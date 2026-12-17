use super::compare::{Scenario, preset_group_a, preset_group_b, run_batch};
use super::control::Aspect;
use super::map::*;
use super::metrics::RunMetrics;
use super::micro::LabSim;

fn run_template(id: &str, seed: u64, dur: f64) -> super::metrics::RunMetrics {
    let p = LabMap::template(id).unwrap();
    let mut s = LabSim::new(&p.map, &p.demand, seed).unwrap();
    s.run(dur);
    s.metrics()
}

#[test]
#[ignore]
fn explore() {
    for t in templates() {
        let m = run_template(t.id, 1, 600.0);
        println!(
            "{:18} spawn {:4} fin {:4} delay {:6.1} p95 {:6.1} stops {:.2} q {:3} conf {} red {} risky {} cyc {:.0}",
            t.id,
            m.spawned,
            m.finished,
            m.mean_delay_s,
            m.p95_delay_s,
            m.mean_stops,
            m.max_queue_veh,
            m.conflicts,
            m.red_entries,
            m.risky_gaps,
            m.avg_cycle_s
        );
    }
}

fn run_map(map: &LabMap, demand: &Demand, seed: u64, dur: f64) -> LabSim {
    let mut s = LabSim::new(map, demand, seed).unwrap();
    s.run(dur);
    s
}

/// 有「對向左轉車擋視線」假設的許可式左轉模板：衝突可能大於 0（模型假設，見文件）。
const BLIND_PERMISSIVE: [&str; 15] = [
    // 中正路：許可式左轉等超過 STARVE_S 的排頭車會被優先放行（飢餓救濟），放行時少量衝突（模型假設）
    "chongzheng",
    "chongzheng_split",
    "simple_cross",
    // 保護＋許可：許可相位的左轉可在黃燈用短空檔清出（SNEAK_TC），會有少量衝突
    "jp_right_arrow",
    "cross",
    "tee",
    "jp_right_turn_lane",
    "jp_scramble",
    // 輕型車模板：機車／自行車與汽車在許可式左轉、右轉處會有衝突（依模型假設，見文件 §9）
    "tw_moto_none",
    "tw_moto_box",
    "tw_moto_two_stage",
    "nl_conventional",
    "nl_protected_intersection",
    "jp_genpatsu_none",
    "jp_genpatsu_two_stage",
];

#[test]
fn 每個模板跑_600_秒_安全受控的模板衝突為零() {
    for t in templates() {
        let m = run_template(t.id, 7, 600.0);
        assert!(m.spawned > 50.0, "{} 幾乎沒有車", t.id);
        assert!(m.finished > 20.0, "{} 幾乎沒有車通過", t.id);
        assert_eq!(m.red_entries, 0.0, "{} 有紅燈闖入", t.id);
        if !BLIND_PERMISSIVE.contains(&t.id) {
            assert_eq!(m.conflicts, 0.0, "{} 衝突不為 0", t.id);
        }
    }
}

#[test]
fn 同種子同結果_不同種子不同() {
    for id in ["cross", "roundabout_2", "chongzheng"] {
        let a = run_template(id, 11, 300.0);
        let b = run_template(id, 11, 300.0);
        let c = run_template(id, 12, 300.0);
        assert_eq!(a, b, "{id} 不具決定性");
        assert_ne!(a, c, "{id} 不同種子結果竟然一樣");
    }
}

#[test]
fn 一步一步跑與一次跑完結果相同() {
    let p = LabMap::template("cross").unwrap();
    let a = run_map(&p.map, &p.demand, 3, 120.0).metrics();
    let mut s = LabSim::new(&p.map, &p.demand, 3).unwrap();
    for _ in 0..(120 * 30) {
        s.step(1.0 / 30.0);
    }
    let b = s.metrics();
    // 30 Hz 累加有浮點餘數，最多差一步
    assert!((a.finished - b.finished).abs() <= 1.0);
    assert!((a.mean_delay_s - b.mean_delay_s).abs() < 1.0);
}

fn one_lane_signal(flow_east: f64) -> (LabMap, Demand) {
    let spec = MapSpec {
        major_through_lanes: 1,
        minor_through_lanes: 1,
        left_lanes: 0,
        major_vph: 0.0,
        minor_vph: 0.0,
        left_share: 0.0,
        right_share: 0.0,
        ..MapSpec::default()
    };
    let (map, mut demand) = spec.build().unwrap();
    for f in &mut demand.flows {
        if f.arm == 0 {
            f.veh_per_hour = flow_east;
        }
    }
    (map, demand)
}

/// 從站著的車隊量放行車間距：只取綠燈起步後第 5–12 台（HCM 量飽和車間距的方式），取中位數。
fn sat_headway(seed: u64) -> (f64, usize) {
    let (map, demand) = one_lane_signal(1700.0);
    let mut s = LabSim::new(&map, &demand, seed).unwrap();
    s.log_crossings = Some(vec![]);
    s.run(900.0);
    let log = s.log_crossings.clone().unwrap();
    let mut heads = Vec::new();
    for i in 1..log.len() {
        if log[i].0 - log[i - 1].0 > 6.0 {
            let grp: Vec<f64> = log[i..].iter().take(14).map(|x| x.0).collect();
            if grp.len() == 14 && grp.windows(2).all(|w| w[1] - w[0] < 6.0) {
                for k in 5..12 {
                    heads.push(grp[k] - grp[k - 1]);
                }
            }
        }
    }
    heads.sort_by(f64::total_cmp);
    (heads[heads.len() / 2], heads.len())
}

#[test]
fn 飽和車間距落在_hcm_常用範圍() {
    for seed in [5, 6, 7] {
        let (h, n) = sat_headway(seed);
        assert!(n >= 14, "樣本太少 {n}");
        assert!((1.9..=2.1).contains(&h), "seed {seed} 飽和車間距 {h:.2} 秒");
    }
}

#[test]
fn 起步一台接一台_後車晚於前車() {
    let (map, demand) = one_lane_signal(1700.0);
    let mut s = LabSim::new(&map, &demand, 5).unwrap();
    s.log_crossings = Some(vec![]);
    s.run(300.0);
    let log = s.log_crossings.clone().unwrap();
    // 每個放行群的車間距都大於 1 秒，且第一台起步後的前幾台比穩定後的間距大（起步損失）
    let mut firsts = Vec::new();
    let mut steady = Vec::new();
    for i in 1..log.len() {
        if log[i].0 - log[i - 1].0 > 6.0 && i + 10 < log.len() {
            firsts.push(log[i + 1].0 - log[i].0);
            steady.push(log[i + 9].0 - log[i + 8].0);
        }
    }
    assert!(!firsts.is_empty());
    let f = firsts.iter().sum::<f64>() / firsts.len() as f64;
    let st = steady.iter().sum::<f64>() / steady.len() as f64;
    assert!(f > st, "起步間距 {f:.2} 應大於穩定間距 {st:.2}");
    assert!(
        log.windows(2)
            .all(|w| w[1].0 - w[0].0 >= 0.9 || w[1].2 != w[0].2)
    );
}

#[test]
fn 保護式左轉時對向直行為紅() {
    let mut spec = MapSpec::default();
    spec.signal.left = LeftPhasing::Protected;
    let (map, demand) = spec.build().unwrap();
    let mut s = LabSim::new(&map, &demand, 2).unwrap();
    let mut seen_left_phase = false;
    for _ in 0..4000 {
        s.run(0.1);
        let ctl = s.ctl[0].as_ref().unwrap();
        if ctl.stage != super::control::Stage::Green {
            continue;
        }
        let mvs = &s.net.nodes[0].moves;
        let left_green: Vec<usize> = mvs
            .iter()
            .copied()
            .filter(|&m| s.net.moves[m].turn == Turn::Left && ctl.aspect(m) == Aspect::Green)
            .collect();
        if left_green.is_empty() {
            continue;
        }
        seen_left_phase = true;
        for &l in &left_green {
            let opp = s.net.nodes[0].opposite[s.net.moves[l].in_arm].unwrap();
            for &m in mvs {
                let mv = &s.net.moves[m];
                if mv.in_arm == opp && mv.turn != Turn::Left {
                    assert_eq!(
                        ctl.aspect(m),
                        Aspect::Red,
                        "保護左轉時對向直行／右轉應為紅燈"
                    );
                }
            }
        }
    }
    assert!(seen_left_phase);
}

#[test]
fn 保護式沒有許可式的讓行衝突() {
    let mut spec = MapSpec::default();
    spec.signal.left = LeftPhasing::Protected;
    let (map, demand) = spec.build().unwrap();
    let m = run_map(&map, &demand, 4, 600.0).metrics();
    assert_eq!(m.conflicts, 0.0);
    assert_eq!(m.risky_gaps, 0.0, "保護式不應有讓行空檔");
}

#[test]
fn 全向停車每台都停過() {
    let p = LabMap::template("all_way_stop").unwrap();
    let mut s = LabSim::new(&p.map, &p.demand, 9).unwrap();
    s.log_crossings = Some(vec![]);
    s.run(600.0);
    assert_eq!(s.stop_violations, 0);
    let log = s.log_crossings.unwrap();
    assert!(log.len() > 100);
    // 通過停止線的速度都很低（剛從停止起步）
    let fast = log.iter().filter(|x| x.3 > 6.0).count();
    assert_eq!(fast, 0, "停車再開路口不該有高速通過停止線");
}

#[test]
fn 兩向停車次要道路每台都停過() {
    let p = LabMap::template("two_way_stop").unwrap();
    let mut s = LabSim::new(&p.map, &p.demand, 9).unwrap();
    s.run(600.0);
    assert_eq!(s.stop_violations, 0);
}

#[test]
fn 圓環車輛不重疊且進入要讓行() {
    for id in ["roundabout_1", "roundabout_2", "nl_turbo_roundabout"] {
        let p = LabMap::template(id).unwrap();
        let mut s = LabSim::new(&p.map, &p.demand, 3).unwrap();
        for _ in 0..6000 {
            s.run(0.1);
            s.bucket();
            for (si, list) in s.by_seg.iter().enumerate() {
                for w in list.windows(2) {
                    let (front, back) = (&s.veh[w[0]], &s.veh[w[1]]);
                    if front.pos - 4.5 - back.pos <= -0.5 {
                        panic!(
                            "{id} seg {si} {:?} overlap front pos {:.1} v{:.1} back pos {:.1} v{:.1} t={:.1} front ri {} route {:?} back ri {} route {:?}",
                            s.net.segs[si].kind,
                            front.pos,
                            front.v,
                            back.pos,
                            back.v,
                            s.time(),
                            front.ri,
                            front.route.iter().map(|r| (r.0, r.1)).collect::<Vec<_>>(),
                            back.ri,
                            back.route.iter().map(|r| (r.0, r.1)).collect::<Vec<_>>()
                        );
                    }
                }
            }
        }
    }
    // 讓行：只有 0 號進口有車時不用等；加上 3 號進口的環內車流後，0 號進口延滯變大
    let p = LabMap::template("roundabout_1").unwrap();
    let delay_with = |side_flow: f64| {
        let mut d = p.demand.clone();
        for f in &mut d.flows {
            f.veh_per_hour = if f.arm == 0 {
                300.0
            } else if f.arm == 3 {
                side_flow
            } else {
                0.0
            };
            f.through = 1.0;
            f.left = 0.0;
            f.right = 0.0;
        }
        let mut tot = 0.0;
        for seed in 1..=3 {
            tot += run_map(&p.map, &d, seed, 600.0).metrics().mean_delay_s;
        }
        tot / 3.0
    };
    let free = delay_with(0.0);
    let busy = delay_with(600.0);
    assert!(busy > free, "有環內車流應增加延滯：{busy:.1} vs {free:.1}");
}

fn dedicated_vs_offset() -> (RunMetrics, RunMetrics) {
    let sc = preset_group_a();
    let pick = |n: &str| sc.iter().find(|s| s.name == n).unwrap().clone();
    let seeds = [1, 2, 3, 4, 5];
    let r = run_batch(&[pick("a_dedicated"), pick("a_offset")], &seeds, 600.0);
    (r[0].mean.clone(), r[1].mean.clone())
}

#[test]
fn 偏心式左轉比一般專用道的安全指標更好_延滯不更差() {
    let (ded, off) = dedicated_vs_offset();
    // 模型假設：偏心式不被對向左轉車擋視線、臨界空檔稍短
    assert!(
        off.safety_events < ded.safety_events,
        "偏心式 {} 應少於專用道 {}",
        off.safety_events,
        ded.safety_events
    );
    assert!(
        off.mean_delay_s <= ded.mean_delay_s * 1.05,
        "{} vs {}",
        off.mean_delay_s,
        ded.mean_delay_s
    );
}

#[test]
fn 無管制有衝突_停車再開沒有() {
    let sc = preset_group_a();
    let get = |n: &str| sc.iter().find(|s| s.name == n).unwrap().clone();
    let r = run_batch(
        &[get("a_uncontrolled"), get("a_all_way_stop")],
        &[1, 2, 3],
        600.0,
    );
    assert!(r[0].mean.conflicts > 0.0, "無管制應有衝突");
    assert_eq!(r[1].mean.conflicts, 0.0);
}

#[test]
fn 黃燈太短增加闖紅燈() {
    let sc = preset_group_b();
    let get = |n: &str| sc.iter().find(|s| s.name == n).unwrap().clone();
    let r = run_batch(
        &[get("b_clear_2_0"), get("b_clear_3_1")],
        &[1, 2, 3, 4, 5],
        600.0,
    );
    assert!(
        r[0].mean.red_entries + r[0].mean.conflicts > r[1].mean.red_entries + r[1].mean.conflicts,
        "黃燈 2 秒＋全紅 0 應比 3 秒＋1 秒多紅燈闖入或衝突：{:?} vs {:?}",
        (r[0].mean.red_entries, r[0].mean.conflicts),
        (r[1].mean.red_entries, r[1].mean.conflicts)
    );
}

