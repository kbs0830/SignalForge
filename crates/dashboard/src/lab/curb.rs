//! 「路邊臨停：直接停在車道上 對 停進避車灣」：兩側、結論用的情境與結論文字。
//!
//! 路口與每個參數的說明在 `signalforge_shared::lab::curb` 與 docs/LAB-MODEL.md §15：
//! 兩邊是同一個十字路口（幹道每個方向一條直行車道加一條偏心式左轉專用道，保護式左轉時相）、同一組車流、同樣的臨停頻率與停留秒數，
//! 只差臨停的車停在外側車道上（A），還是停進避車灣（B）。臨停頻率與停留秒數是本專題的假設，沒有出處。

use signalforge_shared::lab::ScenarioResult;
use signalforge_shared::lab::compare::Scenario;
use signalforge_shared::lab::curb::{CURB_BAY_SLOTS, CURB_DWELL_S, CURB_PER_HOUR, curb_junction};

use super::conclusion::f1;
use super::gap::{Gap, MIN_PASSED, MIN_T_S};
use super::headline::Claim;
use super::pairs::Side;
use super::runtime::SideLive;
use super::topics::{PairCfg, Topic, pair_claim, pair_scenarios};

pub const PRESET_ID: &str = "curb_bay";

pub const TOPIC: Topic = Topic {
    id: PRESET_ID,
    heading: "這一題的結論：路邊臨停，直接停在車道上 對 停進避車灣",
    claim_title: "直接停 對 避車灣",
    scenarios,
    claim,
};

pub const LABEL_DIRECT: &str = "直接停在車道上";
pub const LABEL_BAY: &str = "停進避車灣";

const CFG: PairCfg = PairCfg {
    prefix: "curb",
    a: "直接停",
    b: "避車灣",
    notes,
    level_extra,
};

/// 畫面上的「目前差距」句：以到目前為止被臨停車擋住的車數為主，平均等待照實說（差不多就說差不多）。
/// 數字都是這次模擬到現在的實際計數，沒有寫死。
pub fn live_sentence(name_a: &str, name_b: &str, a: &SideLive, b: &SideLive, t_s: f64) -> Gap {
    if t_s < MIN_T_S || a.passed < MIN_PASSED || b.passed < MIN_PASSED {
        return Gap {
            text: "資料還不夠，再跑一會兒才有意義。".to_string(),
            flat: false,
        };
    }
    let dd = a.delay_s - b.delay_s; // 正：A 等比較久
    let delay_diff = dd.abs() > (a.delay_s.max(b.delay_s) * 0.08).max(1.0);
    let wait = if delay_diff {
        let win = if dd < 0.0 { name_a } else { name_b };
        format!("平均等待：{win}少等 {:.1} 秒", dd.abs())
    } else {
        "平均等待兩邊差不多".to_string()
    };
    // 被擋住的車數差 2 輛以上才算有差（次數小，差 1 輛是雜訊）
    let blocked_diff = a.curb_blocked.abs_diff(b.curb_blocked) >= 2;
    let text = if blocked_diff {
        let (more, less, m, l) = if a.curb_blocked > b.curb_blocked {
            (name_a, name_b, a, b)
        } else {
            (name_b, name_a, b, a)
        };
        let mut by = format!("，平均各停滯 {} 秒", f1(m.curb_blocked_mean_wait()));
        if m.curb_bypass > 0 {
            by += &format!("、其中 {} 輛換車道繞過", m.curb_bypass);
        }
        format!(
            "到目前為止，{more}擋住了 {} 輛車{by}；{less}擋住 {} 輛。{wait}。",
            m.curb_blocked, l.curb_blocked
        )
    } else {
        format!(
            "到目前為止，被臨停車擋住的車兩邊差不多（{name_a} {} 輛、{name_b} {} 輛）。{wait}。",
            a.curb_blocked, b.curb_blocked
        )
    };
    let note =
        super::gap::passed_note(name_a, name_b, (a.passed, a.delay_s), (b.passed, b.delay_s))
            .unwrap_or_default();
    Gap {
        text: format!("{text}{note}"),
        flat: !blocked_diff && !delay_diff,
    }
}

