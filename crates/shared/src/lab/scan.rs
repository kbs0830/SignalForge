//! 行為掃描：逐步檢查同車道重疊、位置跳躍、真正卡住、堵路口、進口零通過、全域死結，
//! 並統計每個進口的到達、通過與結束時佇列。階段二的除錯工具；精簡版測試鎖住「沒有重疊、沒有死結、沒有卡住」。

use std::collections::HashMap;

use super::map::{LabMap, templates};
use super::micro::LabSim;
use super::net::SegKind;
use super::params::DT;

#[derive(Debug, Default, Clone)]
pub struct ArmStat {
    pub arrivals: u32,
    pub departures: u32,
    pub end_queue: u32,
}

#[derive(Debug, Default)]
pub struct ScanReport {
    pub overlaps: Vec<String>,
    pub jumps: Vec<String>,
    pub stuck: Vec<String>,
    pub box_blocked: Vec<String>,
    pub no_throughput: Vec<String>,
    pub deadlock: Vec<String>,
    pub arms: HashMap<(usize, usize), ArmStat>,
}

pub fn scan(id: &str, seed: u64, dur: f64) -> ScanReport {
    let p = LabMap::template(id).unwrap();
    scan_map(&p.map, &p.demand, seed, dur)
}

pub fn scan_map(map: &LabMap, demand: &super::map::Demand, seed: u64, dur: f64) -> ScanReport {
    let mut s = LabSim::new(map, demand, seed).unwrap();
    let mut rep = ScanReport {
        ..ScanReport::default()
    };
    let lay = s.layout();
    let cycle = lay
        .phases
        .iter()
        .map(|ph| {
            ph.iter()
                .map(|x| x.green_s + x.yellow_s + x.all_red_s)
                .sum::<f64>()
        })
        .fold(0.0, f64::max);
    let signalized = cycle > 0.0;
    let no_pass_limit = if signalized { 2.0 * cycle } else { 120.0 };
    let steps = (dur / DT).round() as usize;
    // 每台車：上一步位置、各種計時
    let mut prev_pos: HashMap<u32, (f64, f64, f64)> = HashMap::new();
    let mut prev_ri: HashMap<u32, (usize, usize, usize)> = HashMap::new();
    let mut stuck_t: HashMap<u32, f64> = HashMap::new();
    let mut box_t: HashMap<u32, f64> = HashMap::new();
    let mut reported: std::collections::HashSet<(u8, u32)> = Default::default();
    let mut last_depart: HashMap<(usize, usize), f64> = HashMap::new();
    let mut last_finish = 0.0;
    let mut last_fin_count = 0u32;
    for _ in 0..steps {
        s.step(DT);
        s.bucket();
        let t = s.time();
        // 重疊
        for l in &s.by_seg {
            for c in 0..2 {
                let list: Vec<usize> = l
                    .iter()
                    .copied()
                    .filter(|&i| usize::from(s.veh[i].lateral()) == c)
                    .collect();
                for w in list.windows(2) {
                    let (a, b) = (&s.veh[w[0]], &s.veh[w[1]]);
                    let gap = a.pos - a.len - b.pos;
                    if gap < -0.05 && reported.insert((0, b.id)) {
                        let desc = |v: &super::micro::Veh| {
                            let (sg, _) = v.route[v.ri];
                            let k = match s.net.segs[sg].kind {
                                SegKind::Approach { node, arm, lane } => {
                                    format!("進口{node}-{arm}-{lane}")
                                }
                                SegKind::Exit => "出口".into(),
                                SegKind::Cross { mv } => {
                                    let m = &s.net.moves[mv];
                                    format!("動線{}-{}→{}", m.node, m.in_arm, m.out_arm)
                                }
                                SegKind::Ring { node, k, lane } => format!("環道{node}-{k}-{lane}"),
                            };
                            format!("{k} seg{sg} pos{:.1} v{:.1} ri{}", v.pos, v.v, v.ri)
                        };
                        rep.overlaps.push(format!(
                            "t={t:.1} 車{} [{}] 與前車{} [{}] 淨距 {gap:.2}",
                            b.id,
                            desc(b),
                            a.id,
                            desc(a)
                        ));
                    }
                }
            }
        }
        // 位置跳躍
        let snap = s.snapshot();
        let mut cur = HashMap::new();
        for v in &snap.vehicles {
            if let Some(&(px, py, pv)) = prev_pos.get(&v.id) {
                let d = (v.x - px).hypot(v.y - py);
                let lim = v.speed.max(pv) * DT * 1.2 + 0.6;
                if d > lim && reported.insert((1, v.id)) {
                    let at = s
                        .veh
                        .iter()
                        .find(|u| u.id == v.id)
                        .map_or(String::new(), |u| {
                            let (sg, _) = u.route[u.ri];
                            format!(
                                "{:?} seg{sg} pos{:.1} ri{}",
                                s.net.segs[sg].kind, u.pos, u.ri
                            )
                        });
                    rep.jumps.push(format!(
                        "t={t:.1} 車{} 一步移動 {d:.2} m（速度 {:.1}）{at}",
                        v.id, v.speed
                    ));
                }
            }
            cur.insert(v.id, (v.x, v.y, v.speed));
        }
        prev_pos = cur;
        // 逐車
        let mut nowri = HashMap::new();
        for i in 0..s.veh.len() {
            let v = &s.veh[i];
            let (seg, _) = v.route[v.ri];
            let kind = s.net.segs[seg].kind;
            if let SegKind::Approach { node, arm, .. } = kind {
                nowri.insert(v.id, (v.ri, node, arm));
                if !prev_ri.contains_key(&v.id) && v.ri == 0 {
                    rep.arms.entry((node, arm)).or_default().arrivals += 1;
                }
            } else {
                nowri.insert(v.id, (v.ri, usize::MAX, usize::MAX));
            }
            if v.v < 0.1 {
                match kind {
                    SegKind::Approach { .. } => {
                        let d = s.decide(i);
                        // 有路權（閘門沒關）、前方沒車、卻停著
                        if !d.gate_closed && d.leader_gap > 8.0 {
                            let e = stuck_t.entry(v.id).or_insert(0.0);
                            *e += DT;
                            if *e > 20.0 && reported.insert((2, v.id)) {
                                rep.stuck.push(format!(
                                    "t={t:.1} 車{} 閘門開著、前方 {:.0} m 無車，卻停 {:.0} 秒",
                                    v.id, d.leader_gap, *e
                                ));
                            }
                        } else {
                            stuck_t.remove(&v.id);
                        }
                    }
                    SegKind::Cross { .. } => {
                        let e = box_t.entry(v.id).or_insert(0.0);
                        *e += DT;
                        if *e > 40.0 && reported.insert((3, v.id)) {
                            rep.box_blocked
                                .push(format!("t={t:.1} 車{} 在路口內停超過 40 秒", v.id));
                        }
                    }
                    _ => {}
                }
            } else {
                stuck_t.remove(&v.id);
                box_t.remove(&v.id);
            }
        }
        // 通過停止線：上一步在進口、這一步離開進口
        let alive: std::collections::HashSet<u32> = s.veh.iter().map(|v| v.id).collect();
        for (id, &(_, node, arm)) in &prev_ri {
            if node == usize::MAX {
                continue;
            }
            let left = match nowri.get(id) {
                Some(&(_, n2, a2)) => n2 != node || a2 != arm,
                None => !alive.contains(id),
            };
            if left {
                rep.arms.entry((node, arm)).or_default().departures += 1;
                last_depart.insert((node, arm), t);
            }
        }
        // 進口有車但太久沒有任何車通過
        let mut queued: HashMap<(usize, usize), u32> = HashMap::new();
        for v in &s.veh {
            if let SegKind::Approach { node, arm, .. } = s.net.segs[v.route[v.ri].0].kind
                && v.v < 1.0
            {
                *queued.entry((node, arm)).or_default() += 1;
            }
        }
        for (&k, &q) in &queued {
            let since = t - last_depart.get(&k).copied().unwrap_or(0.0);
            if q > 0 && since > no_pass_limit && reported.insert((4, (k.0 * 100 + k.1) as u32)) {
                let mut detail = String::new();
                for i in 0..s.veh.len() {
                    let v = &s.veh[i];
                    if let SegKind::Approach { node, arm, lane } = s.net.segs[v.route[v.ri].0].kind
                        && (node, arm) == k
                        && s.rank_of(i) == 0
                    {
                        let d = s.decide(i);
                        detail += &format!(
                            " [車{} 道{lane} {:?} v{:.1} pos{:.0}/{:.0} 閘門關{} hard{} 最小空檔{:.1} 等{:.0}s]",
                            v.id,
                            v.turn,
                            v.v,
                            v.pos,
                            s.net.segs[v.route[v.ri].0].len,
                            d.gate_closed,
                            d.gate_hard,
                            d.min_gap,
                            v.wait_s
                        );
                    }
                }
                rep.no_throughput.push(format!(
                    "t={t:.1} 路口{} 來向{} 有 {q} 台等待，已 {since:.0} 秒沒有車通過{detail}",
                    k.0, k.1
                ));
            }
        }
        // 全域死結
        if snap.finished != last_fin_count {
            last_fin_count = snap.finished;
            last_finish = t;
        }
        // 開頭那段場內是空的、第一批車還在路上或在等第一個綠燈（週期長的號誌可超過 60 秒），不算死結
        if !s.veh.is_empty()
            && t > no_pass_limit
            && t - last_finish > 60.0
            && reported.insert((5, 0))
        {
            rep.deadlock.push(format!(
                "t={t:.1} 場內 {} 台但 60 秒沒有車離開",
                s.veh.len()
            ));
        }
        prev_ri = nowri;
    }
    for v in &s.veh {
        if let SegKind::Approach { node, arm, .. } = s.net.segs[v.route[v.ri].0].kind
            && v.v < 1.0
        {
            rep.arms.entry((node, arm)).or_default().end_queue += 1;
        }
    }
    rep
}

