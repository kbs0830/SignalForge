//! 「對照實驗」區塊：固定配時 vs 智慧配時的實測結果。
//!
//! 資料來自 `GET /api/experiments`（開頁讀一次，另有重新整理按鈕）。圖是靜態的，
//! 選到的實驗變、或視窗大小變時重畫，沒有動畫。所有數字都是後端實測值，這裡只做換算與排版。
//! 執行實驗的端點需要管理 token，不放在前端。

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use leptos::prelude::*;
use leptos::task::spawn_local;
use signalforge_shared::api::{ExperimentSummary, ExportFormat, ExportTable};
use wasm_bindgen::JsValue;
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement};

use crate::exp_fmt::{
    HistRow, MetricRow, RouteRow, Trend, align_histograms, bar_len, detail_rows, export_url,
    find_other_layout, fmt_duration, fmt_int, fmt_interval, fmt_ms, fmt_pct, fmt_speedup,
    fmt_value, interchange_only, label_every, layout_compare_rows, metric_rows, nice_ceil,
    route_rows, setup_label,
};
use crate::gfx::{Ctx2dExt, Fit, Rgb, W_COLOR, context_2d, fit_canvas, rgba};
use crate::net::fetch_experiments;
use crate::state::Sig;
use crate::ui::Panel;

/// 固定配時用中性灰藍，智慧配時用天藍；兩色在深色底上與彼此都分得開。
const FIXED_RGB: Rgb = (148, 163, 184);
const SMART_RGB: Rgb = W_COLOR;

// ---------------------------------------------------------------- 取資料

/// 讀一次實驗列表。失敗只記錄訊息，不影響其餘畫面；已有的資料保留。
pub fn refresh_experiments(sig: Sig) {
    if sig.exp_busy.get_untracked() {
        return;
    }
    sig.exp_busy.set(true);
    spawn_local(async move {
        match fetch_experiments().await {
            Ok(list) => {
                sig.experiments.set(Some(list));
                sig.exp_error.set(None);
            }
            Err(e) => sig.exp_error.set(Some(e)),
        }
        sig.exp_busy.set(false);
    });
}

/// 建立時間（本機時區）：`YYYY-MM-DD HH:MM:SS`。
fn fmt_local(ms: u64) -> String {
    let d = js_sys::Date::new(&JsValue::from_f64(ms as f64));
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        d.get_full_year(),
        d.get_month() + 1,
        d.get_date(),
        d.get_hours(),
        d.get_minutes(),
        d.get_seconds()
    )
}

fn option_label(e: &ExperimentSummary) -> String {
    format!(
        "#{}・{}・{}・種子 {}・{}",
        e.id,
        e.layout.map_or("—", |l| l.label()),
        e.scenario.label(),
        e.seed,
        fmt_local(e.created_ms)
    )
}

// ---------------------------------------------------------------- 畫圖

/// 取得 context 與尺寸後交給 `f` 畫。版面還沒算好（尺寸為 0）時稍後重試幾次。
fn paint(
    canvas: &HtmlCanvasElement,
    redraw: RwSignal<u32>,
    retries: &Cell<u8>,
    f: impl FnOnce(&CanvasRenderingContext2d, Fit),
) {
    let (Some(ctx), Some(fit)) = (context_2d(canvas), fit_canvas(canvas)) else {
        if retries.get() < 8 {
            retries.set(retries.get() + 1);
            set_timeout(
                move || redraw.update(|t| *t += 1),
                Duration::from_millis(80),
            );
        }
        return;
    };
    f(&ctx, fit);
}