fn side(label: &str, bay: bool) -> Side {
    let (mut map, demand) = curb_junction(bay);
    map.smart_signals();
    map.name = label.to_string();
    Side {
        label: label.to_string(),
        map,
        demand,
    }
}

/// 預設組的兩側：左邊直接停在車道上、右邊停進避車灣。
pub fn sides() -> Result<(Side, Side), String> {
    Ok((side(LABEL_DIRECT, false), side(LABEL_BAY, true)))
}

pub fn scenarios() -> Vec<Scenario> {
    let (a, b) = (side(LABEL_DIRECT, false), side(LABEL_BAY, true));
    pair_scenarios(&CFG, &a, &b)
}

/// 被擋住的車平均在臨停車後面停滯幾秒（平均值裡的被擋車數與停滯車輛秒數都是 5 個種子的平均）。
fn mean_wait(r: &ScenarioResult) -> f64 {
    if r.mean.blocked_by_stop > 0.0 {
        r.mean.blocked_wait_s / r.mean.blocked_by_stop
    } else {
        0.0
    }
}

/// 每個流量檔補一句：臨停那個進口的其他車平均等多久、被臨停車擋住的車與它們停滯多久。
fn level_extra(a: &ScenarioResult, b: &ScenarioResult) -> Option<String> {
    Some(format!(
        "臨停那個進口（臨停車以外的車）平均等待 直接停 {} 秒、避車灣 {} 秒；被臨停車擋住的車 直接停 {} 輛（平均各停滯 {} 秒）、避車灣 {} 輛；完成臨停 {} 次。",
        f1(a.mean.delay_curb_arm_s),
        f1(b.mean.delay_curb_arm_s),
        f1(a.mean.blocked_by_stop),
        f1(mean_wait(a)),
        f1(b.mean.blocked_by_stop),
        f1(a.mean.curb_stops),
    ))
}

