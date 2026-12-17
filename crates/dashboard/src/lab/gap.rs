//! 「目前差距」：由兩邊即時數字算出的一句話。純函式，有單元測試。

/// 一側到目前為止的累計數字。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Tally {
    /// 已通過的車輛數。
    pub passed: u32,
    /// 平均延滯（秒）。
    pub delay_s: f64,
    pub conflicts: u32,
}

/// 資料夠不夠：模擬時間至少 60 秒，而且兩邊各至少通過 20 輛。
pub const MIN_T_S: f64 = 60.0;
pub const MIN_PASSED: u32 = 20;

/// 延滯差距的雜訊門檻：至少 1 秒，或較大那邊的 8%。
fn delay_noise(a: f64, b: f64) -> f64 {
    (a.max(b) * 0.08).max(1.0)
}

/// 衝突差距要到 2 次以上才算有差（次數小，差 1 次是雜訊）。
const CONFLICT_NOISE: u32 = 1;

/// 「等得比較少的那一邊」同時是「通過輛數少很多（少於另一邊的 80%）的那一邊」時，補一句提醒：
/// 平均等待是「已通過的車＋還在場上與入口排隊的車（算到現在）」的平均，少等但處理的車也少，只看平均等待會誤判。
/// 少等的一邊通過的車也比較多時不提醒（那是真的比較好）。數字照實填。
pub fn passed_note(name_a: &str, name_b: &str, a: (u32, f64), b: (u32, f64)) -> Option<String> {
    let ((a_passed, a_delay), (b_passed, b_delay)) = (a, b);
    let (win_passed, other_passed) = if a_delay < b_delay {
        (a_passed, b_passed)
    } else {
        (b_passed, a_passed)
    };
    if f64::from(win_passed) >= f64::from(other_passed) * 0.8 {
        return None;
    }
    Some(format!(
        "注意兩邊已通過的車數差很多（{name_a} {a_passed} 輛、{name_b} {b_passed} 輛），平均等待要連通過輛數一起看。"
    ))
}

/// 支道（次要道路）的車幾乎過不去時補一句白話：過飽和下幹道車流不間斷、支道找不到空檔，不是模型當掉。
/// 條件：支道進來的車已有 20 輛以上，而且通過的不到進來的四分之一（照實數字，沒有調過的門檻）。
/// `t_s` 是模擬時間，換算成「一小時只過了 N 輛」。
pub fn minor_starved_note(name: &str, passed: u32, entered: u32, t_s: f64) -> Option<String> {
    if t_s < MIN_T_S || entered < 20 || f64::from(passed) * 4.0 >= f64::from(entered) {
        return None;
    }
    let per_hour = f64::from(passed) * 3600.0 / t_s;
    Some(format!(
        "{name}：支道的車幾乎過不去：一小時只過了 {per_hour:.0} 輛（支道進來 {entered} 輛、只通過 {passed} 輛）。幹道車流不間斷、支道找不到空檔，這是車太多的結果，不是畫面卡住。"
    ))
}

/// 差距句：`flat` 表示資料夠了但看不出差別。
#[derive(Debug, Clone, PartialEq)]
pub struct Gap {
    pub text: String,
    pub flat: bool,
}

