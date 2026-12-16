//! 比較圖：一個子組一張 SVG，每個情境一列。
//!
//! 每列四條橫條：延滯（粗條＋誤差線，範圍是各個種子的平均延滯最小到最大）、衝突、危險空檔、闖紅燈。
//! 四個指標各自用自己的比例尺，長度只能在同一種指標內比較。
//! 直接組字串（不用 Leptos 的 view）：純函式，好測試，也不拖慢首頁。

use signalforge_shared::lab::ScenarioResult;

use super::job::delay_range;

const W: f64 = 440.0;
const LEFT: f64 = 8.0;
/// 條的最長長度。
const BAR_MAX: f64 = 190.0;
const ROW_H: f64 = 90.0;
/// 有機車或自行車的列多出來的高度：三條分車種延滯＋一行分車種衝突。
const KIND_H: f64 = 80.0;
const TOP: f64 = 6.0;

const C_DELAY: &str = "#114b9b";
const C_CONF: &str = "#b45309";
const C_RISKY: &str = "#6d4aa8";
const C_RED: &str = "#c4161c";
/// 分車種延滯條的顏色：與動畫的車種色相一致（汽車藍、機車紫、自行車綠）。
const C_CAR: &str = "#56708f";
const C_MOTO: &str = "#c8651b";
const C_BIKE: &str = "#138f8a";

pub fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn scale(max: f64) -> f64 {
    if max > 0.0 { BAR_MAX / max } else { 0.0 }
}

/// 這一列有沒有機車或自行車（有的話多畫分車種的延滯與衝突）。
pub fn has_light(r: &ScenarioResult) -> bool {
    r.mean.n_moto > 0.0 || r.mean.n_bike > 0.0
}

fn row_height(r: &ScenarioResult) -> f64 {
    ROW_H + if has_light(r) { KIND_H } else { 0.0 }
}

