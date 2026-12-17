//! 「六岔路口：圓環 對 智慧號誌」：兩側、結論用的情境與結論文字。
//!
//! 路口規格與每個參數的出處在 `signalforge_shared::lab::six`：六條路每 60 度一條、雙向各 1 車道，
//! 同一組車流，A 是三時相號誌（每個時相放行正對面的一對路），B 是單環道圓環。

use signalforge_shared::lab::ScenarioResult;
use signalforge_shared::lab::compare::Scenario;
use signalforge_shared::lab::six::{SIX_BASE_VPH, SixControl, six_leg};

use super::conclusion::f1;
use super::headline::Claim;
use super::pairs::Side;
use super::topics::{PairCfg, Topic, no_extra, pair_claim, pair_scenarios};

pub const PRESET_ID: &str = "six_leg";

pub const TOPIC: Topic = Topic {
    id: PRESET_ID,
    heading: "這一題的結論：六岔路口，圓環 對 智慧號誌",
    claim_title: "圓環 對 智慧號誌",
    scenarios,
    claim,
};

pub const LABEL_SIGNAL: &str = "智慧號誌（六岔，三時相）";
pub const LABEL_RING: &str = "圓環（六岔）";

const CFG: PairCfg = PairCfg {
    prefix: "six",
    a: "智慧號誌",
    b: "圓環",
    notes,
    level_extra: no_extra,
};

fn side(label: &str, control: SixControl) -> Side {
    let (mut map, demand) = six_leg(control);
    map.smart_signals();
    map.name = label.to_string();
    Side {
        label: label.to_string(),
        map,
        demand,
    }
}

/// 預設組的兩側：左邊智慧號誌、右邊圓環。
pub fn sides() -> Result<(Side, Side), String> {
    Ok((
        side(LABEL_SIGNAL, SixControl::Signal),
        side(LABEL_RING, SixControl::Roundabout),
    ))
}

/// 結論要算的情境：每個流量檔兩個（智慧號誌、圓環）。
pub fn scenarios() -> Vec<Scenario> {
    let (a, b) = (
        side(LABEL_SIGNAL, SixControl::Signal),
        side(LABEL_RING, SixControl::Roundabout),
    );
    pair_scenarios(&CFG, &a, &b)
}

fn notes(a: &ScenarioResult, b: &ScenarioResult) -> Vec<String> {
    vec![
        // 圓環沒有號誌保護，進環時接受的小空檔會比較多：安全替代指標照實列出
        format!(
            "平常流量下的安全替代指標（次／10 分鐘）：衝突 智慧號誌 {}、圓環 {}；接受小於 3 秒的空檔 智慧號誌 {}、圓環 {}。圓環沒有號誌保護，進環時接受較短空檔的次數比較多，這不是事故數。",
            f1(a.mean.conflicts),
            f1(b.mean.conflicts),
            f1(a.mean.risky_gaps),
            f1(b.mean.risky_gaps),
        ),
        format!(
            "平常流量下智慧號誌各動線的平均等待：左轉 {}、直行 {}、右轉 {} 秒。每條路只有一條車道、左轉與直行共用，許可式左轉車要等對向的空檔，會擋住後面的直行車。",
            f1(a.mean.delay_left_s),
            f1(a.mean.delay_through_s),
            f1(a.mean.delay_right_s),
        ),
        format!(
            "車流量與去向是本專題的假設，不是實測：六條路進入流量相同，平常（100%）每條路 {SIX_BASE_VPH:.0} veh/h，是把號誌路口的流量加大、量出它最多每條路通過約 165 veh/h 之後，取約八成；去向：正對面 40%、與正對面相鄰的兩條各 20%、最近的兩條各 10%、不迴轉。",
        ),
        "智慧（感應式）號誌：三時相（每個時相放行正對面的一對路）、許可式左轉、最小綠＋空檔延長、沒有呼叫的時相跳過、每個時相最大綠燈＝當下流量 Webster 綠燈 ×1.5。因為每條路只有一條共用車道，改成保護式只能六個進口輪流放行，就算感應式會跳過沒車的時相，100% 的平均等待仍由 24.9 秒變 51.8 秒，所以維持許可式（docs/LAB-MODEL.md §19）；沒有行人時相、沒有左轉專用道。圓環是單環道，外緣半徑 27 公尺，進環讓環內車。這個模型沒有算行人。".to_string(),
    ]
}

