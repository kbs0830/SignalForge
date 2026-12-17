//! 「圓環：一般圓環 對 渦輪式圓環」：兩側、結論用的情境與結論文字。
//!
//! 兩邊是同樣的雙車道圓環（外緣半徑 26 m、四個來向、每個來向 500 veh/h），只差環道的規則：
//! 一般圓環（`roundabout_2`）：要繞過一個以上出口的車走內側環道、最後一段才切到外側環道出環（環內換道）；
//! 渦輪式（`nl_turbo_roundabout`）：進口車道決定環道車道、環道內不換車道（簡化版，見 LAB-MODEL.md §4、§14）。
//! 模型量得到的差別是等待、排隊與環內換道次數（`RunMetrics::ring_changes`）；畫面上的實體分隔、預告箭頭是示意。

use signalforge_shared::lab::ScenarioResult;
use signalforge_shared::lab::compare::Scenario;

use super::conclusion::f1;
use super::headline::Claim;
use super::pairs::Side;
use super::topics::{PairCfg, Topic, pair_claim, pair_scenarios};

pub const PRESET_ID: &str = "ring_turbo";

pub const TOPIC: Topic = Topic {
    id: PRESET_ID,
    heading: "這一題的結論：圓環，一般圓環 對 渦輪式圓環",
    claim_title: "一般圓環 對 渦輪式圓環",
    scenarios,
    claim,
};

pub const LABEL_PLAIN: &str = "一般雙車道圓環";
pub const LABEL_TURBO: &str = "渦輪式圓環";

const CFG: PairCfg = PairCfg {
    prefix: "ring",
    a: "一般圓環",
    b: "渦輪式",
    notes,
    level_extra,
};

/// 預設組的兩側：左邊一般雙車道圓環、右邊渦輪式。
pub fn sides() -> Result<(Side, Side), String> {
    Ok((
        Side::from_template("roundabout_2", LABEL_PLAIN)?,
        Side::from_template("nl_turbo_roundabout", LABEL_TURBO)?,
    ))
}

pub fn scenarios() -> Vec<Scenario> {
    match sides() {
        Ok((a, b)) => pair_scenarios(&CFG, &a, &b),
        Err(_) => Vec::new(),
    }
}

/// 每個流量檔那一句後面補的話：環內換道次數（模型量到的）。
fn level_extra(a: &ScenarioResult, b: &ScenarioResult) -> Option<String> {
    Some(format!(
        "環內換道：一般圓環 {} 次、渦輪式 {} 次。",
        f1(a.mean.ring_changes),
        f1(b.mean.ring_changes)
    ))
}

fn notes(a: &ScenarioResult, b: &ScenarioResult) -> Vec<String> {
    vec![
        format!(
            "平常流量下各動線的平均等待（秒）：一般圓環 左轉 {}、直行 {}、右轉 {}；渦輪式 左轉 {}、直行 {}、右轉 {}。渦輪式進口車道就決定了環道車道，車在環內不換車道、也就不必在環內找空檔切換，等待的差別主要來自這裡。",
            f1(a.mean.delay_left_s),
            f1(a.mean.delay_through_s),
            f1(a.mean.delay_right_s),
            f1(b.mean.delay_left_s),
            f1(b.mean.delay_through_s),
            f1(b.mean.delay_right_s),
        ),
        format!(
            "平常流量下進環時接受小於 3 秒空檔的次數（次／10 分鐘）：一般圓環 {}、渦輪式 {}；衝突 一般圓環 {}、渦輪式 {}。這個模型不把環道內的併入與交織算成衝突點，所以衝突次數看不出兩者在交織上的差別（兩邊都是 0），這一題只能比等待、排隊與環內換道次數。",
            f1(a.mean.risky_gaps),
            f1(b.mean.risky_gaps),
            f1(a.mean.conflicts),
            f1(b.mean.conflicts),
        ),
        format!(
            "環內換道（模型量到的）：平常流量下一般圓環每 10 分鐘 {} 次（通過 {} 輛，內側車道的車出環前切到外側車道），渦輪式 {} 次。其中換進去的當下、外側車道 3 秒內有來車或車身蓋住的只有 {} 次：模型的外側環道只給「下一個出口要出環」的車用、沒有繞圈的車流，而且換道不用等空檔，所以這個次數不能當成「一般圓環交織很安全」，真實圓環的外側車道有繞圈車流，交織的代價在模型裡被低估了（對一般圓環有利的方向）。",
            f1(a.mean.ring_changes),
            f1(a.mean.finished),
            f1(b.mean.ring_changes),
            f1(a.mean.ring_changes_risky),
        ),
        "畫面上的實體車道分隔（灰白相間的帶）、進口的預告箭頭與整條實線、琥珀色的換道位置都是示意：渦輪式沒有畫螺旋，因為模型的環道車道是同心圓、車也是照同心圓走。".to_string(),
        "渦輪式是簡化版：兩車道環道、進口車道決定環道車道、環道內不換道；沒有依荷蘭設計準則（Fortuijn）的容量或安全數據校正，也沒有實體的分隔線與導流島。幾何與流量（每個來向 500 veh/h、外緣半徑 26 公尺）是兩邊相同的本專題假設，不是實測。".to_string(),
    ]
}

