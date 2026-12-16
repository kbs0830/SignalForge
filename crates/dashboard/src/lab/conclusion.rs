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
    /// 「機車與自行車設施」（A 組的 moto_facility、bike_facility 與 C 組的 light_vehicle）
    pub light_lead: Option<String>,
    pub light: Vec<String>,
}

pub(super) fn find<'a>(rs: &'a [ScenarioResult], name: &str) -> Option<&'a ScenarioResult> {
    rs.iter()
        .find(|r| r.name == name && r.error.is_none() && !r.runs.is_empty())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Dir {
    Down,
    Up,
    Same,
}

/// 兩個數字差多少算「有變」：相對 4% 或絕對 `abs`，取大的。
pub(super) fn dir(from: f64, to: f64, abs: f64) -> Dir {
    let th = (from.abs() * 0.04).max(abs);
    if to < from - th {
        Dir::Down
    } else if to > from + th {
        Dir::Up
    } else {
        Dir::Same
    }
}

pub(super) fn f1(v: f64) -> String {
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

pub(super) fn delay(r: &ScenarioResult) -> f64 {
    r.mean.mean_delay_s
}

pub fn build(rs: &[ScenarioResult]) -> Conclusions {
    let mut c = Conclusions::default();
    marking(rs, &mut c);
    signal(rs, &mut c);
    light(rs, &mut c);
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

// ---------------------------------------------------------------- 機車與自行車設施

/// 「差距有多大」：用兩個情境各自 5 個種子的標準差判斷，差距不到較大的標準差就說在雜訊內。
pub(super) fn within_noise(a: &ScenarioResult, b: &ScenarioResult) -> bool {
    (delay(a) - delay(b)).abs() < a.mean_delay_sd_s.max(b.mean_delay_sd_s)
}

fn light(rs: &[ScenarioResult], c: &mut Conclusions) {
    let none = find(rs, "a_moto_none");
    let boxz = find(rs, "a_moto_box");
    let two = find(rs, "a_moto_two_stage");
    let conv = find(rs, "a_bike_conventional");
    let prot = find(rs, "a_bike_protected");
    let jp_none = find(rs, "c_jp_genpatsu_none");
    let jp_two = find(rs, "c_jp_genpatsu_two_stage");
    let tw_two = find(rs, "c_tw_moto_two_stage");
    let nl = find(rs, "c_nl_protected");

    // 兩段式左轉（台灣）
    if let (Some(n), Some(t)) = (none, two) {
        let mut x = format!(
            "機車兩段式左轉待轉區（機車占 40%，同一組號誌與車流）：總衝突{}，其中涉及機車的衝突{}；左轉機車要繞到待轉區等橫向綠燈，機車平均延滯{}，汽車平均延滯{}。",
            mv(n.mean.conflicts, t.mean.conflicts, 0.25, " 次"),
            mv(n.mean.conflicts_moto, t.mean.conflicts_moto, 0.25, " 次"),
            mv(n.mean.delay_moto_s, t.mean.delay_moto_s, 0.5, " 秒"),
            mv(n.mean.delay_car_s, t.mean.delay_car_s, 0.5, " 秒"),
        );
        if dir(n.mean.conflicts, t.mean.conflicts, 0.25) != Dir::Down {
            x.push_str("總衝突沒有看出改善（次數很小，5 個種子沒做顯著性檢定）。");
        }
        x.push_str(&format!(
            "「危險空檔」{}，但這是機制的必然結果：二段式後左轉機車不再參與許可式左轉的找空檔，次數自然少掉機車那一份，不是安全證據。",
            mv(n.mean.risky_gaps, t.mean.risky_gaps, 0.5, " 次"),
        ));
        c.light.push(x);
    }

    // 停等區（台灣）
    if let (Some(n), Some(b)) = (none, boxz) {
        let car = dir(n.mean.delay_car_s, b.mean.delay_car_s, 0.5);
        let moto = dir(n.mean.delay_moto_s, b.mean.delay_moto_s, 0.5);
        let mut x = format!(
            "機車停等區（停止線後 3 m）：汽車平均延滯{}，機車平均延滯{}，總衝突{}。",
            mv(n.mean.delay_car_s, b.mean.delay_car_s, 0.5, " 秒"),
            mv(n.mean.delay_moto_s, b.mean.delay_moto_s, 0.5, " 秒"),
            mv(n.mean.conflicts, b.mean.conflicts, 0.25, " 次"),
        );
        if moto != Dir::Down && dir(n.mean.conflicts, b.mean.conflicts, 0.25) != Dir::Down {
            x.push_str("在本模型下看不出停等區有效益");
            if car == Dir::Up {
                x.push_str("，汽車延滯反而略增（汽車停止線後退了 3 m）");
            }
            x.push('。');
        }
        x.push_str(
            "這個結果取決於「機車在次車道並行、不被汽車擋住」的假設：停等區在模型裡只是把機車停止線前移、汽車停止線後退，真實的機車鑽車縫與停等區的互動沒有被模擬。",
        );
        c.light.push(x);
    }

    // 荷蘭保護型路口
    if let (Some(a), Some(p)) = (conv, prot) {
        let mut x = format!(
            "荷蘭保護型路口（自行車專用道＋護島＋汽車停止線後退 5 m）和一般路口比：涉及自行車的衝突{}，總衝突{}；汽車平均延滯{}，自行車平均延滯{}。",
            mv(a.mean.conflicts_bike, p.mean.conflicts_bike, 0.25, " 次"),
            mv(a.mean.conflicts, p.mean.conflicts, 0.25, " 次"),
            mv(a.mean.delay_car_s, p.mean.delay_car_s, 0.5, " 秒"),
            mv(a.mean.delay_bike_s, p.mean.delay_bike_s, 0.5, " 秒"),
        );
        x.push_str(
            "要注意自行車衝突的差距完全來自 P_BIKE_BLIND 這個模型假設（一般路口的右轉車有 20% 的機率沒看到直行自行車，護島路口設為 0，數值未查證）：這不是模型證明了護島有效，只是「假設成立的話」。",
        );
        if dir(a.mean.delay_car_s, p.mean.delay_car_s, 0.5) == Dir::Up {
            x.push_str(
                "汽車延滯變長來自汽車要讓所有直行自行車與停止線後退；模型沒有實作退縮空間（讓右轉車先轉彎再等候而不堵住後方），所以延滯可能被高估。",
            );
        }
        if within_noise(a, p) {
            x.push_str("整體平均延滯的差距沒有超過種子間的標準差，不能說有差。");
        }
        c.light.push(x);
    }

    // 各國並列
    if let (Some(jn), Some(jt)) = (jp_none, jp_two) {
        let mut x = format!(
            "日本原付二段階右折（原付占 30%、時速上限 30 公里）和直接右轉比：原付平均延滯{}，涉及機車的衝突{}，危險空檔{}。",
            mv(jn.mean.delay_moto_s, jt.mean.delay_moto_s, 0.5, " 秒"),
            mv(jn.mean.conflicts_moto, jt.mean.conflicts_moto, 0.25, " 次"),
            mv(jn.mean.risky_gaps, jt.mean.risky_gaps, 0.5, " 次"),
        );
        x.push_str(
            "衝突次數很小、5 個種子沒做檢定；危險空檔下降同樣是左轉原付不再找空檔的機制結果。",
        );
        x.push_str(
            "日本靠左行駛在模型裡只是左右鏡像，所以和台灣兩段式左轉的差別只剩原付的 30 km/h 上限與 30% 的比例，不是日本設計本身的差異。",
        );
        c.light.push(x);
    }
    let parts: Vec<String> = [
        ("台灣兩段式左轉", tw_two),
        ("日本原付二段階右折", jp_two),
        ("荷蘭保護型路口", nl),
    ]
    .into_iter()
    .filter_map(|(n, r)| r.map(|r| format!("{n} {} 秒", f1(delay(r)))))
    .collect();
    if parts.len() >= 2 {
        c.light.push(format!(
            "各國並列的平均延滯：{}。這幾列的流量、車道數與車種組成都不同（台灣與日本每進口 500 veh/h、荷蘭每進口 400 veh/h 且是單車道），這是並列，不是設計優劣的排名。",
            parts.join("；")
        ));
    }

    c.light_lead = match (none, two, boxz, conv, prot) {
        (Some(n), Some(t), b, Some(a), Some(p)) => Some(format!(
            "機車與自行車的設施：兩段式左轉的總衝突{}、機車延滯{}；{}荷蘭護島的涉自行車衝突{}，但那個差距來自假設，不是設計的效果。",
            mv(n.mean.conflicts, t.mean.conflicts, 0.25, " 次"),
            mv(n.mean.delay_moto_s, t.mean.delay_moto_s, 0.5, " 秒"),
            b.map(|b| format!(
                "停等區的汽車延滯{}；",
                mv(n.mean.delay_car_s, b.mean.delay_car_s, 0.5, " 秒")
            ))
            .unwrap_or_default(),
            mv(a.mean.conflicts_bike, p.mean.conflicts_bike, 0.25, " 次"),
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

    /// docs/LAB-MODEL.md §10.5 的表（5 個種子 1–5、600 秒、平均）。比較頁用同一組情境與種子，數字必須逐格一致。
    /// 欄位：名稱、汽車／機車／自行車輛數、延滯、sd、汽車延滯、機車延滯、自行車延滯、停等次數、通過量、
    /// 衝突、汽車間、涉機車、涉自行車、闖紅燈、危險空檔。
    #[allow(clippy::type_complexity)]
    const TABLE_10_5: &[(&str, [&str; 3], [&str; 14])] = &[
        (
            "a_moto_none",
            ["199", "139", "0"],
            [
                "12.5", "0.5", "13.3", "11.4", "–", "0.50", "1868", "1.0", "0.2", "0.8", "0.0",
                "0.0", "26.8", "",
            ],
        ),
        (
            "a_moto_box",
            ["199", "139", "0"],
            [
                "13.1", "0.6", "14.1", "11.7", "–", "0.53", "1865", "0.8", "0.2", "0.6", "0.0",
                "0.0", "24.4", "",
            ],
        ),
        (
            "a_moto_two_stage",
            ["199", "139", "0"],
            [
                "13.2", "0.6", "13.7", "12.4", "–", "0.57", "1867", "0.8", "0.4", "0.4", "0.0",
                "0.0", "15.8", "",
            ],
        ),
        (
            "a_bike_conventional",
            ["181", "0", "87"],
            [
                "21.1", "2.3", "25.6", "–", "11.7", "0.75", "1416", "2.0", "0.4", "0.0", "1.6",
                "0.0", "15.8", "",
            ],
        ),
        (
            "a_bike_protected",
            ["181", "0", "87"],
            [
                "23.9", "3.7", "29.6", "–", "11.7", "0.81", "1409", "1.4", "1.0", "0.0", "0.4",
                "0.0", "12.0", "",
            ],
        ),
        (
            "c_tw_moto_two_stage",
            ["199", "139", "0"],
            [
                "13.2", "0.6", "13.7", "12.4", "–", "0.57", "1867", "0.8", "0.4", "0.4", "0.0",
                "0.0", "15.8", "",
            ],
        ),
        (
            "c_jp_genpatsu_none",
            ["230", "108", "0"],
            [
                "12.8", "1.3", "14.0", "10.0", "–", "0.52", "1854", "0.6", "0.2", "0.4", "0.0",
                "0.0", "23.4", "",
            ],
        ),
        (
            "c_jp_genpatsu_two_stage",
            ["230", "108", "0"],
            [
                "13.4", "1.3", "14.3", "11.5", "–", "0.57", "1849", "0.2", "0.2", "0.0", "0.0",
                "0.0", "14.6", "",
            ],
        ),
        (
            "c_nl_protected",
            ["181", "0", "87"],
            [
                "23.9", "3.7", "29.6", "–", "11.7", "0.81", "1409", "1.4", "1.0", "0.0", "0.4",
                "0.0", "12.0", "",
            ],
        ),
    ];

    fn dash(n: f64, v: f64) -> String {
        if n > 0.0 {
            format!("{v:.1}")
        } else {
            "–".into()
        }
    }

    #[test]
    fn 機車與自行車的數字與_lab_model_10_5_逐格一致() {
        use signalforge_shared::lab::compare::preset_group_c;
        let want: Vec<&str> = TABLE_10_5.iter().map(|t| t.0).collect();
        let sc: Vec<_> = preset_group_a()
            .into_iter()
            .chain(preset_group_c())
            .filter(|s| want.contains(&s.name.as_str()))
            .collect();
        assert_eq!(sc.len(), want.len());
        let mut job = Job::new(sc, &[1, 2, 3, 4, 5], 600.0);
        let mut rs = Vec::new();
        while !job.is_done() {
            rs.extend(job.advance(20_000));
        }
        for (name, n, v) in TABLE_10_5 {
            let r = find(&rs, name).unwrap_or_else(|| panic!("{name}"));
            let m = &r.mean;
            let got = [
                format!("{:.1}", m.mean_delay_s),
                format!("{:.1}", r.mean_delay_sd_s),
                dash(m.n_car, m.delay_car_s),
                dash(m.n_moto, m.delay_moto_s),
                dash(m.n_bike, m.delay_bike_s),
                format!("{:.2}", m.mean_stops),
                format!("{:.0}", m.throughput_vph),
                format!("{:.1}", m.conflicts),
                format!("{:.1}", m.conflicts_car),
                format!("{:.1}", m.conflicts_moto),
                format!("{:.1}", m.conflicts_bike),
                format!("{:.1}", m.red_entries),
                format!("{:.1}", m.risky_gaps),
            ];
            assert_eq!(&got[..], &v[..13], "{name}");
            let kinds = [
                format!("{:.0}", m.n_car),
                format!("{:.0}", m.n_moto),
                format!("{:.0}", m.n_bike),
            ];
            assert_eq!(&kinds[..], &n[..], "{name} 車種輛數");
        }
        // 結論句子也用同一份數字，並且帶出限制
        let c = build(&rs);
        let all = c.light.join("\n") + &c.light_lead.clone().unwrap_or_default();
        for must in [
            "P_BIKE_BLIND",
            "必然結果",
            "不是安全證據",
            "排名",
            "不被汽車擋住",
        ] {
            assert!(all.contains(must), "結論缺少「{must}」：{all}");
        }
        assert!(c.light.len() >= 5, "{c:?}");
        assert!(all.contains("12.4") && all.contains("11.4"));
    }
}