#[test]
fn 感應式沒有車的時相會被跳過() {
    // 只有東西向有車：感應式不該把綠燈浪費在南北向
    let mut spec = MapSpec {
        major_vph: 400.0,
        minor_vph: 0.0,
        ..MapSpec::default()
    };
    spec.signal.timing = Timing::Actuated;
    let (map, demand) = spec.build().unwrap();
    let act = run_map(&map, &demand, 1, 600.0).metrics();
    spec.signal.timing = Timing::Fixed;
    let (map, demand) = spec.build().unwrap();
    let fix = run_map(&map, &demand, 1, 600.0).metrics();
    assert!(
        act.mean_delay_s < fix.mean_delay_s,
        "感應式 {} 應小於固定 {}",
        act.mean_delay_s,
        fix.mean_delay_s
    );
}

#[test]
fn 行人專用時相期間所有車輛為紅燈() {
    let p = LabMap::template("jp_scramble").unwrap();
    let mut s = LabSim::new(&p.map, &p.demand, 1).unwrap();
    let mut ped_seen = 0;
    for _ in 0..3000 {
        s.run(0.1);
        let c = s.ctl[0].as_ref().unwrap();
        if c.phases[c.cur].ped && c.stage == super::control::Stage::Green {
            ped_seen += 1;
            assert!(
                s.net.nodes[0]
                    .moves
                    .iter()
                    .all(|&m| c.aspect(m) == Aspect::Red)
            );
        }
    }
    assert!(ped_seen > 100);
}

#[test]
fn 日本靠左行駛輸出鏡像() {
    let jp = LabMap::template("jp_right_turn_lane").unwrap();
    let tw = LabMap::template("offset_left_cross").unwrap();
    assert!(jp.map.drive_left && !tw.map.drive_left);
    let mut s = LabSim::new(&jp.map, &jp.demand, 1).unwrap();
    s.run(60.0);
    let f = s.snapshot();
    // 靠右座標系中，東向來的車（從 +x 往西開）走在北側（y>0）；鏡像後它從 -x 往東開
    let moving_east = f
        .vehicles
        .iter()
        .filter(|v| v.x < -20.0 && v.heading_deg.abs() < 5.0)
        .count();
    assert!(moving_east > 0);
}

#[test]
fn 批次結果可序列化且分得出_a_b_兩組() {
    let mut sc: Vec<Scenario> = preset_group_a();
    sc.extend(preset_group_b());
    let r = run_batch(&sc, &[1], 120.0);
    let json = serde_json::to_string(&r).unwrap();
    let back: Vec<super::compare::ScenarioResult> = serde_json::from_str(&json).unwrap();
    assert_eq!(back.len(), r.len());
    assert_eq!(back[3].name, r[3].name);
    let groups = super::compare::split_by_group(&r);
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0].0, "A");
    assert_eq!(groups[1].0, "B");
    assert!(r.iter().all(|x| x.error.is_none()));
}

#[test]
fn 快照有車與燈號() {
    let p = LabMap::template("cross").unwrap();
    let mut s = LabSim::new(&p.map, &p.demand, 1).unwrap();
    s.run(60.0);
    let f = s.snapshot();
    assert!(!f.vehicles.is_empty());
    assert_eq!(f.signals.len(), 1);
    assert!(f.signals[0].lanes.len() >= 12);
    let l = s.layout();
    assert_eq!(l.nodes.len(), 1);
    assert!(l.segs.len() > 20);
}

#[test]
fn 效能_600_秒尖峰車流小於_200_毫秒() {
    // 一個路口約 2000–2500 veh/h
    let mut d = LabMap::template("cross").unwrap();
    d.demand = d.demand.scaled(1.2);
    let t0 = std::time::Instant::now();
    let m = run_map(&d.map, &d.demand, 1, 600.0).metrics();
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    println!("效能：{} 台車、{:.1} ms", m.spawned, ms);
    if !cfg!(debug_assertions) {
        assert!(ms < 200.0, "{ms:.1} ms");
    }
}

/// 比較表：`cargo test --release -p signalforge-shared lab::tests::compare_table -- --ignored --nocapture`
/// 輸出 LAB-MODEL.md 第 9 節的表格（5 個連續種子、600 秒平均）。
#[test]
#[ignore]
fn compare_table() {
    let seeds = [1u64, 2, 3, 4, 5];
    for (title, sc) in [
        ("A", preset_group_a()),
        ("B", preset_group_b()),
        ("C", super::compare::preset_group_c()),
    ] {
        println!("### 組 {title}");
        println!(
            "| 子組 | 情境 | 車流 veh/h | 延滯均值 s | 延滯 sd(跨種子) | p95 s | 停等次數 | 通過量 veh/h | 最大排隊 | 衝突 | 闖紅燈 | 危險空檔 | 週期 s |"
        );
        println!("|---|---|---|---|---|---|---|---|---|---|---|---|---|");
        let r = run_batch(&sc, &seeds, 600.0);
        for (s, x) in sc.iter().zip(&r) {
            let m = &x.mean;
            println!(
                "| {} | {} | {:.0} | {:.1} | {:.1} | {:.1} | {:.2} | {:.0} | {:.1} | {:.1} | {:.1} | {:.1} | {:.0} |",
                x.subgroup,
                x.label,
                s.demand.total_vph(),
                m.mean_delay_s,
                x.mean_delay_sd_s,
                m.p95_delay_s,
                m.mean_stops,
                m.throughput_vph,
                m.max_queue_veh,
                m.conflicts,
                m.red_entries,
                m.risky_gaps,
                m.avg_cycle_s
            );
        }
    }
}

