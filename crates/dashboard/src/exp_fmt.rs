//! 對照實驗的純函式：百分比變化、數字格式化、長條比例尺、直方圖對齊。
//!
//! 這裡不碰瀏覽器 API，方便在主機上寫單元測試。所有數字都來自後端實測的 `ExperimentSummary`，
//! 這個檔案只做換算與排版，不產生任何數據。

use signalforge_shared::api::{
    ExperimentSummary, ExportFormat, ExportTable, HistogramBin, ModeMetrics, WAIT_HISTOGRAM_BIN_S,
};

/// 指標是越小越好還是越大越好。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Better {
    Lower,
    Higher,
}

/// 智慧相對固定的結果：照數字如實分類，不挑好的講。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trend {
    Improved,
    Worse,
    Same,
}

impl Trend {
    pub const fn label(self) -> &'static str {
        match self {
            Trend::Improved => "改善",
            Trend::Worse => "變差",
            Trend::Same => "持平",
        }
    }
}

/// 智慧相對固定的變化百分比：`(智慧 − 固定) ÷ 固定 × 100`。
/// 任一邊沒有值、固定為 0 或不是有限數時回傳 `None`。
pub fn pct_change(fixed: Option<f64>, smart: Option<f64>) -> Option<f64> {
    let (f, s) = (fixed?, smart?);
    if !f.is_finite() || !s.is_finite() || f == 0.0 {
        return None;
    }
    Some((s - f) / f.abs() * 100.0)
}

/// 顯示成一位小數都是 0 的變化視為持平；其餘依「越小／越大越好」判斷方向。
pub fn trend(pct: f64, better: Better) -> Trend {
    if pct.abs() < 0.05 {
        return Trend::Same;
    }
    match (better, pct < 0.0) {
        (Better::Lower, true) | (Better::Higher, false) => Trend::Improved,
        (Better::Lower, false) | (Better::Higher, true) => Trend::Worse,
    }
}

/// 變化百分比的顯示字串：負號用「−」，正號明確寫「+」；絕對值 10 以上取整數，否則一位小數。
pub fn fmt_pct(pct: Option<f64>) -> String {
    let Some(p) = pct.filter(|p| p.is_finite()) else {
        return "—".to_string();
    };
    if p.abs() < 0.05 {
        return "0%".to_string();
    }
    let body = if p.abs() >= 10.0 {
        format!("{:.0}", p.abs())
    } else {
        format!("{:.1}", p.abs())
    };
    if p < 0.0 {
        format!("−{body}%")
    } else {
        format!("+{body}%")
    }
}