/// 對照長條圖：每組指標一個橫向小圖，固定在上、智慧在下，各組有自己的比例尺。
fn draw_compare(ctx: &CanvasRenderingContext2d, fit: Fit, rows: &[MetricRow]) {
    let (w, h) = (fit.css_w, fit.css_h);
    ctx.xform(fit.dpr, 0.0, 0.0, fit.dpr, 0.0, 0.0);
    ctx.clear_rect(0.0, 0.0, w, h);
    if rows.is_empty() {
        return;
    }

    let gh = h / rows.len() as f64;
    // 右側留給數值文字
    let avail = (w - if w < 420.0 { 64.0 } else { 78.0 }).max(20.0);
    let bh = ((gh - 30.0) / 2.0 - 2.0).clamp(8.0, 16.0);

    for (i, r) in rows.iter().enumerate() {
        let y0 = i as f64 * gh;
        if i > 0 {
            ctx.line_c(
                "rgba(148,163,184,0.12)",
                1.0,
                0.0,
                y0.round() + 0.5,
                w,
                y0.round() + 0.5,
            );
        }
        ctx.text_at(
            &format!("{}（{}）", r.label, r.unit),
            0.0,
            y0 + 14.0,
            12.0,
            "600",
            "rgba(203,213,225,0.95)",
            "left",
        );
        let max = r.scale_max();
        for (k, (val, rgb)) in [(r.fixed, FIXED_RGB), (r.smart, SMART_RGB)]
            .into_iter()
            .enumerate()
        {
            let by = y0 + 26.0 + k as f64 * (bh + 4.0);
            let cy = by + bh / 2.0;
            if val.is_none() {
                ctx.text_at("—", 2.0, cy, 12.0, "400", "rgba(148,163,184,0.8)", "left");
                continue;
            }
            let len = bar_len(val, max, avail);
            if len > 0.0 {
                ctx.fill_rrect(&rgba(rgb, 0.9), 0.0, by, len, bh, 2.5_f64.min(len / 2.0));
            }
            ctx.text_at(
                &fmt_value(val, r.decimals),
                len + 6.0,
                cy,
                12.0,
                "600",
                "rgba(241,245,249,0.95)",
                "left",
            );
        }
    }
}

/// 等待分布直方圖：每個區間兩根並排的柱（固定、智慧），y 軸是車輛數。
fn draw_hist(ctx: &CanvasRenderingContext2d, fit: Fit, rows: &[HistRow]) {
    let (w, h) = (fit.css_w, fit.css_h);
    ctx.xform(fit.dpr, 0.0, 0.0, fit.dpr, 0.0, 0.0);
    ctx.clear_rect(0.0, 0.0, w, h);
    if rows.is_empty() {
        ctx.text_at(
            "沒有等待分布資料",
            w / 2.0,
            h / 2.0,
            13.0,
            "400",
            "rgba(148,163,184,0.7)",
            "center",
        );
        return;
    }

    let small = w < 420.0;
    let (ml, mr, mt, mb) = (if small { 34.0 } else { 42.0 }, 8.0, 10.0, 36.0);
    let (px0, px1, py0, py1) = (ml, w - mr, mt, h - mb);
    let (pw, ph) = (px1 - px0, py1 - py0);
    if pw < 20.0 || ph < 20.0 {
        return;
    }
    let label_px = if small { 10.0 } else { 11.0 };

    let peak = rows.iter().map(|r| r.fixed.max(r.smart)).max().unwrap_or(0);
    let y_max = nice_ceil(peak as f64);
    let y_of = |v: f64| py1 - (v / y_max) * ph;

    for frac in [0.0, 0.5, 1.0] {
        let v = y_max * frac;
        let y = y_of(v);
        ctx.line_c(
            if frac == 0.0 {
                "rgba(148,163,184,0.35)"
            } else {
                "rgba(148,163,184,0.12)"
            },
            1.0,
            px0,
            y.round() + 0.5,
            px1,
            y.round() + 0.5,
        );
        ctx.text_at(
            &format!("{v}"),
            px0 - 6.0,
            y,
            label_px,
            "400",
            "rgba(148,163,184,0.85)",
            "right",
        );
    }

    let n = rows.len();
    let slot = pw / n as f64;
    let group = slot * 0.8;
    let bw = (group / 2.0 - 0.5).max(0.5);
    // 標籤間距依「最寬的標籤」量出來，窄螢幕就自動隔更多格，不會擠在一起
    let widest = rows
        .iter()
        .map(|r| ctx.text_width(&format!("{}", r.from_s), label_px, "400"))
        .fold(0.0_f64, f64::max);
    let every = label_every(n, pw, widest + if small { 14.0 } else { 12.0 });
    for (i, r) in rows.iter().enumerate() {
        let x0 = px0 + i as f64 * slot + (slot - group) / 2.0;
        for (k, (count, rgb)) in [(r.fixed, FIXED_RGB), (r.smart, SMART_RGB)]
            .into_iter()
            .enumerate()
        {
            if count == 0 {
                continue;
            }
            let bar_h = ((count as f64 / y_max) * ph).max(1.0);
            ctx.fill_rect_c(
                &rgba(rgb, 0.92),
                x0 + k as f64 * (bw + 1.0),
                py1 - bar_h,
                bw,
                bar_h,
            );
        }
        if i % every == 0 {
            ctx.text_at(
                &format!("{}", r.from_s),
                px0 + (i as f64 + 0.5) * slot,
                h - 20.0,
                label_px,
                "400",
                "rgba(148,163,184,0.75)",
                "center",
            );
        }
    }
    ctx.text_at(
        "等待秒數（每格 10 秒，標起點）",
        (px0 + px1) / 2.0,
        h - 6.0,
        label_px,
        "400",
        "rgba(148,163,184,0.6)",
        "center",
    );
    let _ = py0;
}