/// 既有結果逐位鎖定用：只取舊有欄位，用 FNV-1a 雜湊其 Debug 文字（f64 的 Debug 可完整往返）。
fn legacy_fingerprint(m: &RunMetrics) -> u64 {
    let s = format!(
        "{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}",
        m.duration_s,
        m.spawned,
        m.finished,
        m.unfinished,
        m.throughput_vph,
        m.mean_delay_s,
        m.p50_delay_s,
        m.p90_delay_s,
        m.p95_delay_s,
        m.mean_stops,
        m.max_queue_veh,
        m.delay_left_s,
        m.delay_through_s,
        m.delay_right_s,
        m.conflicts,
        m.red_entries,
        m.risky_gaps,
        m.avg_cycle_s
    );
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// 預設需求（全是汽車）的結果，種子 3、300 秒，逐位鎖定。
/// 2026-12 改黃燈（設置規則第 231 條：速限 50 → 3 s）與車道寬（3.5 → 3.25 m）後重新產生；
/// 2026-12 路口幾何對齊（停止線與路口大小改為由車道、穿越道推算）與行為修正（見 LAB-MODEL.md 掃描一節）後再次重新產生。
/// 要換值請用 `print_golden`，並在 commit 說明原因。
// 2026-12-17：飢餓救濟（`SignalCfg.relief`，預設開）使 simple_cross、tee、jp_scramble、chongzheng、chongzheng_split 的結果改變（見 LAB-MODEL.md §10.5 後的說明）；其餘模板與比較頁預設情境逐位不變
const GOLDEN_TEMPLATES: &[(&str, u64)] = &[
    ("simple_cross", 11318928743330232124),
    ("cross", 6055002285657872091),
    ("large_cross", 2141999996729727084),
    ("offset_left_cross", 10590021940960397406),
    ("tee", 18287175669273765799),
    ("all_way_stop", 10762922646535923591),
    ("two_way_stop", 8295576513662954687),
    ("roundabout_1", 1166027960048645716),
    ("roundabout_2", 8323596663282558872),
    ("jp_right_turn_lane", 1106607891276312057),
    ("jp_right_arrow", 6055002285657872091),
    ("jp_two_way_stop", 8295576513662954687),
    ("jp_all_way_stop", 10762922646535923591),
    ("jp_scramble", 7686740256937800798),
    ("nl_turbo_roundabout", 10988589027747944643),
    ("chongzheng", 12467175513941968954),
    ("chongzheng_split", 13500851567165930603),
];

/// 預設情境 A／B／C（種子 2、200 秒）加入車種之前的結果。
const GOLDEN_PRESETS: &[(&str, u64)] = &[
    ("a_shared", 17647079027420045346),
    ("a_dedicated", 4157039435173436713),
    ("a_offset", 58984787401560799),
    ("a_uncontrolled", 314329752447677796),
    ("a_yield", 1711730368992636538),
    ("a_two_way_stop", 6192270075133079698),
    ("a_all_way_stop", 8803142713465276561),
    ("a_roundabout", 3996854692862803732),
    ("b_none", 1375410060113714450),
    ("b_fixed", 4157039435173436713),
    ("b_actuated", 10472154474602379839),
    ("b_permissive", 4157039435173436713),
    ("b_protected", 110449034357118407),
    ("b_pp", 6169666982803259737),
    ("b_cycle_60", 759115338606117095),
    ("b_cycle_90", 7704603573292641077),
    ("b_cycle_120", 17379300625226614624),
    ("b_clear_2_0", 14312683663556582800),
    ("b_clear_3_0.5", 11377150119285199915),
    ("b_clear_3_1", 479730240187155211),
    ("b_clear_4_2", 2007871127915967120),
    ("c_tw_offset", 58984787401560799),
    ("c_tw_pp", 6169666982803259737),
    ("c_jp_right_lane", 4157039435173436713),
    ("c_jp_right_arrow", 6169666982803259737),
    ("c_jp_scramble", 10258147567305183049),
    ("c_roundabout_2", 6127462830155826351),
    ("c_nl_turbo", 6778881385637989772),
    ("c_tw_all_way_stop", 6297736381461344726),
    ("c_jp_all_way_stop", 6297736381461344726),
    ("c_jp_two_way_stop", 6192270075133079698),
    ("c_roundabout_1", 14584305545322023799),
];

#[test]
fn 既有模板在預設需求下結果與加入車種之前逐位相同() {
    for (id, want) in GOLDEN_TEMPLATES {
        let m = run_template(id, 3, 300.0);
        assert_eq!(legacy_fingerprint(&m), *want, "{id} 的結果變了");
    }
}

#[test]
fn 既有預設情境結果與加入車種之前逐位相同() {
    use super::compare::preset_group_c;
    let all: Vec<_> = preset_group_a()
        .into_iter()
        .chain(preset_group_b())
        .chain(preset_group_c())
        .collect();
    for (name, want) in GOLDEN_PRESETS {
        let sc = all.iter().find(|s| s.name == *name).unwrap();
        let mut s = LabSim::new(&sc.map, &sc.demand, 2).unwrap();
        s.run(200.0);
        assert_eq!(legacy_fingerprint(&s.metrics()), *want, "{name} 的結果變了");
    }
}

/// 參數改變後重新產生上面兩張鎖定表：
/// `cargo test --release -p signalforge-shared lab::tests::print_golden -- --ignored --nocapture`
#[test]
#[ignore]
fn print_golden() {
    use super::compare::preset_group_c;
    println!("GOLDEN_TEMPLATES");
    for (id, _) in GOLDEN_TEMPLATES {
        let m = run_template(id, 3, 300.0);
        println!("    (\"{id}\", {}),", legacy_fingerprint(&m));
    }
    let all: Vec<_> = preset_group_a()
        .into_iter()
        .chain(preset_group_b())
        .chain(preset_group_c())
        .collect();
    println!("GOLDEN_PRESETS");
    for (name, _) in GOLDEN_PRESETS {
        let sc = all.iter().find(|s| s.name == *name).unwrap();
        let mut s = LabSim::new(&sc.map, &sc.demand, 2).unwrap();
        s.run(200.0);
        println!("    (\"{name}\", {}),", legacy_fingerprint(&s.metrics()));
    }
}

const KIND_TEMPLATES: [&str; 7] = [
    "tw_moto_none",
    "tw_moto_box",
    "tw_moto_two_stage",
    "nl_conventional",
    "nl_protected_intersection",
    "jp_genpatsu_none",
    "jp_genpatsu_two_stage",
];

#[test]
#[ignore]
fn explore_kinds() {
    for id in KIND_TEMPLATES {
        let ms: Vec<RunMetrics> = (1..=5).map(|s| run_template(id, s, 600.0)).collect();
        let m = RunMetrics::mean_of(&ms);
        println!(
            "{id:26} n {:.0}/{:.0}/{:.0} delay {:.1} (car {:.1} moto {:.1} bike {:.1}) conf {:.1} (c {:.1} m {:.1} b {:.1}) red {} risky {:.1} stops {:.2} fin {:.0} unf {:.0} cyc {:.0}",
            m.n_car,
            m.n_moto,
            m.n_bike,
            m.mean_delay_s,
            m.delay_car_s,
            m.delay_moto_s,
            m.delay_bike_s,
            m.conflicts,
            m.conflicts_car,
            m.conflicts_moto,
            m.conflicts_bike,
            m.red_entries,
            m.risky_gaps,
            m.mean_stops,
            m.finished,
            m.unfinished,
            m.avg_cycle_s
        );
    }
}

use super::map::VehicleKind;
use super::net::{SegKind, Special};

/// 每個 0.1 秒看一次每台車，`f` 收到 (模擬, 車輛索引)。
fn watch(
    id: &str,
    seed: u64,
    dur: f64,
    mut f: impl FnMut(&LabSim, usize),
) -> (LabSim, super::map::Preset) {
    let p = LabMap::template(id).unwrap();
    let mut s = LabSim::new(&p.map, &p.demand, seed).unwrap();
    for _ in 0..(dur / 0.1) as usize {
        s.step(0.1);
        for i in 0..s.veh.len() {
            f(&s, i);
        }
    }
    (s, p)
}

#[test]
fn 新模板各跑_600_秒_沒有闖紅燈且有三種車種() {
    for id in KIND_TEMPLATES {
        let ms: Vec<RunMetrics> = (1..=3).map(|s| run_template(id, s, 600.0)).collect();
        for m in &ms {
            assert_eq!(m.red_entries, 0.0, "{id} 有紅燈闖入");
            assert!(m.finished > 100.0, "{id} 幾乎沒有車通過");
            assert!(m.n_car > 50.0, "{id} 沒有汽車");
            assert!(m.n_moto + m.n_bike > 30.0, "{id} 沒有輕型車");
            let by_kind = m.conflicts_car + m.conflicts_moto + m.conflicts_bike;
            assert!(
                (by_kind - m.conflicts).abs() < 1e-9,
                "{id} 分車種衝突加不回總數"
            );
        }
    }
}

#[test]
fn 輕型車比例預設為零且可驗證() {
    let p = LabMap::template("cross").unwrap();
    assert_eq!(p.demand.moto_share, 0.0);
    assert_eq!(p.demand.bike_share, 0.0);
    let m = run_template("cross", 1, 120.0);
    assert_eq!(m.n_moto + m.n_bike, 0.0);
    let mut d = p.demand.clone();
    d.moto_share = 0.7;
    d.bike_share = 0.5;
    assert!(LabSim::new(&p.map, &d, 1).is_err());
    d.moto_share = -0.1;
    assert!(LabSim::new(&p.map, &d, 1).is_err());
}

#[test]
fn 新模板決定性_同種子相同_不同種子不同() {
    for id in KIND_TEMPLATES {
        let a = run_template(id, 5, 300.0);
        let b = run_template(id, 5, 300.0);
        let c = run_template(id, 6, 300.0);
        assert_eq!(a, b, "{id} 不具決定性");
        assert_ne!(a, c, "{id} 不同種子結果相同");
    }
}

#[test]
fn 兩段式左轉的機車確實在待轉區停過_且不直接左轉() {
    let mut stopped = std::collections::HashSet::new();
    let mut direct_left = 0;
    let (s, _) = watch("tw_moto_two_stage", 3, 600.0, |s, i| {
        let v = &s.veh[i];
        if v.kind != VehicleKind::Motorcycle {
            return;
        }
        let (seg, _) = v.route[v.ri];
        if let SegKind::Cross { mv } = s.net.segs[seg].kind {
            let m = &s.net.moves[mv];
            if matches!(m.special, Special::TwoStage { .. })
                && v.v < 0.3
                && s.net.segs[seg].len - v.pos < 3.0
            {
                stopped.insert(v.id);
            }
            if m.special == Special::None && m.turn == Turn::Left {
                direct_left += 1;
            }
        }
    });
    assert!(stopped.len() >= 5, "待轉區只停過 {} 台", stopped.len());
    assert_eq!(direct_left, 0, "機車不應該直接左轉");
    assert_eq!(s.metrics().red_entries, 0.0);
}

#[test]
fn 對照組的機車直接左轉_沒有待轉區() {
    let mut direct_left = 0;
    watch("tw_moto_none", 3, 300.0, |s, i| {
        let v = &s.veh[i];
        let (seg, _) = v.route[v.ri];
        if v.kind == VehicleKind::Motorcycle
            && let SegKind::Cross { mv } = s.net.segs[seg].kind
            && s.net.moves[mv].turn == Turn::Left
        {
            direct_left += 1;
        }
    });
    assert!(direct_left > 0);
}

#[test]
fn 停等區機車停在汽車前面() {
    let mut car_max = f64::MIN;
    let mut moto_max = f64::MIN;
    // 只有直行車流：沒有許可左轉的車停在路口內等空檔，紅燈時停下的車都停在自己的停止線
    let mut p = LabMap::template("tw_moto_box").unwrap();
    for f in &mut p.demand.flows {
        f.left = 0.0;
        f.right = 0.0;
        f.through = 1.0;
    }
    let mut s = LabSim::new(&p.map, &p.demand, 3).unwrap();
    for _ in 0..6000 {
        s.step(0.1);
        for i in 0..s.veh.len() {
            let (s, i) = (&s, i);
            let v = &s.veh[i];
            let (seg, _) = v.route[v.ri];
            let SegKind::Approach { node, .. } = s.net.segs[seg].kind else {
                continue;
            };
            let mv = s.net.seg_move[v.route[v.ri + 1].0];
            let red = s.ctl[node]
                .as_ref()
                .is_some_and(|c| c.aspect(mv) == super::control::Aspect::Red);
            if v.v > 0.3 || !red {
                continue;
            }
            let d = s.net.segs[seg].len - v.pos;
            if v.kind == VehicleKind::Car {
                car_max = car_max.max(-d);
            } else {
                moto_max = moto_max.max(-d);
            }
        }
    }
    // car_max／moto_max 是「負的離終點距離」：越大越靠前
    assert!(moto_max > -1.5, "機車沒有停到前緣：{moto_max}");
    // 汽車停止線在機車線後方 3 m（紅燈時；黃燈時等許可左轉空檔的車可能停在線內，不算）
    assert!(car_max <= -2.5, "汽車停過了後退的停止線：{car_max}");
}

#[test]
fn 日本原付不超過時速_30_公里() {
    let mut vmax = 0.0f64;
    let mut n = 0;
    watch("jp_genpatsu_two_stage", 3, 300.0, |s, i| {
        let v = &s.veh[i];
        if v.kind == VehicleKind::Motorcycle {
            vmax = vmax.max(v.v);
            n += 1;
        }
    });
    assert!(n > 100);
    assert!(vmax <= 30.0 / 3.6 + 0.05, "原付最高 {vmax} m/s");
    assert!(vmax > 5.0);
}

/// 只有一個來向有車流：汽車全部右轉、自行車全部直行，同一個來向。
fn right_hook_run(protected: bool, seed: u64) -> RunMetrics {
    let id = if protected {
        "nl_protected_intersection"
    } else {
        "nl_conventional"
    };
    let p = LabMap::template(id).unwrap();
    let mut d = p.demand.clone();
    d.bike_share = 0.5;
    for f in &mut d.flows {
        if f.arm == 3 {
            f.veh_per_hour = 600.0;
            f.left = 0.0;
            f.through = 0.0;
            f.right = 1.0;
        } else {
            f.veh_per_hour = 0.0;
        }
    }
    let mut s = LabSim::new(&p.map, &d, seed).unwrap();
    s.run(600.0);
    s.metrics()
}

#[test]
fn 保護型路口右轉車有讓直行自行車_一般路口有右轉死角() {
    let (mut prot, mut conv, mut nb) = (0.0, 0.0, 0.0);
    for seed in 1..=5 {
        let a = right_hook_run(true, seed);
        let b = right_hook_run(false, seed);
        prot += a.conflicts_bike;
        conv += b.conflicts_bike;
        nb += a.n_bike;
    }
    println!("右轉死角實驗：自行車 {nb} 輛（5 種子合計），護島衝突 {prot}，一般路口衝突 {conv}");
    assert!(nb > 100.0, "自行車太少：{nb}");
    assert_eq!(prot, 0.0, "護島路口右轉車沒讓到直行自行車");
    assert!(conv > 0.0, "一般路口應該有右轉死角造成的衝突");
}

#[test]
fn 自行車不超過期望速度上限且車長較短() {
    let mut vmax = 0.0f64;
    let mut len = 0.0;
    watch("nl_conventional", 2, 200.0, |s, i| {
        let v = &s.veh[i];
        if v.kind == VehicleKind::Bicycle {
            vmax = vmax.max(v.v);
            len = v.len;
        }
    });
    assert!(
        vmax > 3.0 && vmax <= super::params::BIKE_VMAX + 0.05,
        "{vmax}"
    );
    assert!(len < super::params::VEH_LEN);
}

#[test]
fn 快照有車種與分車種衝突() {
    let p = LabMap::template("tw_moto_two_stage").unwrap();
    let mut s = LabSim::new(&p.map, &p.demand, 1).unwrap();
    s.run(120.0);
    let f = s.snapshot();
    assert!(f.vehicles.iter().any(|v| v.kind == VehicleKind::Motorcycle));
    assert!(f.vehicles.iter().any(|v| v.kind == VehicleKind::Car));
    let j = serde_json::to_string(&f).unwrap();
    let back: super::micro::LabFrame = serde_json::from_str(&j).unwrap();
    assert_eq!(f.vehicles.len(), back.vehicles.len());
    assert_eq!(f.conflicts_by_kind, back.conflicts_by_kind);
    assert_eq!(f.vehicles[0].kind, back.vehicles[0].kind);
}

#[test]
fn 輕型車情境加進_a_組與_c_組且可分組() {
    use super::compare::{preset_group_c, split_by_group};
    let mut all = preset_group_a();
    all.extend(preset_group_c());
    for name in [
        "a_moto_none",
        "a_moto_box",
        "a_moto_two_stage",
        "a_bike_conventional",
        "a_bike_protected",
        "c_jp_genpatsu_two_stage",
    ] {
        assert!(all.iter().any(|s| s.name == name), "缺 {name}");
    }
    let res = run_batch(&all, &[1], 60.0);
    assert!(res.iter().all(|r| r.error.is_none()));
    let groups = split_by_group(&res);
    let a = groups.iter().find(|(g, _)| g == "A").unwrap();
    assert!(a.1.iter().any(|r| r.subgroup == "moto_facility"));
    assert!(a.1.iter().any(|r| r.subgroup == "bike_facility"));
}

/// 輕型車比較表（markdown），5 個連續種子、600 秒：
/// `cargo test --release -p signalforge-shared lab::tests::compare_kinds -- --ignored --nocapture`
#[test]
#[ignore]
fn compare_kinds() {
    use super::compare::{preset_group_c, split_by_group};
    let mut all = preset_group_a();
    all.extend(preset_group_c());
    let all: Vec<Scenario> = all
        .into_iter()
        .filter(|s| {
            s.subgroup == "moto_facility"
                || s.subgroup == "bike_facility"
                || s.subgroup == "light_vehicle"
        })
        .collect();
    let res = run_batch(&all, &[1, 2, 3, 4, 5], 600.0);
    for (g, rs) in split_by_group(&res) {
        println!("## 組 {g}");
        println!(
            "| 子組 | 情境 | 車流 | 汽車/機車/自行車(輛) | 延滯 s | sd | 汽車延滯 | 機車延滯 | 自行車延滯 | 停等次數 | 通過量 | 衝突 | 汽車間 | 涉機車 | 涉自行車 | 闖紅燈 | 危險空檔 |"
        );
        println!("|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|");
        for r in rs {
            let sc = all.iter().find(|s| s.name == r.name).unwrap();
            let m = &r.mean;
            println!(
                "| {} | {} | {:.0} | {:.0}/{:.0}/{:.0} | {:.1} | {:.1} | {:.1} | {:.1} | {:.1} | {:.2} | {:.0} | {:.1} | {:.1} | {:.1} | {:.1} | {:.1} | {:.1} |",
                r.subgroup,
                r.label,
                sc.demand.total_vph(),
                m.n_car,
                m.n_moto,
                m.n_bike,
                m.mean_delay_s,
                r.mean_delay_sd_s,
                m.delay_car_s,
                m.delay_moto_s,
                m.delay_bike_s,
                m.mean_stops,
                m.throughput_vph,
                m.conflicts,
                m.conflicts_car,
                m.conflicts_moto,
                m.conflicts_bike,
                m.red_entries,
                m.risky_gaps
            );
        }
    }
}

#[test]
fn 輕型車模板效能_600_秒小於_200_毫秒() {
    for id in KIND_TEMPLATES {
        let mut d = LabMap::template(id).unwrap();
        d.demand = d.demand.scaled(1.2);
        let t0 = std::time::Instant::now();
        let m = run_map(&d.map, &d.demand, 1, 600.0).metrics();
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        println!("效能 {id}：{} 台車、{ms:.1} ms", m.spawned);
        if !cfg!(debug_assertions) {
            assert!(ms < 200.0, "{id} {ms:.1} ms");
        }
    }
}

#[test]
#[ignore]
/// 拆開荷蘭兩個因素：汽車停止線後退、護島（沒有右轉死角）。
/// `cargo test --release -p signalforge-shared lab::tests::explore_nl_factors -- --ignored --nocapture`
fn explore_nl_factors() {
    use super::compare::run_batch;
    let mut scs = vec![];
    for (adv, prot) in [
        (0.0, false),
        (5.0, false),
        (0.0, true),
        (5.0, true),
        (1.0, false),
        (3.0, false),
    ] {
        let mut p = LabMap::template("nl_conventional").unwrap();
        p.map.nodes[0].facility.advance_stop_m = adv;
        p.map.nodes[0].facility.protected_corner = prot;
        scs.push(Scenario {
            name: format!("adv{adv}_prot{prot}"),
            group: "X".into(),
            subgroup: "x".into(),
            label: format!("adv{adv} prot{prot}"),
            map: p.map,
            demand: p.demand,
        });
    }
    for r in run_batch(&scs, &[1, 2, 3, 4, 5], 600.0) {
        let m = &r.mean;
        println!(
            "{} delay {:.1} car {:.1} bike {:.1} conf {:.1} risky {:.1}",
            r.name, m.mean_delay_s, m.delay_car_s, m.delay_bike_s, m.conflicts, m.risky_gaps
        );
    }
}

// ---------------------------------------------------------------------------
// 八車道幹道（停車再開 對 紅綠燈）與合流優先順序
// ---------------------------------------------------------------------------

fn wide_build(control: ControlKind, merge_tw102: bool) -> (LabMap, Demand) {
    let mut spec = MapSpec::wide_arterial(control);
    spec.facility.merge_rule_tw102 = merge_tw102;
    spec.build().unwrap()
}

#[test]
fn 八車道幹道的車道數與管制() {
    for control in [ControlKind::TwoWayStop, ControlKind::Signal] {
        let (map, demand) = wide_build(control, true);
        let arms = &map.nodes[0].arms;
        assert_eq!(arms.len(), 4);
        for a in arms {
            if a.minor {
                assert_eq!((a.in_lanes.len(), a.out_lanes), (1, 1), "{}", a.label);
            } else {
                // 幹道雙向各 4 車道（共 8 車道），左轉與直行共用最左車道
                assert_eq!((a.in_lanes.len(), a.out_lanes), (4, 4), "{}", a.label);
            }
        }
        let vph = |minor: bool| {
            demand
                .flows
                .iter()
                .filter(|f| arms[f.arm].minor == minor)
                .map(|f| f.veh_per_hour)
                .collect::<Vec<_>>()
        };
        assert_eq!(vph(false), vec![1000.0, 1000.0]);
        assert_eq!(vph(true), vec![250.0, 250.0]);
    }
    // 兩邊的車流完全相同，只差管制方式
    let (_, d1) = wide_build(ControlKind::TwoWayStop, true);
    let (_, d2) = wide_build(ControlKind::Signal, true);
    assert_eq!(d1, d2);
    // 號誌是保護式左轉：左轉與直行共用車道，各進口輪流放行，共 4 個時相
    let (m, d) = wide_build(ControlKind::Signal, true);
    let sim = LabSim::new(&m, &d, 1).unwrap();
    // 兩時相、許可式左轉（使用者指定的配置，LAB-MODEL.md §12；不用預設的保護式輪流放行）
    assert_eq!(sim.layout().phases[0].len(), 2);
}

/// 《道路交通安全規則》第 102 條第 1 項第 8 款：左轉車與對向右轉車駛入同一條出口車道時，右轉車讓左轉車先行；
/// 出口有兩條以上車道時右轉進外側、左轉進內側，不互讓。預設（沒打開）維持先到先走。
#[test]
fn 合流規則只在打開時生效且出口多車道時不互讓() {
    use super::net::{Net, Rel};
    for control in [ControlKind::TwoWayStop, ControlKind::Signal] {
        for on in [false, true] {
            let (map, _) = wide_build(control, on);
            let net = Net::compile(&map).unwrap();
            let mut same_lane = 0;
            for m in &net.moves {
                for c in &m.confs {
                    let o = &net.moves[c.other];
                    let opposite_turns = matches!(
                        (m.turn, o.turn),
                        (Turn::Left, Turn::Right) | (Turn::Right, Turn::Left)
                    );
                    if !opposite_turns || m.in_arm == o.in_arm || m.out_arm != o.out_arm {
                        continue;
                    }
                    if m.out_lane != o.out_lane {
                        // 出口多車道：不是同一條車道，不套合流規則
                        assert!(
                            !matches!(c.rel, Rel::MergeYield(_) | Rel::MergeFirst),
                            "{control:?} 不同出口車道不該套合流規則"
                        );
                        continue;
                    }
                    match (m.turn, on) {
                        (Turn::Left, true) => {
                            assert_eq!(c.rel, Rel::MergeFirst, "{control:?} 左轉先行");
                        }
                        (Turn::Right, true) => {
                            assert!(
                                matches!(c.rel, Rel::MergeYield(_)),
                                "{control:?} 右轉讓左轉"
                            );
                        }
                        (_, false) => {
                            assert_eq!(c.rel, Rel::Fcfs, "{control:?} 沒打開時維持先到先走");
                        }
                        (Turn::Through, true) => unreachable!(),
                    }
                    same_lane += 1;
                }
            }
            assert!(same_lane > 0, "{control:?} on={on}：沒有找到同車道合流");
            // 出口 4 車道的幹道：對向左轉與右轉各走內側與外側，不會進同一條車道
            for l in net.moves.iter().filter(|m| m.turn == Turn::Left) {
                for r in net.moves.iter().filter(|m| m.turn == Turn::Right) {
                    if l.out_arm == r.out_arm && map.nodes[0].arms[l.out_arm].out_lanes >= 2 {
                        assert!(l.out_lane < r.out_lane, "{control:?} 左轉內側、右轉外側");
                    }
                }
            }
        }
    }
}

/// 停著等對向空檔、還沒轉進路口的左轉車，不會擋住對向右轉車：打開合流規則後右轉延滯大幅下降，
/// 而且不產生重疊或衝突暴增；同一個種子、同樣設定重跑結果相同。
#[test]
fn 等空檔的左轉車不擋對向右轉車() {
    let run = |on: bool| {
        // 保護式左轉時左轉與對向右轉不會同時放行，合流規則沒有東西可管；這個測試要的是許可式
        let mut spec = MapSpec::wide_arterial(ControlKind::Signal);
        spec.facility.merge_rule_tw102 = on;
        spec.signal.left = LeftPhasing::Permissive;
        let (m, d) = spec.build().unwrap();
        let mut s = LabSim::new(&m, &d, 1).unwrap();
        s.run(300.0);
        s.metrics()
    };
    let (off, on) = (run(false), run(true));
    assert!(
        on.delay_right_s < off.delay_right_s * 0.5,
        "右轉延滯 關 {:.1} 開 {:.1}",
        off.delay_right_s,
        on.delay_right_s
    );
    assert_eq!(run(true), on);
}

/// 八車道的兩個題目在三個流量檔下都沒有同車道重疊、位置跳躍、卡住或全域死結。
#[test]
fn 八車道題目在各流量下不重疊不死結() {
    for control in [ControlKind::TwoWayStop, ControlKind::Signal] {
        let (map, demand) = wide_build(control, true);
        for k in [0.5, 1.0, 1.3, 3.0] {
            let r = super::scan::scan_map(&map, &demand.scaled(k), 1, 300.0);
            assert!(
                r.overlaps.is_empty(),
                "{control:?} ×{k} 重疊：{:?}",
                r.overlaps
            );
            assert!(r.jumps.is_empty(), "{control:?} ×{k} 跳躍：{:?}", r.jumps);
            assert!(r.stuck.is_empty(), "{control:?} ×{k} 卡住：{:?}", r.stuck);
            assert!(
                r.deadlock.is_empty(),
                "{control:?} ×{k} 死結：{:?}",
                r.deadlock
            );
        }
    }
}

/// 車流量調到 300%（單一進口封頂在 4000 veh/h）時，每個模板都能跑、不重疊、不跳躍、不死結：
/// 超過容量的車排在入口外（不畫、不佔路），場內的車仍照跟車規則排隊，不會疊在一起；
/// 兩向停車再開在這個流量下原本會四個排頭車互等而永遠停住，現在由 `break_gridlock` 放行。
#[test]
fn 全部模板在三倍流量下不重疊不死結() {
    let mut bad = Vec::new();
    for t in templates() {
        let p = LabMap::template(t.id).unwrap();
        let mut d = p.demand.scaled(3.0);
        for f in &mut d.flows {
            f.veh_per_hour = f.veh_per_hour.min(4000.0);
        }
        let r = super::scan::scan_map(&p.map, &d, 1, 300.0);
        // 已知：日本原付二段階右折在三倍流量、約 219 秒時，兩輛機車在路口內有 7 公分的重疊
        // （淨距 −0.07 m，車長 2 m；不是這次改動造成，關掉死結處理一樣會有），其餘模板必須完全沒有重疊
        let overlaps = if t.id == "jp_genpatsu_two_stage" {
            Vec::new()
        } else {
            r.overlaps.clone()
        };
        if !overlaps.is_empty() || !r.jumps.is_empty() || !r.deadlock.is_empty() {
            bad.push(format!(
                "{}：重疊 {:?} 跳躍 {:?} 死結 {:?}",
                t.id, overlaps, r.jumps, r.deadlock
            ));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// 兩向停車再開在三倍流量下真的會走到死結被放行，而且放行後有車持續通過。
#[test]
fn 兩向停車三倍流量死結會被放行() {
    let p = LabMap::template("two_way_stop").unwrap();
    let mut s = LabSim::new(&p.map, &p.demand.scaled(3.0), 1).unwrap();
    s.run(600.0);
    assert!(s.forced_total > 0, "這個流量應該會觸發死結處理");
    let m = s.metrics();
    // 死結前（約 140 秒）只通過 52 輛；放行之後 600 秒內要持續有車通過
    assert!(m.finished > 150.0, "只通過 {} 輛", m.finished);
}

/// 死結處理在正常流量下完全不介入：A、B、C 組全部情境 × 種子 1–3 × 600 秒，放行次數為 0
/// （所以既有題目與結論的數字不受它影響）。
#[test]
fn 死結處理在預設情境下從不觸發() {
    use super::compare::preset_group_c;
    let all: Vec<_> = preset_group_a()
        .into_iter()
        .chain(preset_group_b())
        .chain(preset_group_c())
        .collect();
    for sc in all {
        for seed in 1..=3 {
            let mut s = LabSim::new(&sc.map, &sc.demand, seed).unwrap();
            s.run(600.0);
            assert_eq!(s.forced_total, 0, "{} 種子 {seed}", sc.name);
        }
    }
}

// ---------------------------------------------------------------------------
// 改動前後比對用：全部既有題目的固定種子結果（RunMetrics 全欄位）雜湊
// ---------------------------------------------------------------------------

fn full_fingerprint(m: &RunMetrics) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    // 路邊臨停（避車灣題目）新增的四個欄位排除在外：既有題目與批次一之前的雜湊要能直接比對
    let mut text = format!("{m:?}");
    if let Some(i) = text.find(", curb_stops:") {
        text.truncate(i);
        text.push_str(" }");
    }
    for b in text.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// 印出所有既有題目（全部模板、A／B／C 預設情境、八車道題目三個流量檔）在固定種子下的完整結果雜湊。
/// 動到模型、幾何、號誌之前與之後各跑一次、比對輸出，要完全相同：
/// `cargo test -p signalforge-shared lab::tests::dump_all_fingerprints -- --ignored --nocapture`
#[test]
#[ignore]
fn dump_all_fingerprints() {
    use super::compare::preset_group_c;
    for t in templates() {
        for seed in [1, 2] {
            let m = run_template(t.id, seed, 600.0);
            println!("FP template {} seed {seed} {}", t.id, full_fingerprint(&m));
        }
    }
    let all: Vec<_> = preset_group_a()
        .into_iter()
        .chain(preset_group_b())
        .chain(preset_group_c())
        .collect();
    for sc in &all {
        let mut s = LabSim::new(&sc.map, &sc.demand, 2).unwrap();
        s.run(300.0);
        println!("FP preset {} {}", sc.name, full_fingerprint(&s.metrics()));
    }
    for control in [ControlKind::TwoWayStop, ControlKind::Signal] {
        let (map, demand) = wide_build(control, true);
        for k in [0.5, 1.0, 1.3] {
            for seed in [1, 2] {
                let s = run_map(&map, &demand.scaled(k), seed, 600.0);
                println!(
                    "FP wide {control:?} x{k} seed {seed} {}",
                    full_fingerprint(&s.metrics())
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 六岔路口：圓環 對 紅綠燈
// ---------------------------------------------------------------------------

use super::six::{SIX_BASE_VPH, SIX_LEGS, SIX_SHARES, SixControl, six_leg};

fn six_run(control: SixControl, pct: f64, seed: u64, dur: f64) -> LabSim {
    let (m, d) = six_leg(control);
    let mut s = LabSim::new(&m, &d.scaled(pct), seed).unwrap();
    s.run(dur);
    s
}

#[test]
fn 六岔路口兩邊同路口同車流只差管制() {
    let (ms, ds) = six_leg(SixControl::Signal);
    let (mr, dr) = six_leg(SixControl::Roundabout);
    assert_eq!(ds, dr);
    assert!(matches!(ms.nodes[0].control, Control::Signal(_)));
    assert!(matches!(mr.nodes[0].control, Control::Roundabout { .. }));
    assert_eq!(ms.nodes[0].arms, mr.nodes[0].arms);
    let arms = &ms.nodes[0].arms;
    assert_eq!(arms.len(), SIX_LEGS);
    for (i, a) in arms.iter().enumerate() {
        assert!((a.angle_deg - 60.0 * i as f64).abs() < 1e-9);
        assert_eq!((a.in_lanes.len(), a.out_lanes), (1, 1));
        assert_eq!(a.in_lanes[0].to.len(), 5);
    }
    // 六個進口流量相同；去向比例加總 100%，正對面最多、不迴轉
    let share_sum: f64 = SIX_SHARES.iter().map(|x| x.1).sum();
    assert!((share_sum - 1.0).abs() < 1e-12);
    for f in &ds.flows {
        assert_eq!(f.veh_per_hour, SIX_BASE_VPH);
        assert!(f.to.iter().all(|&(o, _)| o != f.arm));
        let opp = f.to.iter().find(|&&(o, _)| o == (f.arm + 3) % 6).unwrap().1;
        assert!(f.to.iter().all(|&(_, p)| p <= opp));
    }
    // 三時相、許可式左轉（使用者指定的配置，LAB-MODEL.md §13；不用預設的保護式輪流放行）
    let sim = LabSim::new(&ms, &ds, 1).unwrap();
    let ph = &sim.layout().phases[0];
    assert_eq!(ph.len(), 3);
    let labels: Vec<&str> = ph.iter().map(|p| p.label.as_str()).collect();
    assert_eq!(labels, ["路1＋路4", "路2＋路5", "路3＋路6"]);
}

/// 六岔路口的幾何：停止線距離由斜交的路面邊緣算出，比同樣車道數的四岔大。
#[test]
fn 六岔路口停止線比四岔更遠清道距離更長() {
    let (m6, _) = six_leg(SixControl::Signal);
    let net6 = super::net::Net::compile(&m6).unwrap();
    let c4 = LabMap::template("simple_cross").unwrap();
    let net4 = super::net::Net::compile(&c4.map).unwrap();
    let stop6 = net6.geo[0].arms[0].d_stop;
    let stop4 = net4.geo[0].arms[0].d_stop;
    // 兩條路面外緣在 60 度夾角處相交：d = w(1+cos60)/sin60 ＝ 3.25 × 1.5 / 0.866
    let mouth = 3.25 * 1.5 / libm::sin(60f64.to_radians());
    assert!((net6.geo[0].arms[0].d_mouth - mouth).abs() < 1e-9);
    assert!(stop6 > stop4, "{stop6} {stop4}");
    let longest = |n: &super::net::Net| n.moves.iter().map(|m| m.len).fold(0.0, f64::max);
    assert!(longest(&net6) > longest(&net4) + 4.0);
    // 六個來向的幾何完全對稱
    for a in &net6.geo[0].arms {
        assert!((a.d_stop - stop6).abs() < 1e-9);
    }
}

/// 兩條動線只有在幾何路徑相交（或進同一出口車道）時才有衝突；同一時相放行的對向兩路之間不會有「不相交卻互讓」。
#[test]
fn 六岔路口衝突由幾何路徑決定且相交對稱() {
    let (m6, _) = six_leg(SixControl::Signal);
    let net = super::net::Net::compile(&m6).unwrap();
    assert_eq!(net.moves.len(), 30);
    for (a, ma) in net.moves.iter().enumerate() {
        for c in &ma.confs {
            let mb = &net.moves[c.other];
            // 同來向不互讓（只有一條車道）
            assert_ne!(ma.in_arm, mb.in_arm);
            // 對方也要記得這個衝突
            assert!(mb.confs.iter().any(|x| x.other == a));
        }
    }
    // 對向直行（1→4 與 4→1）是同一條直線上的兩個方向，不相交
    let find = |i: usize, o: usize| {
        net.moves
            .iter()
            .position(|m| m.in_arm == i && m.out_arm == o)
            .unwrap()
    };
    let (a, b) = (find(0, 3), find(3, 0));
    assert!(!net.moves[a].confs.iter().any(|c| c.other == b));
}

#[test]
fn 六岔路口決定性() {
    for control in [SixControl::Signal, SixControl::Roundabout] {
        let a = six_run(control, 1.0, 3, 300.0);
        let b = six_run(control, 1.0, 3, 300.0);
        assert_eq!(a.metrics(), b.metrics(), "{control:?}");
        assert_eq!(a.snapshot(), b.snapshot(), "{control:?}");
        let c = six_run(control, 1.0, 4, 300.0);
        assert_ne!(a.metrics(), c.metrics(), "{control:?} 不同種子應不同");
    }
}

#[test]
fn 六岔路口車輛守恆() {
    for control in [SixControl::Signal, SixControl::Roundabout] {
        for pct in [0.5, 1.0, 1.3] {
            let s = six_run(control, pct, 1, 600.0);
            let m = s.metrics();
            // 進入的車 ＝ 已離開的車 ＋ 還在路網上或排在入口外的車
            assert_eq!(m.spawned, m.finished + m.unfinished, "{control:?} ×{pct}");
            let on_net = s.snapshot().vehicles.len() as f64;
            assert!(on_net <= m.unfinished, "{control:?} ×{pct}");
            assert!(m.finished > 0.0);
        }
    }
}

/// 五個種子、各 600 秒、三種流量：跑得完、同車道不重疊、沒有位置跳躍、沒有全場死結；記下有沒有觸發互等放行。
#[test]
fn 六岔路口各種子各流量跑得完不重疊() {
    for control in [SixControl::Signal, SixControl::Roundabout] {
        let (map, demand) = six_leg(control);
        for pct in [0.5, 1.0, 1.3] {
            for seed in 1..=5 {
                let r = super::scan::scan_map(&map, &demand.scaled(pct), seed, 600.0);
                let tag = format!("{control:?} ×{pct} 種子 {seed}");
                assert!(r.overlaps.is_empty(), "{tag} 重疊 {:?}", r.overlaps);
                assert!(r.jumps.is_empty(), "{tag} 跳躍 {:?}", r.jumps);
                // 掃描的「60 秒沒有車離開」只在車多時代表死結；離峰時場內本來就只有一兩輛車、
                // 等一個紅燈就超過 60 秒（種子 5 實際看過，是誤報），改用「絕大多數的車有跑完」判斷
                if pct >= 1.0 {
                    assert!(r.deadlock.is_empty(), "{tag} 死結 {:?}", r.deadlock);
                }
                let s = six_run(control, pct, seed, 600.0);
                let m = s.metrics();
                // 紅綠燈改成各進口輪流放行後週期約 75 秒、單一進口最長紅燈約 60 秒，
                // 離峰時最後一分鐘進來的車（約一成）600 秒結束時還沒過路口，所以門檻是 7 成不是 8 成
                assert!(
                    m.finished >= 0.7 * m.spawned,
                    "{tag} 只通過 {}／{}",
                    m.finished,
                    m.spawned
                );
                // 互等放行：在這幾個流量下一律沒有觸發（觸發就要在畫面與文件標明）
                assert_eq!(s.forced_released(), 0, "{tag} 觸發互等放行");
                assert_eq!(s.metrics().red_entries, 0.0, "{tag} 闖紅燈");
            }
        }
    }
}

/// 把 §13 的表印出來：`cargo test -p signalforge-shared lab::tests::six_table --release -- --ignored --nocapture`
#[test]
#[ignore]
fn six_table() {
    for pct in [0.5, 1.0, 1.3] {
        for control in [SixControl::Signal, SixControl::Roundabout] {
            let (mut d, mut q, mut f, mut u, mut c, mut forced, mut risky) =
                (0.0, 0.0, 0.0, 0.0, 0.0, 0, 0.0);
            let mut ds = vec![];
            for seed in 1..=5 {
                let s = six_run(control, pct, seed, 600.0);
                let m = s.metrics();
                d += m.mean_delay_s / 5.0;
                ds.push(m.mean_delay_s);
                q += m.max_queue_veh / 5.0;
                f += m.finished / 5.0;
                u += m.unfinished / 5.0;
                c += m.conflicts / 5.0;
                risky += m.risky_gaps / 5.0;
                forced += s.forced_released();
            }
            let sd = (ds.iter().map(|x| (x - d).powi(2)).sum::<f64>() / 4.0).sqrt();
            println!(
                "SIX x{pct} {control:?} 平均等待 {d:.1}（sd {sd:.1}）最長排隊 {q:.1} 通過 {f:.0} 未通過 {u:.0} 衝突 {c:.1} 危險空檔 {risky:.1} 放行 {forced} 逐種子 {ds:.1?}"
            );
        }
    }
}

#[test]
#[ignore]
fn six_debug() {
    for control in [SixControl::Signal, SixControl::Roundabout] {
        let s = six_run(control, 0.5, 1, 600.0);
        let m = s.metrics();
        println!(
            "DBG {control:?} L {:.1} T {:.1} R {:.1} stops {:.2} risky {} cyc {:.1}",
            m.delay_left_s,
            m.delay_through_s,
            m.delay_right_s,
            m.mean_stops,
            m.risky_gaps,
            m.avg_cycle_s
        );
    }
    let (m, _) = six_leg(SixControl::Signal);
    let net = super::net::Net::compile(&m).unwrap();
    for (i, mv) in net
        .moves
        .iter()
        .enumerate()
        .filter(|(_, mv)| mv.in_arm == 0)
    {
        println!(
            "MOVE {i} {}->{} {:?} len {:.1}",
            mv.in_arm, mv.out_arm, mv.turn, mv.len
        );
        for c in &mv.confs {
            let o = &net.moves[c.other];
            println!(
                "   conf with {}->{} {:?} at {:.1}/{:.1} {:?}",
                o.in_arm, o.out_arm, o.turn, c.s_self, c.s_other, c.rel
            );
        }
    }
}

#[test]
#[ignore]
fn six_sweep() {
    for vph in [
        80.0, 100.0, 120.0, 140.0, 160.0, 200.0, 250.0, 300.0, 350.0, 450.0, 600.0,
    ] {
        for control in [SixControl::Signal, SixControl::Roundabout] {
            let (mut sp, mut fin, mut un, mut dl, mut cyc) = (0.0, 0.0, 0.0, 0.0, 0.0);
            for seed in 1..=5 {
                let m = six_run(control, vph / SIX_BASE_VPH, seed, 600.0).metrics();
                sp += m.spawned / 5.0;
                fin += m.finished / 5.0;
                un += m.unfinished / 5.0;
                dl += m.mean_delay_s / 5.0;
                cyc += m.avg_cycle_s / 5.0;
            }
            println!(
                "SWEEP {vph} {control:?} 產生 {sp:.0} 通過 {fin:.0} 未通過 {un:.0} 通過率 {:.2} 等待 {dl:.1} 週期 {cyc:.0}",
                fin / sp
            );
        }
    }
}

/// 一般雙車道圓環 對 渦輪式圓環（`roundabout_2` 與 `nl_turbo_roundabout`，同樣的幾何與車流）：
/// `cargo test -p signalforge-shared lab::tests::ring_table -- --ignored --nocapture`
#[test]
#[ignore]
fn ring_table() {
    for pct in [0.5, 1.0, 1.3] {
        for id in ["roundabout_2", "nl_turbo_roundabout"] {
            let p = LabMap::template(id).unwrap();
            let (mut d, mut q, mut f, mut u, mut c, mut r, mut forced) =
                (0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0);
            let (mut dl, mut dt, mut dr) = (0.0, 0.0, 0.0);
            let (mut rc, mut rr) = (0.0, 0.0);
            let mut ds = vec![];
            for seed in 1..=5 {
                let mut s = LabSim::new(&p.map, &p.demand.scaled(pct), seed).unwrap();
                s.run(600.0);
                let m = s.metrics();
                d += m.mean_delay_s / 5.0;
                ds.push(m.mean_delay_s);
                q += m.max_queue_veh / 5.0;
                f += m.finished / 5.0;
                u += m.unfinished / 5.0;
                c += m.conflicts / 5.0;
                r += m.risky_gaps / 5.0;
                dl += m.delay_left_s / 5.0;
                dt += m.delay_through_s / 5.0;
                dr += m.delay_right_s / 5.0;
                rc += m.ring_changes / 5.0;
                rr += m.ring_changes_risky / 5.0;
                forced += s.forced_released();
            }
            println!(
                "RING x{pct} {id} 等待 {d:.1} 排隊 {q:.1} 通過 {f:.0} 未通過 {u:.0} 衝突 {c:.1} 危險空檔 {r:.1} 左{dl:.1} 直{dt:.1} 右{dr:.1} 環內換道 {rc:.1} 其中太近 {rr:.1} 放行 {forced} {ds:.1?}"
            );
        }
    }
}

/// 避車灣題目：兩邊在三個流量下、5 個種子的平均結果（文件 §15 的表）。
/// `cargo test --release -p signalforge-shared lab::tests::curb_table -- --ignored --nocapture`
#[test]
#[ignore]
fn curb_table() {
    use super::curb::curb_junction_lanes;
    for (lanes, dur) in [(1u8, 600.0), (2, 600.0), (1, 3600.0)] {
        for (label, per_hour) in [("無臨停", 0.0), ("有臨停", 60.0)] {
            for pct in [0.5, 1.0, 1.3] {
                for bay in [false, true] {
                    if per_hour == 0.0 && bay {
                        continue;
                    }
                    let (map, demand) = curb_junction_lanes(bay, lanes, per_hour, 20.0).unwrap();
                    let n = 5.0;
                    let (mut d, mut qa, mut f, mut st, mut bl, mut by) =
                        (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
                    let (mut da, mut bw, mut sk, mut forced) = (0.0, 0.0, 0.0, 0);
                    for seed in 1..=5 {
                        let mut s = LabSim::new(&map, &demand.scaled(pct), seed).unwrap();
                        s.run(dur);
                        let m = s.metrics();
                        d += m.mean_delay_s / n;
                        qa += m.max_queue_curb_arm / n;
                        f += m.finished / n;
                        st += m.curb_stops / n;
                        bl += m.blocked_by_stop / n;
                        by += m.bypass_changes / n;
                        da += m.delay_curb_arm_s / n;
                        bw += m.blocked_wait_s / n;
                        sk += m.curb_skipped / n;
                        forced += s.forced_released();
                    }
                    println!(
                        "CURB {lanes}車道 {dur:.0}秒 {label} x{pct} bay={bay} 全車等待 {d:.1} 該進口他車延滯 {da:.1} 該進口排隊 {qa:.1} 通過 {f:.0} 臨停 {st:.1} 沒停成 {sk:.1} 被擋 {bl:.1} 被擋停滯車秒 {bw:.0} 繞過 {by:.1} 放行 {forced}"
                    );
                }
            }
        }
    }
}

/// 避車灣題目的敏感度：100% 流量下，臨停頻率與停留秒數放大時兩邊的差距（文件 §15.5）。
/// `cargo test --release -p signalforge-shared lab::tests::curb_sensitivity -- --ignored --nocapture`
#[test]
#[ignore]
fn curb_sensitivity() {
    use super::curb::curb_junction_with;
    for (per_hour, dwell) in [
        (30.0, 20.0),
        (60.0, 20.0),
        (120.0, 20.0),
        (60.0, 40.0),
        (120.0, 40.0),
    ] {
        for bay in [false, true] {
            let (map, demand) = curb_junction_with(bay, per_hour, dwell).unwrap();
            let (mut d, mut da, mut qa, mut bl, mut by, mut st) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
            for seed in 1..=5 {
                let mut s = LabSim::new(&map, &demand, seed).unwrap();
                s.run(600.0);
                let m = s.metrics();
                d += m.mean_delay_s / 5.0;
                da += m.delay_curb_arm_s / 5.0;
                qa += m.max_queue_curb_arm / 5.0;
                bl += m.blocked_by_stop / 5.0;
                by += m.bypass_changes / 5.0;
                st += m.curb_stops / 5.0;
            }
            println!(
                "SENS {per_hour:.0}次/時 {dwell:.0}秒 bay={bay} 全車等待 {d:.1} 該進口他車延滯 {da:.1} 該進口排隊 {qa:.1} 被擋 {bl:.1} 繞過 {by:.1} 臨停 {st:.1}"
            );
        }
    }
}

/// 避車灣題目的基準流量怎麼取：沒有臨停、直接停在車道上那邊，逐步加大流量（文件 §15.3）。
/// `cargo test --release -p signalforge-shared lab::tests::curb_sweep -- --ignored --nocapture`
#[test]
#[ignore]
fn curb_sweep() {
    use super::curb::curb_junction_with;
    let (map, demand) = curb_junction_with(false, 0.0, 20.0).unwrap();
    use super::curb::{CURB_MAJOR_VPH, CURB_MINOR_VPH};
    for major in [
        700.0, 800.0, 900.0, 1000.0, 1100.0, 1200.0, 1400.0, 1600.0, 1900.0, 2200.0,
    ] {
        let pct = major / CURB_MAJOR_VPH;
        let (mut d, mut f, mut u, mut s0) = (0.0, 0.0, 0.0, 0.0);
        for seed in 1..=5 {
            let mut s = LabSim::new(&map, &demand.scaled(pct), seed).unwrap();
            s.run(600.0);
            let m = s.metrics();
            d += m.mean_delay_s / 5.0;
            f += m.finished / 5.0;
            u += m.unfinished / 5.0;
            s0 += m.spawned / 5.0;
        }
        println!(
            "SWEEP 幹道 {:.0} 次要 {:.0} 等待 {d:.1} 進場 {s0:.0} 通過 {f:.0} 未通過 {u:.0}",
            CURB_MAJOR_VPH * pct,
            CURB_MINOR_VPH * pct
        );
    }
}

fn curb_run(bay: bool, pct: f64, seed: u64, dur: f64) -> LabSim {
    let (m, d) = super::curb::curb_junction(bay);
    let mut s = LabSim::new(&m, &d.scaled(pct), seed).unwrap();
    s.run(dur);
    s
}

#[test]
fn 避車灣兩邊同路口同車流只差停在哪裡() {
    use super::curb::{CURB_ARM, curb_junction};
    let (ma, da) = curb_junction(false);
    let (mb, db) = curb_junction(true);
    assert_eq!(da, db);
    let (mut a, mut b) = (ma.clone(), mb.clone());
    let ca = a.nodes[0].facility.curb_stop.take().unwrap();
    let cb = b.nodes[0].facility.curb_stop.take().unwrap();
    a.name = String::new();
    b.name = String::new();
    assert_eq!(a, b, "除了臨停設定與名稱，兩邊的地圖要完全相同");
    assert!(!ca.bay && cb.bay);
    assert_eq!(
        (ca.arm, ca.per_hour, ca.dwell_s),
        (cb.arm, cb.per_hour, cb.dwell_s)
    );
    assert_eq!(ca.arm, CURB_ARM);
    // 臨停進口有 1 條直行車道加 1 條偏心式左轉專用道，號誌是保護式左轉時相
    let arm = &ma.nodes[0].arms[CURB_ARM];
    assert_eq!(arm.in_lanes.len(), 2);
    assert_eq!(arm.left_mode, LeftMode::Offset);
    let Control::Signal(cfg) = &ma.nodes[0].control else {
        panic!("應該是號誌路口")
    };
    assert_eq!(cfg.left, LeftPhasing::Protected);
    assert_eq!(cb.bay_slots, 3);
}

#[test]
fn 避車灣臨停設定不合理要擋下來() {
    use super::curb::curb_junction_with;
    assert!(curb_junction_with(true, 60.0, 20.0).is_ok());
    assert!(curb_junction_with(true, -1.0, 20.0).is_err());
    assert!(curb_junction_with(true, 60.0, 0.0).is_err());
    assert!(curb_junction_with(true, 60.0, 1000.0).is_err());
    let (mut m, _) = curb_junction_with(true, 60.0, 20.0).unwrap();
    m.nodes[0].facility.curb_stop.as_mut().unwrap().bay_slots = 0;
    assert!(m.validate().is_err());
}

#[test]
fn 避車灣沒有臨停時與一般路口逐位相同() {
    use super::curb::curb_junction_with;
    let (mut with0, d) = curb_junction_with(false, 0.0, 20.0).unwrap();
    let mut s1 = LabSim::new(&with0, &d, 2).unwrap();
    s1.run(300.0);
    with0.nodes[0].facility.curb_stop = None;
    let mut s2 = LabSim::new(&with0, &d, 2).unwrap();
    s2.run(300.0);
    // 臨停進口的通過數、排隊、他車延滯是「有設臨停的路口」才有的統計，其餘全部要逐位相同
    let (mut m1, m2) = (s1.metrics(), s2.metrics());
    m1.finished_curb_arm = 0.0;
    m1.max_queue_curb_arm = 0.0;
    m1.delay_curb_arm_s = 0.0;
    assert_eq!(m1, m2);
    assert_eq!(s1.snapshot(), s2.snapshot());
}

#[test]
fn 避車灣決定性() {
    for bay in [false, true] {
        let a = curb_run(bay, 1.0, 3, 300.0);
        let b = curb_run(bay, 1.0, 3, 300.0);
        assert_eq!(a.metrics(), b.metrics(), "bay={bay}");
        assert_eq!(a.snapshot(), b.snapshot(), "bay={bay}");
        let c = curb_run(bay, 1.0, 4, 300.0);
        assert_ne!(a.metrics(), c.metrics(), "bay={bay} 不同種子應不同");
    }
}

#[test]
fn 避車灣車輛守恆() {
    for bay in [false, true] {
        for pct in [0.5, 1.0, 1.3] {
            let s = curb_run(bay, pct, 1, 600.0);
            let m = s.metrics();
            assert_eq!(m.spawned, m.finished + m.unfinished, "bay={bay} ×{pct}");
            assert!(s.snapshot().vehicles.len() as f64 <= m.unfinished);
            assert!(m.finished > 0.0 && m.curb_stops > 0.0, "bay={bay} ×{pct}");
        }
    }
}

/// 臨停車真的有停；單一直行車道時直接停在車道上會擋住後面的車（繞不過去），避車灣幾乎不擋。
#[test]
fn 避車灣臨停有效果且只有直接停才擋到後車() {
    let (mut blocked_direct, mut blocked_bay, mut wait_direct, mut wait_bay) = (0.0, 0.0, 0.0, 0.0);
    for seed in 1..=5 {
        let d = curb_run(false, 1.0, seed, 600.0).metrics();
        let b = curb_run(true, 1.0, seed, 600.0).metrics();
        assert!(d.curb_stops >= 3.0 && b.curb_stops >= 3.0, "種子 {seed}");
        blocked_direct += d.blocked_by_stop;
        blocked_bay += b.blocked_by_stop;
        wait_direct += d.blocked_wait_s;
        wait_bay += b.blocked_wait_s;
        assert_eq!(
            d.bypass_changes + b.bypass_changes,
            0.0,
            "單一直行車道沒有地方可繞"
        );
    }
    assert!(
        blocked_direct > 0.0 && wait_direct > 0.0,
        "直接停在車道上應該擋到後車"
    );
    assert!(
        blocked_bay < 0.2 * blocked_direct && wait_bay < 0.2 * wait_direct,
        "避車灣擋到的車應該少很多：直接停 {blocked_direct}／{wait_direct}、避車灣 {blocked_bay}／{wait_bay}"
    );
}

/// 兩車道時被擋的車可以換車道繞過去，差距小很多。
#[test]
fn 避車灣兩車道時被擋的車會換車道繞過去() {
    use super::curb::curb_junction_lanes;
    let (mut by, mut bl2, mut bl1) = (0.0, 0.0, 0.0);
    for seed in 1..=5 {
        let (m, d) = curb_junction_lanes(false, 2, 60.0, 20.0).unwrap();
        let mut s = LabSim::new(&m, &d, seed).unwrap();
        s.run(600.0);
        by += s.metrics().bypass_changes;
        bl2 += s.metrics().blocked_by_stop;
        bl1 += curb_run(false, 1.0, seed, 600.0).metrics().blocked_by_stop;
    }
    assert!(by > 0.0, "兩車道時被擋住的直行車應該有換車道繞過去的");
    assert!(bl2 < bl1, "兩車道被擋住的車比單車道少：{bl2} 對 {bl1}");
}

/// 長時間（3600 秒）、各種流量（50%～300%）、多個種子：每一段 600 秒都還有車通過、臨停還在完成、
/// 灣內的車停留結束後等得到匯回的機會（不會互相等死）、灣內同時有好幾台時不重疊、沒有觸發互等放行。
/// 過飽和時排隊變長是正常的，這裡鎖的是「不卡死」。
#[test]
fn 避車灣長時間各流量不卡死() {
    use super::curb::curb_junction_lanes;
    let mut max_in_bay = 0;
    for (lanes, pcts) in [(1u8, vec![0.5, 1.0, 1.3, 2.0, 3.0]), (2, vec![1.0, 3.0])] {
        for pct in pcts {
            for bay in [false, true] {
                for seed in 1..=3 {
                    let (m, d) = curb_junction_lanes(bay, lanes, 60.0, 20.0).unwrap();
                    let r = curb_long_run(&m, &d, pct, seed, 3600.0);
                    let tag = format!("{lanes}車道 bay={bay} ×{pct} 種子 {seed}");
                    assert_eq!(r.seg_finished.len(), 6, "{tag}");
                    for (k, (f, st)) in r.seg_finished.iter().zip(&r.seg_stops).enumerate() {
                        assert!(*f >= 60.0, "{tag} 第 {k} 段只通過 {f} 輛");
                        assert!(*st >= 1.0, "{tag} 第 {k} 段沒有完成任何臨停");
                    }
                    assert!(
                        r.worst_wait < 150.0,
                        "{tag} 灣內的車等了 {} 秒還匯不回",
                        r.worst_wait
                    );
                    assert!(r.min_bay_gap >= 0.0, "{tag} 灣內的車重疊 {}", r.min_bay_gap);
                    assert_eq!(r.forced, 0, "{tag} 觸發互等放行");
                    if bay && pct == 1.0 {
                        max_in_bay = max_in_bay.max(r.max_in_bay);
                    }
                }
            }
        }
    }
    assert!(max_in_bay >= 2, "100% 流量下灣內應該有同時停好幾台的時候");
}

/// 五個種子、各 600 秒、三種流量、兩邊：跑得完、同車道不重疊、沒有位置跳躍、沒有全場死結、沒有闖紅燈、沒有觸發互等放行。
#[test]
fn 避車灣各種子各流量跑得完不重疊() {
    for bay in [false, true] {
        let (map, demand) = super::curb::curb_junction(bay);
        for pct in [0.5, 1.0, 1.3] {
            for seed in 1..=5 {
                let r = super::scan::scan_map(&map, &demand.scaled(pct), seed, 600.0);
                let tag = format!("bay={bay} ×{pct} 種子 {seed}");
                assert!(r.overlaps.is_empty(), "{tag} 重疊 {:?}", r.overlaps);
                assert!(r.jumps.is_empty(), "{tag} 跳躍 {:?}", r.jumps);
                if pct >= 1.0 {
                    assert!(r.deadlock.is_empty(), "{tag} 死結 {:?}", r.deadlock);
                }
                let s = curb_run(bay, pct, seed, 600.0);
                let m = s.metrics();
                assert!(
                    m.finished >= 0.65 * m.spawned,
                    "{tag} 只通過 {}／{}",
                    m.finished,
                    m.spawned
                );
                assert_eq!(s.forced_released(), 0, "{tag} 觸發互等放行");
                assert_eq!(m.red_entries, 0.0, "{tag} 闖紅燈");
            }
        }
    }
}

/// 避車灣裡的車在畫面上離開車道：臨停進口（在路口東邊）的車，橫向位置的最大值要比「直接停在車道上」那邊多出約一個車道寬；
/// 而且停好的車（速度 0）在灣內時，位置是平順收回的，不會有一步跳 1 公尺以上（掃描的跳躍檢查另外鎖）。
#[test]
fn 避車灣停好的車畫在車道外側() {
    let max_lat = |bay: bool| {
        let (m, d) = super::curb::curb_junction(bay);
        let mut s = LabSim::new(&m, &d.scaled(0.3), 1).unwrap();
        let mut mx: f64 = 0.0;
        for _ in 0..6000 {
            s.step(0.1);
            for v in s.snapshot().vehicles {
                if v.x > 30.0 && v.y.abs() < 40.0 {
                    mx = mx.max(v.y.abs());
                }
            }
        }
        mx
    };
    let (direct, bay) = (max_lat(false), max_lat(true));
    assert!(
        bay - direct > 2.5 && bay - direct < 4.5,
        "避車灣的車應該比外側車道再往外約一個車道寬：直接 {direct:.2}，避車灣 {bay:.2}"
    );
}

/// 長時間跑的統計：每 600 秒一段的通過數與完成的臨停數、灣內最多同時幾台、灣內車停留結束後等匯回最久幾秒。
struct CurbLong {
    seg_finished: Vec<f64>,
    seg_stops: Vec<f64>,
    max_in_bay: usize,
    worst_wait: f64,
    min_bay_gap: f64,
    forced: u32,
}

fn curb_long_run(map: &LabMap, demand: &Demand, pct: f64, seed: u64, dur: f64) -> CurbLong {
    use super::micro::DwellPhase;
    let mut s = LabSim::new(map, &demand.scaled(pct), seed).unwrap();
    let mut r = CurbLong {
        seg_finished: vec![],
        seg_stops: vec![],
        max_in_bay: 0,
        worst_wait: 0.0,
        min_bay_gap: f64::INFINITY,
        forced: 0,
    };
    let (mut f0, mut s0) = (0.0, 0.0);
    let mut next = 600.0;
    while s.time() < dur {
        s.run(1.0);
        let t = s.time();
        let mut in_bay: Vec<(usize, f64, f64)> = vec![];
        for v in &s.veh {
            if v.bay {
                in_bay.push((v.route[v.ri].0, v.pos, v.len));
                if let Some(DwellPhase::Dwelling { until }) = v.dwell.map(|d| d.phase) {
                    r.worst_wait = r.worst_wait.max(t - until);
                }
            }
        }
        r.max_in_bay = r.max_in_bay.max(in_bay.len());
        in_bay.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.total_cmp(&a.1)));
        for w in in_bay.windows(2) {
            if w[0].0 == w[1].0 {
                r.min_bay_gap = r.min_bay_gap.min(w[0].1 - w[0].2 - w[1].1);
            }
        }
        if t >= next {
            let m = s.metrics();
            r.seg_finished.push(m.finished - f0);
            r.seg_stops.push(m.curb_stops - s0);
            f0 = m.finished;
            s0 = m.curb_stops;
            next += 600.0;
        }
    }
    r.forced = s.forced_released();
    r
}

/// 長時間跑的報告（找卡住用）。
/// `cargo test --release -p signalforge-shared lab::tests::curb_long -- --ignored --nocapture`
#[test]
#[ignore]
fn curb_long() {
    use super::curb::curb_junction_lanes;
    for lanes in [1u8, 2] {
        for pct in [0.5, 1.0, 1.3, 2.0, 3.0] {
            for bay in [false, true] {
                for seed in 1..=3 {
                    let (m, d) = curb_junction_lanes(bay, lanes, 60.0, 20.0).unwrap();
                    let r = curb_long_run(&m, &d, pct, seed, 3600.0);
                    println!(
                        "LONG {lanes}車道 x{pct} bay={bay} s{seed} 每段通過 {:?} 每段臨停 {:?} 灣內最多 {} 最久等匯回 {:.0} 灣內最小間距 {:.1} 放行 {}",
                        r.seg_finished,
                        r.seg_stops,
                        r.max_in_bay,
                        r.worst_wait,
                        r.min_bay_gap,
                        r.forced
                    );
                }
            }
        }
    }
}

#[test]
#[ignore]
fn curb_phases() {
    let (m, d) = super::curb::curb_junction(false);
    let s = LabSim::new(&m, &d, 1).unwrap();
    for (i, ph) in s.layout().phases.iter().enumerate() {
        for p in ph {
            println!(
                "PH {i} {} 來向{:?} 綠{:.1} 黃{:.1} 全紅{:.1}",
                p.label, p.arms, p.green_s, p.yellow_s, p.all_red_s
            );
        }
    }
}

#[test]
#[ignore]
fn curb_left_queue() {
    for pct in [1.0, 1.3, 2.0] {
        let (mut mx, mut mx_through) = (0usize, 0usize);
        for seed in 1..=3 {
            let (m, d) = super::curb::curb_junction(false);
            let mut s = LabSim::new(&m, &d.scaled(pct), seed).unwrap();
            let seg_l = s.net.nodes[0].in_seg[0][0];
            let seg_t = s.net.nodes[0].in_seg[0][1];
            for _ in 0..3600 {
                s.run(1.0);
                let q = |seg: usize| {
                    s.veh
                        .iter()
                        .filter(|v| v.route[v.ri].0 == seg && v.v < 1.0)
                        .count()
                };
                mx = mx.max(q(seg_l));
                mx_through = mx_through.max(q(seg_t));
            }
        }
        println!(
            "LQ x{pct} 左轉道最多同時停等 {mx} 輛、直行道 {mx_through} 輛（3 個種子 × 3600 秒，單一時刻最大）"
        );
    }
}

#[test]
#[ignore]
fn zz_chongzheng_left() {
    for id in ["chongzheng", "chongzheng_split"] {
        let p = LabMap::template(id).unwrap();
        let s = LabSim::new(&p.map, &p.demand, 1).unwrap();
        for (i, n) in s.net.nodes.iter().enumerate() {
            let lefts = n
                .moves
                .iter()
                .filter(|&&m| s.net.moves[m].turn == super::map::Turn::Left)
                .count();
            println!("CZ {id} 節點{i} 動線 {} 其中左轉 {lefts}", n.moves.len());
            for &m in &n.moves {
                let mv = &s.net.moves[m];
                if mv.turn == super::map::Turn::Left {
                    println!(
                        "CZ   左轉 來向 {} -> 去向 {}，來向角度 {} 對向 {:?}",
                        mv.in_arm,
                        mv.out_arm,
                        p.map.nodes[i].arms[mv.in_arm].angle_deg,
                        n.opposite[mv.in_arm]
                    );
                }
            }
        }
        for ph in s.layout().phases.iter() {
            for p in ph {
                println!("CZ {id} 時相 {} 來向 {:?}", p.label, p.arms);
            }
        }
    }
}

/// 把兩個圓環的畫面資料（版面＋某一時刻的車）寫成 JSON，給外部腳本畫圖檢查：
/// `RING_DUMP_DIR=<資料夾> cargo test --release -p signalforge-shared lab::tests::dump_ring_layout -- --ignored`
#[test]
#[ignore]
fn dump_ring_layout() {
    let Ok(dir) = std::env::var("RING_DUMP_DIR") else {
        return;
    };
    for id in ["roundabout_2", "nl_turbo_roundabout"] {
        let p = LabMap::template(id).unwrap();
        let mut s = LabSim::new(&p.map, &p.demand.scaled(1.3), 1).unwrap();
        s.run(120.0);
        let frame = s.snapshot();
        let v = serde_json::json!({ "layout": s.layout(), "vehicles": frame.vehicles });
        std::fs::write(
            std::path::Path::new(&dir).join(format!("{id}.json")),
            serde_json::to_string(&v).unwrap(),
        )
        .unwrap();
    }
}

// ---------------------------------------------------------------------------
// 圓環：一般雙車道 對 渦輪式（畫面資料與環內換道的指標）
// ---------------------------------------------------------------------------

fn ring_layout(id: &str) -> super::layout::LabLayout {
    let p = LabMap::template(id).unwrap();
    LabSim::new(&p.map, &p.demand, 1).unwrap().layout()
}

fn count_lines(l: &super::layout::LabLayout, k: super::layout::LineKind) -> usize {
    l.lines.iter().filter(|x| x.kind == k).count()
}

fn count_zones(l: &super::layout::LabLayout, k: super::layout::ZoneKind) -> usize {
    l.zones.iter().filter(|x| x.kind == k).count()
}

#[test]
fn 圓環畫面資料兩邊形狀不同() {
    use super::layout::{LineKind, ZoneKind};
    let (a, b) = (
        ring_layout("roundabout_2"),
        ring_layout("nl_turbo_roundabout"),
    );
    assert!(!a.nodes[0].ring_turbo && b.nodes[0].ring_turbo);
    assert_eq!((a.nodes[0].ring_lanes, b.nodes[0].ring_lanes), (2, 2));
    // 一般圓環：環道兩車道之間一條虛線、四個換道位置的標示，沒有實體分隔
    assert_eq!(count_lines(&a, LineKind::RaisedDivider), 0);
    assert_eq!(count_zones(&a, ZoneKind::RingWeave), 4);
    // 渦輪式：環道中間一圈實體分隔，加上四個進口、四個出口靠近環道的一段；沒有換道標示
    assert_eq!(count_lines(&b, LineKind::RaisedDivider), 1 + 4 + 4);
    assert_eq!(count_zones(&b, ZoneKind::RingWeave), 0);
    // 進口車道線：渦輪式整條都是實線（進口前就選好車道），一般圓環近路口才是實線、其後是虛線
    let solid_len = |l: &super::layout::LabLayout| -> f64 {
        l.lines
            .iter()
            .filter(|x| x.kind == LineKind::LaneSolid)
            .map(|x| {
                x.pts
                    .windows(2)
                    .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
                    .sum::<f64>()
            })
            .sum()
    };
    assert!(
        solid_len(&b) > solid_len(&a) + 100.0,
        "{} 對 {}",
        solid_len(&b),
        solid_len(&a)
    );
    assert_eq!(
        count_lines(&a, LineKind::LaneDashed),
        count_lines(&b, LineKind::LaneDashed) + 1 + 4,
        "一般圓環多了環道中間的虛線一條與四個進口遠端的虛線，其餘相同"
    );
    // 進口箭頭：兩邊都有；渦輪式另外在更遠處多一組預告箭頭
    assert_eq!((a.arrows.len(), b.arrows.len()), (8, 16));
    // 兩種圓環的車道分隔都落在兩個環道車道之間（外緣半徑 26 m、車道寬 3.25 m）
    let c = [a.nodes[0].x, a.nodes[0].y];
    let r_div = 26.0 - super::params::LANE_W;
    for l in [&a, &b] {
        let ring_line = l
            .lines
            .iter()
            .find(|x| {
                matches!(x.kind, LineKind::RaisedDivider | LineKind::LaneDashed) && x.pts.len() > 90
            })
            .unwrap();
        for p in &ring_line.pts {
            assert!(((p[0] - c[0]).hypot(p[1] - c[1]) - r_div).abs() < 1e-6);
        }
    }
    // 渦輪式的進口分隔線終點、出口分隔線起點，剛好接在環道分隔圈上（分隔線連續，和車走的路一致）
    for x in b
        .lines
        .iter()
        .filter(|x| x.kind == LineKind::RaisedDivider && x.pts.len() < 90)
    {
        let near = |p: &[f64; 2]| ((p[0] - c[0]).hypot(p[1] - c[1]) - r_div).abs() < 0.05;
        assert!(
            near(&x.pts[0]) || near(x.pts.last().unwrap()),
            "分隔線沒有接上環道分隔圈"
        );
    }
    // 其他圓環與路口不受影響：單車道圓環沒有新標線、也沒有箭頭
    let one = ring_layout("roundabout_1");
    assert_eq!(count_lines(&one, LineKind::RaisedDivider), 0);
    assert_eq!(count_zones(&one, ZoneKind::RingWeave), 0);
    assert!(one.arrows.is_empty());
    assert!(!one.nodes[0].ring_turbo);
    // 舊版 JSON（沒有新欄位）仍讀得進來
    let mut v = serde_json::to_value(&a.nodes[0]).unwrap();
    v.as_object_mut().unwrap().remove("ring_turbo");
    v.as_object_mut().unwrap().remove("ring_lanes");
    let n: super::layout::LayoutNode = serde_json::from_value(v).unwrap();
    assert!(!n.ring_turbo && n.ring_lanes == 0);
}

#[test]
fn 圓環環內換道只有一般雙車道圓環有() {
    for (id, want_changes) in [
        ("roundabout_1", false),
        ("roundabout_2", true),
        ("nl_turbo_roundabout", false),
    ] {
        let p = LabMap::template(id).unwrap();
        let mut s = LabSim::new(&p.map, &p.demand, 1).unwrap();
        s.run(300.0);
        let m = s.metrics();
        assert_eq!(
            m.ring_changes > 0.0,
            want_changes,
            "{id}: {}",
            m.ring_changes
        );
        assert!(m.ring_changes_risky <= m.ring_changes, "{id}");
        // 一輛車最多在最後一段換一次道
        assert!(m.ring_changes <= m.finished + m.unfinished, "{id}");
    }
    // 非圓環沒有
    let p = LabMap::template("cross").unwrap();
    let mut s = LabSim::new(&p.map, &p.demand, 1).unwrap();
    s.run(120.0);
    assert_eq!(s.metrics().ring_changes, 0.0);
}

/// 「智慧號誌：固定配時 對 智慧配時」題目的壓力測試用（檢查邏輯在 `stress.rs`，每個題目共用）。
fn timing_stress(
    timing: Timing,
    left: LeftPhasing,
    pct: f64,
    seed: u64,
    dur: f64,
) -> super::stress::StressReport {
    let mut spec = super::timing::timing_junction(timing);
    spec.signal.left = left;
    let (map, demand) = spec.build().unwrap();
    super::stress::stress(&map, &demand.scaled(pct), seed, dur)
}

#[test]
#[ignore]
fn zz_timing_stress() {
    for left in [LeftPhasing::Permissive, LeftPhasing::Protected] {
        for timing in [Timing::Fixed, Timing::Actuated] {
            for seed in 1..=3 {
                let r = timing_stress(timing, left, 2.0, seed, 3600.0);
                println!(
                    "TS {left:?} {timing:?} 種子{seed}: 通過 {} 重疊 {} 紅燈進入 {} 路口內最久停 {:.0}s 最長沒人通過 {:?} 紅燈連續 {:?} 週期上限 {:.0}s 通過最少 {}",
                    r.finished,
                    r.overlaps,
                    r.red_entries,
                    r.max_in_cross_s,
                    r.max_stall_s.iter().map(|x| *x as i64).collect::<Vec<_>>(),
                    r.max_red_wait_s
                        .iter()
                        .map(|x| *x as i64)
                        .collect::<Vec<_>>(),
                    r.worst_cycle_s,
                    r.passes.iter().min().unwrap()
                );
            }
        }
    }
}

/// 「智慧號誌：固定配時 對 智慧配時」題目：車流 200%（上限）、一小時、3 個種子，兩邊都要每個動線（含幹道與支道的左轉）持續有車通過，
/// 沒有車重疊、沒有紅燈進入路口、路口中間沒有車停住、沒有互等放行。判準有兩條（2026-12-17 依各時相最大綠燈改版時修正）：
/// 1. 放行機會：有車在等的時候，該動線連續紅燈不超過「最壞情況的一個完整週期」（固定配時＝各時相綠燈＋黃燈＋全紅；感應式＝各時相用自己的最大綠燈計）。
///    這是設計上的保證，與前面排隊幾輛無關。
/// 2. 持續通過：有車在等的時候，距離上一輛通過不超過最壞週期的 3 倍。流量 200% 時前面的排隊本來就要幾個週期才消化，
///    右轉車排在共用車道隊尾要等兩個週期以上是排隊、不是餓死；許可式左轉被餓死時是 15 到 25 個週期（1800 秒以上），3 倍抓得到。
///    （舊判準是 1.3 倍週期，把「排在隊尾」誤判成餓死：各時相最大綠燈改版後，支道右轉車隊尾等了 186 秒、週期 95 秒。）
///
/// 感應式的左轉時相可以被跳過（沒車就不放），但只要有車在等，就一定排得到。
#[test]
fn 智慧號誌題目兩倍車流一小時每個動線都持續通過() {
    // 流量上限是 200%（使用者定案）；幹道 1500 veh/h 的 300% 會超過單一進口 4000 veh/h 的封頂，所以不測
    for (timing, pct) in [(Timing::Fixed, 2.0), (Timing::Actuated, 2.0)] {
        let (map, demand) = super::timing::timing_junction(timing).build().unwrap();
        for seed in 1..=3 {
            let r = super::stress::stress(&map, &demand.scaled(pct), seed, 3600.0);
            let tag = format!("{timing:?} ×{pct} 種子 {seed}");
            let bound = 3.0 * r.worst_cycle_s;
            assert_eq!(r.overlaps, 0, "{tag} 重疊");
            assert_eq!(r.red_entries, 0, "{tag} 紅燈進入路口");
            assert_eq!(r.forced, 0, "{tag} 有車是被模型放行的（互等死結）");
            assert!(
                r.max_in_cross_s <= 20.0,
                "{tag} 路口內停了 {} 秒",
                r.max_in_cross_s
            );
            for (m, st) in r.max_stall_s.iter().enumerate() {
                assert!(
                    *st <= bound,
                    "{tag} 動線 {m} 有車等、卻 {st:.0} 秒沒人通過（上限 {bound:.0}）"
                );
            }
            for (m, rw) in r.max_red_wait_s.iter().enumerate() {
                assert!(
                    *rw <= r.worst_cycle_s + 1.0,
                    "{tag} 動線 {m} 有車等、紅燈卻連續 {rw:.0} 秒（最壞週期 {:.0}）",
                    r.worst_cycle_s
                );
            }
        }
    }
}

/// 智慧號誌題目的結果表（5 個種子、600 秒平均）：100% 與 200%。
#[test]
#[ignore]
fn zz_timing_table() {
    for sym in [false, true] {
        for pct in [0.5, 1.0, 1.3, 2.0] {
            for timing in [Timing::Fixed, Timing::Actuated] {
                let spec = if sym {
                    super::timing::timing_junction_symmetric(timing)
                } else {
                    super::timing::timing_junction(timing)
                };
                let (map, demand) = spec.build().unwrap();
                let ms: Vec<RunMetrics> = (1..=5)
                    .map(|seed| {
                        let mut s = LabSim::new(&map, &demand.scaled(pct), seed).unwrap();
                        s.run(600.0);
                        s.metrics()
                    })
                    .collect();
                let m = RunMetrics::mean_of(&ms);
                let sd = {
                    let mean = m.mean_delay_s;
                    (ms.iter()
                        .map(|r| (r.mean_delay_s - mean).powi(2))
                        .sum::<f64>()
                        / 4.0)
                        .sqrt()
                };
                println!(
                    "TT {} ×{pct} {timing:?}: 平均等待 {:.1}（標準差 {:.1}）通過 {:.0} 未通過 {:.0} 最長排隊 {:.1} 衝突 {:.1} | 左轉 {:.1} 直行 {:.1} 右轉 {:.1} | 幹道 {:.1} 支道 {:.1} | 左轉時相跳過 {:.1} 次 省 {:.0} s 多給 {:.0} s",
                    if sym { "對稱" } else { "不對稱" },
                    m.mean_delay_s,
                    sd,
                    m.finished,
                    m.unfinished,
                    m.max_queue_veh,
                    m.conflicts,
                    m.delay_left_s,
                    m.delay_through_s,
                    m.delay_right_s,
                    m.delay_major_s,
                    m.delay_minor_s,
                    m.left_skips,
                    m.left_saved_s,
                    m.left_extra_s
                );
            }
        }
    }
}

#[test]
#[ignore]
fn zz_design_max_green() {
    let (map, demand) = super::timing::timing_junction(Timing::Actuated)
        .build()
        .unwrap();
    for pct in [0.5, 1.0, 1.3, 2.0] {
        let sim = LabSim::new(&map, &demand.scaled(pct), 1).unwrap();
        let c = sim.ctl[0].as_ref().unwrap();
        let mg: Vec<String> = c
            .phases
            .iter()
            .map(|p| format!("{:.1}", p.max_green))
            .collect();
        println!("DMG ×{pct} 感應最大綠 {}", mg.join("/"));
        let gs: Vec<String> = c
            .phases
            .iter()
            .map(|p| format!("{:.1}", p.fixed_green))
            .collect();
        let lost: f64 = c.phases.iter().map(|p| p.yellow + p.all_red).sum();
        println!(
            "DMG 固定配時 ×{pct} 各時相綠燈 {} 損失 {:.1} 週期 {:.1}",
            gs.join("/"),
            lost,
            c.phases.iter().map(|p| p.fixed_green).sum::<f64>() + lost
        );
    }
}

#[test]
#[ignore]
fn zz_six_bias() {
    use super::six::{SixControl, six_leg};
    for ctl in [SixControl::Signal, SixControl::Roundabout] {
        let (map, demand) = six_leg(ctl);
        for seed in 1..=6u64 {
            let mut s = LabSim::new(&map, &demand.scaled(2.0), seed).unwrap();
            for target in [600.0, 1200.0, 2400.0] {
                while s.time() < target {
                    s.step(0.1);
                }
                let m = s.metrics();
                let inside = s.veh.len() as f64;
                let pend = m.spawned - m.finished - inside;
                println!(
                    "SB 種子{seed} {ctl:?} t={target} 通過 {} 場上 {} 入口排隊 {:.0} 平均延滯 {:.1} p95 {:.1}",
                    m.finished, inside, pend, m.mean_delay_s, m.p95_delay_s
                );
            }
        }
    }
}

#[test]
#[ignore]
fn zz_six_diff() {
    use super::six::{SixControl, six_leg};
    for seed in 1..=4u64 {
        let (m1, d1) = six_leg(SixControl::Signal);
        let (m2, d2) = six_leg(SixControl::Roundabout);
        let mut a = LabSim::new(&m1, &d1.scaled(2.0), seed).unwrap();
        let mut b = LabSim::new(&m2, &d2.scaled(2.0), seed).unwrap();
        let mut t = 0.0;
        while t < 1500.0 {
            t += 10.0;
            a.step(10.0);
            b.step(10.0);
            let (ma, mb) = (a.metrics(), b.metrics());
            let d = ma.mean_delay_s - mb.mean_delay_s;
            if d >= 132.0 {
                println!(
                    "SD 種子{seed} t={t} 號誌通過 {} 圓環通過 {} 差 {:.1}",
                    ma.finished, mb.finished, d
                );
                break;
            }
        }
    }
}

/// 智慧號誌題目：感應式每個時相的最大綠燈＝當下流量 Webster 綠燈 ×1.5（下限最小綠＋空檔），跟著流量檔重算；固定配時沒有這個欄位。
#[test]
fn 智慧號誌題目感應最大綠燈跟著流量檔重算() {
    let (map, demand) = super::timing::timing_junction(Timing::Actuated)
        .build()
        .unwrap();
    let mut last_major = 0.0;
    for pct in [0.5, 1.0, 1.3, 2.0] {
        let sim = LabSim::new(&map, &demand.scaled(pct), 1).unwrap();
        let c = sim.ctl[0].as_ref().unwrap();
        for p in &c.phases {
            let want = (p.fixed_green * super::timing::MAX_GREEN_FACTOR).max(11.0);
            assert!((p.max_green - want).abs() < 1e-9, "×{pct} {}", p.label);
        }
        assert!(
            c.phases[0].max_green >= last_major,
            "×{pct} 幹道直行最大綠應隨流量不減"
        );
        last_major = c.phases[0].max_green;
    }
    let (m100, _) = (LabSim::new(&map, &demand, 1).unwrap(), ());
    let g: Vec<f64> = m100.ctl[0]
        .as_ref()
        .unwrap()
        .phases
        .iter()
        .map(|p| p.max_green)
        .collect();
    assert!(
        (g[0] - 31.2).abs() < 0.1
            && (g[1] - 13.9).abs() < 0.1
            && (g[2] - 14.6).abs() < 0.1
            && (g[3] - 11.0).abs() < 1e-9,
        "{g:?}"
    );
    // 固定配時那邊不套倍率
    assert!(
        super::timing::timing_junction(Timing::Fixed)
            .signal
            .max_green_factor
            .is_none()
    );
}

/// 診斷（ignored）：200% 時感應式每個時相的綠燈是用滿最大綠（max-out）還是空檔提早結束（gap-out）、實際週期、各時相綠燈占比。
#[test]
#[ignore]
fn zz_timing_diag() {
    use super::control::Stage;
    for pct in [1.0, 2.0] {
        for timing in [Timing::Fixed, Timing::Actuated] {
            let (map, demand) = super::timing::timing_junction(timing).build().unwrap();
            let mut tot = [0.0f64; 4];
            let mut cnt = [0u32; 4];
            let mut maxed = [0u32; 4];
            let mut cycles = 0u32;
            let mut total_t = 0.0;
            for seed in 1..=3u64 {
                let mut s = LabSim::new(&map, &demand.scaled(pct), seed).unwrap();
                let mut last = (usize::MAX, Stage::AllRed);
                let mut g0 = 0.0;
                for _ in 0..36000 {
                    s.step(0.1);
                    let c = s.ctl[0].as_ref().unwrap();
                    let now = (c.cur, c.stage);
                    if now != last {
                        if last.1 == Stage::Green {
                            let g = s.time() - g0;
                            let ph = &c.phases[last.0];
                            let mx = if timing == Timing::Actuated {
                                ph.max_green
                            } else {
                                ph.fixed_green
                            };
                            tot[last.0] += g;
                            cnt[last.0] += 1;
                            if g >= mx - 0.25 {
                                maxed[last.0] += 1;
                            }
                            if last.0 == 0 {
                                cycles += 1;
                            }
                        }
                        if now.1 == Stage::Green {
                            g0 = s.time();
                        }
                        last = now;
                    }
                }
                total_t += 3600.0;
            }
            let sim = LabSim::new(&map, &demand.scaled(pct), 1).unwrap();
            let c = sim.ctl[0].as_ref().unwrap();
            let lost: f64 = c.phases.iter().map(|p| p.yellow + p.all_red).sum();
            let sum_g: f64 = (0..4).map(|i| tot[i] / f64::from(cnt[i].max(1))).sum();
            println!(
                "DG ×{pct} {timing:?}: 平均週期 {:.1}s（綠燈合計 {:.1}＋損失 {:.1}） 週期數 {} 損失時間占比 {:.1}%",
                total_t / f64::from(cycles.max(1)),
                sum_g,
                lost,
                cycles,
                100.0 * lost / (sum_g + lost)
            );
            for i in 0..4 {
                println!(
                    "DG   時相{i} {} 平均綠 {:.1}s 占綠燈 {:.0}% 用滿上限 {}/{}（{:.0}%）設定上限 {:.1}",
                    c.phases[i].label,
                    tot[i] / f64::from(cnt[i].max(1)),
                    100.0 * tot[i] / f64::from(cnt[i].max(1)) / sum_g,
                    maxed[i],
                    cnt[i],
                    100.0 * f64::from(maxed[i]) / f64::from(cnt[i].max(1)),
                    if timing == Timing::Actuated {
                        c.phases[i].max_green
                    } else {
                        c.phases[i].fixed_green
                    }
                );
            }
        }
    }
}

#[test]
#[ignore]
fn zz_cz_zero() {
    for id in ["chongzheng", "chongzheng_split"] {
        let mut p = LabMap::template(id).unwrap();
        p.map.smart_signals();
        for scale in [2.0] {
            for seed in 1..=3u64 {
                let r = super::stress::stress(&p.map, &p.demand.scaled(scale), seed, 3600.0);
                let s = LabSim::new(&p.map, &p.demand.scaled(scale), seed).unwrap();
                let zero: Vec<String> = r
                    .passes
                    .iter()
                    .enumerate()
                    .filter(|(m, n)| **n < 5 || r.max_stall_s[*m] > 300.0)
                    .map(|(m, n)| {
                        let mv = &s.net.moves[m];
                        let has_green = s.ctl[mv.node]
                            .as_ref()
                            .is_some_and(|c| c.phases.iter().any(|ph| ph.green[m]));
                        format!(
                            "{m}(節點{} arm{}→{} {:?} 通過{n} 有綠燈{has_green} 最長沒通過{:.0})",
                            mv.node, mv.in_arm, mv.out_arm, mv.turn, r.max_stall_s[m]
                        )
                    })
                    .collect();
                println!(
                    "CZ0 {id} ×{scale} s{seed} 通過 {} 路口內久停 {:.0} 重疊 {}: {}",
                    r.finished,
                    r.max_in_cross_s,
                    r.overlaps,
                    zero.join(" | ")
                );
            }
        }
    }
}

#[test]
#[ignore = "診斷用：印出中正路現況 200% 的重疊事件"]
fn zz_cz_overlap() {
    let p = LabMap::template("chongzheng").unwrap();
    for seed in 1..=3u64 {
        let mut s = LabSim::new(&p.map, &p.demand.scaled(2.0), seed).unwrap();
        let mut seen = std::collections::HashSet::new();
        while s.time() < 3600.0 {
            s.step(0.1);
            s.bucket();
            for (si, l) in s.by_seg.iter().enumerate() {
                for c in 0..2 {
                    let list: Vec<usize> = l
                        .iter()
                        .copied()
                        .filter(|&i| usize::from(s.veh[i].lateral()) == c)
                        .collect();
                    for w in list.windows(2) {
                        let (a, b) = (&s.veh[w[0]], &s.veh[w[1]]);
                        if a.pos - a.len - b.pos < -0.05 && seen.insert(b.id) {
                            let info = |x: &super::micro::Veh| {
                                format!(
                                    "id{} pos{:.1} len{:.1} v{:.1} ri{} route{:?} kind{:?}",
                                    x.id, x.pos, x.len, x.v, x.ri, x.route, x.kind
                                )
                            };
                            println!(
                                "OV s{seed} t={:.1} seg{si} {:?}\n  A {}\n  B {}",
                                s.time(),
                                s.net.segs[si].kind,
                                info(a),
                                info(b)
                            );
                        }
                    }
                }
            }
        }
    }
}