fn notes(a: &ScenarioResult, b: &ScenarioResult) -> Vec<String> {
    vec![
        format!(
            "本專題的假設（沒有出處）：臨停車每小時 {} 次、每次停 {} 秒，頻率與車流量無關；臨停點在進口離停止線 60 公尺處；避車灣有 {} 格。照這個頻率，直接停的那條車道約有三分之一的時間被停著的車占住。",
            f1(CURB_PER_HOUR),
            f1(CURB_DWELL_S),
            CURB_BAY_SLOTS,
        ),
        "這一題模擬的是「幹道每個方向只有一條直行車道」的路段：臨停車停在那條車道上，後面的直行車繞不過去，只能等；避車灣正是蓋在這種路段。路口設計兩邊相同：偏心式左轉專用道加保護式左轉時相，左轉車有自己的綠燈，不受對向車流影響。兩條以上直行車道時被擋的車可以換道繞過去，差距小很多（對照數字見 docs/LAB-MODEL.md §15.5）。".to_string(),
        "「被擋住」是指排在停著的臨停車後面、速度很慢的車（連鎖排到的也算），每輛只算一次；「平均停滯」是它們在那段連鎖裡慢速排著的秒數。紅燈本來就要等的那一段也算在裡面，所以停滯秒數是上限，不是「因為臨停多等的秒數」。".to_string(),
        "避車灣的簡化：臨停車在停位前 30 公尺起往旁邊移出車道，之後後車看不到它；灣內依序停在最後面那台車的後面，灣滿了的話，後到的臨停車不停、照常往前開（在畫面外的真實道路上多半是繞去別處找位置）。停完後灣內最前面的車要等車道上最近的後車離它車尾至少 8 公尺加 1.5 秒車程、前方也沒有車才匯回；等超過 3 秒，車道上來得及停的後車會減速讓它。畫面上的進出避車灣只是示意，模型沒有算側向衝突。".to_string(),
        "臨停車停留的秒數不算延滯；匯回車道前等空檔的時間才算。排隊長到臨停點以後，臨停車先隨隊伍前進、走到臨停點才停。".to_string(),
        format!(
            "平常流量下，臨停進口的最長排隊 直接停 {} 輛、避車灣 {} 輛；通過 直接停 {} 輛、避車灣 {} 輛（該進口，600 秒）。",
            f1(a.mean.max_queue_curb_arm),
            f1(b.mean.max_queue_curb_arm),
            f1(a.mean.finished_curb_arm),
            f1(b.mean.finished_curb_arm),
        ),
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

    fn live(passed: u32, delay: f64, blocked: u32, bypass: u32) -> SideLive {
        SideLive {
            passed,
            delay_s: delay,
            curb_blocked: blocked,
            curb_bypass: bypass,
            curb_blocked_wait_s: f64::from(blocked) * 30.0,
            ..SideLive::default()
        }
    }

    #[test]
    fn 畫面結論句數字照實填() {
        let (a, b) = (LABEL_DIRECT, LABEL_BAY);
        // 資料不夠
        assert!(
            live_sentence(a, b, &live(10, 5.0, 3, 1), &live(30, 5.0, 0, 0), 100.0)
                .text
                .contains("資料還不夠")
        );
        assert!(
            live_sentence(a, b, &live(30, 5.0, 3, 1), &live(30, 5.0, 0, 0), 30.0)
                .text
                .contains("資料還不夠")
        );
        // 直接停擋得比較多、平均等待差不多
        let g = live_sentence(a, b, &live(80, 20.0, 9, 4), &live(80, 20.4, 2, 0), 300.0);
        assert_eq!(
            g.text,
            "到目前為止，直接停在車道上擋住了 9 輛車，平均各停滯 30.0 秒、其中 4 輛換車道繞過；停進避車灣擋住 2 輛。平均等待兩邊差不多。"
        );
        assert!(!g.flat);
        // 被擋車數差不多
        let g = live_sentence(a, b, &live(80, 20.0, 3, 1), &live(80, 20.5, 2, 0), 300.0);
        assert!(
            g.text
                .contains("兩邊差不多（直接停在車道上 3 輛、停進避車灣 2 輛）"),
            "{}",
            g.text
        );
        assert!(g.text.ends_with("平均等待兩邊差不多。"));
        assert!(g.flat);
        // 平均等待明顯不同：照實說哪邊少等
        let g = live_sentence(a, b, &live(80, 30.0, 6, 2), &live(80, 20.0, 1, 0), 300.0);
        assert!(
            g.text.contains("平均等待：停進避車灣少等 10.0 秒"),
            "{}",
            g.text
        );
        // 避車灣擋得比較多（例如前一輛還占著灣）：照實說避車灣擋得多
        let g = live_sentence(a, b, &live(80, 20.0, 1, 0), &live(80, 20.0, 5, 3), 300.0);
        assert!(g.text.starts_with("到目前為止，停進避車灣擋住了 5 輛車，平均各停滯 30.0 秒、其中 3 輛換車道繞過；直接停在車道上擋住 1 輛。"), "{}", g.text);
    }

    #[test]
    fn 兩邊同路口同車流只差停在哪裡() {
        let (a, b) = build_preset(PRESET_ID).unwrap();
        assert_eq!(a.demand, b.demand);
        assert!((total_vph(&a.demand) - total_vph(&b.demand)).abs() < 1e-9);
        let (ca, cb) = (
            a.map.nodes[0].facility.curb_stop.clone().unwrap(),
            b.map.nodes[0].facility.curb_stop.clone().unwrap(),
        );
        assert!(!ca.bay && cb.bay);
        assert_eq!(
            (ca.arm, ca.per_hour, ca.dwell_s, ca.from_line_m),
            (cb.arm, cb.per_hour, cb.dwell_s, cb.from_line_m)
        );
    }

    #[test]
    fn 結論情境三個流量檔各兩邊() {
        let sc = scenarios();
        assert_eq!(sc.len(), 6);
        for (pct, ..) in LEVELS {
            assert!(sc.iter().any(|s| s.name == name_of("curb", true, pct)));
            assert!(sc.iter().any(|s| s.name == name_of("curb", false, pct)));
        }
    }

    #[test]
    fn 真的跑一遍結論出得來() {
        use crate::lab::job::Job;
        let mut job = Job::new(scenarios(), &[1], 120.0);
        let mut rs = Vec::new();
        while !job.is_done() {
            rs.extend(job.advance(5000));
        }
        let c = claim(&rs).unwrap();
        assert!(c.text.contains("最長排隊"));
        assert!(c.text.contains("被臨停車擋住的車"));
        assert_eq!(c.details.len(), 2);
        assert!(c.notes.iter().any(|n| n.contains("本專題的假設")));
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
