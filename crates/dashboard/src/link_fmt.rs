//! 裝置段連線實測資訊的格式化純函式：微秒轉毫秒、CBOR 比 JSON 省幾 %、指紋截短。
//!
//! 這裡不碰瀏覽器 API，方便在主機上寫單元測試。

/// CoAP 往返時間（微秒）轉成顯示字串：小於 10 ms 顯示一位小數，其餘取整數；`None` 顯示「—」。
pub fn fmt_rtt(rtt_us: Option<u32>) -> String {
    match rtt_us {
        None => "—".to_string(),
        Some(us) => {
            let ms = f64::from(us) / 1000.0;
            if ms < 10.0 {
                format!("{ms:.1} ms")
            } else {
                format!("{ms:.0} ms")
            }
        }
    }
}

/// CBOR 比 JSON 省下的百分比（四捨五入到整數）。JSON 為 0 時回傳 `None`；
/// CBOR 比 JSON 大時為負值，照實顯示。
pub fn saved_percent(cbor: u32, json: u32) -> Option<i32> {
    if json == 0 {
        return None;
    }
    let pct = (f64::from(json) - f64::from(cbor)) / f64::from(json) * 100.0;
    Some(pct.round() as i32)
}

/// 「CBOR B 對 JSON B（省 N%）」；JSON 為 0 時不顯示百分比。
pub fn fmt_size_compare(cbor: u32, json: u32) -> String {
    match saved_percent(cbor, json) {
        Some(p) if p >= 0 => format!("{cbor} B（CBOR）對 {json} B（JSON），省 {p}%"),
        Some(p) => format!("{cbor} B（CBOR）對 {json} B（JSON），多 {}%", -p),
        None => format!("{cbor} B（CBOR）對 {json} B（JSON）"),
    }
}

/// 指紋只顯示前 16 個字元加「…」；不到 16 個字元就原樣顯示。
pub fn short_fingerprint(fp: &str) -> String {
    const KEEP: usize = 16;
    if fp.is_empty() {
        // 對外的 health 不帶指紋（只在本機與後台顯示），雙方仍有互相釘選憑證。
        "已驗證（後台可看）".to_string()
    } else if fp.chars().count() <= KEEP {
        fp.to_string()
    } else {
        let head: String = fp.chars().take(KEEP).collect();
        format!("{head}…")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 往返時間換算() {
        assert_eq!(fmt_rtt(None), "—");
        assert_eq!(fmt_rtt(Some(0)), "0.0 ms");
        assert_eq!(fmt_rtt(Some(1234)), "1.2 ms");
        assert_eq!(fmt_rtt(Some(9949)), "9.9 ms");
        assert_eq!(fmt_rtt(Some(10_000)), "10 ms");
        assert_eq!(fmt_rtt(Some(42_600)), "43 ms");
    }

    #[test]
    fn 省幾個百分比() {
        assert_eq!(saved_percent(60, 100), Some(40));
        assert_eq!(saved_percent(100, 100), Some(0));
        assert_eq!(saved_percent(1, 3), Some(67));
        assert_eq!(saved_percent(120, 100), Some(-20));
        assert_eq!(saved_percent(10, 0), None);
    }

    #[test]
    fn 大小比較字串() {
        assert_eq!(
            fmt_size_compare(60, 100),
            "60 B（CBOR）對 100 B（JSON），省 40%"
        );
        assert_eq!(fmt_size_compare(10, 0), "10 B（CBOR）對 0 B（JSON）");
        assert_eq!(
            fmt_size_compare(120, 100),
            "120 B（CBOR）對 100 B（JSON），多 20%"
        );
    }

    #[test]
    fn 指紋截短() {
        let fp = "0123456789abcdef0123456789abcdef";
        assert_eq!(short_fingerprint(fp), "0123456789abcdef…");
        assert_eq!(short_fingerprint("abcd"), "abcd");
        assert_eq!(short_fingerprint("0123456789abcdef"), "0123456789abcdef");
        assert_eq!(short_fingerprint(""), "已驗證（後台可看）");
    }
}
