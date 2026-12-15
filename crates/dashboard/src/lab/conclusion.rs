//! 結論文字：全部由當下跑出來的數字產生，沒有寫死的結論。
//!
//! 方向（降到／升到／差不多）依數字判斷；數字不在預期方向時就如實說「沒有優勢」。
//! 缺情境（還沒跑那一組）就略過那一條。

use signalforge_shared::lab::ScenarioResult;

use super::job::delay_range;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Conclusions {
    /// 「標誌標線的重要」
    pub marking_lead: Option<String>,
    pub marking: Vec<String>,
    /// 「燈號控制的影響」
    pub signal_lead: Option<String>,
    pub signal: Vec<String>,
}

fn find<'a>(rs: &'a [ScenarioResult], name: &str) -> Option<&'a ScenarioResult> {
    rs.iter()
        .find(|r| r.name == name && r.error.is_none() && !r.runs.is_empty())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dir {
    Down,
    Up,
    Same,
}

/// 兩個數字差多少算「有變」：相對 4% 或絕對 `abs`，取大的。
fn dir(from: f64, to: f64, abs: f64) -> Dir {
    let th = (from.abs() * 0.04).max(abs);
    if to < from - th {
        Dir::Down
    } else if to > from + th {
        Dir::Up
    } else {
        Dir::Same
    }
}

fn f1(v: f64) -> String {
    format!("{v:.1}")
}

/// 「從 A 降到 B 秒」。`unit` 放在 B 後面。
fn mv(from: f64, to: f64, abs: f64, unit: &str) -> String {
    match dir(from, to, abs) {
        Dir::Down => format!("從 {} 降到 {}{unit}", f1(from), f1(to)),
        Dir::Up => format!("從 {} 升到 {}{unit}", f1(from), f1(to)),
        Dir::Same => format!("差不多（{} 與 {}{unit}）", f1(from), f1(to)),
    }
}

fn pct(from: f64, to: f64) -> Option<String> {
    if from > 0.0 {
        Some(format!("{:.0}%", ((to - from) / from).abs() * 100.0))
    } else {
        None
    }
}

fn delay(r: &ScenarioResult) -> f64 {
    r.mean.mean_delay_s
}

pub fn build(rs: &[ScenarioResult]) -> Conclusions {
    let mut c = Conclusions::default();
    marking(rs, &mut c);
    signal(rs, &mut c);
    c
}

// ---------------------------------------------------------------- 標誌標線