/// `subject`：這一組主要看哪一類車（空字串＝全部車輛，「機車」＝只看機車，數字也要是機車的）。
pub fn gap_sentence(
    subject: &str,
    name_a: &str,
    name_b: &str,
    a: &Tally,
    b: &Tally,
    t_s: f64,
    same_flow: bool,
) -> Gap {
    let prefix = if same_flow {
        ""
    } else {
        "兩邊車流不同，數字不能直接比。"
    };
    if t_s < MIN_T_S || a.passed < MIN_PASSED || b.passed < MIN_PASSED {
        return Gap {
            text: format!("{prefix}資料還不夠，再跑一會兒才有意義。"),
            flat: false,
        };
    }
    let dd = a.delay_s - b.delay_s; // 正：A 等比較久
    let delay_diff = dd.abs() > delay_noise(a.delay_s, b.delay_s);
    let dc = i64::from(a.conflicts) - i64::from(b.conflicts); // 正：A 衝突比較多
    let conf_diff = dc.unsigned_abs() > u64::from(CONFLICT_NOISE);
    if !delay_diff && !conf_diff {
        let note = passed_note(name_a, name_b, (a.passed, a.delay_s), (b.passed, b.delay_s))
            .unwrap_or_default();
        return Gap {
            text: format!("{prefix}到目前為止{}看不出差別。{note}", about(subject)),
            flat: true,
        };
    }
    // 等得比較少的一邊
    let wait_win = if dd < 0.0 { name_a } else { name_b };
    // 衝突比較少的一邊
    let conf_win = if dc < 0 { name_a } else { name_b };
    let (wait_who, conf_who) = if subject.is_empty() {
        (String::new(), "衝突".to_string())
    } else {
        (format!("的{subject}"), format!("涉及{subject}的衝突"))
    };
    let body = match (delay_diff, conf_diff) {
        (true, true) if wait_win == conf_win => format!(
            "到目前為止，{wait_win}{wait_who}平均少等 {:.1} 秒，{conf_who}少 {} 次",
            dd.abs(),
            dc.unsigned_abs()
        ),
        (true, true) => format!(
            "到目前為止，{wait_win}{wait_who}平均少等 {:.1} 秒，但{conf_win}{conf_who}少 {} 次",
            dd.abs(),
            dc.unsigned_abs()
        ),
        (true, false) => format!(
            "到目前為止，{wait_win}{wait_who}平均少等 {:.1} 秒，{conf_who}差不多",
            dd.abs()
        ),
        (false, _) => format!(
            "到目前為止，{conf_win}{conf_who}少 {} 次，{}平均等待差不多",
            dc.unsigned_abs(),
            if subject.is_empty() {
                String::new()
            } else {
                format!("{subject}的")
            }
        ),
    };
    let note = passed_note(name_a, name_b, (a.passed, a.delay_s), (b.passed, b.delay_s))
        .unwrap_or_default();
    Gap {
        text: format!("{prefix}{body}。{note}"),
        flat: false,
    }
}