/// 整數部分加千分位逗號。
fn group_digits(s: &str) -> String {
    let (neg, digits) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s),
    };
    let (int, frac) = match digits.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (digits, None),
    };
    let mut out = String::new();
    for (i, ch) in int.chars().enumerate() {
        if i > 0 && (int.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    if let Some(f) = frac {
        out.push('.');
        out.push_str(f);
    }
    if neg { format!("-{out}") } else { out }
}

pub fn fmt_int(n: u64) -> String {
    group_digits(&n.to_string())
}

/// 帶千分位與指定小數位的數字；`None` 或非有限數顯示「—」。
pub fn fmt_value(v: Option<f64>, decimals: usize) -> String {
    match v {
        Some(v) if v.is_finite() => group_digits(&format!("{v:.decimals$}")),
        _ => "—".to_string(),
    }
}

/// 毫秒：小於 10 顯示一位小數，其餘取整數並加千分位。
pub fn fmt_ms(ms: f64) -> String {
    if !ms.is_finite() || ms < 0.0 {
        "—".to_string()
    } else if ms < 10.0 {
        format!("{ms:.1} ms")
    } else {
        format!("{} ms", group_digits(&format!("{ms:.0}")))
    }
}

/// 實測加速倍率：「約 N 倍速」。10 倍以上取整數，之內一位小數。
pub fn fmt_speedup(v: f64) -> String {
    if !v.is_finite() || v <= 0.0 {
        "—".to_string()
    } else if v >= 10.0 {
        format!("約 {} 倍速", group_digits(&format!("{v:.0}")))
    } else {
        format!("約 {v:.1} 倍速")
    }
}

/// 模擬時長：600 → 「10 分鐘」，90 → 「1 分 30 秒」。
pub fn fmt_duration(s: u32) -> String {
    if s < 60 {
        format!("{s} 秒")
    } else if s.is_multiple_of(60) {
        format!("{} 分鐘", s / 60)
    } else {
        format!("{} 分 {} 秒", s / 60, s % 60)
    }
}

/// 救護車間隔；0 表示這次實驗沒有救護車。
pub fn fmt_interval(every_s: u32) -> String {
    if every_s == 0 {
        "無救護車".to_string()
    } else {
        format!("每 {every_s} 秒一台")
    }
}

// ---------------------------------------------------------------- 對照指標

/// 對照長條圖的一組指標（固定與智慧各一個值，單位相同、各自有比例尺）。
#[derive(Debug, Clone, PartialEq)]
pub struct MetricRow {
    pub label: &'static str,
    pub unit: &'static str,
    pub decimals: usize,
    pub better: Better,
    pub fixed: Option<f64>,
    pub smart: Option<f64>,
}

impl MetricRow {
    pub fn change(&self) -> Option<f64> {
        pct_change(self.fixed, self.smart)
    }

    pub fn trend(&self) -> Option<Trend> {
        self.change().map(|p| trend(p, self.better))
    }

    /// 這一組長條的比例尺上限：兩個值的較大者；都沒有值時為 0。
    pub fn scale_max(&self) -> f64 {
        group_max(self.fixed, self.smart)
    }
}

pub fn group_max(a: Option<f64>, b: Option<f64>) -> f64 {
    [a, b]
        .into_iter()
        .flatten()
        .filter(|v| v.is_finite())
        .fold(0.0, f64::max)
}

fn max_queue(m: &ModeMetrics) -> f64 {
    f64::from(m.max_queue.ns.max(m.max_queue.ew))
}

/// 要放進對照圖與差異卡的五組指標。
pub fn metric_rows(e: &ExperimentSummary) -> Vec<MetricRow> {
    let (f, s) = (&e.fixed, &e.smart);
    vec![
        MetricRow {
            label: "平均等待",
            unit: "秒",
            decimals: 1,
            better: Better::Lower,
            fixed: f.avg_wait_s,
            smart: s.avg_wait_s,
        },
        MetricRow {
            label: "p90 等待",
            unit: "秒",
            decimals: 1,
            better: Better::Lower,
            fixed: f.p90_wait_s,
            smart: s.p90_wait_s,
        },
        MetricRow {
            label: "總通過",
            unit: "輛",
            decimals: 0,
            better: Better::Higher,
            fixed: Some(f.passed as f64),
            smart: Some(s.passed as f64),
        },
        MetricRow {
            label: "兩向最大排隊",
            unit: "輛",
            decimals: 0,
            better: Better::Lower,
            fixed: Some(max_queue(f)),
            smart: Some(max_queue(s)),
        },
        MetricRow {
            label: "救護車平均通過時間",
            unit: "秒",
            decimals: 1,
            better: Better::Lower,
            fixed: f.ambulance_avg_s,
            smart: s.ambulance_avg_s,
        },
    ]
}

/// 無障礙表格用：每列「指標、固定、智慧」，包含圖上沒畫的細項。
pub fn detail_rows(e: &ExperimentSummary) -> Vec<(String, String, String)> {
    let (f, s) = (&e.fixed, &e.smart);
    let opt_s = |v: Option<f64>| match v {
        Some(_) => format!("{} 秒", fmt_value(v, 1)),
        None => "—".to_string(),
    };
    let max_s = |v: Option<u32>| match v {
        Some(x) => format!("{} 秒", fmt_int(u64::from(x))),
        None => "—".to_string(),
    };
    let cnt = |v: u64| format!("{} 輛", fmt_int(v));
    let row = |l: &str, a: String, b: String| (l.to_string(), a, b);
    vec![
        row("到達車輛", cnt(f.arrived), cnt(s.arrived)),
        row("總通過", cnt(f.passed), cnt(s.passed)),
        row(
            "結束時仍在排隊（未計入等待）",
            cnt(f.unfinished),
            cnt(s.unfinished),
        ),
        row("平均等待", opt_s(f.avg_wait_s), opt_s(s.avg_wait_s)),
        row("p50 等待", opt_s(f.p50_wait_s), opt_s(s.p50_wait_s)),
        row("p90 等待", opt_s(f.p90_wait_s), opt_s(s.p90_wait_s)),
        row("p99 等待", opt_s(f.p99_wait_s), opt_s(s.p99_wait_s)),
        row("最長等待", max_s(f.max_wait_s), max_s(s.max_wait_s)),
        row(
            "南北向最大排隊",
            cnt(u64::from(f.max_queue.ns)),
            cnt(u64::from(s.max_queue.ns)),
        ),
        row(
            "東西向最大排隊",
            cnt(u64::from(f.max_queue.ew)),
            cnt(u64::from(s.max_queue.ew)),
        ),
        row(
            "救護車（排入／已通過）",
            format!("{}／{}", f.ambulances, f.ambulances_passed),
            format!("{}／{}", s.ambulances, s.ambulances_passed),
        ),
        row(
            "救護車平均通過時間",
            opt_s(f.ambulance_avg_s),
            opt_s(s.ambulance_avg_s),
        ),
        row(
            "救護車最長通過時間",
            max_s(f.ambulance_max_s),
            max_s(s.ambulance_max_s),
        ),
    ]
}

// ---------------------------------------------------------------- 車道設定與依轉向的等待

/// 這次實驗的車道與轉向設定，一行文字。舊紀錄（單一隊伍模型）沒有這些欄位。
pub fn lane_setup_label(e: &ExperimentSummary) -> String {
    let Some(n) = e.lanes_per_approach else {
        return "舊模型（單一隊伍）".to_string();
    };
    let mut s = format!("{n} 車道／來向");
    if let (Some(l), Some(r)) = (e.turn_left, e.turn_right) {
        let straight = (1.0 - l - r).max(0.0);
        s.push_str(&format!(
            "，左 {:.0}%／直 {:.0}%／右 {:.0}%",
            l * 100.0,
            straight * 100.0,
            r * 100.0
        ));
    }
    if let Some(h) = e.left_turn_headway_s {
        s.push_str(&format!("，對向有車時左轉間隔 {h} 秒"));
    }
    s
}

/// 依轉向的平均等待：左／直／右各一列，固定與智慧各一個值。
#[derive(Debug, Clone, PartialEq)]
pub struct TurnWaitRow {
    pub label: &'static str,
    pub fixed: Option<f64>,
    pub smart: Option<f64>,
}

impl TurnWaitRow {
    pub fn change(&self) -> Option<f64> {
        pct_change(self.fixed, self.smart)
    }

    pub fn trend(&self) -> Option<Trend> {
        self.change().map(|p| trend(p, Better::Lower))
    }
}

/// 三個轉向的平均等待。兩邊都沒有任何轉向的值（舊紀錄）時回傳空，畫面就不顯示這一塊。
pub fn turn_wait_rows(e: &ExperimentSummary) -> Vec<TurnWaitRow> {
    let (f, s) = (&e.fixed.avg_wait_by_turn, &e.smart.avg_wait_by_turn);
    let rows = vec![
        TurnWaitRow {
            label: "左轉",
            fixed: f.left,
            smart: s.left,
        },
        TurnWaitRow {
            label: "直行",
            fixed: f.straight,
            smart: s.straight,
        },
        TurnWaitRow {
            label: "右轉",
            fixed: f.right,
            smart: s.right,
        },
    ];
    if rows.iter().all(|r| r.fixed.is_none() && r.smart.is_none()) {
        Vec::new()
    } else {
        rows
    }
}

// ---------------------------------------------------------------- 長條比例尺

/// 長條長度（CSS 像素）：`value ÷ max × avail`。沒有值、為 0 或 `max` 無效時為 0；
/// 有值但太短時至少畫 1.5 px，才看得到。
pub fn bar_len(value: Option<f64>, max: f64, avail: f64) -> f64 {
    const MIN_VISIBLE: f64 = 1.5;
    let Some(v) = value.filter(|v| v.is_finite() && *v > 0.0) else {
        return 0.0;
    };
    if !max.is_finite() || max <= 0.0 || avail <= 0.0 {
        return 0.0;
    }
    (v / max * avail).clamp(MIN_VISIBLE.min(avail), avail)
}

/// 不小於 `v` 的 1、2、5 倍數上限（直方圖 y 軸）；`v ≤ 1` 時為 1。
pub fn nice_ceil(v: f64) -> f64 {
    if !v.is_finite() || v <= 1.0 {
        return 1.0;
    }
    let mut scale = 1.0;
    loop {
        for m in [1.0, 2.0, 5.0] {
            let c = m * scale;
            if c >= v {
                return c;
            }
        }
        scale *= 10.0;
    }
}

/// x 軸標籤每幾格標一個，讓相鄰標籤至少隔 `min_px`。
pub fn label_every(bins: usize, plot_w: f64, min_px: f64) -> usize {
    if bins == 0 || plot_w <= 0.0 {
        return 1;
    }
    let slot = plot_w / bins as f64;
    ((min_px / slot).ceil() as usize).max(1)
}

// ---------------------------------------------------------------- 直方圖

/// 兩個模式對齊後的一格。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HistRow {
    pub from_s: u32,
    pub to_s: u32,
    pub fixed: u64,
    pub smart: u64,
}