// ---------------------------------------------------------------- 元件

fn trend_class(t: Option<Trend>) -> &'static str {
    match t {
        Some(Trend::Improved) => "text-sig-green",
        Some(Trend::Worse) => "text-sig-red",
        Some(Trend::Same) => "text-slate-300",
        None => "text-slate-500",
    }
}

#[component]
fn Legend() -> impl IntoView {
    view! {
        <div class="flex flex-wrap items-center gap-x-5 gap-y-1 text-xs text-slate-300">
            <span class="inline-flex items-center gap-2">
                <span class="h-2.5 w-4 rounded-sm" style="background:rgb(148,163,184)"></span>
                "固定配時"
            </span>
            <span class="inline-flex items-center gap-2">
                <span class="h-2.5 w-4 rounded-sm" style="background:rgb(56,189,248)"></span>
                "智慧配時"
            </span>
        </div>
    }
}

#[component]
fn DeltaCard(row: MetricRow) -> impl IntoView {
    let change = row.change();
    let trend = row.trend();
    let pct = fmt_pct(change);
    let word = trend.map_or("", Trend::label);
    let dir = if row.better == crate::exp_fmt::Better::Lower {
        "越小越好"
    } else {
        "越大越好"
    };
    let detail = format!(
        "固定 {} → 智慧 {} {}",
        fmt_value(row.fixed, row.decimals),
        fmt_value(row.smart, row.decimals),
        row.unit
    );
    let color = trend_class(trend);
    view! {
        <li class="rounded-lg border border-white/[0.06] bg-ink-900/60 p-3">
            <p class="stat-label">{row.label}<span class="ml-1.5 text-slate-600">{dir}</span></p>
            <p class="mt-1 flex items-baseline gap-2">
                <span class=format!("text-2xl font-bold leading-none tabular-nums {color}")>{pct}</span>
                <span class=format!("text-xs font-medium {color}")>{word}</span>
            </p>
            <p class="mt-1.5 text-[11px] leading-snug text-slate-500">{detail}</p>
        </li>
    }
}

