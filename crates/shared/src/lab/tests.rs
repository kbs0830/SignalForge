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
const BLIND_PERMISSIVE: [&str; 5] = [
    "simple_cross",
    "cross",
    "tee",
    "jp_right_turn_lane",
    "jp_scramble",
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
