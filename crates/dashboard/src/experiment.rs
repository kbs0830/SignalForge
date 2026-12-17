//! 「實驗結果」區塊：先給一句由資料產生的結論與成對長條圖，單次實驗的完整明細收在摺疊區裡。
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
use crate::exp_sum::{Group, Summary, conclude, observations, summarize};
use crate::gfx::{Ctx2dExt, Fit, Rgb, context_2d, fit_canvas, rgba};
use crate::net::fetch_experiments;
use crate::state::Sig;

/// 固定配時用 fixed-gray，智慧配時用 sign-green（與主題變數一致）。
const FIXED_RGB: Rgb = (123, 129, 137);
const SMART_RGB: Rgb = (10, 107, 74);
const INK: &str = "rgba(36,39,43,0.95)";
const INK2: &str = "rgba(90,96,104,0.95)";
const RULE: &str = "rgba(36,39,43,0.16)";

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
        "#{}・{}・{}・種子 {}・{} 秒・{}",
        e.id,
        e.layout.map_or("—", |l| l.label()),
        e.scenario.label(),
        e.seed,
        e.duration_s,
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
            ctx.line_c(RULE, 1.0, 0.0, y0.round() + 0.5, w, y0.round() + 0.5);
        }
        ctx.text_at(
            &format!("{}（{}）", r.label, r.unit),
            0.0,
            y0 + 14.0,
            13.0,
            "600",
            INK,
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
                ctx.text_at("—", 2.0, cy, 13.0, "400", INK2, "left");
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
                13.0,
                "600",
                INK,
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
            INK2,
            "center",
        );
        return;
    }

    let small = w < 420.0;
    let (ml, mr, mt, mb) = (if small { 38.0 } else { 44.0 }, 8.0, 10.0, 40.0);
    let (px0, px1, py0, py1) = (ml, w - mr, mt, h - mb);
    let (pw, ph) = (px1 - px0, py1 - py0);
    if pw < 20.0 || ph < 20.0 {
        return;
    }
    let label_px = 13.0;

    let peak = rows.iter().map(|r| r.fixed.max(r.smart)).max().unwrap_or(0);
    let y_max = nice_ceil(peak as f64);
    let y_of = |v: f64| py1 - (v / y_max) * ph;

    for frac in [0.0, 0.5, 1.0] {
        let v = y_max * frac;
        let y = y_of(v);
        ctx.line_c(
            if frac == 0.0 {
                "rgba(36,39,43,0.45)"
            } else {
                RULE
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
            INK2,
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
                h - 24.0,
                label_px,
                "400",
                INK2,
                "center",
            );
        }
    }
    ctx.text_at(
        "等待秒數（每格 10 秒，標起點）",
        (px0 + px1) / 2.0,
        h - 8.0,
        label_px,
        "400",
        INK2,
        "center",
    );
    let _ = py0;
}

// ---------------------------------------------------------------- 元件

fn trend_class(t: Option<Trend>) -> &'static str {
    match t {
        Some(Trend::Improved) => "text-sign-green",
        Some(Trend::Worse) => "text-stop-red",
        Some(Trend::Same) => "text-asphalt",
        None => "text-asphalt-2",
    }
}

