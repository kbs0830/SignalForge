//! 「智慧號誌：固定配時 對 智慧配時」：畫面上的目前差距句（路口與車流在 `signalforge_shared::lab::timing`，說明見 docs/LAB-MODEL.md §16）。
//!
//! 兩邊是同一個不對稱路口（幹道 5 車道、車多；支道 3 車道、車少）、同一組車流、都是保護式左轉（左轉有自己的綠燈）；
//! 只差配時：固定配時（Webster 依車流算好的綠燈秒數，沒車也照放），或感應式（含可被跳過、可延長的左轉時相）。

use super::conclusion::f1;
use super::gap::{Gap, MIN_PASSED, MIN_T_S};
use super::runtime::SideLive;

/// 畫面上的「目前差距」句：全部車輛的平均等待、左轉車的平均等待（兩邊各一）、感應式左轉時相被跳過／省下的綠燈。
/// 數字都是這次模擬到現在的實際計數；沒有差別就說沒有差別。
pub fn live_sentence(name_a: &str, name_b: &str, a: &SideLive, b: &SideLive, t_s: f64) -> Gap {
    if t_s < MIN_T_S || a.passed < MIN_PASSED || b.passed < MIN_PASSED {
        return Gap {
            text: "資料還不夠，再跑一會兒才有意義。".to_string(),
            flat: false,
        };
    }
    let verdict = |x: f64, y: f64, what: &str| {
        let d = x - y; // 正：A 等比較久
        if d.abs() <= (x.max(y) * 0.08).max(1.0) {
            format!(
                "{what}差不多（{name_a} {} 秒、{name_b} {} 秒）",
                f1(x),
                f1(y)
            )
        } else {
            let win = if d < 0.0 { name_a } else { name_b };
            format!("{what}{win}少等 {} 秒", f1(d.abs()))
        }
    };
    let all = verdict(a.delay_s, b.delay_s, "全部車輛平均等待：");
    let left = verdict(a.left_delay_s, b.left_delay_s, "左轉車平均等待：");
    let skip = if b.left_skips == 0 && b.left_saved_s < 1.0 && b.left_extra_s < 1.0 {
        format!("{name_b}的左轉時相到目前沒有被跳過、也沒有縮短或延長")
    } else {
        format!(
            "{name_b}的左轉時相被跳過 {} 次、縮短省下 {} 秒、延長多給 {} 秒",
            b.left_skips,
            f1(b.left_saved_s),
            f1(b.left_extra_s)
        )
    };
    let flat = (a.delay_s - b.delay_s).abs() <= (a.delay_s.max(b.delay_s) * 0.08).max(1.0);
    let note =
        super::gap::passed_note(name_a, name_b, (a.passed, a.delay_s), (b.passed, b.delay_s))
            .unwrap_or_default();
    Gap {
        text: format!("到目前為止，{all}；{left}；{skip}。{note}"),
        flat,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn live(passed: u32, d: f64, left: f64, skips: u32, saved: f64, extra: f64) -> SideLive {
        SideLive {
            passed,
            delay_s: d,
            left_delay_s: left,
            left_skips: skips,
            left_saved_s: saved,
            left_extra_s: extra,
            ..SideLive::default()
        }
    }

    #[test]
    fn 資料不夠不下結論() {
        let g = live_sentence(
            "固定",
            "感應",
            &live(5, 30.0, 40.0, 0, 0.0, 0.0),
            &live(5, 30.0, 40.0, 0, 0.0, 0.0),
            100.0,
        );
        assert!(g.text.contains("資料還不夠"));
    }

    #[test]
    fn 句子數字照實填() {
        let a = live(300, 30.0, 68.0, 0, 0.0, 0.0);
        let b = live(300, 36.0, 52.0, 4, 31.0, 58.0);
        let g = live_sentence("固定", "感應", &a, &b, 300.0);
        assert!(
            g.text.contains("全部車輛平均等待：固定少等 6.0 秒"),
            "{}",
            g.text
        );
        assert!(
            g.text.contains("左轉車平均等待：感應少等 16.0 秒"),
            "{}",
            g.text
        );
        assert!(g.text.contains("被跳過 4 次"), "{}", g.text);
        assert!(
            g.text.contains("省下 31.0 秒") && g.text.contains("多給 58.0 秒"),
            "{}",
            g.text
        );
        assert!(!g.flat);
    }

    #[test]
    fn 沒有差別就說沒有差別() {
        let a = live(300, 30.0, 50.0, 0, 0.0, 0.0);
        let b = live(300, 30.5, 50.5, 0, 0.0, 0.0);
        let g = live_sentence("固定", "感應", &a, &b, 300.0);
        assert!(
            g.text.contains("差不多") && g.text.contains("沒有被跳過"),
            "{}",
            g.text
        );
        assert!(g.flat);
    }
}