/// 全部模板 × 種子 1–5 × 900 秒：`cargo test --release -p signalforge-shared lab::scan::scan_all -- --ignored --nocapture`
#[test]
#[ignore]
fn scan_all() {
    for t in templates() {
        for seed in 1..=5 {
            let r = scan(t.id, seed, 900.0);
            println!(
                "{:26} seed {} 重疊 {} 跳躍 {} 卡住 {} 堵路口 {} 零通過 {} 死結 {}",
                t.id,
                seed,
                r.overlaps.len(),
                r.jumps.len(),
                r.stuck.len(),
                r.box_blocked.len(),
                r.no_throughput.len(),
                r.deadlock.len()
            );
            for m in r
                .overlaps
                .iter()
                .chain(&r.jumps)
                .chain(&r.stuck)
                .chain(&r.box_blocked)
                .chain(&r.no_throughput)
                .chain(&r.deadlock)
                .take(4)
            {
                println!("    {m}");
            }
            if seed == 1 {
                let mut ks: Vec<_> = r.arms.iter().collect();
                ks.sort_by_key(|(k, _)| **k);
                for (k, a) in ks {
                    println!(
                        "    進口 {}-{}: 到達 {} 通過 {} 結束佇列 {}",
                        k.0, k.1, a.arrivals, a.departures, a.end_queue
                    );
                }
            }
        }
    }
}

