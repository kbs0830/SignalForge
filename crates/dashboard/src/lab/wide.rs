//! 「停車再開 對 智慧號誌」（八車道幹道）：兩側、結論用的情境與結論文字。
//!
//! 路口規格與每個參數的出處在 `MapSpec::wide_arterial`（shared）：幹道雙向各 4 車道、支道雙向各 1 車道，同一組車流，
//! A 在支道設停車再開標誌（幹道不管制），B 改裝固定配時的兩時相號誌。這裡只負責把它變成兩側與結論。

use signalforge_shared::lab::ScenarioResult;
use signalforge_shared::lab::compare::Scenario;
use signalforge_shared::lab::map::{ControlKind, MapSpec};

use super::conclusion::{Dir, delay, dir, f1, find, within_noise};
use super::headline::{BarRow, Claim};
use super::pairs::{Side, pct_factor, scale_demand};

pub const PRESET_ID: &str = "wide_stop_signal";

pub const TOPIC: super::topics::Topic = super::topics::Topic {
    id: PRESET_ID,
    heading: "這一題的結論：八車道幹道，停車再開 對 智慧號誌",
    claim_title: "停車再開 對 智慧號誌",
    scenarios,
    claim,
};

/// 八車道幹道的基本規格；`control` 決定是停車再開還是號誌。
pub fn spec(control: ControlKind) -> MapSpec {
    MapSpec::wide_arterial(control)
}

pub const LABEL_STOP: &str = "支道停車再開（八車道幹道）";
pub const LABEL_SIGNAL: &str = "智慧號誌（八車道幹道）";

/// 預設組的兩側。
pub fn sides() -> Result<(Side, Side), String> {
    Ok((
        Side::from_spec(LABEL_STOP, &spec(ControlKind::TwoWayStop))?,
        Side::from_spec(LABEL_SIGNAL, &spec(ControlKind::Signal))?.smart(),
    ))
}

/// 結論用的流量檔：離峰、平常、尖峰（與車流按鈕同一組倍率）。
/// (百分比, 名稱, 平均等待那一列的標題, 衝突那一列的標題)
pub const LEVELS: [(u32, &str, &str, &str); 3] = [
    (
        50,
        "離峰",
        "平均等待（秒）：離峰 ×0.5",
        "衝突（次／10 分鐘）：離峰 ×0.5",
    ),
    (
        100,
        "平常",
        "平均等待（秒）：平常 ×1.0",
        "衝突（次／10 分鐘）：平常 ×1.0",
    ),
    (
        130,
        "尖峰",
        "平均等待（秒）：尖峰 ×1.3",
        "衝突（次／10 分鐘）：尖峰 ×1.3",
    ),
];

pub fn name_of(stop: bool, pct: u32) -> String {
    format!("w_{}_{pct}", if stop { "stop" } else { "signal" })
}

/// 結論要算的情境：每個流量檔兩個（停車再開、號誌）。
pub fn scenarios() -> Vec<Scenario> {
    let mut v = Vec::new();
    for (pct, ..) in LEVELS {
        for stop in [true, false] {
            let (label, control) = if stop {
                (LABEL_STOP, ControlKind::TwoWayStop)
            } else {
                (LABEL_SIGNAL, ControlKind::Signal)
            };
            let Ok((mut map, demand)) = spec(control).build() else {
                continue;
            };
            map.smart_signals();
            map.name = label.to_string();
            v.push(Scenario {
                name: name_of(stop, pct),
                group: "W".into(),
                subgroup: "wide".into(),
                label: label.into(),
                map,
                demand: scale_demand(&demand, pct_factor(pct)),
            });
        }
    }
    v
}

fn unstable(r: &ScenarioResult) -> bool {
    r.mean_delay_sd_s > 0.3 * delay(r)
}

/// 平均等待：停車再開（A）對智慧號誌（B）。回傳一句，如實說誰比較短、或看不出差別。
fn delay_verdict(a: &ScenarioResult, b: &ScenarioResult) -> String {
    let (da, db) = (delay(a), delay(b));
    if within_noise(a, b) {
        return format!(
            "平均等待看不出差別（停車再開 {} 秒、智慧號誌 {} 秒，差距在 5 個種子的變動範圍內）",
            f1(da),
            f1(db)
        );
    }
    match dir(da, db, 0.5) {
        Dir::Down => format!(
            "智慧號誌比停車再開每輛車平均少等 {} 秒（{} 秒對 {} 秒）",
            f1(da - db),
            f1(db),
            f1(da)
        ),
        Dir::Up => format!(
            "停車再開反而比智慧號誌每輛車平均少等 {} 秒（{} 秒對 {} 秒）",
            f1(db - da),
            f1(da),
            f1(db)
        ),
        Dir::Same => format!(
            "平均等待差不多（停車再開 {} 秒、智慧號誌 {} 秒）",
            f1(da),
            f1(db)
        ),
    }
}