fn marking(rs: &[ScenarioResult], c: &mut Conclusions) {
    let shared = find(rs, "a_shared");
    let ded = find(rs, "a_dedicated");
    let off = find(rs, "a_offset");
    let unc = find(rs, "a_uncontrolled");
    let yld = find(rs, "a_yield");
    let two = find(rs, "a_two_way_stop");
    let all = find(rs, "a_all_way_stop");
    let rnd = find(rs, "a_roundabout");

    if let (Some(s), Some(d)) = (shared, ded) {
        let dd = dir(delay(s), delay(d), 0.5);
        let mut t = format!(
            "同一組號誌、同樣車流，只在路面上畫出左轉專用道，平均延滯{}，p95 延滯{}。",
            mv(delay(s), delay(d), 0.5, " 秒"),
            mv(s.mean.p95_delay_s, d.mean.p95_delay_s, 1.0, " 秒"),
        );
        match dd {
            Dir::Down => t.push_str(
                "在這個模型裡，共用車道的左轉車停下來等空檔時會擋住同車道的直行車，專用道把它們分開了。",
            ),
            Dir::Up => t.push_str("這次專用道沒有比較快，和預期不同，照實寫。"),
            Dir::Same => t.push_str("這個流量下兩者沒有明顯差別。"),
        }
        if d.mean.conflicts > s.mean.conflicts + 0.25 {
            t.push_str(&format!(
                "代價是衝突次數從 {} 增加到 {}（左轉量不再被擋在直行車後面，通過交會區的左轉車變多，不代表專用道比較危險；次數很小，沒做檢定）。",
                f1(s.mean.conflicts),
                f1(d.mean.conflicts)
            ));
        }
        c.marking.push(t);
    }

    if let (Some(d), Some(o)) = (ded, off) {
        let mut t = format!(
            "偏心式左轉專用道和一般專用道比：延滯{}，衝突{}。",
            mv(delay(d), delay(o), 0.5, " 秒"),
            mv(d.mean.conflicts, o.mean.conflicts, 0.25, " 次"),
        );
        t.push_str(
            "要注意這個差距是模型假設造成的（偏心式被設定成不會被對向左轉車擋視線、臨界空檔少 0.3 秒），兩個數字都沒有出處，所以只能說「假設成立的話」，不是偏心式比較安全的證明。",
        );
        c.marking.push(t);
    }

    // 標誌：同一車流下有沒有標誌
    let sign: Vec<(&str, &ScenarioResult)> = [
        ("兩向讓路", yld),
        ("兩向停車再開", two),
        ("全向停車再開", all),
        ("單車道圓環", rnd),
    ]
    .into_iter()
    .filter_map(|(n, r)| r.map(|r| (n, r)))
    .collect();
    if let Some(u) = unc {
        let mut t = format!(
            "同樣每進口 300 veh/h 的車流，什麼標誌標線都沒有（無管制）時延滯只有 {} 秒，但衝突有 {} 次／600 秒。",
            f1(delay(u)),
            f1(u.mean.conflicts)
        );
        if !sign.is_empty() {
            let parts: Vec<String> = sign
                .iter()
                .map(|(n, r)| format!("{n} {} 秒、衝突 {}", f1(delay(r)), f1(r.mean.conflicts)))
                .collect();
            t.push_str(&format!("加上標誌標線後：{}。", parts.join("；")));
            let all_fewer = sign
                .iter()
                .all(|(_, r)| r.mean.conflicts + 0.25 < u.mean.conflicts);
            let all_slower = sign.iter().all(|(_, r)| delay(r) > delay(u) + 0.5);
            if all_fewer && all_slower {
                t.push_str("標誌標線等於用等待時間換掉交會衝突。");
            }
        }
        t.push_str("無管制的衝突是暴露量（車輛不會閃避），不是事故率。");
        c.marking.push(t);
    }

    // 停車與全向停車
    if let (Some(t2), Some(a)) = (two, all) {
        let mut t = format!(
            "同一個路口改變誰要停：全向停車再開平均延滯 {} 秒，兩向停車再開 {} 秒（次要道路在這個流量下接近飽和）。",
            f1(delay(a)),
            f1(delay(t2))
        );
        if t2.mean_delay_sd_s > 0.3 * delay(t2) {
            t.push_str(&format!(
                "兩向停車的種子間差異大（標準差 {} 秒），數字只能參考。",
                f1(t2.mean_delay_sd_s)
            ));
        }
        c.marking.push(t);
    }
    if let Some(y) = yld
        && y.mean_delay_sd_s > 0.3 * delay(y)
    {
        c.marking.push(format!(
            "兩向讓路標誌的平均延滯 {} 秒，但各個種子從 {} 秒到 {} 秒差很多（標準差 {} 秒），這組不穩定，不下結論。",
            f1(delay(y)),
            f1(delay_range(y).0),
            f1(delay_range(y).1),
            f1(y.mean_delay_sd_s)
        ));
    }

    // 開頭一句：「標誌換掉衝突」只在數字真的是這個方向時才說
    let tradeoff = unc.is_some_and(|u| {
        !sign.is_empty()
            && sign.iter().all(|(_, r)| {
                r.mean.conflicts + 0.25 < u.mean.conflicts && delay(r) > delay(u) + 0.5
            })
    });
    c.marking_lead = match (shared, ded, unc) {
        (Some(s), Some(d), Some(u)) => Some(format!(
            "路面上畫什麼、立什麼牌，決定了車怎麼走、誰讓誰：左轉專用道讓延滯{}；沒有任何標誌標線時衝突是 {} 次{}",
            mv(delay(s), delay(d), 0.5, " 秒"),
            f1(u.mean.conflicts),
            if tradeoff {
                "，加上標誌標線後衝突降下來，但延滯變長。"
            } else {
                "，各種標誌的效果見下面各條的數字。"
            }
        )),
        (Some(s), Some(d), None) => Some(format!(
            "光是把左轉車道畫出來，平均延滯就{}。",
            mv(delay(s), delay(d), 0.5, " 秒")
        )),
        (None, None, Some(u)) => Some(format!(
            "沒有任何標誌標線的路口，600 秒內衝突有 {} 次。",
            f1(u.mean.conflicts)
        )),
        _ => None,
    };
}

// ---------------------------------------------------------------- 燈號控制