pub fn claim(rs: &[ScenarioResult]) -> Option<Claim> {
    pair_claim(&CFG, rs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lab::pairs::{build_preset, total_vph};
    use crate::lab::topics::{LEVELS, name_of};
    use signalforge_shared::lab::LabSim;
    use signalforge_shared::lab::map::Control;

    #[test]
    fn 兩邊同幾何同車流只差渦輪式() {
        let (a, b) = build_preset(PRESET_ID).unwrap();
        assert_eq!(a.demand, b.demand);
        assert!((total_vph(&a.demand) - total_vph(&b.demand)).abs() < 1e-9);
        let ring = |s: &Side| match s.map.nodes[0].control {
            Control::Roundabout {
                radius_m,
                ring_lanes,
                turbo,
            } => (radius_m, ring_lanes, turbo),
            _ => panic!("不是圓環"),
        };
        let (ra, rb) = (ring(&a), ring(&b));
        assert_eq!((ra.0, ra.1, ra.2), (26.0, 2, false));
        assert_eq!((rb.0, rb.1, rb.2), (26.0, 2, true));
        assert_eq!(a.map.nodes[0].arms.len(), b.map.nodes[0].arms.len());
    }

    #[test]
    fn 結論情境三個流量檔各兩邊() {
        let sc = scenarios();
        assert_eq!(sc.len(), 6);
        for (pct, ..) in LEVELS {
            assert!(sc.iter().any(|s| s.name == name_of("ring", true, pct)));
            assert!(sc.iter().any(|s| s.name == name_of("ring", false, pct)));
        }
    }

    #[test]
    fn 真的跑一遍結論出得來() {
        use crate::lab::job::Job;
        // 縮短時間：只驗證整條路徑（情境 → 批次 → 結論）接得起來，數字不拿來比；文字的兩個方向由 six.rs 的合成結果測試
        let mut job = Job::new(scenarios(), &[1], 30.0);
        let mut rs = Vec::new();
        while !job.is_done() {
            rs.extend(job.advance(5000));
        }
        let c = claim(&rs).unwrap();
        assert!(c.text.contains("最長排隊"));
        assert!(c.text.contains("環內換道"));
        assert_eq!(c.details.len(), 2);
        // 說明文字交代「量不到換道的危險」與「畫面只是示意」
        assert!(c.notes.iter().any(|n| n.contains("低估")));
        assert!(c.notes.iter().any(|n| n.contains("示意")));
    }

    #[test]
    fn 這一題的數字列看環內換道() {
        use crate::lab::pairs::{Focus, preset};
        assert_eq!(preset(PRESET_ID).map(|p| p.focus), Some(Focus::Ring));
        // 渦輪式的環內換道（模型）是 0，一般圓環不是：同一個種子跑 120 秒
        let (a, b) = sides().unwrap();
        let run = |s: &Side| {
            let mut sim = LabSim::new(&s.map, &s.demand, 1).unwrap();
            sim.run(120.0);
            sim.metrics().ring_changes
        };
        assert!(run(&a) > 0.0);
        assert_eq!(run(&b), 0.0);
    }

    /// 結論用的三個流量檔 × 兩邊 × 種子 1–5：互等放行都沒有介入。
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