#[test]
#[ignore]
fn scan_one() {
    let id = std::env::var("SCAN_ID").unwrap_or("chongzheng".into());
    let r = scan(&id, 1, 900.0);
    for m in r
        .overlaps
        .iter()
        .chain(&r.jumps)
        .chain(&r.stuck)
        .chain(&r.box_blocked)
        .chain(&r.no_throughput)
        .chain(&r.deadlock)
        .take(12)
    {
        println!("{m}");
    }
}

#[test]
#[ignore]
fn scan_debug_veh() {
    let id = std::env::var("SCAN_ID").unwrap_or("chongzheng".into());
    let seed: u64 = std::env::var("SCAN_SEED")
        .ok()
        .and_then(|x| x.parse().ok())
        .unwrap_or(1);
    let vid: u32 = std::env::var("SCAN_VEH")
        .ok()
        .and_then(|x| x.parse().ok())
        .unwrap_or(1);
    let until: f64 = std::env::var("SCAN_T")
        .ok()
        .and_then(|x| x.parse().ok())
        .unwrap_or(400.0);
    let p = LabMap::template(&id).unwrap();
    let mut s = LabSim::new(&p.map, &p.demand, seed).unwrap();
    s.run(until);
    let Some(vi) = s.veh.iter().position(|v| v.id == vid) else {
        println!("車不存在");
        return;
    };
    let v = &s.veh[vi];
    let (seg, _) = v.route[v.ri];
    println!(
        "車{} seg{seg} {:?} pos{:.1} v{:.1}",
        v.id, s.net.segs[seg].kind, v.pos, v.v
    );
    println!(
        "seg長 {:.1}，領先車: {:?}，路線剩餘 {:?}",
        s.net.segs[seg].len,
        s.leader(vi),
        &v.route[v.ri..]
    );
    for &(sg, _) in &v.route[v.ri..] {
        for &ui in &s.by_seg[sg] {
            let u = &s.veh[ui];
            println!(
                "  seg{sg} 車{} pos{:.1} v{:.1} len{:.1}",
                u.id, u.pos, u.v, u.len
            );
        }
    }
    let Some(&(next, _)) = v.route.get(v.ri + 1) else {
        return;
    };
    let mv = s.net.seg_move[next];
    let m = &s.net.moves[mv];
    println!("動線 {}:{}→{} {:?}", m.in_arm, m.in_lane, m.out_arm, m.turn);
    for c in &m.confs {
        let o = &s.net.moves[c.other];
        let asp = s.ctl[m.node].as_ref().map(|k| k.aspect(c.other));
        println!(
            "  衝突 {:?} 對方 {}:{}→{} {:?} 燈 {:?} 場上 {} 台",
            c.rel,
            o.in_arm,
            o.in_lane,
            o.out_arm,
            o.turn,
            asp,
            s.on_move[c.other].len()
        );
    }
}