/// 兩模式的格數可能不同（最大等待不同）：從 0 開始補齊到較長的那一邊，缺的格補 0。
pub fn align_histograms(fixed: &[HistogramBin], smart: &[HistogramBin]) -> Vec<HistRow> {
    let width = fixed
        .iter()
        .chain(smart)
        .map(|b| b.to_s.saturating_sub(b.from_s))
        .find(|w| *w > 0)
        .unwrap_or(WAIT_HISTOGRAM_BIN_S);
    let n = fixed
        .iter()
        .chain(smart)
        .map(|b| (b.from_s / width) as usize + 1)
        .max()
        .unwrap_or(0);
    let mut rows: Vec<HistRow> = (0..n as u32)
        .map(|i| HistRow {
            from_s: i * width,
            to_s: (i + 1) * width,
            fixed: 0,
            smart: 0,
        })
        .collect();
    for b in fixed {
        rows[(b.from_s / width) as usize].fixed += b.count;
    }
    for b in smart {
        rows[(b.from_s / width) as usize].smart += b.count;
    }
    rows
}

// ---------------------------------------------------------------- 下載連結

/// `/api/experiments/{id}/export?format=…&table=…`。
pub fn export_url(id: u64, format: ExportFormat, table: ExportTable) -> String {
    let f = match format {
        ExportFormat::Csv => "csv",
        ExportFormat::Parquet => "parquet",
    };
    let t = match table {
        ExportTable::Vehicles => "vehicles",
        ExportTable::Ticks => "ticks",
    };
    format!("/api/experiments/{id}/export?format={f}&table={t}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use signalforge_shared::{
        Mode, PerDir, Scenario,
        api::{ExperimentList, ExperimentTimings},
    };

    fn bin(from_s: u32, count: u64) -> HistogramBin {
        HistogramBin {
            from_s,
            to_s: from_s + 10,
            count,
        }
    }

    fn metrics(mode: Mode, avg: Option<f64>, passed: u64, amb: Option<f64>) -> ModeMetrics {
        ModeMetrics {
            mode,
            arrived: passed + 3,
            passed,
            unfinished: 3,
            avg_wait_s: avg,
            p50_wait_s: avg,
            p90_wait_s: avg.map(|a| a * 2.0),
            p99_wait_s: avg.map(|a| a * 3.0),
            max_wait_s: Some(90),
            wait_histogram: vec![bin(0, 5), bin(10, 2)],
            max_queue: PerDir::new(12, 7),
            ambulances: 5,
            ambulances_passed: 5,
            ambulance_avg_s: amb,
            ambulance_max_s: Some(30),
            avg_wait_by_turn: Default::default(),
        }
    }

    fn sample() -> ExperimentSummary {
        ExperimentSummary {
            id: 7,
            created_ms: 1_700_000_000_000,
            scenario: Scenario::PeakAsymmetric,
            seed: 42,
            duration_s: 600,
            ambulance_every_s: 120,
            fixed: metrics(Mode::Fixed, Some(40.0), 100, Some(20.0)),
            smart: metrics(Mode::Smart, Some(26.0), 110, None),
            timings: ExperimentTimings {
                simulate_ms: 12.0,
                store_ms: 30.0,
                analyze_ms: 50.0,
                speedup: 1200.0,
            },
            tick_rows: 1200,
            vehicle_rows: 400,
            duckdb_version: "v1.0".to_string(),
            lanes_per_approach: None,
            turn_left: None,
            turn_right: None,
            left_turn_headway_s: None,
        }
    }

    #[test]
    fn 百分比變化的方向與分母() {
        assert_eq!(pct_change(Some(40.0), Some(26.0)), Some(-35.0));
        assert_eq!(
            pct_change(Some(10.0), Some(11.2)).map(|p| p.round()),
            Some(12.0)
        );
        assert_eq!(pct_change(Some(0.0), Some(5.0)), None);
        assert_eq!(pct_change(None, Some(5.0)), None);
        assert_eq!(pct_change(Some(5.0), None), None);
        assert_eq!(pct_change(Some(f64::NAN), Some(5.0)), None);
        assert_eq!(pct_change(Some(5.0), Some(5.0)), Some(0.0));
    }

    #[test]
    fn 越小越好與越大越好要分清楚() {
        // 等待變少是改善、變多是變差
        assert_eq!(trend(-35.0, Better::Lower), Trend::Improved);
        assert_eq!(trend(12.0, Better::Lower), Trend::Worse);
        // 總通過變多是改善、變少是變差
        assert_eq!(trend(8.0, Better::Higher), Trend::Improved);
        assert_eq!(trend(-3.0, Better::Higher), Trend::Worse);
        assert_eq!(trend(0.0, Better::Lower), Trend::Same);
        assert_eq!(trend(0.04, Better::Higher), Trend::Same);
    }

    #[test]
    fn 百分比字串() {
        assert_eq!(fmt_pct(Some(-35.0)), "−35%");
        assert_eq!(fmt_pct(Some(12.0)), "+12%");
        assert_eq!(fmt_pct(Some(3.456)), "+3.5%");
        assert_eq!(fmt_pct(Some(-0.4)), "−0.4%");
        assert_eq!(fmt_pct(Some(0.0)), "0%");
        assert_eq!(fmt_pct(Some(0.01)), "0%");
        assert_eq!(fmt_pct(Some(-100.0)), "−100%");
        assert_eq!(fmt_pct(None), "—");
        assert_eq!(fmt_pct(Some(f64::INFINITY)), "—");
    }

    #[test]
    fn 數字格式化() {
        assert_eq!(fmt_int(0), "0");
        assert_eq!(fmt_int(999), "999");
        assert_eq!(fmt_int(1000), "1,000");
        assert_eq!(fmt_int(1_234_567), "1,234,567");
        assert_eq!(fmt_value(Some(1234.5678), 1), "1,234.6");
        assert_eq!(fmt_value(Some(-1234.0), 0), "-1,234");
        assert_eq!(fmt_value(None, 1), "—");
        assert_eq!(fmt_value(Some(f64::NAN), 1), "—");
        assert_eq!(fmt_ms(2.72), "2.7 ms");
        assert_eq!(fmt_ms(12.4), "12 ms");
        assert_eq!(fmt_ms(12_345.0), "12,345 ms");
        assert_eq!(fmt_ms(f64::NAN), "—");
        assert_eq!(fmt_speedup(1234.6), "約 1,235 倍速");
        assert_eq!(fmt_speedup(7.31), "約 7.3 倍速");
        assert_eq!(fmt_speedup(0.0), "—");
        assert_eq!(fmt_duration(30), "30 秒");
        assert_eq!(fmt_duration(600), "10 分鐘");
        assert_eq!(fmt_duration(90), "1 分 30 秒");
        assert_eq!(fmt_interval(0), "無救護車");
        assert_eq!(fmt_interval(120), "每 120 秒一台");
    }

    #[test]
    fn 舊紀錄沒有車道設定也沒有轉向等待() {
        let e = sample();
        assert_eq!(lane_setup_label(&e), "舊模型（單一隊伍）");
        assert!(turn_wait_rows(&e).is_empty());
    }

    #[test]
    fn 車道設定與依轉向的等待() {
        use signalforge_shared::api::TurnWaits;
        let mut e = sample();
        e.lanes_per_approach = Some(2);
        e.turn_left = Some(0.2);
        e.turn_right = Some(0.15);
        e.left_turn_headway_s = Some(4);
        assert_eq!(
            lane_setup_label(&e),
            "2 車道／來向，左 20%／直 65%／右 15%，對向有車時左轉間隔 4 秒"
        );
        e.fixed.avg_wait_by_turn = TurnWaits {
            left: Some(50.0),
            straight: Some(40.0),
            right: None,
        };
        e.smart.avg_wait_by_turn = TurnWaits {
            left: Some(30.0),
            straight: Some(44.0),
            right: Some(10.0),
        };
        let rows = turn_wait_rows(&e);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].trend(), Some(Trend::Improved));
        assert_eq!(rows[1].trend(), Some(Trend::Worse));
        // 一邊沒有值就不算變化，也不猜
        assert_eq!(rows[2].change(), None);
    }

    #[test]
    fn 長條比例尺() {
        assert_eq!(bar_len(Some(50.0), 100.0, 200.0), 100.0);
        assert_eq!(bar_len(Some(100.0), 100.0, 200.0), 200.0);
        // 太短的長條至少看得到
        assert_eq!(bar_len(Some(0.1), 100.0, 200.0), 1.5);
        // 沒有值、0、比例尺無效都不畫
        assert_eq!(bar_len(None, 100.0, 200.0), 0.0);
        assert_eq!(bar_len(Some(0.0), 100.0, 200.0), 0.0);
        assert_eq!(bar_len(Some(5.0), 0.0, 200.0), 0.0);
        assert_eq!(bar_len(Some(5.0), 10.0, 0.0), 0.0);
        // 超過上限不會畫出界
        assert_eq!(bar_len(Some(500.0), 100.0, 200.0), 200.0);
    }

    #[test]
    fn 比例尺上限與刻度() {
        assert_eq!(group_max(Some(3.0), Some(9.0)), 9.0);
        assert_eq!(group_max(None, Some(9.0)), 9.0);
        assert_eq!(group_max(None, None), 0.0);
        assert_eq!(nice_ceil(0.0), 1.0);
        assert_eq!(nice_ceil(3.0), 5.0);
        assert_eq!(nice_ceil(5.0), 5.0);
        assert_eq!(nice_ceil(6.0), 10.0);
        assert_eq!(nice_ceil(101.0), 200.0);
        assert_eq!(label_every(0, 300.0, 30.0), 1);
        assert_eq!(label_every(10, 300.0, 30.0), 1);
        assert_eq!(label_every(60, 300.0, 30.0), 6);
    }

    #[test]
    fn 直方圖兩邊格數不同時補齊() {
        let fixed = vec![bin(0, 5), bin(10, 3), bin(20, 1), bin(30, 2)];
        let smart = vec![bin(0, 8), bin(10, 1)];
        let rows = align_histograms(&fixed, &smart);
        assert_eq!(rows.len(), 4);
        assert_eq!(
            rows[0],
            HistRow {
                from_s: 0,
                to_s: 10,
                fixed: 5,
                smart: 8
            }
        );
        assert_eq!(rows[2].smart, 0);
        assert_eq!(rows[3].fixed, 2);
        assert_eq!(rows[3].to_s, 40);
        // 反過來也一樣，並且總數不變
        let rev = align_histograms(&smart, &fixed);
        assert_eq!(rev.len(), 4);
        assert_eq!(rev.iter().map(|r| r.fixed).sum::<u64>(), 9);
        assert!(align_histograms(&[], &[]).is_empty());
    }

    #[test]
    fn 五組指標與缺值() {
        let rows = metric_rows(&sample());
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0].change(), Some(-35.0));
        assert_eq!(rows[0].trend(), Some(Trend::Improved));
        // 總通過變多是改善
        assert_eq!(rows[2].trend(), Some(Trend::Improved));
        // 兩向取較大者：12
        assert_eq!(rows[3].fixed, Some(12.0));
        // 智慧沒有救護車通過時間 → 不算變化、比例尺只看固定
        assert_eq!(rows[4].smart, None);
        assert_eq!(rows[4].change(), None);
        assert_eq!(rows[4].scale_max(), 20.0);
    }

    #[test]
    fn 智慧比較差就照實顯示變差() {
        let mut e = sample();
        e.smart.avg_wait_s = Some(44.8);
        e.smart.passed = 90;
        let rows = metric_rows(&e);
        assert_eq!(fmt_pct(rows[0].change()), "+12%");
        assert_eq!(rows[0].trend(), Some(Trend::Worse));
        assert_eq!(rows[2].trend(), Some(Trend::Worse));
    }

    #[test]
    fn 細項表格含未完成車數() {
        let rows = detail_rows(&sample());
        let unfinished = rows.iter().find(|r| r.0.contains("仍在排隊")).unwrap();
        assert_eq!(unfinished.1, "3 輛");
        assert_eq!(unfinished.2, "3 輛");
        let amb = rows.iter().find(|r| r.0 == "救護車平均通過時間").unwrap();
        assert_eq!(amb.1, "20.0 秒");
        assert_eq!(amb.2, "—");
    }

    #[test]
    fn 下載連結() {
        assert_eq!(
            export_url(3, ExportFormat::Csv, ExportTable::Vehicles),
            "/api/experiments/3/export?format=csv&table=vehicles"
        );
        assert_eq!(
            export_url(12, ExportFormat::Parquet, ExportTable::Ticks),
            "/api/experiments/12/export?format=parquet&table=ticks"
        );
    }

    #[test]
    fn 後端回應能反序列化() {
        let json = r#"{
            "run_enabled": false,
            "experiments": [{
                "id": 1, "created_ms": 1700000000000,
                "scenario": "peak_asymmetric", "seed": 1,
                "duration_s": 600, "ambulance_every_s": 0,
                "fixed": {"mode":"fixed","arrived":10,"passed":8,"unfinished":2,
                  "avg_wait_s":12.5,"p50_wait_s":10.0,"p90_wait_s":20.0,"p99_wait_s":null,
                  "max_wait_s":null,
                  "wait_histogram":[{"from_s":0,"to_s":10,"count":4}],
                  "max_queue":{"ns":3,"ew":1},
                  "ambulances":0,"ambulances_passed":0,
                  "ambulance_avg_s":null,"ambulance_max_s":null},
                "smart": {"mode":"smart","arrived":10,"passed":9,"unfinished":1,
                  "avg_wait_s":null,"p50_wait_s":null,"p90_wait_s":null,"p99_wait_s":null,
                  "max_wait_s":null,"wait_histogram":[],
                  "max_queue":{"ns":2,"ew":1},
                  "ambulances":0,"ambulances_passed":0,
                  "ambulance_avg_s":null,"ambulance_max_s":null},
                "timings": {"simulate_ms":1.5,"store_ms":2.5,"analyze_ms":3.5,"speedup":800.0},
                "tick_rows": 1200, "vehicle_rows": 18, "duckdb_version": "v1.0"
            }]
        }"#;
        let list: ExperimentList = serde_json::from_str(json).unwrap();
        assert!(!list.run_enabled);
        let e = &list.experiments[0];
        let rows = metric_rows(e);
        // 智慧沒有等待統計 → 變化顯示「—」，不亂算
        assert_eq!(fmt_pct(rows[0].change()), "—");
        assert_eq!(
            align_histograms(&e.fixed.wait_histogram, &e.smart.wait_histogram).len(),
            1
        );
    }
}
