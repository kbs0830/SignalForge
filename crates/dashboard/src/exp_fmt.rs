//! 對照實驗的純函式：百分比變化、數字格式化、長條比例尺、直方圖對齊。
//!
//! 這裡不碰瀏覽器 API，方便在主機上寫單元測試。所有數字都來自後端實測的 `ExperimentSummary`，
//! 這個檔案只做換算與排版，不產生任何數據。

use signalforge_shared::api::{
    ExperimentList, ExperimentSummary, ExportFormat, ExportTable, HistogramBin, MODEL_INTERCHANGE,
    ModeMetrics, WAIT_HISTOGRAM_BIN_S,
};
use signalforge_shared::geo::{Layout, RouteClass};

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
    if !f.is_finite() || !s.is_finite() {
        return None;
    }
    // 兩邊都是 0（例如交織衝突 0 → 0）是持平，不是「沒有值」
    if f == 0.0 {
        return (s == 0.0).then_some(0.0);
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

fn link_full_total(m: &ModeMetrics) -> f64 {
    f64::from(m.link_full_s.eastbound) + f64::from(m.link_full_s.westbound)
}

/// 兩個路口累計的匝道回堵秒數（下匝道排隊超過停等區的秒數）。
pub fn ramp_total_s(m: &ModeMetrics) -> f64 {
    f64::from(m.ramp_overflow_s.w) + f64::from(m.ramp_overflow_s.e)
}

/// 匝道回堵秒數；舊紀錄（沒有量過停等區，`ramp_storage_per_lane` 為 `None`）回傳 `None`，不把「沒量」當成 0。
fn ramp_known(e: &ExperimentSummary, m: &ModeMetrics) -> Option<f64> {
    e.ramp_storage_per_lane.map(|_| ramp_total_s(m))
}

/// 要放進對照圖與差異卡的六組指標（固定 vs 智慧）。
pub fn metric_rows(e: &ExperimentSummary) -> Vec<MetricRow> {
    let (f, s) = (&e.fixed, &e.smart);
    let row = |label, unit, decimals, better, fixed, smart| MetricRow {
        label,
        unit,
        decimals,
        better,
        fixed,
        smart,
    };
    vec![
        row(
            "平均等待",
            "秒",
            1,
            Better::Lower,
            f.avg_wait_s,
            s.avg_wait_s,
        ),
        row(
            "p90 等待",
            "秒",
            1,
            Better::Lower,
            f.p90_wait_s,
            s.p90_wait_s,
        ),
        row(
            "總通過",
            "輛",
            0,
            Better::Higher,
            Some(f.passed as f64),
            Some(s.passed as f64),
        ),
        row(
            "連接段滿載",
            "秒",
            0,
            Better::Lower,
            Some(link_full_total(f)),
            Some(link_full_total(s)),
        ),
        row(
            "匝道回堵",
            "秒",
            0,
            Better::Lower,
            ramp_known(e, f),
            ramp_known(e, s),
        ),
        row(
            "救護車平均停等時間",
            "秒",
            1,
            Better::Lower,
            f.ambulance_avg_s,
            s.ambulance_avg_s,
        ),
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
    let ramp_cell = |e: &ExperimentSummary, m: &ModeMetrics| match ramp_known(e, m) {
        Some(v) => format!("{} 秒", fmt_int(v as u64)),
        None => "—".to_string(),
    };
    let ramp_max_cell = |e: &ExperimentSummary, m: &ModeMetrics| match e.ramp_storage_per_lane {
        Some(_) => format!("{}／{} 輛", m.max_ramp_overflow.w, m.max_ramp_overflow.e),
        None => "—".to_string(),
    };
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
            "西側路口最大排隊",
            cnt(u64::from(f.max_queue_by_junction.w)),
            cnt(u64::from(s.max_queue_by_junction.w)),
        ),
        row(
            "東側路口最大排隊",
            cnt(u64::from(f.max_queue_by_junction.e)),
            cnt(u64::from(s.max_queue_by_junction.e)),
        ),
        row(
            "連接段東行滿載",
            format!("{} 秒", f.link_full_s.eastbound),
            format!("{} 秒", s.link_full_s.eastbound),
        ),
        row(
            "連接段西行滿載",
            format!("{} 秒", f.link_full_s.westbound),
            format!("{} 秒", s.link_full_s.westbound),
        ),
        row(
            "匝道回堵（回堵到國道的秒數）",
            ramp_cell(e, f),
            ramp_cell(e, s),
        ),
        row(
            "匝道最大溢出（西側／東側）",
            ramp_max_cell(e, f),
            ramp_max_cell(e, s),
        ),
        row(
            "救護車（排入／已通過）",
            format!("{}／{}", f.ambulances, f.ambulances_passed),
            format!("{}／{}", s.ambulances, s.ambulances_passed),
        ),
        row(
            "救護車平均停等時間",
            opt_s(f.ambulance_avg_s),
            opt_s(s.ambulance_avg_s),
        ),
        row(
            "救護車最長停等時間",
            max_s(f.ambulance_max_s),
            max_s(s.ambulance_max_s),
        ),
    ]
}