/// 鎖住：每個模板（種子 1、300 秒）沒有同車道重疊、沒有位置跳躍、沒有「有路權卻停著」的卡住、沒有全域死結。
/// 「路口內停超過 40 秒」與「進口長時間零通過」不在這裡斷言：它們多半是下游排隊回堵與主道車流把次要道路完全擋住，
/// 屬於需求超過容量的壅塞，見 `docs/LAB-MODEL.md` 的掃描一節。
#[test]
fn 全部模板沒有重疊_跳躍_卡住_死結() {
    for t in templates() {
        let r = scan(t.id, 1, 300.0);
        assert!(
            r.overlaps.is_empty(),
            "{} 同車道重疊：{:?}",
            t.id,
            r.overlaps
        );
        assert!(r.jumps.is_empty(), "{} 位置跳躍：{:?}", t.id, r.jumps);
        assert!(r.stuck.is_empty(), "{} 卡住：{:?}", t.id, r.stuck);
        assert!(r.deadlock.is_empty(), "{} 死結：{:?}", t.id, r.deadlock);
    }
}

#[test]
#[ignore]
fn scan_red_entries() {
    let id = std::env::var("SCAN_ID").unwrap_or("tw_moto_two_stage".into());
    let seed: u64 = std::env::var("SCAN_SEED")
        .ok()
        .and_then(|x| x.parse().ok())
        .unwrap_or(3);
    let p = LabMap::template(&id).unwrap();
    let mut s = LabSim::new(&p.map, &p.demand, seed).unwrap();
    let mut last = 0.0;
    let mut prev: Vec<(u32, usize, f64, f64)> = vec![];
    for _ in 0..6000 {
        let before: Vec<(u32, usize, f64, f64)> = s
            .veh
            .iter()
            .map(|v| (v.id, v.route[v.ri].0, v.pos, v.v))
            .collect();
        s.step(DT);
        let r = s.metrics().red_entries;
        if r > last {
            last = r;
            println!("t={:.1} 紅燈闖入 累計 {r}", s.time());
            for v in &s.veh {
                let (sg, _) = v.route[v.ri];
                if let Some(&(_, osg, op, ov)) = before.iter().find(|b| b.0 == v.id)
                    && (osg != sg
                        || (s.net.segs[sg].len - v.pos) < 6.0
                            && matches!(s.net.segs[sg].kind, SegKind::Approach { .. }))
                {
                    let mv = v.route.get(v.ri + 1).map(|r| s.net.seg_move[r.0]);
                    let asp =
                        mv.and_then(|m| s.ctl.iter().flatten().next().map(|c| (m, c.aspect(m))));
                    println!(
                        "  車{} {:?} kind{:?} seg{osg}→{sg} pos {op:.1}→{:.1} v {ov:.1}→{:.1} 動線/燈 {:?} offset{}",
                        v.id, s.net.segs[sg].kind, v.kind, v.pos, v.v, asp, s.net.stop_off[osg]
                    );
                }
            }
        }
        prev = before;
    }
    let _ = prev;
}

#[test]
#[ignore]
fn scan_trace_veh() {
    let id = std::env::var("SCAN_ID").unwrap_or("simple_cross".into());
    let seed: u64 = std::env::var("SCAN_SEED")
        .ok()
        .and_then(|x| x.parse().ok())
        .unwrap_or(1);
    let vid: u32 = std::env::var("SCAN_VEH")
        .ok()
        .and_then(|x| x.parse().ok())
        .unwrap_or(1);
    let t0: f64 = std::env::var("SCAN_T0")
        .ok()
        .and_then(|x| x.parse().ok())
        .unwrap_or(0.0);
    let t1: f64 = std::env::var("SCAN_T1")
        .ok()
        .and_then(|x| x.parse().ok())
        .unwrap_or(100.0);
    let p = LabMap::template(&id).unwrap();
    let mut s = LabSim::new(&p.map, &p.demand, seed).unwrap();
    s.run(t0);
    let mut last = String::new();
    while s.time() < t1 {
        s.step(DT);
        let Some(vi) = s.veh.iter().position(|v| v.id == vid) else {
            break;
        };
        let v = &s.veh[vi];
        let (seg, _) = v.route[v.ri];
        let Some(&(next, _)) = v.route.get(v.ri + 1) else {
            break;
        };
        let mv = s.net.seg_move[next];
        let asp = s.ctl[s.net.moves[mv].node].as_ref().map(|k| k.aspect(mv));
        let d = s.decide(vi);
        let line = format!(
            "{:?} 閘門關{} hard{} commit{} 最小空檔{:.1} d={:.1} v={:.1} rank{} seg{seg}",
            asp,
            d.gate_closed,
            d.gate_hard,
            d.commit,
            d.min_gap,
            s.d_line(vi),
            v.v,
            s.rank_of(vi)
        );
        if line != last {
            println!("t={:.1} {line}", s.time());
            last = line;
        }
    }
}