#[component]
fn Legend() -> impl IntoView {
    view! {
        <div class="flex flex-wrap items-center gap-x-5 gap-y-1 text-note text-asphalt">
            <span class="inline-flex items-center gap-2">
                <span class="h-2.5 w-4" style="background:rgb(123,129,137)"></span>
                "固定配時"
            </span>
            <span class="inline-flex items-center gap-2">
                <span class="h-2.5 w-4" style="background:rgb(10,107,74)"></span>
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
        <li class="border border-kerb bg-paint p-3">
            <p class="stat-label">{row.label}<span class="ml-1.5 text-asphalt-2">{dir}</span></p>
            <p class="mt-1 flex items-baseline gap-2">
                <span class=format!("text-head font-bold leading-none tabular-nums {color}")>{pct}</span>
                <span class=format!("text-note font-medium {color}")>{word}</span>
            </p>
            <p class="mt-1.5 text-note leading-snug text-asphalt-2">{detail}</p>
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
        <ul class="divide-y divide-kerb border border-kerb bg-paint">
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
                            <p class="min-w-0 text-note leading-snug text-asphalt">{r.label}</p>
                            <p class=format!("text-right text-note font-semibold tabular-nums sm:order-last {color}")>{change}</p>
                            <div class="col-span-2 flex flex-col gap-1 sm:col-span-1">
                                <div class="flex items-center gap-2">
                                    <div class="h-2 min-w-0 flex-1 bg-pave">
                                        <div class="h-2 bg-fixed-gray" style=format!("width:{fw}")></div>
                                    </div>
                                    <span class="w-14 text-right num text-note tabular-nums text-asphalt">{fv}</span>
                                </div>
                                <div class="flex items-center gap-2">
                                    <div class="h-2 min-w-0 flex-1 bg-pave">
                                        <div class="h-2 bg-sign-green" style=format!("width:{sw}")></div>
                                    </div>
                                    <span class="w-14 text-right num text-note tabular-nums text-asphalt">{sv}</span>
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
        <div class="border border-kerb bg-paint px-3 py-2">
            <dt class="stat-label">{label}</dt>
            <dd class="mt-0.5 num text-body tabular-nums text-asphalt">{value}</dd>
        </div>
    }
}