pub fn claim(rs: &[ScenarioResult]) -> Option<Claim> {
    pair_claim(&CFG, rs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lab::job::Job;
    use crate::lab::pairs::{LIVE_SEED, build_preset, pct_factor, total_vph};
    use crate::lab::topics::{LEVELS, name_of};
    use signalforge_shared::lab::LabSim;
    use signalforge_shared::lab::RunMetrics;

    fn fake(name: &str, delay: f64, queue: f64, sd: f64) -> ScenarioResult {
        let mean = RunMetrics {
            mean_delay_s: delay,
            max_queue_veh: queue,
            finished: 100.0,
            ..RunMetrics::default()
        };
        ScenarioResult {
            name: name.into(),
            group: "S".into(),
            subgroup: "six".into(),
            label: name.into(),
            seeds: vec![1],
            runs: vec![mean.clone()],
            mean,
            mean_delay_sd_s: sd,
            error: None,
        }
    }

    fn all_levels(sig: [(f64, f64); 3], ring: [(f64, f64); 3], sd: f64) -> Vec<ScenarioResult> {
        let mut v = Vec::new();
        for (i, (pct, ..)) in LEVELS.iter().enumerate() {
            v.push(fake(&name_of("six", true, *pct), sig[i].0, sig[i].1, sd));
            v.push(fake(&name_of("six", false, *pct), ring[i].0, ring[i].1, sd));
        }
        v
    }

    #[test]
    fn 兩邊是同一個路口同一組車流只差管制() {
        let (a, b) = build_preset(PRESET_ID).unwrap();
        assert_eq!(a.demand, b.demand);
        assert!((total_vph(&a.demand) - 6.0 * SIX_BASE_VPH).abs() < 1e-9);
        use signalforge_shared::lab::map::Control;
        assert!(matches!(a.map.nodes[0].control, Control::Signal(_)));
        assert!(matches!(b.map.nodes[0].control, Control::Roundabout { .. }));
        assert_eq!(a.map.nodes[0].arms.len(), 6);
        let sim = LabSim::new(&a.map, &a.demand, LIVE_SEED).unwrap();
        assert_eq!(sim.layout().phases[0].len(), 3);
    }

    #[test]
    fn 結論情境三個流量檔各兩邊且同車流() {
        let sc = scenarios();
        assert_eq!(sc.len(), 6);
        for (pct, ..) in LEVELS {
            let a = sc
                .iter()
                .find(|s| s.name == name_of("six", true, pct))
                .unwrap();
            let b = sc
                .iter()
                .find(|s| s.name == name_of("six", false, pct))
                .unwrap();
            assert_eq!(a.demand, b.demand);
            assert!(
                (total_vph(&a.demand) - 6.0 * SIX_BASE_VPH * pct_factor(pct)).abs() < 1e-6,
                "{pct}"
            );
        }
    }

    #[test]
    fn 沒有結果就沒有結論() {
        assert!(claim(&[]).is_none());
    }

    #[test]
    fn 圓環比較好時照實寫_圓環比較差時也照實寫() {
        let rs = all_levels(
            [(10.0, 2.0), (50.0, 6.0), (70.0, 10.0)],
            [(15.0, 3.0), (30.0, 4.0), (45.0, 5.0)],
            0.5,
        );
        let c = claim(&rs).unwrap();
        assert!(c.text.starts_with("平常"), "{}", c.text);
        assert!(
            c.text.contains("圓環比智慧號誌每輛車平均少等 20.0 秒"),
            "{}",
            c.text
        );
        let all = c.details.concat();
        // 離峰是智慧號誌比較快：不能硬說圓環比較好
        assert!(
            all.contains("離峰（流量 50%）：智慧號誌反而比圓環每輛車平均少等 5.0 秒"),
            "{all}"
        );
        assert!(
            all.contains("尖峰（流量 130%）：圓環比智慧號誌每輛車平均少等 25.0 秒"),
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
        assert!(c.notes.iter().any(|n| n.contains("只能參考")));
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
        assert!(c.text.starts_with("離峰"), "{}", c.text);
        assert_eq!(c.details.len(), 1);
        assert_eq!(c.rows.len(), 4);
    }

    #[test]
    fn 真的跑一遍結論出得來() {
        let mut job = Job::new(scenarios(), &[1, 2], 60.0);
        let mut rs = Vec::new();
        while !job.is_done() {
            rs.extend(job.advance(5000));
        }
        assert_eq!(rs.len(), 6);
        let c = claim(&rs).unwrap();
        assert!(c.text.ends_with('。') && c.text.contains("最長排隊"));
        assert_eq!(c.details.len(), 2);
    }

    /// 結論用的三個流量檔 × 兩邊 × 種子 1–5：互等放行都沒有介入，數字就是模型原本的行為。
    #[test]
    fn 結論情境不觸發互等放行() {
        for sc in scenarios() {
            for seed in 1..=5 {
                let mut sim = LabSim::new(&sc.map, &sc.demand, seed).unwrap();
                sim.run(600.0);
                assert_eq!(sim.forced_released(), 0, "{} 種子 {seed}", sc.name);
            }
        }
    }
}