/// 依路線的平均等待：每列兩條小長條（固定、智慧）＋變化百分比。
#[component]
fn RouteTable(rows: Vec<RouteRow>) -> impl IntoView {
    let max = rows
        .iter()
        .flat_map(|r| [r.fixed, r.smart])
        .flatten()
        .fold(0.0_f64, f64::max);
    let pct = |v: Option<f64>| match v {
        Some(v) if max > 0.0 => format!("{:.1}%", (v / max * 100.0).clamp(1.5, 100.0)),
        _ => "0%".to_string(),
    };
    view! {
        <ul class="divide-y divide-white/[0.05] rounded-lg border border-white/[0.06] bg-ink-900/40">
            {rows
                .into_iter()
                .map(|r| {
                    let t = r.trend();
                    let color = trend_class(t);
                    let change = fmt_pct(r.change());
                    let (fw, sw) = (pct(r.fixed), pct(r.smart));
                    let (fv, sv) = (fmt_value(r.fixed, 1), fmt_value(r.smart, 1));
                    view! {
                        <li class="grid grid-cols-[minmax(0,1fr)_auto] items-center gap-x-3 gap-y-1 px-3 py-2 sm:grid-cols-[minmax(0,15rem)_minmax(0,1fr)_4rem]">
                            <p class="min-w-0 text-xs leading-snug text-slate-300">{r.label}</p>
                            <p class=format!("text-right text-xs font-semibold tabular-nums sm:order-last {color}")>{change}</p>
                            <div class="col-span-2 flex flex-col gap-1 sm:col-span-1">
                                <div class="flex items-center gap-2">
                                    <div class="h-2 min-w-0 flex-1 rounded-sm bg-white/[0.04]">
                                        <div class="h-2 rounded-sm bg-slate-400/90" style=format!("width:{fw}")></div>
                                    </div>
                                    <span class="w-14 text-right font-mono text-[11px] tabular-nums text-slate-300">{fv}</span>
                                </div>
                                <div class="flex items-center gap-2">
                                    <div class="h-2 min-w-0 flex-1 rounded-sm bg-white/[0.04]">
                                        <div class="h-2 rounded-sm bg-sky-400/90" style=format!("width:{sw}")></div>
                                    </div>
                                    <span class="w-14 text-right font-mono text-[11px] tabular-nums text-slate-300">{sv}</span>
                                </div>
                            </div>
                        </li>
                    }
                })
                .collect_view()}
        </ul>
    }
}

#[component]
fn TimingItem(label: &'static str, #[prop(into)] value: String) -> impl IntoView {
    view! {
        <div class="rounded-lg border border-white/[0.06] bg-ink-900/60 px-3 py-2">
            <dt class="stat-label">{label}</dt>
            <dd class="mt-0.5 font-mono text-sm tabular-nums text-slate-100">{value}</dd>
        </div>
    }
}

const LINK_CLASS: &str = "inline-flex min-h-11 items-center rounded-lg border border-white/10 bg-ink-800 px-3 text-xs text-slate-200 hover:bg-ink-700 focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ns";

