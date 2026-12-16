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

pub fn gap_sentence(
    name_a: &str,
    name_b: &str,
    a: &Tally,
    b: &Tally,
    t_s: f64,
    same_flow: bool,
) -> String {
    let prefix = if same_flow {
        ""
    } else {
        "兩邊車流不同，數字不能直接比。"
    };
    if t_s < MIN_T_S || a.passed < MIN_PASSED || b.passed < MIN_PASSED {
        return format!("{prefix}資料還不夠，再跑一會兒才有意義。");
    }
    let dd = a.delay_s - b.delay_s; // 正：A 等比較久
    let delay_diff = dd.abs() > delay_noise(a.delay_s, b.delay_s);
    let dc = i64::from(a.conflicts) - i64::from(b.conflicts); // 正：A 衝突比較多
    let conf_diff = dc.unsigned_abs() > u64::from(CONFLICT_NOISE);
    if !delay_diff && !conf_diff {
        return format!("{prefix}到目前為止看不出差別。");
    }
    // 等得比較少的一邊
    let wait_win = if dd < 0.0 { name_a } else { name_b };
    // 衝突比較少的一邊
    let conf_win = if dc < 0 { name_a } else { name_b };
    let body = match (delay_diff, conf_diff) {
        (true, true) if wait_win == conf_win => format!(
            "到目前為止，{wait_win}平均少等 {:.1} 秒，衝突少 {} 次",
            dd.abs(),
            dc.unsigned_abs()
        ),
        (true, true) => format!(
            "到目前為止，{wait_win}平均少等 {:.1} 秒，但{conf_win}衝突少 {} 次",
            dd.abs(),
            dc.unsigned_abs()
        ),
        (true, false) => format!(
            "到目前為止，{wait_win}平均少等 {:.1} 秒，衝突差不多",
            dd.abs()
        ),
        (false, _) => format!(
            "到目前為止，{conf_win}衝突少 {} 次，平均等待差不多",
            dc.unsigned_abs()
        ),
    };
    format!("{prefix}{body}。")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(passed: u32, delay_s: f64, conflicts: u32) -> Tally {
        Tally {
            passed,
            delay_s,
            conflicts,
        }
    }

    #[test]
    fn 資料不足() {
        let s = gap_sentence("甲", "乙", &t(5, 3.0, 0), &t(40, 9.0, 0), 200.0, true);
        assert!(s.contains("資料還不夠"), "{s}");
        let s = gap_sentence("甲", "乙", &t(50, 3.0, 0), &t(40, 9.0, 0), 30.0, true);
        assert!(s.contains("資料還不夠"), "{s}");
    }

    #[test]
    fn 平手在雜訊內() {
        let s = gap_sentence("甲", "乙", &t(60, 10.0, 3), &t(58, 10.4, 4), 300.0, true);
        assert!(s.contains("看不出差別"), "{s}");
    }

    #[test]
    fn 甲比較好() {
        let s = gap_sentence(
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
        let s = gap_sentence(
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
        let s = gap_sentence("甲", "乙", &t(60, 8.0, 6), &t(58, 14.0, 1), 300.0, true);
        assert!(s.contains("甲平均少等 6.0 秒，但乙衝突少 5 次"), "{s}");
    }

    #[test]
    fn 只有一項有差() {
        let s = gap_sentence("甲", "乙", &t(60, 8.0, 2), &t(58, 14.0, 2), 300.0, true);
        assert!(s.contains("衝突差不多"), "{s}");
        let s = gap_sentence("甲", "乙", &t(60, 10.0, 0), &t(58, 10.2, 5), 300.0, true);
        assert!(s.contains("乙") || s.contains("甲衝突少 5 次"), "{s}");
        assert!(s.contains("平均等待差不多"), "{s}");
    }

    #[test]
    fn 兩邊車流不同要先講() {
        let s = gap_sentence("甲", "乙", &t(60, 8.0, 1), &t(58, 14.2, 4), 300.0, false);
        assert!(s.starts_with("兩邊車流不同，數字不能直接比。"), "{s}");
        let s = gap_sentence("甲", "乙", &t(1, 8.0, 1), &t(58, 14.2, 4), 300.0, false);
        assert!(s.starts_with("兩邊車流不同"), "{s}");
    }
}
