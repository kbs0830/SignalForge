//! 比較圖：一個子組一張 SVG，每個情境一列。
//!
//! 每列四條橫條：延滯（粗條＋誤差線，範圍是各個種子的平均延滯最小到最大）、衝突、危險空檔、闖紅燈。
//! 四個指標各自用自己的比例尺，長度只能在同一種指標內比較。
//! 直接組字串（不用 Leptos 的 view）：純函式，好測試，也不拖慢首頁。

use signalforge_shared::lab::ScenarioResult;

use super::job::delay_range;

const W: f64 = 360.0;
const LEFT: f64 = 8.0;
/// 條的最長長度。
const BAR_MAX: f64 = 190.0;
const ROW_H: f64 = 74.0;
const TOP: f64 = 6.0;

const C_DELAY: &str = "#38bdf8";
const C_CONF: &str = "#fbbf24";
const C_RISKY: &str = "#a78bfa";
const C_RED: &str = "#ff4d4f";

pub fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn scale(max: f64) -> f64 {
    if max > 0.0 { BAR_MAX / max } else { 0.0 }
}

pub fn figure_height(rows: usize) -> f64 {
    TOP * 2.0 + ROW_H * rows as f64
}

/// 畫一張圖。`title` 給螢幕閱讀器。沒有資料回傳空字串。
pub fn figure_svg(title: &str, rows: &[&ScenarioResult]) -> String {
    let rows: Vec<&ScenarioResult> = rows
        .iter()
        .copied()
        .filter(|r| r.error.is_none() && !r.runs.is_empty())
        .collect();
    if rows.is_empty() {
        return String::new();
    }
    let max_delay = rows
        .iter()
        .map(|r| delay_range(r).1.max(r.mean.mean_delay_s))
        .fold(0.0, f64::max);
    let max_of = |f: fn(&ScenarioResult) -> f64| rows.iter().map(|r| f(r)).fold(0.0, f64::max);
    let (kd, kc, kr, kz) = (
        scale(max_delay),
        scale(max_of(|r| r.mean.conflicts)),
        scale(max_of(|r| r.mean.risky_gaps)),
        scale(max_of(|r| r.mean.red_entries)),
    );
    let h = figure_height(rows.len());
    let mut s = format!(
        "<svg viewBox=\"0 0 {W} {h}\" width=\"100%\" xmlns=\"http://www.w3.org/2000/svg\" role=\"img\" aria-label=\"{}\" style=\"display:block;max-width:560px;margin:0 auto\" font-family=\"'Segoe UI','Microsoft JhengHei','PingFang TC',system-ui,sans-serif\">",
        esc(title)
    );
    for (i, r) in rows.iter().enumerate() {
        let y0 = TOP + ROW_H * i as f64;
        let (lo, hi) = delay_range(r);
        let m = &r.mean;
        // 底線
        if i > 0 {
            s.push_str(&format!(
                "<line x1=\"{LEFT}\" y1=\"{y:.1}\" x2=\"{x2}\" y2=\"{y:.1}\" stroke=\"#1f2933\" stroke-width=\"1\"/>",
                y = y0 - 1.0,
                x2 = W - LEFT
            ));
        }
        s.push_str(&format!(
            "<text x=\"{LEFT}\" y=\"{:.1}\" font-size=\"12\" fill=\"#e2e8f0\">{}</text>",
            y0 + 13.0,
            esc(&r.label)
        ));
        // 延滯
        let by = y0 + 20.0;
        let bw = (m.mean_delay_s * kd).max(0.0);
        s.push_str(&format!(
            "<rect x=\"{LEFT}\" y=\"{by:.1}\" width=\"{bw:.1}\" height=\"13\" rx=\"2\" fill=\"{C_DELAY}\"/>"
        ));
        let (x_lo, x_hi) = (LEFT + lo * kd, LEFT + hi * kd);
        let ym = by + 6.5;
        if hi > lo {
            s.push_str(&format!(
                "<g stroke=\"#f1f5f9\" stroke-width=\"1.4\"><line x1=\"{x_lo:.1}\" y1=\"{ym:.1}\" x2=\"{x_hi:.1}\" y2=\"{ym:.1}\"/><line x1=\"{x_lo:.1}\" y1=\"{:.1}\" x2=\"{x_lo:.1}\" y2=\"{:.1}\"/><line x1=\"{x_hi:.1}\" y1=\"{:.1}\" x2=\"{x_hi:.1}\" y2=\"{:.1}\"/></g>",
                ym - 4.0,
                ym + 4.0,
                ym - 4.0,
                ym + 4.0
            ));
        }
        let tx = x_hi.max(LEFT + bw) + 6.0;
        s.push_str(&format!(
            "<text x=\"{tx:.1}\" y=\"{:.1}\" font-size=\"11\" fill=\"#e2e8f0\">延滯 {:.1} 秒（{:.1}–{:.1}）</text>",
            by + 10.5,
            m.mean_delay_s,
            lo,
            hi
        ));
        // 其餘三條
        for (k, (val, ks, color, name, dec)) in [
            (m.conflicts, kc, C_CONF, "衝突", 1),
            (m.risky_gaps, kr, C_RISKY, "危險空檔", 1),
            (m.red_entries, kz, C_RED, "闖紅燈", 1),
        ]
        .into_iter()
        .enumerate()
        {
            let y = y0 + 38.0 + 11.0 * k as f64;
            let w = (val * ks).max(0.0);
            s.push_str(&format!(
                "<rect x=\"{LEFT}\" y=\"{y:.1}\" width=\"{w:.1}\" height=\"7\" rx=\"1.5\" fill=\"{color}\"/><text x=\"{:.1}\" y=\"{:.1}\" font-size=\"10\" fill=\"#cbd5e1\">{name} {val:.dec$}</text>",
                LEFT + w + 6.0,
                y + 6.5
            ));
        }
    }
    s.push_str("</svg>");
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lab::job::Job;
    use signalforge_shared::lab::compare::preset_group_a;

    fn rows() -> Vec<ScenarioResult> {
        let mut job = Job::new(
            preset_group_a().into_iter().take(3).collect(),
            &[1, 2],
            60.0,
        );
        let mut out = Vec::new();
        while !job.is_done() {
            out.extend(job.advance(5000));
        }
        out
    }

    #[test]
    fn 圖的結構() {
        let rs = rows();
        let refs: Vec<&ScenarioResult> = rs.iter().collect();
        let svg = figure_svg("測試", &refs);
        assert!(svg.starts_with("<svg") && svg.ends_with("</svg>"));
        assert!(svg.contains("共用車道（無左轉專用道）"));
        assert!(
            svg.contains("延滯")
                && svg.contains("衝突")
                && svg.contains("危險空檔")
                && svg.contains("闖紅燈")
        );
        // 每列 4 條
        assert_eq!(svg.matches("<rect").count(), 4 * rs.len());
        // 不產生 NaN 或無限大
        assert!(!svg.contains("NaN") && !svg.contains("inf"));
    }

    #[test]
    fn 沒資料不畫() {
        assert_eq!(figure_svg("x", &[]), "");
    }

    #[test]
    fn 跳脫特殊字元() {
        assert_eq!(esc("a<b>&\"c"), "a&lt;b&gt;&amp;&quot;c");
    }

    #[test]
    fn 比例尺不被零除() {
        assert_eq!(scale(0.0), 0.0);
        assert!((scale(10.0) * 10.0 - BAR_MAX).abs() < 1e-9);
    }
}