/// 選定的一次實驗：差異卡、兩張圖、耗時、下載、表格。選到別次實驗時整個重建。
#[component]
fn ExperimentBody(exp: ExperimentSummary, pair: Option<ExperimentSummary>) -> impl IntoView {
    let rows = metric_rows(&exp);
    let hist = align_histograms(&exp.fixed.wait_histogram, &exp.smart.wait_histogram);
    let details = detail_rows(&exp);

    let cmp_ref = NodeRef::<leptos::html::Canvas>::new();
    let hist_ref = NodeRef::<leptos::html::Canvas>::new();
    let redraw = RwSignal::new(0_u32);
    let retries = Rc::new(Cell::new(0_u8));
    let _ = window_event_listener(leptos::ev::resize, move |_| redraw.update(|t| *t += 1));

    {
        let rows = rows.clone();
        let hist = hist.clone();
        let retries = retries.clone();
        Effect::new(move |_| {
            redraw.track();
            if let Some(c) = cmp_ref.get() {
                paint(&c, redraw, &retries, |ctx, fit| {
                    draw_compare(ctx, fit, &rows)
                });
            }
            if let Some(c) = hist_ref.get() {
                paint(&c, redraw, &retries, |ctx, fit| draw_hist(ctx, fit, &hist));
            }
        });
    }

    let cmp_label = format!(
        "固定配時與智慧配時的對照長條圖，共 {} 組指標，各組比例尺獨立；完整數字見下方表格",
        rows.len()
    );
    let hist_label = format!(
        "等待時間分布直方圖，共 {} 個區間，每格 10 秒；完整數字見下方表格",
        hist.len()
    );

    let t = exp.timings;
    let info = [
        ("情境", exp.scenario.label().to_string()),
        ("種子", exp.seed.to_string()),
        ("模擬時長", fmt_duration(exp.duration_s)),
        ("救護車", fmt_interval(exp.ambulance_every_s)),
        ("建立時間", fmt_local(exp.created_ms)),
        ("配置與車流", setup_label(&exp)),
    ];
    let route = route_rows(&exp);
    let compare = pair.as_ref().map(|p| {
        let (before, after) = if exp.layout == Some(signalforge_shared::geo::Layout::Before) {
            (&exp, p)
        } else {
            (p, &exp)
        };
        (before.id, after.id, layout_compare_rows(before, after))
    });
    let unfinished_f = fmt_int(exp.fixed.unfinished);
    let unfinished_s = fmt_int(exp.smart.unfinished);
    let id = exp.id;
    let links = [
        ("逐台紀錄 CSV", ExportFormat::Csv, ExportTable::Vehicles),
        (
            "逐台紀錄 Parquet",
            ExportFormat::Parquet,
            ExportTable::Vehicles,
        ),
        ("每秒時序 CSV", ExportFormat::Csv, ExportTable::Ticks),
        (
            "每秒時序 Parquet",
            ExportFormat::Parquet,
            ExportTable::Ticks,
        ),
    ];

    view! {
        <dl class="mb-3 flex flex-wrap gap-x-6 gap-y-1 text-xs">
            {info
                .into_iter()
                .map(|(k, v)| {
                    view! {
                        <div class="flex min-w-0 items-baseline gap-1.5">
                            <dt class="text-slate-500">{k}</dt>
                            <dd class="min-w-0 break-words font-mono tabular-nums text-slate-200">{v}</dd>
                        </div>
                    }
                })
                .collect_view()}
        </dl>

        <h3 class="mb-2 text-xs font-semibold text-slate-300">"智慧配時相對固定配時的變化"</h3>
        <ul class="grid grid-cols-2 gap-2 sm:grid-cols-3 lg:grid-cols-6">
            {rows.iter().cloned().map(|r| view! { <DeltaCard row=r /> }).collect_view()}
        </ul>
        <p class="mt-2 text-[11px] leading-relaxed text-slate-500">
            "百分比 = (智慧 − 固定) ÷ 固定，照實驗數字計算；變差也照實顯示。「—」表示沒有值或固定值為 0。"
        </p>

        <h3 class="mb-2 mt-4 text-xs font-semibold text-slate-300">"改善前 vs 改善後（同情境、同種子）"</h3>
        {match compare {
            Some((bid, aid, rows)) => {
                view! {
                    <div class="overflow-x-auto rounded-lg border border-white/[0.06] bg-ink-900/40">
                        <table class="w-full min-w-[460px] text-left text-xs">
                            <caption class="sr-only">"改善前與改善後的實驗指標"</caption>
                            <thead class="text-slate-500">
                                <tr>
                                    <th scope="col" class="px-3 py-1.5 font-medium">"指標"</th>
                                    <th scope="col" class="px-2 py-1.5 text-right font-medium">"前・固定"</th>
                                    <th scope="col" class="px-2 py-1.5 text-right font-medium">"前・智慧"</th>
                                    <th scope="col" class="px-2 py-1.5 text-right font-medium">"後・固定"</th>
                                    <th scope="col" class="px-3 py-1.5 text-right font-medium">"後・智慧"</th>
                                </tr>
                            </thead>
                            <tbody class="font-mono tabular-nums text-slate-200">
                                {rows
                                    .into_iter()
                                    .map(|(k, c)| {
                                        view! {
                                            <tr class="border-t border-white/[0.05]">
                                                <th scope="row" class="px-3 py-1.5 font-sans font-normal text-slate-400">{k}</th>
                                                <td class="px-2 py-1.5 text-right">{c[0].clone()}</td>
                                                <td class="px-2 py-1.5 text-right">{c[1].clone()}</td>
                                                <td class="px-2 py-1.5 text-right">{c[2].clone()}</td>
                                                <td class="px-3 py-1.5 text-right">{c[3].clone()}</td>
                                            </tr>
                                        }
                                    })
                                    .collect_view()}
                            </tbody>
                        </table>
                    </div>
                    <p class="mt-2 text-[11px] leading-relaxed text-slate-500">
                        {format!("改善前 = 實驗 #{bid}、改善後 = 實驗 #{aid}。數字照實驗結果，沒有挑選；改善後不一定每項都較好，以上表為準。")}
                    </p>
                }
                    .into_any()
            }
            None => {
                view! {
                    <p class="rounded-lg border border-dashed border-white/10 px-3 py-3 text-xs text-slate-500">
                        "沒有同情境、同種子、另一種配置的實驗可以對照。"
                    </p>
                }
                    .into_any()
            }
        }}

        {(!route.is_empty())
            .then(|| {
                view! {
                    <div class="mb-2 mt-4 flex flex-wrap items-baseline justify-between gap-2">
                        <h3 class="text-xs font-semibold text-slate-300">"依路線的平均等待（一般車輛，秒）"</h3>
                        <Legend />
                    </div>
                    <RouteTable rows=route.clone() />
                    <p class="mt-2 text-[11px] leading-relaxed text-slate-500">
                        "路線依進入點與第一個路口的去向分 12 類；只算已駛離的車，沒有車的類別顯示「—」。百分比 = (智慧 − 固定) ÷ 固定。"
                    </p>
                }
            })}

        <div class="mt-4 flex flex-wrap items-baseline justify-between gap-2">
            <h3 class="text-xs font-semibold text-slate-300">"指標對照"</h3>
            <Legend />
        </div>
        <canvas
            node_ref=cmp_ref
            class="mt-2 block h-[400px] w-full"
            role="img"
            aria-label=cmp_label
        ></canvas>
        <p class="mt-1 text-[11px] text-slate-500">"每組指標單位不同，各用自己的比例尺（長條長度只在同一組內比較）。"</p>

        <div class="mt-4 flex flex-wrap items-baseline justify-between gap-2">
            <h3 class="text-xs font-semibold text-slate-300">"等待時間分布（一般車輛）"</h3>
            <Legend />
        </div>
        <canvas
            node_ref=hist_ref
            class="mt-2 block h-[200px] w-full sm:h-[240px]"
            role="img"
            aria-label=hist_label
        ></canvas>
        <p class="mt-1 text-[11px] leading-relaxed text-slate-500">
            "橫軸：等待秒數（每格 10 秒，標的是起點）；縱軸：車輛數。只統計已駛離的車；結束時仍在排隊、沒算進等待的車數：固定配時 "
            <span class="font-mono text-slate-300">{unfinished_f}</span>
            " 輛、智慧配時 "
            <span class="font-mono text-slate-300">{unfinished_s}</span>
            " 輛。"
        </p>

        <details class="mt-3 rounded-lg border border-white/[0.06] bg-ink-900/40 p-3">
            <summary class="cursor-pointer text-xs font-medium text-slate-300 focus-visible:outline focus-visible:outline-2 focus-visible:outline-ns">
                "以表格查看全部數字"
            </summary>
            <div class="mt-3 overflow-x-auto">
                <table class="w-full min-w-[420px] text-left text-xs">
                    <caption class="sr-only">"固定配時與智慧配時的實驗指標"</caption>
                    <thead class="text-slate-500">
                        <tr>
                            <th scope="col" class="py-1 pr-3 font-medium">"指標"</th>
                            <th scope="col" class="py-1 pr-3 text-right font-medium">"固定配時"</th>
                            <th scope="col" class="py-1 text-right font-medium">"智慧配時"</th>
                        </tr>
                    </thead>
                    <tbody class="font-mono tabular-nums text-slate-200">
                        {details
                            .into_iter()
                            .map(|(k, a, b)| {
                                view! {
                                    <tr class="border-t border-white/[0.05]">
                                        <th scope="row" class="py-1 pr-3 font-sans font-normal text-slate-400">{k}</th>
                                        <td class="py-1 pr-3 text-right">{a}</td>
                                        <td class="py-1 text-right">{b}</td>
                                    </tr>
                                }
                            })
                            .collect_view()}
                    </tbody>
                </table>
                <table class="mt-4 w-full min-w-[420px] text-left text-xs">
                    <caption class="sr-only">"等待時間分布"</caption>
                    <thead class="text-slate-500">
                        <tr>
                            <th scope="col" class="py-1 pr-3 font-medium">"等待（秒）"</th>
                            <th scope="col" class="py-1 pr-3 text-right font-medium">"固定配時（輛）"</th>
                            <th scope="col" class="py-1 text-right font-medium">"智慧配時（輛）"</th>
                        </tr>
                    </thead>
                    <tbody class="font-mono tabular-nums text-slate-200">
                        {hist
                            .iter()
                            .map(|r| {
                                view! {
                                    <tr class="border-t border-white/[0.05]">
                                        <th scope="row" class="py-1 pr-3 font-sans font-normal text-slate-400">
                                            {format!("{}–{}", r.from_s, r.to_s)}
                                        </th>
                                        <td class="py-1 pr-3 text-right">{fmt_int(r.fixed)}</td>
                                        <td class="py-1 text-right">{fmt_int(r.smart)}</td>
                                    </tr>
                                }
                            })
                            .collect_view()}
                    </tbody>
                </table>
            </div>
        </details>

        <h3 class="mb-2 mt-4 text-xs font-semibold text-slate-300">"實測運算耗時"</h3>
        <dl class="grid grid-cols-2 gap-2 sm:grid-cols-3 lg:grid-cols-6">
            <TimingItem label="批次模擬（兩模式）" value=fmt_ms(t.simulate_ms) />
            <TimingItem label="寫入 SQLite" value=fmt_ms(t.store_ms) />
            <TimingItem label="DuckDB 分析與匯出" value=fmt_ms(t.analyze_ms) />
            <TimingItem label="模擬加速" value=fmt_speedup(t.speedup) />
            <TimingItem
                label="寫入列數"
                value=format!("{} 秒＋{} 台", fmt_int(exp.tick_rows), fmt_int(exp.vehicle_rows))
            />
            <TimingItem label="DuckDB 版本" value=exp.duckdb_version.clone() />
        </dl>

        <h3 class="mb-2 mt-4 text-xs font-semibold text-slate-300">"下載這次實驗的原始資料"</h3>
        <div class="flex flex-wrap gap-2">
            {links
                .into_iter()
                .map(|(label, f, tb)| {
                    view! {
                        <a class=LINK_CLASS href=export_url(id, f, tb) download>{label}</a>
                    }
                })
                .collect_view()}
        </div>
    }
}