fn about(subject: &str) -> String {
    if subject.is_empty() {
        String::new()
    } else {
        format!("，{subject}的平均等待與衝突")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gs(a: &str, b: &str, x: &Tally, y: &Tally, t: f64, same: bool) -> String {
        gap_sentence("", a, b, x, y, t, same).text
    }

    #[test]
    fn 機車那一組的句子與平手原因() {
        let m = |p, d, c| Tally {
            passed: p,
            delay_s: d,
            conflicts: c,
        };
        let g = gap_sentence(
            "機車",
            "兩段式",
            "直接左轉",
            &m(60, 12.4, 1),
            &m(60, 12.0, 1),
            300.0,
            true,
        );
        assert!(
            g.flat && g.text.contains("機車的平均等待與衝突"),
            "{}",
            g.text
        );
        let g = gap_sentence(
            "機車",
            "兩段式",
            "直接左轉",
            &m(60, 20.0, 4),
            &m(60, 12.0, 0),
            300.0,
            true,
        );
        assert!(!g.flat);
        assert!(
            g.text.contains("直接左轉的機車平均少等 8.0 秒")
                && g.text.contains("涉及機車的衝突少 4 次"),
            "{}",
            g.text
        );
    }

    #[test]
    fn 通過輛數差很多時提醒要連輛數一起看() {
        let g = gap_sentence(
            "",
            "號誌",
            "圓環",
            &t(221, 200.0, 0),
            &t(339, 60.0, 0),
            800.0,
            true,
        );
        // 少等的一邊通過的車也比較多（真的比較好）：不提醒
        assert!(
            g.text.contains("圓環平均少等") && !g.text.contains("注意"),
            "{}",
            g.text
        );
        // 少等的一邊通過的車少很多：提醒
        let g = gap_sentence(
            "",
            "甲",
            "乙",
            &t(221, 60.0, 0),
            &t(339, 200.0, 0),
            800.0,
            true,
        );
        assert!(
            g.text.contains("甲平均少等") && g.text.contains("甲 221 輛、乙 339 輛"),
            "{}",
            g.text
        );
        let g = gap_sentence(
            "",
            "甲",
            "乙",
            &t(300, 30.0, 0),
            &t(310, 20.0, 0),
            800.0,
            true,
        );
        assert!(!g.text.contains("注意"), "{}", g.text);
    }

    fn t(passed: u32, delay_s: f64, conflicts: u32) -> Tally {
        Tally {
            passed,
            delay_s,
            conflicts,
        }
    }

    #[test]
    fn 資料不足() {
        let s = gs("甲", "乙", &t(5, 3.0, 0), &t(40, 9.0, 0), 200.0, true);
        assert!(s.contains("資料還不夠"), "{s}");
        let s = gs("甲", "乙", &t(50, 3.0, 0), &t(40, 9.0, 0), 30.0, true);
        assert!(s.contains("資料還不夠"), "{s}");
    }

    #[test]
    fn 平手在雜訊內() {
        let s = gs("甲", "乙", &t(60, 10.0, 3), &t(58, 10.4, 4), 300.0, true);
        assert!(s.contains("看不出差別"), "{s}");
    }

    #[test]
    fn 甲比較好() {
        let s = gs(
            "專用道",
            "共用",
            &t(60, 8.0, 1),
            &t(58, 14.2, 4),
            300.0,
            true,
        );
        assert_eq!(s, "到目前為止，專用道平均少等 6.2 秒，衝突少 3 次。");
    }

    #[test]
    fn 乙比較好要照實寫反向() {
        let s = gs(
            "專用道",
            "共用",
            &t(60, 14.2, 4),
            &t(58, 8.0, 1),
            300.0,
            true,
        );
        assert_eq!(s, "到目前為止，共用平均少等 6.2 秒，衝突少 3 次。");
    }

    #[test]
    fn 各有勝負() {
        let s = gs("甲", "乙", &t(60, 8.0, 6), &t(58, 14.0, 1), 300.0, true);
        assert!(s.contains("甲平均少等 6.0 秒，但乙衝突少 5 次"), "{s}");
    }

    #[test]
    fn 只有一項有差() {
        let s = gs("甲", "乙", &t(60, 8.0, 2), &t(58, 14.0, 2), 300.0, true);
        assert!(s.contains("衝突差不多"), "{s}");
        let s = gs("甲", "乙", &t(60, 10.0, 0), &t(58, 10.2, 5), 300.0, true);
        assert!(s.contains("乙") || s.contains("甲衝突少 5 次"), "{s}");
        assert!(s.contains("平均等待差不多"), "{s}");
    }

    #[test]
    fn 兩邊車流不同要先講() {
        let s = gs("甲", "乙", &t(60, 8.0, 1), &t(58, 14.2, 4), 300.0, false);
        assert!(s.starts_with("兩邊車流不同，數字不能直接比。"), "{s}");
        let s = gs("甲", "乙", &t(1, 8.0, 1), &t(58, 14.2, 4), 300.0, false);
        assert!(s.starts_with("兩邊車流不同"), "{s}");
    }

    #[test]
    fn 支道幾乎過不去時說白話並換算成一小時() {
        let n = minor_starved_note("支道停車再開", 3, 60, 600.0).unwrap();
        assert!(n.contains("支道的車幾乎過不去：一小時只過了 18 輛"), "{n}");
        assert!(n.contains("不是畫面卡住"), "{n}");
    }

    #[test]
    fn 支道還過得去或資料不夠時不提醒() {
        assert!(minor_starved_note("x", 20, 60, 600.0).is_none());
        assert!(minor_starved_note("x", 0, 10, 600.0).is_none());
        assert!(minor_starved_note("x", 0, 60, 30.0).is_none());
    }
}