const LINK_CLASS: &str = "linkbtn";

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
        <dl class="mb-3 flex flex-wrap gap-x-6 gap-y-1 text-note">
            {info
                .into_iter()
                .map(|(k, v)| {
                    view! {
                        <div class="flex min-w-0 items-baseline gap-1.5">
                            <dt class="text-asphalt-2">{k}</dt>
                            <dd class="min-w-0 break-words num tabular-nums text-asphalt">{v}</dd>
                        </div>
                    }
                })
                .collect_view()}
        </dl>

        <h3 class="mb-2 text-note font-semibold text-asphalt">"智慧配時相對固定配時的變化"</h3>
        <ul class="grid grid-cols-2 gap-2 sm:grid-cols-3 lg:grid-cols-6">
            {rows.iter().cloned().map(|r| view! { <DeltaCard row=r /> }).collect_view()}
        </ul>
        <p class="mt-2 text-note leading-relaxed text-asphalt-2">
            "百分比 = (智慧 − 固定) ÷ 固定，照實驗數字計算；變差也照實顯示。「—」表示沒有值或固定值為 0。"
        </p>

        <h3 class="mb-2 mt-4 text-note font-semibold text-asphalt">"改善前 vs 改善後（同情境、同種子）"</h3>
        {match compare {
            Some((bid, aid, rows)) => {
                view! {
                    <div class="overflow-x-auto border border-kerb bg-paint">
                        <table class="w-full min-w-[460px] text-left text-note">
                            <caption class="sr-only">"改善前與改善後的實驗指標"</caption>
                            <thead class="text-asphalt-2">
                                <tr>
                                    <th scope="col" class="px-3 py-1.5 font-medium">"指標"</th>
                                    <th scope="col" class="px-2 py-1.5 text-right font-medium">"前・固定"</th>
                                    <th scope="col" class="px-2 py-1.5 text-right font-medium">"前・智慧"</th>
                                    <th scope="col" class="px-2 py-1.5 text-right font-medium">"後・固定"</th>
                                    <th scope="col" class="px-3 py-1.5 text-right font-medium">"後・智慧"</th>
                                </tr>
                            </thead>
                            <tbody class="num tabular-nums text-asphalt">
                                {rows
                                    .into_iter()
                                    .map(|(k, c)| {
                                        view! {
                                            <tr class="border-t border-kerb">
                                                <th scope="row" class="px-3 py-1.5 font-sans font-normal text-asphalt-2">{k}</th>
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
                    <p class="mt-2 text-note leading-relaxed text-asphalt-2">
                        {format!("改善前 = 實驗 #{bid}、改善後 = 實驗 #{aid}。數字照實驗結果，沒有挑選；改善後不一定每項都較好，以上表為準。")}
                    </p>
                }
                    .into_any()
            }
            None => {
                view! {
                    <p class="border border-dashed border-kerb px-3 py-3 text-note text-asphalt-2">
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
                        <h3 class="text-note font-semibold text-asphalt">"依路線的平均等待（一般車輛，秒）"</h3>
                        <Legend />
                    </div>
                    <RouteTable rows=route.clone() />
                    <p class="mt-2 text-note leading-relaxed text-asphalt-2">
                        "路線依進入點與第一個路口的去向分 12 類；只算已駛離的車，沒有車的類別顯示「—」。百分比 = (智慧 − 固定) ÷ 固定。"
                    </p>
                }
            })}

        <div class="mt-4 flex flex-wrap items-baseline justify-between gap-2">
            <h3 class="text-note font-semibold text-asphalt">"指標對照"</h3>
            <Legend />
        </div>
        <canvas
            node_ref=cmp_ref
            class="mt-2 block h-[400px] w-full"
            role="img"
            aria-label=cmp_label
        ></canvas>
        <p class="mt-1 text-note text-asphalt-2">"每組指標單位不同，各用自己的比例尺（長條長度只在同一組內比較）。"</p>

        <div class="mt-4 flex flex-wrap items-baseline justify-between gap-2">
            <h3 class="text-note font-semibold text-asphalt">"等待時間分布（一般車輛）"</h3>
            <Legend />
        </div>
        <canvas
            node_ref=hist_ref
            class="mt-2 block h-[200px] w-full sm:h-[240px]"
            role="img"
            aria-label=hist_label
        ></canvas>
        <p class="mt-1 text-note leading-relaxed text-asphalt-2">
            "橫軸：等待秒數（每格 10 秒，標的是起點）；縱軸：車輛數。只統計已駛離的車；結束時仍在排隊、沒算進等待的車數：固定配時 "
            <span class="num text-asphalt">{unfinished_f}</span>
            " 輛、智慧配時 "
            <span class="num text-asphalt">{unfinished_s}</span>
            " 輛。"
        </p>

        <details class="mt-3 border border-kerb bg-paint p-3">
            <summary class="cursor-pointer text-note font-medium text-asphalt focus-visible:outline focus-visible:outline-2 focus-visible:outline-ns">
                "以表格查看全部數字"
            </summary>
            <div class="mt-3 overflow-x-auto">
                <table class="w-full min-w-[420px] text-left text-note">
                    <caption class="sr-only">"固定配時與智慧配時的實驗指標"</caption>
                    <thead class="text-asphalt-2">
                        <tr>
                            <th scope="col" class="py-1 pr-3 font-medium">"指標"</th>
                            <th scope="col" class="py-1 pr-3 text-right font-medium">"固定配時"</th>
                            <th scope="col" class="py-1 text-right font-medium">"智慧配時"</th>
                        </tr>
                    </thead>
                    <tbody class="num tabular-nums text-asphalt">
                        {details
                            .into_iter()
                            .map(|(k, a, b)| {
                                view! {
                                    <tr class="border-t border-kerb">
                                        <th scope="row" class="py-1 pr-3 font-sans font-normal text-asphalt-2">{k}</th>
                                        <td class="py-1 pr-3 text-right">{a}</td>
                                        <td class="py-1 text-right">{b}</td>
                                    </tr>
                                }
                            })
                            .collect_view()}
                    </tbody>
                </table>
                <table class="mt-4 w-full min-w-[420px] text-left text-note">
                    <caption class="sr-only">"等待時間分布"</caption>
                    <thead class="text-asphalt-2">
                        <tr>
                            <th scope="col" class="py-1 pr-3 font-medium">"等待（秒）"</th>
                            <th scope="col" class="py-1 pr-3 text-right font-medium">"固定配時（輛）"</th>
                            <th scope="col" class="py-1 text-right font-medium">"智慧配時（輛）"</th>
                        </tr>
                    </thead>
                    <tbody class="num tabular-nums text-asphalt">
                        {hist
                            .iter()
                            .map(|r| {
                                view! {
                                    <tr class="border-t border-kerb">
                                        <th scope="row" class="py-1 pr-3 font-sans font-normal text-asphalt-2">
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

        <h3 class="mb-2 mt-4 text-note font-semibold text-asphalt">"實測運算耗時"</h3>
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

        <h3 class="mb-2 mt-4 text-note font-semibold text-asphalt">"下載這次實驗的原始資料"</h3>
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

/// 一組（情境 × 配置）的成對長條：固定與智慧的平均等待，比例尺全部共用。
#[component]
fn GroupBars(group: Group, max: f64) -> impl IntoView {
    let pct = |v: f64| format!("{:.1}%", (v / max * 100.0).clamp(0.5, 100.0));
    let change = group.change_pct();
    let tone = if change < 0.0 {
        "text-sign-green"
    } else {
        "text-stop-red"
    };
    let rows = [
        ("固定", "bar bar-fixed", group.fixed_wait),
        ("智慧", "bar bar-smart", group.smart_wait),
    ];
    let ramp = format!(
        "{:.0}／{:.0} 秒",
        group.fixed_ramp_s.round(),
        group.smart_ramp_s.round()
    );
    view! {
        <li class="border-t border-kerb py-3">
            <div class="flex flex-wrap items-baseline justify-between gap-x-4">
                <p class="text-body font-bold">
                    {group.label()}
                    <span class=format!("num ml-3 {tone}")>{signed(change)}</span>
                </p>
                <p class="note" title="每次實驗下匝道排隊超過停等區（回堵到國道）的秒數平均，固定配時對智慧配時">
                    "匝道回堵 " <span class="num font-bold text-asphalt">{ramp}</span>
                </p>
            </div>
            <div class="mt-1.5 grid grid-cols-[2.5rem_minmax(0,1fr)_4.5rem] items-center gap-x-3 gap-y-1">
                {rows
                    .into_iter()
                    .map(|(name, cls, v)| {
                        view! {
                            <span class="note">{name}</span>
                            <span class="block min-w-0">
                                <span class=cls style=format!("display:block;width:{}", pct(v))></span>
                            </span>
                            <span class="num text-right text-body font-bold">{format!("{v:.1} 秒")}</span>
                        }
                    })
                    .collect_view()}
            </div>
        </li>
    }
}

fn signed(pct: f64) -> String {
    let r = pct.round();
    if r < 0.0 {
        format!("−{}%", -r)
    } else if r > 0.0 {
        format!("+{r}%")
    } else {
        "0%".to_string()
    }
}

/// 結論：一句由資料產生的話、一個大數字、取捨，加上成對長條圖。
#[component]
fn Conclusion(summary: Summary) -> impl IntoView {
    let c = conclude(&summary);
    let max = summary
        .groups
        .iter()
        .flat_map(|g| [g.fixed_wait, g.smart_wait])
        .fold(0.0_f64, f64::max)
        .max(1.0);
    view! {
        <p class="mt-3 max-w-[64rem] text-head font-bold leading-snug sm:text-figure sm:leading-tight">{c.headline}</p>
        <div class="mt-6 grid gap-x-12 gap-y-6 lg:grid-cols-[minmax(0,1fr)_minmax(0,1.3fr)]">
            <div class="min-w-0">
                {c
                    .hero
                    .map(|(v, cap)| {
                        view! {
                            <p class="num text-figure font-bold text-sign-green">{v}</p>
                            <p class="note mt-1">{cap}</p>
                        }
                    })}
                <ul class="mt-4 space-y-2">
                    {c.lines.into_iter().map(|l| view! { <li class="text-body">{l}</li> }).collect_view()}
                </ul>
            </div>
            <div class="min-w-0">
                <div class="flex flex-wrap items-baseline justify-between gap-x-4 gap-y-1">
                    <p class="text-lead font-bold">"平均等待"</p>
                    <p class="note inline-flex items-center gap-4">
                        <span class="inline-flex items-center gap-1.5">
                            <span class="inline-block h-3 w-4 bg-fixed-gray"></span>
                            "固定配時"
                        </span>
                        <span class="inline-flex items-center gap-1.5">
                            <span class="inline-block h-3 w-4 bg-sign-green"></span>
                            "智慧配時"
                        </span>
                    </p>
                </div>
                <ul class="mt-1" aria-label="各情境的平均等待，固定配時對智慧配時">
                    {summary
                        .groups
                        .into_iter()
                        .map(|g| view! { <GroupBars group=g max=max /> })
                        .collect_view()}
                </ul>
            </div>
        </div>
        <p class="note mt-3 max-w-[60rem]">{c.basis}</p>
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
    let summary = Memo::new(move |_| {
        sig.experiments
            .with(|l| l.as_ref().map(|l| summarize(&observations(l))))
    });

    view! {
        <section class="blk mt-14" aria-labelledby="exp-title">
            <h2 id="exp-title" class="blk-title">"實驗結果"</h2>
            {move || match summary.get() {
                Some(Some(s)) => view! { <Conclusion summary=s /> }.into_any(),
                Some(None) => {
                    view! { <p class="mt-3 text-lead">"還沒有足夠的實驗。"</p> }.into_any()
                }
                None if sig.exp_error.with(|e| e.is_some()) => ().into_any(),
                None => view! { <p class="note mt-3">"讀取中"</p> }.into_any(),
            }}
            {move || {
                sig.exp_error
                    .get()
                    .map(|e| {
                        view! {
                            <p role="alert" class="strip strip-red mt-3">
                                "讀取實驗結果失敗：" {e}
                            </p>
                        }
                    })
            }}

            <details class="fold mt-4">
                <summary>"單次實驗明細"</summary>
                <div class="pb-2 pt-2">
                    {move || {
                        sig.experiments
                            .with(|l| {
                                l.as_ref()
                                    .map(interchange_only)
                                    .filter(|v| !v.is_empty())
                                    .map(|v| {
                                        let (lo, hi) = (
                                            v.iter().map(|e| e.id).min().unwrap_or(0),
                                            v.iter().map(|e| e.id).max().unwrap_or(0),
                                        );
                                        view! {
                                            <p class="note mb-2 max-w-[60rem]">
                                                {format!(
                                                    "這裡列出全部 {} 次實驗紀錄（編號 {lo}–{hi}），含不同秒數（選單裡每筆都標了秒數）、不同時間重跑的批次、手動調過車流的；上面「實驗結果」的平均只取其中標明編號的那一批。",
                                                    v.len()
                                                )}
                                            </p>
                                        }
                                    })
                            })
                    }}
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
                                                <label class="flex min-w-0 items-center gap-2 text-body">
                                                    "實驗"
                                                    <select
                                                        class="field"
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
                            class="quiet"
                            prop:disabled=move || sig.exp_busy.get()
                            on:click=move |_| refresh_experiments(sig)
                        >
                            {move || if sig.exp_busy.get() { "讀取中" } else { "重新整理" }}
                        </button>
                    </div>

                    {move || match (current.get(), sig.experiments.with(|l| l.is_some())) {
                        (Some(e), _) => view! { <ExperimentBody exp=e pair=pair.get() /> }.into_any(),
                        (None, true) => {
                            let enabled = sig.experiments.with(|l| l.as_ref().is_some_and(|l| l.run_enabled));
                            view! {
                                <div class="border-t border-kerb py-4">
                                    <p>"還沒有實驗結果。"</p>
                                    {(!enabled)
                                        .then(|| {
                                            view! { <p class="note mt-1">"執行實驗需要管理 token，展示期間關閉。"</p> }
                                        })}
                                </div>
                            }
                                .into_any()
                        }
                        (None, false) => ().into_any(),
                    }}

                    {move || {
                        (current.get().is_some() && sig.experiments.with(|l| l.as_ref().is_some_and(|l| !l.run_enabled)))
                            .then(|| {
                                view! {
                                    <p class="note mt-3">"執行實驗需要管理 token，展示期間關閉；這裡只顯示已有的結果。"</p>
                                }
                            })
                    }}
                </div>
            </details>
        </section>
    }
}