pub fn figure_height(rows: &[&ScenarioResult]) -> f64 {
    TOP * 2.0 + rows.iter().map(|r| row_height(r)).sum::<f64>()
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
    let h = figure_height(&rows);
    // 分車種延滯共用同一個比例尺（含汽車、機車、自行車的最大值）
    let max_kind = rows
        .iter()
        .flat_map(|r| [r.mean.delay_car_s, r.mean.delay_moto_s, r.mean.delay_bike_s])
        .fold(0.0, f64::max);
    let kk = scale(max_kind);
    let mut y_top = TOP;
    let mut s = format!(
        "<svg viewBox=\"0 0 {W} {h}\" width=\"100%\" xmlns=\"http://www.w3.org/2000/svg\" role=\"img\" aria-label=\"{}\" style=\"display:block;max-width:560px;margin:0 auto\" font-family=\"'Segoe UI','Microsoft JhengHei','PingFang TC',system-ui,sans-serif\">",
        esc(title)
    );
    for (i, r) in rows.iter().enumerate() {
        let y0 = y_top;
        y_top += row_height(r);
        let (lo, hi) = delay_range(r);
        let m = &r.mean;
        // 底線
        if i > 0 {
            s.push_str(&format!(
                "<line x1=\"{LEFT}\" y1=\"{y:.1}\" x2=\"{x2}\" y2=\"{y:.1}\" stroke=\"#c9cdc8\" stroke-width=\"1\"/>",
                y = y0 - 1.0,
                x2 = W - LEFT
            ));
        }
        s.push_str(&format!(
            "<text x=\"{LEFT}\" y=\"{:.1}\" font-size=\"14\" font-weight=\"700\" fill=\"#24272b\">{}</text>",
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
                "<g stroke=\"#24272b\" stroke-width=\"1.4\"><line x1=\"{x_lo:.1}\" y1=\"{ym:.1}\" x2=\"{x_hi:.1}\" y2=\"{ym:.1}\"/><line x1=\"{x_lo:.1}\" y1=\"{:.1}\" x2=\"{x_lo:.1}\" y2=\"{:.1}\"/><line x1=\"{x_hi:.1}\" y1=\"{:.1}\" x2=\"{x_hi:.1}\" y2=\"{:.1}\"/></g>",
                ym - 4.0,
                ym + 4.0,
                ym - 4.0,
                ym + 4.0
            ));
        }
        let tx = x_hi.max(LEFT + bw) + 6.0;
        s.push_str(&format!(
            "<text x=\"{tx:.1}\" y=\"{:.1}\" font-size=\"13\" fill=\"#24272b\">延滯 {:.1} 秒（{:.1}–{:.1}）</text>",
            by + 11.0,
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
            let y = y0 + 38.0 + 16.0 * k as f64;
            let w = (val * ks).max(0.0);
            s.push_str(&format!(
                "<rect x=\"{LEFT}\" y=\"{y:.1}\" width=\"{w:.1}\" height=\"7\" rx=\"1.5\" fill=\"{color}\"/><text x=\"{:.1}\" y=\"{:.1}\" font-size=\"13\" fill=\"#5a6068\">{name} {val:.dec$}</text>",
                LEFT + w + 6.0,
                y + 6.5
            ));
        }
        if has_light(r) {
            // 分車種：延滯（三條）與衝突（一行）
            let base = y0 + ROW_H - 2.0;
            for (k, (n, delay, color, name)) in [
                (m.n_car, m.delay_car_s, C_CAR, "汽車"),
                (m.n_moto, m.delay_moto_s, C_MOTO, "機車"),
                (m.n_bike, m.delay_bike_s, C_BIKE, "自行車"),
            ]
            .into_iter()
            .enumerate()
            {
                let y = base + 16.0 * k as f64;
                if n > 0.0 {
                    let w = (delay * kk).max(0.0);
                    s.push_str(&format!(
                        "<rect x=\"{LEFT}\" y=\"{y:.1}\" width=\"{w:.1}\" height=\"7\" rx=\"1.5\" fill=\"{color}\"/><text x=\"{:.1}\" y=\"{:.1}\" font-size=\"13\" fill=\"#5a6068\">{name}延滯 {delay:.1} 秒（{n:.0} 輛）</text>",
                        LEFT + w + 6.0,
                        y + 6.5
                    ));
                } else {
                    s.push_str(&format!(
                        "<text x=\"{LEFT}\" y=\"{:.1}\" font-size=\"13\" fill=\"#5a6068\">{name}：這個情境沒有</text>",
                        y + 6.5
                    ));
                }
            }
            s.push_str(&format!(
                "<text x=\"{LEFT}\" y=\"{:.1}\" font-size=\"13\" fill=\"#5a6068\">衝突分車種：汽車間 {:.1}／涉機車 {:.1}／涉自行車 {:.1}</text>",
                base + 62.0,
                m.conflicts_car,
                m.conflicts_moto,
                m.conflicts_bike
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

    #[test]
    fn 有機車自行車的列多畫分車種() {
        use signalforge_shared::lab::compare::preset_group_a;
        let sc: Vec<_> = preset_group_a()
            .into_iter()
            .filter(|s| {
                s.name == "a_moto_none" || s.name == "a_bike_protected" || s.name == "a_shared"
            })
            .collect();
        let mut job = Job::new(sc, &[1], 60.0);
        let mut rs = Vec::new();
        while !job.is_done() {
            rs.extend(job.advance(5000));
        }
        let refs: Vec<&ScenarioResult> = rs.iter().collect();
        let svg = figure_svg("測試", &refs);
        assert!(
            svg.contains("機車延滯") && svg.contains("自行車延滯") && svg.contains("衝突分車種")
        );
        assert!(svg.contains("機車：這個情境沒有") || svg.contains("自行車：這個情境沒有"));
        // 兩列有輕型車（各多 KIND_H），一列沒有
        let want = TOP * 2.0 + 3.0 * ROW_H + 2.0 * KIND_H;
        assert!((figure_height(&refs) - want).abs() < 1e-9);
        assert!(!svg.contains("NaN"));
    }
}