// ---------------------------------------------------------------- 配置、路線、改善前後

/// 只留新模型（交流道）的實驗；舊紀錄（單一路口）的指標不同，前台不混著顯示。
pub fn interchange_only(list: &ExperimentList) -> Vec<&ExperimentSummary> {
    list.experiments
        .iter()
        .filter(|e| e.model == MODEL_INTERCHANGE)
        .collect()
}

/// 這次實驗用的配置與車流，一行文字。
pub fn setup_label(e: &ExperimentSummary) -> String {
    let layout = e.layout.map_or("—", Layout::label);
    let mut s = layout.to_string();
    if let Some(t) = &e.traffic {
        s.push_str(&format!(
            "，流量 {}%，下匝道右轉 {}%，平面側車道上國道 {}%",
            t.volume_pct, t.offramp_right_pct, t.frontage_onramp_pct
        ));
    }
    if let Some(t) = &e.timing {
        s.push_str(&format!(
            "，固定綠 {} 秒／智慧最長 {} 秒／相位差 {} 秒",
            t.fixed_green_s, t.smart_max_green_s, t.fixed_offset_s
        ));
    }
    s
}

/// 依路線類別的平均等待：固定與智慧各一個值。
#[derive(Debug, Clone, PartialEq)]
pub struct RouteRow {
    pub class: RouteClass,
    pub label: &'static str,
    pub fixed: Option<f64>,
    pub smart: Option<f64>,
    pub n_fixed: u64,
    pub n_smart: u64,
}

impl RouteRow {
    pub fn change(&self) -> Option<f64> {
        pct_change(self.fixed, self.smart)
    }

    pub fn trend(&self) -> Option<Trend> {
        self.change().map(|p| trend(p, Better::Lower))
    }
}

/// 12 種路線的平均等待（沒有車駛離的類別 `None`）。舊紀錄沒有這個欄位時回傳空。
pub fn route_rows(e: &ExperimentSummary) -> Vec<RouteRow> {
    if e.fixed.avg_wait_by_route.is_empty() && e.smart.avg_wait_by_route.is_empty() {
        return Vec::new();
    }
    let find = |m: &ModeMetrics, c: RouteClass| {
        m.avg_wait_by_route
            .iter()
            .find(|r| r.class == c)
            .map(|r| (r.avg_wait_s, r.n))
    };
    RouteClass::ALL
        .into_iter()
        .map(|c| {
            let (fixed, n_fixed) = find(&e.fixed, c).unwrap_or((None, 0));
            let (smart, n_smart) = find(&e.smart, c).unwrap_or((None, 0));
            RouteRow {
                class: c,
                label: c.label(),
                fixed: if n_fixed > 0 { fixed } else { None },
                smart: if n_smart > 0 { smart } else { None },
                n_fixed,
                n_smart,
            }
        })
        .collect()
}