fn signal(rs: &[ScenarioResult], c: &mut Conclusions) {
    let none = find(rs, "b_none");
    let fixed = find(rs, "b_fixed");
    let act = find(rs, "b_actuated");
    let perm = find(rs, "b_permissive");
    let prot = find(rs, "b_protected");
    let pp = find(rs, "b_pp");
    let c60 = find(rs, "b_cycle_60");
    let c90 = find(rs, "b_cycle_90");
    let c120 = find(rs, "b_cycle_120");
    let y2 = find(rs, "b_clear_2_0");
    let y3 = find(rs, "b_clear_3_0.5");
    let y31 = find(rs, "b_clear_3_1");
    let y4 = find(rs, "b_clear_4_2");

    if let (Some(n), Some(f)) = (none, fixed) {
        let mut t = format!(
            "每進口 500 veh/h：沒有號誌（無管制）時衝突 {} 次、延滯 {} 秒；裝上固定配時號誌後衝突{}，延滯{}。",
            f1(n.mean.conflicts),
            f1(delay(n)),
            mv(n.mean.conflicts, f.mean.conflicts, 0.25, " 次"),
            mv(delay(n), delay(f), 0.5, " 秒"),
        );
        if let Some(p) = pct(n.mean.conflicts, f.mean.conflicts)
            && f.mean.conflicts < n.mean.conflicts
        {
            t.push_str(&format!("衝突少了約 {p}，代價是每台車多等一些時間。"));
        }
        c.signal.push(t);
    }

    if let (Some(f), Some(a)) = (fixed, act) {
        let d = dir(delay(f), delay(a), 0.5);
        let mut t = format!(
            "智慧配時（感應式）和固定配時比：延滯{}，衝突{}，平均週期 {} 秒對 {} 秒。",
            mv(delay(f), delay(a), 0.5, " 秒"),
            mv(f.mean.conflicts, a.mean.conflicts, 0.25, " 次"),
            f1(a.mean.avg_cycle_s),
            f1(f.mean.avg_cycle_s),
        );
        match d {
            Dir::Down => t.push_str("在這組對稱流量下智慧配時比較快。"),
            Dir::Up => t.push_str(
                "在這組對稱、中等的流量下，智慧配時沒有優勢；感應式的好處要在各向流量不平均時才看得到，這裡沒有跑不對稱流量。",
            ),
            Dir::Same => t.push_str("這組對稱流量下兩者差不多，沒有看出智慧配時的優勢。"),
        }
        c.signal.push(t);
    }

    if let (Some(p), Some(r)) = (perm, prot) {
        let mut t = format!(
            "左轉相位：許可式改成保護式，延滯{}，衝突{}，危險空檔{}。",
            mv(delay(p), delay(r), 0.5, " 秒"),
            mv(p.mean.conflicts, r.mean.conflicts, 0.25, " 次"),
            mv(p.mean.risky_gaps, r.mean.risky_gaps, 0.5, " 次"),
        );
        if let Some(q) = pp {
            t.push_str(&format!(
                "保護＋許可的延滯 {} 秒、衝突 {} 次",
                f1(delay(q)),
                f1(q.mean.conflicts)
            ));
            if delay(q) > delay(p) + 0.5 && (delay(q) - delay(r)).abs() < 1.5 {
                t.push_str("，延滯和保護式差不多，沒有顯示出兼顧效率的優勢（可能和本模型的相位設計有關，沒有調整）。");
            } else {
                t.push('。');
            }
        }
        c.signal.push(t);
    }

    if let (Some(a), Some(b), Some(d), Some(f)) = (c60, c90, c120, fixed) {
        let mut t = format!(
            "固定週期越長{}：60 秒 {}、90 秒 {}、120 秒 {} 秒；自動算出的 {} 秒週期延滯 {} 秒。",
            if delay(d) > delay(a) + 0.5 && delay(b) > delay(a) {
                "延滯越大"
            } else {
                "延滯沒有單調變化"
            },
            f1(delay(a)),
            f1(delay(b)),
            f1(delay(d)),
            f1(f.mean.avg_cycle_s),
            f1(delay(f)),
        );
        if delay(f) <= delay(a) {
            t.push_str("這個需求下 Webster 週期比手動拉長的都好。");
        }
        c.signal.push(t);
    }

    let clear: Vec<(&str, &ScenarioResult)> = [
        ("黃燈 2 秒＋全紅 0", y2),
        ("3＋0.5", y3),
        ("3＋1", y31),
        ("4＋2", y4),
    ]
    .into_iter()
    .filter_map(|(n, r)| r.map(|r| (n, r)))
    .collect();
    if clear.len() >= 2 {
        let parts: Vec<String> = clear
            .iter()
            .map(|(n, r)| {
                format!(
                    "{n}：延滯 {} 秒、闖紅燈 {} 次",
                    f1(delay(r)),
                    f1(r.mean.red_entries)
                )
            })
            .collect();
        let mut t = format!("黃燈與全紅的長短：{}。", parts.join("；"));
        let (first, last) = (clear[0].1, clear[clear.len() - 1].1);
        if first.mean.red_entries > last.mean.red_entries + 0.25 {
            t.push_str("最短的清空時間闖紅燈最多，加長清空時間闖紅燈降下來，換來延滯變長，這是安全和效率的取捨。");
        } else if first.mean.red_entries <= 0.0 {
            t.push_str("這幾組闖紅燈都沒有出現。");
        }
        c.signal.push(t);
    }

    c.signal_lead = match (none, fixed, act) {
        (Some(n), Some(f), Some(a)) => Some(format!(
            "有沒有號誌差很大：衝突{}；而在有號誌之後，換成智慧配時延滯{}，改動左轉相位、週期與黃燈全紅，影響的是延滯與安全事件之間怎麼取捨。",
            mv(n.mean.conflicts, f.mean.conflicts, 0.25, " 次"),
            mv(delay(f), delay(a), 0.5, " 秒"),
        )),
        (Some(n), Some(f), None) => Some(format!(
            "裝上號誌後衝突{}，延滯{}。",
            mv(n.mean.conflicts, f.mean.conflicts, 0.25, " 次"),
            mv(delay(n), delay(f), 0.5, " 秒"),
        )),
        _ => None,
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lab::job::Job;
    use signalforge_shared::lab::compare::{preset_group_a, preset_group_b};

    fn run(sc: Vec<signalforge_shared::lab::Scenario>) -> Vec<ScenarioResult> {
        let mut job = Job::new(sc, &[1, 2], 120.0);
        let mut out = Vec::new();
        while !job.is_done() {
            out.extend(job.advance(5000));
        }
        out
    }

    #[test]
    fn 沒有結果就沒有結論() {
        let c = build(&[]);
        assert_eq!(c, Conclusions::default());
    }

    #[test]
    fn 數字寫進文字而且方向跟著數字() {
        let rs = run(preset_group_a());
        let c = build(&rs);
        assert!(!c.marking.is_empty());
        let s = find(&rs, "a_shared").unwrap();
        let d = find(&rs, "a_dedicated").unwrap();
        let first = &c.marking[0];
        assert!(first.contains(&f1(delay(s))), "{first}");
        assert!(first.contains(&f1(delay(d))), "{first}");
        let word = match dir(delay(s), delay(d), 0.5) {
            Dir::Down => "降到",
            Dir::Up => "升到",
            Dir::Same => "差不多",
        };
        assert!(first.contains(word), "{first}");
    }

    #[test]
    fn 方向詞() {
        assert_eq!(mv(22.3, 14.4, 0.5, " 秒"), "從 22.3 降到 14.4 秒");
        assert_eq!(mv(14.4, 17.1, 0.5, " 秒"), "從 14.4 升到 17.1 秒");
        assert!(mv(14.4, 14.5, 0.5, " 秒").starts_with("差不多"));
        // 小數字用絕對門檻
        assert!(mv(2.4, 2.5, 0.25, " 次").starts_with("差不多"));
    }

    #[test]
    fn 只跑一組時另一組的結論留空() {
        let rs = run(preset_group_b());
        let c = build(&rs);
        assert!(c.marking.is_empty() && c.marking_lead.is_none());
        assert!(!c.signal.is_empty());
        assert!(c.signal_lead.is_some());
    }

    #[test]
    fn 智慧配時沒優勢時如實說() {
        // 手工造一組：感應式延滯比固定高
        let mut rs = run(preset_group_b());
        for r in &mut rs {
            if r.name == "b_actuated" {
                r.mean.mean_delay_s = 99.0;
            }
            if r.name == "b_fixed" {
                r.mean.mean_delay_s = 10.0;
            }
        }
        let c = build(&rs);
        let t = c.signal.iter().find(|t| t.contains("智慧配時")).unwrap();
        assert!(t.contains("升到") && t.contains("沒有優勢"), "{t}");
    }
}