fn conflict_verdict(a: &ScenarioResult, b: &ScenarioResult) -> String {
    let (ca, cb) = (a.mean.conflicts, b.mean.conflicts);
    let w = match dir(ca, cb, 0.25) {
        Dir::Down => "智慧號誌較少",
        Dir::Up => "停車再開較少",
        Dir::Same => "差不多",
    };
    format!("衝突 {} 次對 {} 次（{w}）", f1(ca), f1(cb))
}

/// 「停車再開 對 智慧號誌」的結論：全部由 5 個固定種子、每個 600 秒的平均產生，沒有寫死。
/// 三個流量檔各說一次；哪邊比較好就說哪邊，沒有差別就說沒有差別。
pub fn claim(rs: &[ScenarioResult]) -> Option<Claim> {
    let mut c = Claim::default();
    let mut lines: Vec<(usize, String)> = Vec::new();
    for (i, (pct, name, m_delay, m_conf)) in LEVELS.iter().enumerate() {
        let (Some(a), Some(b)) = (
            find(rs, &name_of(true, *pct)),
            find(rs, &name_of(false, *pct)),
        ) else {
            continue;
        };
        lines.push((
            i,
            format!(
                "{name}（流量 {pct}%）：{}；{}。",
                delay_verdict(a, b),
                conflict_verdict(a, b)
            ),
        ));
        c.rows.push(BarRow {
            metric: m_delay,
            a_name: "停車再開",
            a: delay(a),
            b_name: "智慧號誌",
            b: delay(b),
        });
        c.rows.push(BarRow {
            metric: m_conf,
            a_name: "停車再開",
            a: a.mean.conflicts,
            b_name: "智慧號誌",
            b: b.mean.conflicts,
        });
        if unstable(a) || unstable(b) {
            c.notes.push(format!(
                "{name}：有一邊的結果每個種子差很多（標準差 {} 秒與 {} 秒），只能參考。",
                f1(a.mean_delay_sd_s),
                f1(b.mean_delay_sd_s)
            ));
        }
        for (who, r) in [("停車再開", a), ("智慧號誌", b)] {
            if let Some(n) = super::gap::minor_starved_note(
                &format!("{name}、{who}"),
                r.mean.finished_minor.round() as u32,
                r.mean.entered_minor.round() as u32,
                r.mean.duration_s,
            ) {
                c.notes.push(n);
            }
        }
        let (ua, ub) = (a.mean.unfinished, b.mean.unfinished);
        if ua.max(ub) >= 20.0 {
            c.notes.push(format!(
                "{name}：600 秒結束時還沒通過路口的車，停車再開平均 {} 輛、智慧號誌 {} 輛；這些車的等待算到結束那一刻為止，所以實際等待比數字更長。",
                f1(ua),
                f1(ub)
            ));
        }
    }
    // 平均會把不同動線混在一起：平常流量下左轉與直行各等多久，照實列出來
    if let (Some(a), Some(b)) = (
        find(rs, &name_of(true, 100)),
        find(rs, &name_of(false, 100)),
    ) {
        c.notes.push(format!(
            "平常流量下各動線的平均等待：停車再開左轉 {}、直行 {}、右轉 {} 秒；智慧號誌左轉 {}、直行 {}、右轉 {} 秒。兩時相的許可式左轉要在對向四車道的空檔裡穿越，左轉車與跟在後面的同車道直行車都會等比較久。",
            f1(a.mean.delay_left_s),
            f1(a.mean.delay_through_s),
            f1(a.mean.delay_right_s),
            f1(b.mean.delay_left_s),
            f1(b.mean.delay_through_s),
            f1(b.mean.delay_right_s),
        ));
    }
    // 大字：平常流量那一句；沒有平常的資料就用第一句
    let lead = lines.iter().position(|(i, _)| *i == 1).unwrap_or(0);
    let first = lines.get(lead)?.1.clone();
    c.text = first;
    for (k, (_, l)) in lines.iter().enumerate() {
        if k != lead {
            c.details.push(l.clone());
        }
    }
    c.notes.push(
        "車流量是本專題的假設（幹道每進口 1000 veh/h、支道 250 veh/h，各 4 與 1 條車道，每條車道約 250 veh/h，沿用其他號誌題目的做法），不是實測。".to_string(),
    );
    c.notes.push(
        "智慧（感應式）號誌：兩時相、許可式左轉、最小綠＋空檔延長、每個時相最大綠燈＝當下流量 Webster 綠燈 ×1.5。因為每個進口只有一條共用車道，改成保護式只能四個進口輪流放行，就算感應式會跳過沒車的時相，100% 的平均等待仍由 28.3 秒變 44.4 秒，所以維持許可式（docs/LAB-MODEL.md §19）；沒有算行人穿越八車道所需的綠燈時間，真實的號誌週期會比這裡長。對向的左轉車與右轉車駛入同一個出口車道時，照《道路交通安全規則》第 102 條第 1 項第 8 款：右轉車讓左轉車先行；支道出口只有一條車道所以適用，幹道出口四條車道，右轉進外側、左轉進內側，不互讓。".to_string(),
    );
    Some(c)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lab::job::Job;
    use crate::lab::pairs::{LIVE_SEED, build_preset, total_vph};
    use signalforge_shared::lab::LabSim;
    use signalforge_shared::lab::RunMetrics;

    fn fake(name: &str, delay: f64, conflicts: f64, sd: f64) -> ScenarioResult {
        let mean = RunMetrics {
            mean_delay_s: delay,
            conflicts,
            ..RunMetrics::default()
        };
        ScenarioResult {
            name: name.into(),
            group: "W".into(),
            subgroup: "wide".into(),
            label: name.into(),
            seeds: vec![1],
            runs: vec![mean.clone()],
            mean,
            mean_delay_sd_s: sd,
            error: None,
        }
    }

    fn all_levels(stop: [(f64, f64); 3], signal: [(f64, f64); 3], sd: f64) -> Vec<ScenarioResult> {
        let mut v = Vec::new();
        for (i, (pct, ..)) in LEVELS.iter().enumerate() {
            v.push(fake(&name_of(true, *pct), stop[i].0, stop[i].1, sd));
            v.push(fake(&name_of(false, *pct), signal[i].0, signal[i].1, sd));
        }
        v
    }

    #[test]
    fn 兩邊是同一個路口同一組車流只差管制() {
        let (a, b) = build_preset(PRESET_ID).unwrap();
        assert!((total_vph(&a.demand) - total_vph(&b.demand)).abs() < 1e-9);
        assert_eq!(a.demand, b.demand);
        // 幹道 4 進 4 出、支道 1 進 1 出
        for s in [&a, &b] {
            let arms = &s.map.nodes[0].arms;
            assert_eq!(arms.iter().filter(|x| x.in_lanes.len() == 4).count(), 2);
            assert_eq!(arms.iter().filter(|x| x.in_lanes.len() == 1).count(), 2);
            assert!(
                arms.iter()
                    .all(|x| x.out_lanes as usize == x.in_lanes.len())
            );
        }
        use signalforge_shared::lab::map::Control;
        assert!(matches!(a.map.nodes[0].control, Control::TwoWayStop));
        assert!(matches!(b.map.nodes[0].control, Control::Signal(_)));
        // 號誌兩時相
        let sim = LabSim::new(&b.map, &b.demand, LIVE_SEED).unwrap();
        assert_eq!(sim.layout().phases[0].len(), 2);
    }

    #[test]
    fn 結論情境三個流量檔各兩邊且同車流() {
        let sc = scenarios();
        assert_eq!(sc.len(), 6);
        let base = spec(ControlKind::Signal).build().unwrap().1;
        for (pct, ..) in LEVELS {
            let a = sc.iter().find(|s| s.name == name_of(true, pct)).unwrap();
            let b = sc.iter().find(|s| s.name == name_of(false, pct)).unwrap();
            assert_eq!(a.demand, b.demand);
            assert!(
                (total_vph(&a.demand) - total_vph(&base) * pct_factor(pct)).abs() < 1e-6,
                "{pct}"
            );
        }
    }

    #[test]
    fn 沒有結果就沒有結論() {
        assert!(claim(&[]).is_none());
    }

    #[test]
    fn 智慧號誌比較好時照實寫() {
        let rs = all_levels(
            [(10.0, 1.0), (50.0, 2.0), (70.0, 4.0)],
            [(15.0, 0.5), (30.0, 1.0), (45.0, 0.5)],
            0.5,
        );
        let c = claim(&rs).unwrap();
        // 大字講平常流量
        assert!(c.text.starts_with("平常"), "{}", c.text);
        assert!(
            c.text.contains("智慧號誌比停車再開每輛車平均少等 20.0 秒"),
            "{}",
            c.text
        );
        assert!(
            c.text.contains("衝突 2.0 次對 1.0 次（智慧號誌較少）"),
            "{}",
            c.text
        );
        let all = c.details.concat();
        // 離峰是停車再開比較快：不能硬說智慧號誌比較好
        assert!(
            all.contains("離峰（流量 50%）：停車再開反而比智慧號誌每輛車平均少等 5.0 秒"),
            "{all}"
        );
        assert!(
            all.contains("尖峰（流量 130%）：智慧號誌比停車再開每輛車平均少等 25.0 秒"),
            "{all}"
        );
        assert_eq!(c.rows.len(), 6);
        assert_eq!((c.rows[2].a, c.rows[2].b), (50.0, 30.0));
    }

    #[test]
    fn 差距在雜訊內就說看不出差別() {
        let rs = all_levels(
            [(40.0, 1.0), (50.0, 2.0), (60.0, 3.0)],
            [(41.0, 1.0), (52.0, 2.0), (59.0, 3.0)],
            18.0,
        );
        let c = claim(&rs).unwrap();
        let all = format!("{}{}", c.text, c.details.concat());
        assert_eq!(all.matches("平均等待看不出差別").count(), 3, "{all}");
        assert!(!all.contains("比停車再開每輛車平均少等"), "{all}");
        // 標準差大於平均的三成：提醒只能參考
        assert!(
            c.notes.iter().any(|n| n.contains("只能參考")),
            "{:?}",
            c.notes
        );
    }

    #[test]
    fn 缺資料的流量檔略過不亂寫() {
        let mut rs = all_levels(
            [(10.0, 1.0), (50.0, 2.0), (70.0, 4.0)],
            [(15.0, 0.5), (30.0, 1.0), (45.0, 0.5)],
            0.5,
        );
        rs.retain(|r| !r.name.ends_with("_100"));
        let c = claim(&rs).unwrap();
        // 沒有平常流量，就用第一個有資料的（離峰）當大字
        assert!(c.text.starts_with("離峰"), "{}", c.text);
        assert_eq!(c.details.len(), 1);
        assert_eq!(c.rows.len(), 4);
    }

    #[test]
    fn 真的跑一遍結論出得來() {
        // 縮短時間與種子：只驗證整條路徑（情境 → 批次 → 結論）接得起來，數字不拿來比
        let mut job = Job::new(scenarios(), &[1, 2], 60.0);
        let mut rs = Vec::new();
        while !job.is_done() {
            rs.extend(job.advance(5000));
        }
        assert_eq!(rs.len(), 6);
        let c = claim(&rs).unwrap();
        assert!(c.text.ends_with('。') && c.text.contains("衝突"));
        assert_eq!(c.details.len(), 2);
    }

    /// 結論用的三個流量檔 × 兩邊，死結處理都沒有介入（放行次數 0），所以數字就是模型原本的行為。
    #[test]
    fn 結論情境不觸發死結處理() {
        for sc in scenarios() {
            for seed in 1..=5 {
                let mut sim = LabSim::new(&sc.map, &sc.demand, seed).unwrap();
                sim.run(600.0);
                assert_eq!(sim.forced_released(), 0, "{} 種子 {seed}", sc.name);
            }
        }
    }

    /// 把結論用到的數字完整印出來（報告與文件用）：
    /// `cargo test --release -p signalforge-dashboard 列出結論數字 -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn 列出結論數字() {
        let mut job = Job::new(scenarios(), &[1, 2, 3, 4, 5], 600.0);
        let mut rs = Vec::new();
        while !job.is_done() {
            rs.extend(job.advance(20000));
        }
        for r in &rs {
            println!(
                "{} 延滯 {:.1}（sd {:.1}，p95 {:.1}）衝突 {:.1} 通過 {:.0} veh/h 產生 {:.0} 未通過 {:.0} 最大排隊 {:.0} 週期 {:.0} s 停車 {:.2} 左 {:.1} 直 {:.1} 右 {:.1}",
                r.name,
                r.mean.mean_delay_s,
                r.mean_delay_sd_s,
                r.mean.p95_delay_s,
                r.mean.conflicts,
                r.mean.throughput_vph,
                r.mean.spawned,
                r.mean.unfinished,
                r.mean.max_queue_veh,
                r.mean.avg_cycle_s,
                r.mean.mean_stops,
                r.mean.delay_left_s,
                r.mean.delay_through_s,
                r.mean.delay_right_s,
            );
        }
        let c = claim(&rs).unwrap();
        println!("{}\n{:#?}", c.text, c.details);
        println!("{:#?}", c.notes);
    }
}