/// 同情境、同種子、同時長、另一種配置的實驗（改善前後對照用）；有多個取最新的。
pub fn find_other_layout<'a>(
    list: &[&'a ExperimentSummary],
    e: &ExperimentSummary,
) -> Option<&'a ExperimentSummary> {
    let want = e.layout?.other();
    list.iter()
        .copied()
        .filter(|o| {
            o.layout == Some(want)
                && o.scenario == e.scenario
                && o.seed == e.seed
                && o.duration_s == e.duration_s
        })
        .max_by_key(|o| o.id)
}

/// 改善前後對照表：每列「指標、現況固定、現況智慧、改善後固定、改善後智慧」。
pub fn layout_compare_rows(
    before: &ExperimentSummary,
    after: &ExperimentSummary,
) -> Vec<(String, [String; 4])> {
    let cell = |v: Option<f64>, d: usize, unit: &str| match v {
        Some(_) => format!("{} {unit}", fmt_value(v, d)),
        None => "—".to_string(),
    };
    let pick = |f: fn(&ModeMetrics) -> Option<f64>, d: usize, unit: &str| {
        [
            cell(f(&before.fixed), d, unit),
            cell(f(&before.smart), d, unit),
            cell(f(&after.fixed), d, unit),
            cell(f(&after.smart), d, unit),
        ]
    };
    let route = |c: RouteClass| {
        move |m: &ModeMetrics| {
            m.avg_wait_by_route
                .iter()
                .find(|r| r.class == c && r.n > 0)
                .and_then(|r| r.avg_wait_s)
        }
    };
    let on_ramp = route(RouteClass::WFrontageOnRamp);
    let cell_route = |f: &dyn Fn(&ModeMetrics) -> Option<f64>| {
        [
            cell(f(&before.fixed), 1, "秒"),
            cell(f(&before.smart), 1, "秒"),
            cell(f(&after.fixed), 1, "秒"),
            cell(f(&after.smart), 1, "秒"),
        ]
    };
    vec![
        ("平均等待".to_string(), pick(|m| m.avg_wait_s, 1, "秒")),
        ("p90 等待".to_string(), pick(|m| m.p90_wait_s, 1, "秒")),
        (
            "平面側車道直行上國道的平均等待".to_string(),
            cell_route(&on_ramp),
        ),
        (
            "連接段滿載（兩向合計）".to_string(),
            pick(|m| Some(link_full_total(m)), 0, "秒"),
        ),
        (
            "匝道回堵（回堵到國道的秒數）".to_string(),
            if before.ramp_storage_per_lane.is_some() && after.ramp_storage_per_lane.is_some() {
                pick(|m| Some(ramp_total_s(m)), 0, "秒")
            } else {
                // 其中一次是舊紀錄（沒量過停等區）：不拿「沒量」當 0 比
                std::array::from_fn(|_| "—".to_string())
            },
        ),
        (
            "救護車平均停等時間".to_string(),
            pick(|m| m.ambulance_avg_s, 1, "秒"),
        ),
    ]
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
    use signalforge_shared::api::{ExperimentTimings, PerJunction, PerLink, RouteWait};
    use signalforge_shared::types::{Mode, Scenario};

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
            max_queue: Default::default(),
            ambulances: 5,
            ambulances_passed: 5,
            ambulance_avg_s: amb,
            ambulance_max_s: Some(30),
            avg_wait_by_turn: Default::default(),
            max_queue_by_junction: PerJunction { w: 12, e: 7 },
            link_full_s: PerLink {
                eastbound: 4,
                westbound: 6,
            },
            weaving_conflicts: 0,
            // 固定配時下匝道排隊常超過停等區；智慧配時提早把綠燈給下匝道（測試用的假資料，不是實驗結果）
            ramp_overflow_s: if mode == Mode::Fixed {
                PerJunction { w: 100, e: 20 }
            } else {
                PerJunction { w: 6, e: 0 }
            },
            max_ramp_overflow: if mode == Mode::Fixed {
                PerJunction { w: 9, e: 3 }
            } else {
                PerJunction { w: 2, e: 0 }
            },
            avg_wait_by_route: vec![RouteWait::new(
                RouteClass::WFrontageOnRamp,
                10,
                Some(avg.unwrap_or(0.0) + 1.0),
            )],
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
            model: MODEL_INTERCHANGE.to_string(),
            layout: Some(Layout::Before),
            traffic: None,
            timing: None,
            link_travel_s: Some(8),
            link_storage_per_lane: Some(9),
            ramp_storage_per_lane: Some(9),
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
        // 兩邊都是 0 ＝ 持平
        assert_eq!(pct_change(Some(0.0), Some(0.0)), Some(0.0));
        assert_eq!(pct_change(None, Some(5.0)), None);
        assert_eq!(pct_change(Some(5.0), None), None);
        assert_eq!(pct_change(Some(f64::NAN), Some(5.0)), None);
    }

    #[test]
    fn 越小越好與越大越好要分清楚() {
        assert_eq!(trend(-35.0, Better::Lower), Trend::Improved);
        assert_eq!(trend(12.0, Better::Lower), Trend::Worse);
        assert_eq!(trend(8.0, Better::Higher), Trend::Improved);
        assert_eq!(trend(-3.0, Better::Higher), Trend::Worse);
        assert_eq!(trend(0.0, Better::Lower), Trend::Same);
    }

    #[test]
    fn 百分比字串() {
        assert_eq!(fmt_pct(Some(-35.0)), "−35%");
        assert_eq!(fmt_pct(Some(12.0)), "+12%");
        assert_eq!(fmt_pct(Some(3.456)), "+3.5%");
        assert_eq!(fmt_pct(Some(0.0)), "0%");
        assert_eq!(fmt_pct(None), "—");
    }

    #[test]
    fn 數字格式化() {
        assert_eq!(fmt_int(1_234_567), "1,234,567");
        assert_eq!(fmt_value(Some(1234.5678), 1), "1,234.6");
        assert_eq!(fmt_value(None, 1), "—");
        assert_eq!(fmt_ms(2.72), "2.7 ms");
        assert_eq!(fmt_ms(12_345.0), "12,345 ms");
        assert_eq!(fmt_speedup(1234.6), "約 1,235 倍速");
        assert_eq!(fmt_duration(600), "10 分鐘");
        assert_eq!(fmt_interval(0), "無救護車");
    }

    #[test]
    fn 長條比例尺() {
        assert_eq!(bar_len(Some(50.0), 100.0, 200.0), 100.0);
        assert_eq!(bar_len(Some(0.1), 100.0, 200.0), 1.5);
        assert_eq!(bar_len(None, 100.0, 200.0), 0.0);
        assert_eq!(bar_len(Some(500.0), 100.0, 200.0), 200.0);
    }

    #[test]
    fn 比例尺上限與刻度() {
        assert_eq!(group_max(Some(3.0), Some(9.0)), 9.0);
        assert_eq!(group_max(None, None), 0.0);
        assert_eq!(nice_ceil(3.0), 5.0);
        assert_eq!(nice_ceil(101.0), 200.0);
        assert_eq!(label_every(0, 300.0, 30.0), 1);
        assert_eq!(label_every(60, 300.0, 30.0), 6);
    }

    #[test]
    fn 直方圖標籤_窄螢幕會隔更多格() {
        // 手機：圖寬約 300、60 格，每個標籤至少隔 34 px → 每 7 格才標一個
        let n = label_every(60, 300.0, 34.0);
        assert!(n >= 7, "{n}");
        // 窄螢幕的標籤間距比桌機大
        assert!(label_every(40, 300.0, 34.0) >= label_every(40, 700.0, 34.0));
    }

    #[test]
    fn 直方圖兩邊格數不同時補齊() {
        let fixed = vec![bin(0, 5), bin(10, 3), bin(20, 1), bin(30, 2)];
        let smart = vec![bin(0, 8), bin(10, 1)];
        let rows = align_histograms(&fixed, &smart);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].smart, 8);
        assert_eq!(rows[3].fixed, 2);
        assert!(align_histograms(&[], &[]).is_empty());
    }

    #[test]
    fn 六組指標與缺值() {
        let rows = metric_rows(&sample());
        assert_eq!(rows.len(), 6);
        assert_eq!(rows[0].change(), Some(-35.0));
        assert_eq!(rows[2].trend(), Some(Trend::Improved));
        // 連接段滿載：兩向合計 10 秒
        assert_eq!(rows[3].fixed, Some(10.0));
        // 匝道回堵 120 秒 → 6 秒
        assert_eq!(rows[4].label, "匝道回堵");
        assert_eq!(rows[4].fixed, Some(120.0));
        assert_eq!(fmt_pct(rows[4].change()), "−95%");
        assert_eq!(rows[5].change(), None);
    }

    #[test]
    fn 智慧比較差就照實顯示變差() {
        let mut e = sample();
        e.smart.avg_wait_s = Some(44.8);
        let rows = metric_rows(&e);
        assert_eq!(fmt_pct(rows[0].change()), "+12%");
        assert_eq!(rows[0].trend(), Some(Trend::Worse));
    }

    #[test]
    fn 路線等待只列有車的() {
        let rows = route_rows(&sample());
        assert_eq!(rows.len(), 14);
        let r = rows
            .iter()
            .find(|r| r.class == RouteClass::WFrontageOnRamp)
            .unwrap();
        assert_eq!(r.fixed, Some(41.0));
        assert_eq!(r.smart, Some(27.0));
        assert!(rows.iter().filter(|r| r.fixed.is_some()).count() == 1);
    }

    #[test]
    fn 找同條件另一種配置的實驗() {
        let a = sample();
        let mut b = sample();
        b.id = 8;
        b.layout = Some(Layout::After);
        let mut c = sample();
        c.id = 9;
        c.layout = Some(Layout::After);
        c.seed = 1;
        let all = [&a, &b, &c];
        assert_eq!(find_other_layout(&all, &a).map(|e| e.id), Some(8));
        assert_eq!(find_other_layout(&all, &b).map(|e| e.id), Some(7));
        assert!(find_other_layout(&[&a], &a).is_none());
        let rows = layout_compare_rows(&a, &b);
        assert_eq!(rows.len(), 6);
        assert!(rows[4].0.starts_with("匝道回堵"), "{}", rows[4].0);
        assert_eq!(rows[4].1[0], "120 秒");
        // 舊紀錄（沒量過停等區）不拿「沒量」當 0 來比
        let mut old = sample();
        old.ramp_storage_per_lane = None;
        let rows = layout_compare_rows(&old, &b);
        assert_eq!(rows[4].1[0], "—");
        let m = metric_rows(&old);
        assert_eq!(m[4].fixed, None);
    }

    #[test]
    fn 細項表格含未完成車數() {
        let rows = detail_rows(&sample());
        let unfinished = rows.iter().find(|r| r.0.contains("仍在排隊")).unwrap();
        assert_eq!(unfinished.1, "3 輛");
        let amb = rows.iter().find(|r| r.0 == "救護車平均停等時間").unwrap();
        assert_eq!(amb.2, "—");
    }

    #[test]
    fn 下載連結() {
        assert_eq!(
            export_url(3, ExportFormat::Csv, ExportTable::Vehicles),
            "/api/experiments/3/export?format=csv&table=vehicles"
        );
    }

    #[test]
    fn 舊紀錄被濾掉() {
        let a = sample();
        let mut old = sample();
        old.model = "intersection".to_string();
        let list = ExperimentList {
            run_enabled: false,
            experiments: vec![a, old],
        };
        assert_eq!(interchange_only(&list).len(), 1);
    }
}