#[component]
pub fn ExperimentPanel() -> impl IntoView {
    let sig = expect_context::<Sig>();
    let selected = RwSignal::new(None::<u64>);

    // 選到的那一次；沒選或選的不在列表裡就取最新（列表新的在前）。只看新模型（交流道）的實驗
    let current = Memo::new(move |_| {
        sig.experiments.with(|l| {
            l.as_ref().and_then(|l| {
                let list = interchange_only(l);
                selected
                    .get()
                    .and_then(|id| list.iter().copied().find(|e| e.id == id))
                    .or_else(|| list.first().copied())
                    .cloned()
            })
        })
    });
    let pair = Memo::new(move |_| {
        let cur = current.get()?;
        sig.experiments.with(|l| {
            l.as_ref().and_then(|l| {
                let list = interchange_only(l);
                find_other_layout(&list, &cur).cloned()
            })
        })
    });

    view! {
        <Panel title="對照實驗" hint="同種子：固定 vs 智慧、改善前 vs 改善後（唯讀）">
            <div class="mb-3 flex flex-wrap items-center gap-2">
                {move || {
                    sig.experiments
                        .with(|l| {
                            l.as_ref()
                                .filter(|l| !interchange_only(l).is_empty())
                                .map(|l| {
                                    let opts: Vec<(u64, String)> = interchange_only(l)
                                        .into_iter()
                                        .map(|e| (e.id, option_label(e)))
                                        .collect();
                                    view! {
                                        <label class="flex min-w-0 items-center gap-2 text-xs text-slate-400">
                                            "實驗"
                                            <select
                                                class="min-h-11 min-w-0 max-w-full rounded-lg border border-white/10 bg-ink-800 px-2 text-xs text-slate-200 focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ns"
                                                on:change=move |ev| selected.set(event_target_value(&ev).parse().ok())
                                                prop:value=move || {
                                                    current.get().map(|e| e.id.to_string()).unwrap_or_default()
                                                }
                                            >
                                                {opts
                                                    .into_iter()
                                                    .map(|(id, label)| {
                                                        view! { <option value=id.to_string()>{label}</option> }
                                                    })
                                                    .collect_view()}
                                            </select>
                                        </label>
                                    }
                                })
                        })
                }}
                <button
                    type="button"
                    class="min-h-11 rounded-lg border border-white/10 bg-ink-800 px-3 text-xs text-slate-200 hover:bg-ink-700 disabled:cursor-wait disabled:opacity-60 focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ns"
                    prop:disabled=move || sig.exp_busy.get()
                    on:click=move |_| refresh_experiments(sig)
                >
                    {move || if sig.exp_busy.get() { "讀取中…" } else { "重新整理" }}
                </button>
            </div>

            {move || {
                sig.exp_error
                    .get()
                    .map(|e| {
                        view! {
                            <p role="alert" class="mb-3 rounded-lg border border-sig-red/40 bg-sig-red/10 px-3 py-2 text-xs text-red-200">
                                "讀取實驗結果失敗：" {e}
                            </p>
                        }
                    })
            }}

            {move || match (current.get(), sig.experiments.with(|l| l.is_some())) {
                (Some(e), _) => view! { <ExperimentBody exp=e pair=pair.get() /> }.into_any(),
                (None, true) => {
                    let enabled = sig.experiments.with(|l| l.as_ref().is_some_and(|l| l.run_enabled));
                    view! {
                        <div class="rounded-lg border border-dashed border-white/10 px-4 py-6 text-center text-sm text-slate-400">
                            <p>"還沒有實驗結果。"</p>
                            {(!enabled)
                                .then(|| {
                                    view! {
                                        <p class="mt-1 text-xs text-slate-500">"執行實驗需要管理 token，展示期間關閉。"</p>
                                    }
                                })}
                        </div>
                    }
                        .into_any()
                }
                (None, false) => {
                    if sig.exp_error.with(|e| e.is_some()) {
                        ().into_any()
                    } else {
                        view! { <p class="text-xs text-slate-500">"讀取中…"</p> }.into_any()
                    }
                }
            }}

            {move || {
                (current.get().is_some() && sig.experiments.with(|l| l.as_ref().is_some_and(|l| !l.run_enabled)))
                    .then(|| {
                        view! {
                            <p class="mt-3 text-[11px] text-slate-500">"執行實驗需要管理 token，展示期間關閉；這裡只顯示已有的結果。"</p>
                        }
                    })
            }}
        </Panel>
    }
}
