//! 儀表板的 Leptos 元件（控制區在 `controls.rs`，實驗區在 `experiment.rs`）。
//! 文字數據用 signal；畫布由 `app.rs` 的主迴圈直接更新。

use leptos::prelude::*;
use signalforge_shared::api::{EventKind, IntersectionState, LiveState};
use signalforge_shared::geo::{Arm, Junction, Link};
use signalforge_shared::types::{Direction, SignalState};
use wasm_bindgen::JsValue;

use crate::link_fmt::{fmt_rtt, fmt_size_compare, short_fingerprint};
use crate::net::ConnStatus;
use crate::state::{Refs, Sig, ToastKind, View};

// ---------------------------------------------------------------- 格式化小工具

fn fmt_num(v: Option<f64>, decimals: usize) -> String {
    match v {
        Some(v) if v.is_finite() => format!("{v:.decimals$}"),
        _ => "—".to_string(),
    }
}

fn fmt_uptime(secs: u64) -> String {
    match secs {
        0..=59 => format!("{secs} 秒"),
        60..=3599 => format!("{} 分 {} 秒", secs / 60, secs % 60),
        _ => format!("{} 小時 {} 分", secs / 3600, secs % 3600 / 60),
    }
}

fn clock_hms(ms: u64) -> String {
    let d = js_sys::Date::new(&JsValue::from_f64(ms as f64));
    format!(
        "{:02}:{:02}:{:02}",
        d.get_hours(),
        d.get_minutes(),
        d.get_seconds()
    )
}

/// 平均等待 = `total_wait_s ÷ passed`。還沒有任何車通過時沒有意義，回傳 `None`。
pub fn avg_wait(total_wait_s: u64, passed: u64) -> Option<f64> {
    (passed > 0).then(|| total_wait_s as f64 / passed as f64)
}

/// 號誌狀態的文字、剩餘秒數與顏色（Tailwind class）。
pub fn signal_view(inter: &IntersectionState) -> (String, u8, &'static str) {
    let label = |p: u8| {
        inter
            .phases
            .get(usize::from(p))
            .map_or(String::new(), |p| p.label.clone())
    };
    let rem = inter.signal.remaining();
    match inter.signal {
        SignalState::Green { phase, .. } => (format!("綠燈・{}", label(phase)), rem, "sig-green"),
        SignalState::Yellow { phase, .. } => (format!("黃燈・{}", label(phase)), rem, "sig-yellow"),
        SignalState::AllRed { .. } => ("全紅清空".to_string(), rem, "sig-red"),
        SignalState::Pedestrian { .. } => ("行人時相（全紅）".to_string(), rem, "sky-300"),
        SignalState::Ambulance { phase, .. } => {
            (format!("救護車優先・{}", label(phase)), rem, "amb-blue")
        }
    }
}

fn live_map<T: Send + Sync + 'static>(
    sig: Sig,
    f: impl Fn(&LiveState) -> T + Send + Sync + 'static,
) -> Signal<Option<T>> {
    let live = sig.live;
    Signal::derive(move || live.with(|l| l.as_ref().map(&f)))
}

// ---------------------------------------------------------------- 通用元件

#[component]
pub(crate) fn Panel(
    #[prop(into)] title: String,
    #[prop(optional)] hint: &'static str,
    #[prop(optional, into)] class: String,
    children: Children,
) -> impl IntoView {
    view! {
        <section class=format!("panel p-3 sm:p-4 {class}")>
            <div class="mb-3 flex items-baseline justify-between gap-3">
                <h2 class="panel-title">{title}</h2>
                <span class="truncate text-[11px] text-slate-500">{hint}</span>
            </div>
            {children()}
        </section>
    }
}

// ---------------------------------------------------------------- 頁首

#[component]
pub fn Header() -> impl IntoView {
    let sig = expect_context::<Sig>();
    let tick = live_map(sig, |s| s.tick);
    view! {
        <header class="sticky top-0 z-30 border-b border-white/[0.06] bg-ink-950/85 backdrop-blur-md">
            <div class="mx-auto flex max-w-[1520px] items-center justify-between gap-3 px-3 py-2.5 sm:px-5">
                <div class="flex min-w-0 items-center gap-3">
                    <svg class="h-8 w-8 flex-none" viewBox="0 0 32 32" aria-hidden="true">
                        <rect x="9" y="2" width="14" height="28" rx="5" fill="#0b1015" stroke="#3a4754" stroke-width="1.5" />
                        <circle cx="16" cy="9" r="3.2" fill="#ff4d4f" />
                        <circle cx="16" cy="16" r="3.2" fill="#6b5a1f" />
                        <circle cx="16" cy="23" r="3.2" fill="#2fd68b" />
                    </svg>
                    <div class="min-w-0 leading-tight">
                        <h1 class="truncate text-[15px] font-semibold tracking-wide text-slate-100 sm:text-base">
                            "SignalForge "
                            <span class="font-medium text-slate-400">"中正路交流道"</span>
                        </h1>
                        <p class="truncate text-[11px] text-slate-500 sm:text-xs">"邊緣運算智慧號誌系統・高雄中正路交流道"</p>
                    </div>
                </div>
                <div class="flex flex-none items-center gap-3">
                    <span class="hidden text-xs tabular-nums text-slate-500 sm:inline">
                        {move || tick.get().map(|t| format!("tick {t}")).unwrap_or_default()}
                    </span>
                    <ConnBadge />
                </div>
            </div>
            <div class="mx-auto max-w-[1520px] px-3 pb-2 sm:px-5">
                <crate::lab::NavTabs lab=false />
            </div>
        </header>
    }
}

#[component]
fn ConnBadge() -> impl IntoView {
    let sig = expect_context::<Sig>();
    let conn = sig.conn;
    view! {
        <span
            role="status"
            class=move || {
                let tone = match conn.get() {
                    ConnStatus::Connected => "border-sig-green/30 bg-sig-green/10 text-sig-green",
                    ConnStatus::Connecting | ConnStatus::Reconnecting => {
                        "border-sig-yellow/40 bg-sig-yellow/10 text-sig-yellow"
                    }
                };
                format!("inline-flex items-center gap-2 rounded-full border px-3 py-1 text-xs font-medium {tone}")
            }
        >
            <span
                class=move || {
                    match conn.get() {
                        ConnStatus::Connected => "h-2 w-2 rounded-full bg-sig-green",
                        _ => "h-2 w-2 rounded-full bg-sig-yellow blink",
                    }
                }
            ></span>
            {move || conn.get().label()}
        </span>
    }
}

// ---------------------------------------------------------------- 狀態橫幅

#[component]
pub fn Banners() -> impl IntoView {
    let sig = expect_context::<Sig>();
    let amb = live_map(sig, |s| s.ambulance);
    let offline = live_map(sig, |s| (!s.sensor.online, s.outage_left_s));
    let conn = sig.conn;
    view! {
        {move || {
            let (title, text) = match conn.get() {
                ConnStatus::Connected => return None,
                ConnStatus::Connecting => ("連線中", "正在連到控制器的即時串流（SSE），收到第一筆資料前畫面是空的。"),
                ConnStatus::Reconnecting => ("即時連線中斷", "自動重試中；畫面與數字停在最後一筆，不是現在的狀態。"),
            };
            Some(view! {
                <div class="banner border-sig-yellow/50 bg-sig-yellow/10 text-amber-100" role="status">
                    <span class="mt-1 h-2 w-2 flex-none rounded-full bg-sig-yellow blink"></span>
                    <p>
                        <span class="font-semibold">{title}</span>
                        "：" {text}
                    </p>
                </div>
            })
        }}
        {move || {
            amb.get()
                .flatten()
                .map(|a| {
                    let route = match a.direction {
                        Direction::NorthSouth => "下匝道路線（直行武營路）",
                        Direction::EastWest => "中正一路路線（經兩個路口）",
                    };
                    let at = match a.junction {
                        Some(j) => format!("目前在{}停止線", j.label()),
                        None => "目前在連接段上".to_string(),
                    };
                    let status = if a.prioritized {
                        "號誌正在讓路"
                    } else {
                        "固定配時不優先，照常等綠燈"
                    };
                    view! {
                        <div class="banner amb-banner" role="status">
                            <span class="amb-arrow text-lg leading-none">"▲"</span>
                            <p class="min-w-0 text-slate-100">
                                <span class="font-semibold">"救護車通過中・" {route}</span>
                                <span class="ml-2 text-sm text-slate-300">{at} "・" {status} "・已出現 " {a.waited_s} " 秒（含行駛與等燈）"</span>
                            </p>
                        </div>
                    }
                })
        }}
        {move || {
            offline
                .get()
                .filter(|(off, _)| *off)
                .map(|(_, left)| {
                    view! {
                        <div class="banner border-sig-yellow/50 bg-sig-yellow/10 text-amber-100" role="status">
                            <span class="mt-1 h-2 w-2 flex-none rounded-full bg-sig-yellow blink"></span>
                            <p>
                                <span class="font-semibold">"感知層離線"</span>
                                "：排隊數字是最後一筆，號誌退回固定秒數。"
                                {(left > 0).then(|| format!("（模擬斷線剩 {left} 秒）"))}
                            </p>
                        </div>
                    }
                })
        }}
    }
}

// ---------------------------------------------------------------- 場景

#[component]
pub fn ScenePanel() -> impl IntoView {
    let sig = expect_context::<Sig>();
    let refs = expect_context::<Refs>();
    let btn = move |label: &'static str, v: View| {
        view! {
            <button
                type="button"
                class=move || {
                    if sig.view.get() == v { "seg seg-on" } else { "seg" }
                }
                aria-pressed=move || (sig.view.get() == v).to_string()
                on:click=move |_| {
                    sig.view.set(v);
                    crate::gesture::reset(refs.scene.get_untracked(), sig.user_view);
                }
            >
                {label}
            </button>
        }
    };
    // 畫布掛上之後只掛一次手勢（拖曳、滾輪、雙指）
    let attached = std::cell::Cell::new(false);
    Effect::new(move |_| {
        if let Some(c) = refs.scene.get()
            && !attached.replace(true)
        {
            crate::gesture::attach(&c, sig.user_view);
        }
    });
    let zoom_btn = move |label: &'static str, aria: &'static str, factor: f64| {
        view! {
            <button
                type="button"
                class="seg seg-icon"
                aria-label=aria
                on:click=move |_| {
                    if let Some(c) = refs.scene.get_untracked() {
                        crate::gesture::zoom_by(&c, sig.user_view, factor);
                    }
                }
            >
                {label}
            </button>
        }
    };
    view! {
        <Panel title="交流道即時畫面" hint="北在上・車輛依後端每秒回報重建" class="order-1 lg:order-none">
            <div class="mb-2 flex flex-wrap items-center justify-between gap-2">
                <div class="seg-group" role="group" aria-label="場景鏡頭">
                    {btn("全景", View::Full)}
                    {btn("西側路口", View::West)}
                    {btn("東側路口", View::East)}
                </div>
                <div class="seg-group" role="group" aria-label="縮放與平移">
                    {zoom_btn("＋", "放大", 1.4)}
                    {zoom_btn("－", "縮小", 1.0 / 1.4)}
                    <button
                        type="button"
                        class="seg"
                        disabled=move || sig.user_view.get().is_default()
                        on:click=move |_| crate::gesture::reset(refs.scene.get_untracked(), sig.user_view)
                    >
                        "回到預設視角"
                    </button>
                </div>
            </div>
            <p class="mb-2 text-[11px] text-slate-500">
                "可拖曳平移、滾輪或雙指縮放・高架橋上的車只是風景，不代表數據"
            </p>
            <div class=move || {
                if sig.view.get() == View::Full { "scene-wrap" } else { "scene-wrap scene-zoom" }
            }>
                <canvas
                    node_ref=refs.scene
                    class="block h-full w-full cursor-grab touch-pan-y rounded-lg"
                    role="img"
                    aria-label="中正路交流道俯視動畫：兩個路口、連接段、下匝道與平面側車道的車流與號誌"
                ></canvas>
            </div>
        </Panel>
    }
}

// ---------------------------------------------------------------- 即時數據

#[component]
fn Stat(
    label: &'static str,
    #[prop(into)] value: Signal<String>,
    #[prop(optional)] unit: &'static str,
) -> impl IntoView {
    view! {
        <div class="min-w-0 rounded-lg border border-white/[0.06] bg-ink-900/60 px-3 py-2">
            <p class="stat-label">{label}</p>
            <p class="mt-0.5 flex items-baseline gap-1">
                <span class="text-xl font-bold leading-none tabular-nums text-slate-50">{move || value.get()}</span>
                <span class="text-[11px] text-slate-400">{unit}</span>
            </p>
        </div>
    }
}

#[component]
fn JunctionCard(junction: Junction) -> impl IntoView {
    let sig = expect_context::<Sig>();
    let i = junction.index();
    let sv = live_map(sig, move |s| signal_view(&s.intersections[i]));
    let queue = live_map(sig, move |s| s.intersections[i].queue_len());
    // 切換情境後顯示「本情境」數字，沒切換過就是全部累計；全部累計另列一行
    let epoch = sig.epoch;
    let shown = Signal::derive(move || {
        sig.live.with(|l| {
            l.as_ref().map(|s| {
                let inter = &s.intersections[i];
                match epoch.get() {
                    Some(e) => {
                        let x = e.since(s, i);
                        (x.passed, x.avg_wait_s, x.max_queue)
                    }
                    None => (
                        inter.passed,
                        avg_wait(inter.total_wait_s, inter.passed),
                        inter.max_queue,
                    ),
                }
            })
        })
    });
    let passed = Signal::derive(move || shown.get().map(|v| v.0));
    let avg = Signal::derive(move || shown.get().map(|v| v.1));
    let maxq = Signal::derive(move || shown.get().map(|v| v.2));
    let total_line = live_map(sig, move |s| {
        let inter = &s.intersections[i];
        format!(
            "全部累計：通過 {} 輛・平均等待 {} 秒・最大排隊 {} 輛",
            inter.passed,
            fmt_num(avg_wait(inter.total_wait_s, inter.passed), 1),
            inter.max_queue
        )
    });
    let arms = live_map(sig, move |s| {
        s.intersections[i]
            .arms
            .iter()
            .map(|a| (a.arm, a.queue, s.intersections[i].release.contains(a.arm)))
            .collect::<Vec<_>>()
    });
    view! {
        <div class="rounded-xl border border-white/[0.07] bg-ink-900/50 p-3">
            <div class="flex items-baseline justify-between gap-2">
                <h3 class="text-sm font-semibold text-slate-100">{junction.label()}</h3>
                <p class="min-w-0 truncate text-xs text-slate-400">
                    {move || sv.get().map(|(t, r, _)| format!("{t}　{r} 秒")).unwrap_or_else(|| "—".into())}
                </p>
            </div>
            <div class="mt-2 grid grid-cols-2 gap-2 sm:grid-cols-4">
                <Stat label="排隊" value=Signal::derive(move || queue.get().map_or("—".into(), |v| v.to_string())) unit="輛" />
                <Stat label="通過" value=Signal::derive(move || passed.get().map_or("—".into(), |v| v.to_string())) unit="輛" />
                <Stat label="平均等待" value=Signal::derive(move || fmt_num(avg.get().flatten(), 1)) unit="秒" />
                <Stat label="最大排隊" value=Signal::derive(move || maxq.get().map_or("—".into(), |v| v.to_string())) unit="輛" />
            </div>
            <p class="mt-1.5 text-[11px] leading-snug text-slate-500">
                {move || {
                    if epoch.get().is_some() { total_line.get().unwrap_or_default() } else { String::new() }
                }}
            </p>
            <ul class="mt-2.5 space-y-1.5">
                {Arm::ALL
                    .into_iter()
                    .map(|arm| {
                        let q = move || {
                            arms.get()
                                .and_then(|v| v.iter().find(|a| a.0 == arm).copied())
                                .map_or((0, false), |a| (a.1, a.2))
                        };
                        view! {
                            <li class="grid grid-cols-[6.5rem_minmax(0,1fr)_2rem] items-center gap-2 text-xs">
                                <span class="flex items-center gap-1.5 truncate text-slate-400">
                                    <span class=move || {
                                        if q().1 { "h-2 w-2 flex-none rounded-full bg-sig-green" } else { "h-2 w-2 flex-none rounded-full bg-sig-red/80" }
                                    }></span>
                                    {arm.label()}
                                </span>
                                <span class="h-2 rounded-sm bg-white/[0.05]">
                                    <span
                                        class="block h-2 rounded-sm bg-sky-400/80 transition-[width] duration-500"
                                        style=move || format!("width:{:.1}%", (f64::from(q().0) / 40.0 * 100.0).min(100.0))
                                    ></span>
                                </span>
                                <span class="text-right tabular-nums text-slate-200">{move || q().0}</span>
                            </li>
                        }
                    })
                    .collect_view()}
            </ul>
        </div>
    }
}

#[component]
fn LinkRow(link: Link) -> impl IntoView {
    let sig = expect_context::<Sig>();
    let d = live_map(sig, move |s| *s.link.get(link));
    view! {
        <li class="space-y-1">
            <div class="flex items-baseline justify-between gap-2 text-xs">
                <span class="text-slate-300">{link.label()}</span>
                <span class="tabular-nums text-slate-400">
                    {move || {
                        d.get()
                            .map(|d| format!("占用 {}／{}・行駛中 {}・累計滿載 {} 秒", d.occupancy, d.capacity, d.in_transit, d.full_s))
                            .unwrap_or_default()
                    }}
                </span>
            </div>
            <div class="h-2 rounded-sm bg-white/[0.05]">
                <div
                    class=move || {
                        match d.get() {
                            Some(d) if d.occupancy >= d.capacity && d.capacity > 0 => "h-2 rounded-sm bg-sig-red blink",
                            Some(d) if f64::from(d.occupancy) >= f64::from(d.capacity) * 0.6 => "h-2 rounded-sm bg-sig-yellow",
                            _ => "h-2 rounded-sm bg-sky-400/80",
                        }
                    }
                    style=move || {
                        let p = d.get().map_or(0.0, |d| if d.capacity == 0 { 0.0 } else { f64::from(d.occupancy) / f64::from(d.capacity) * 100.0 });
                        format!("width:{:.1}%", p.min(100.0))
                    }
                ></div>
            </div>
        </li>
    }
}

#[component]
pub fn StatsPanel() -> impl IntoView {
    let sig = expect_context::<Sig>();
    let epoch = sig.epoch;
    let live = sig.live;
    let conflicts = Signal::derive(move || {
        live.with(|l| {
            l.as_ref().map(|s| match epoch.get() {
                Some(e) => e.conflicts(s),
                None => s.weaving_conflicts,
            })
        })
    });
    let layout = live_map(sig, |s| s.layout);
    view! {
        <Panel title="即時數據" hint="全部來自感知層上報" class="order-3 lg:order-none">
            <p class="mb-2 text-xs text-slate-300" aria-live="polite">
                {move || {
                    let e = epoch.get();
                    let l = live.get();
                    match (e, l) {
                        (Some(e), Some(s)) => format!(
                            "統計範圍：本情境「{}」累計 {} 秒（切換情境時重新起算；各路口下方另列全部累計）",
                            e.scenario.label(),
                            e.secs(&s)
                        ),
                        _ => "統計範圍：全部累計（自感知層啟動或重置起算；切換情境後改為從切換那一刻起算）".to_string(),
                    }
                }}
            </p>
            <div class="grid gap-3 xl:grid-cols-2">
                <JunctionCard junction=Junction::W />
                <JunctionCard junction=Junction::E />
            </div>
            <div class="mt-3 grid gap-3 md:grid-cols-[minmax(0,1fr)_minmax(0,14rem)]">
                <div class="rounded-xl border border-white/[0.07] bg-ink-900/50 p-3">
                    <h3 class="mb-2 text-sm font-semibold text-slate-100">"連接段占用"</h3>
                    <ul class="space-y-2.5">
                        <LinkRow link=Link::Eastbound />
                        <LinkRow link=Link::Westbound />
                    </ul>
                    <p class="mt-2 text-[11px] leading-snug text-slate-500">
                        "占用 ＝ 行駛中的車 ＋ 下游路口被供車來向的排隊；滿載時上游要在停止線等。"
                    </p>
                </div>
                <div class="rounded-xl border border-white/[0.07] bg-ink-900/50 p-3">
                    <h3 class="text-sm font-semibold text-slate-100">"交織衝突"</h3>
                    <p class="mt-1 flex items-baseline gap-1.5">
                        <span class="text-3xl font-bold tabular-nums text-slate-50">
                            {move || conflicts.get().map_or("—".into(), |c| c.to_string())}
                        </span>
                        <span class="text-xs text-slate-400">{move || if epoch.get().is_some() { "次（本情境）" } else { "次（累計）" }}</span>
                    </p>
                    <p class="mt-1.5 text-[11px] leading-snug text-slate-500">
                        {move || match layout.get() {
                            Some(signalforge_shared::geo::Layout::After) => {
                                "改善後兩股車流分開放行，結構上不會有交織衝突。"
                            }
                            _ => "同一秒兩個來向各有一台交織動線的車駛離計一次。",
                        }}
                    </p>
                </div>
            </div>
        </Panel>
    }
}

#[component]
pub fn ChartPanel() -> impl IntoView {
    let refs = expect_context::<Refs>();
    view! {
        <Panel
            title="排隊歷史"
            hint="最近 3 分鐘・兩個路口總排隊"
            class="order-4 lg:order-none lg:flex lg:min-h-[240px] lg:grow lg:basis-0 lg:flex-col"
        >
            <div class="mb-2 flex flex-wrap items-center gap-x-5 gap-y-1 text-xs text-slate-300">
                <span class="inline-flex items-center gap-2">
                    <span class="h-0.5 w-4 rounded-sm bg-ns"></span>
                    "西側路口"
                </span>
                <span class="inline-flex items-center gap-2">
                    <span class="h-0.5 w-4 rounded-sm bg-ew"></span>
                    "東側路口"
                </span>
            </div>
            <div class="relative h-[170px] sm:h-[200px] lg:h-auto lg:min-h-[200px] lg:flex-1">
                <canvas
                    node_ref=refs.chart
                    class="absolute inset-0 block h-full w-full"
                    role="img"
                    aria-label="兩個路口總排隊台數的折線圖，最近三分鐘"
                ></canvas>
            </div>
        </Panel>
    }
}

// ---------------------------------------------------------------- 系統健康

#[component]
pub fn HealthPanel() -> impl IntoView {
    let sig = expect_context::<Sig>();
    let online = live_map(sig, |s| s.sensor.online);
    let age = live_map(sig, |s| s.sensor.last_report_age_ms);
    let health = sig.health;
    let sensor_line = move |f: fn(&signalforge_shared::api::SensorHealth) -> String| {
        move || {
            health.with(|h| {
                h.as_ref()
                    .map(|h| f(&h.sensor))
                    .unwrap_or_else(|| "—".to_string())
            })
        }
    };
    let transport_line = move |f: fn(&signalforge_shared::api::TransportInfo) -> String| {
        move || {
            health.with(|h| {
                h.as_ref()
                    .and_then(|h| h.sensor.transport.as_ref())
                    .map(f)
                    .unwrap_or_else(|| "—".to_string())
            })
        }
    };
    let ctrl_line = move |f: fn(&signalforge_shared::api::ControllerHealth) -> String| {
        move || {
            health.with(|h| {
                h.as_ref()
                    .map(|h| f(&h.controller))
                    .unwrap_or_else(|| "—".to_string())
            })
        }
    };
    view! {
        <Panel title="系統健康" hint="感知層與裝置段" class="order-6 lg:order-none">
            <div class="flex items-center justify-between gap-2">
                <p class="stat-label">"感知層（Raspberry Pi 模擬器）"</p>
                <span class=move || match online.get() {
                    Some(true) => "inline-flex items-center gap-1.5 text-xs font-medium text-sig-green",
                    Some(false) => "inline-flex items-center gap-1.5 text-xs font-medium text-sig-red",
                    None => "inline-flex items-center gap-1.5 text-xs font-medium text-slate-500",
                }>
                    {move || match online.get() {
                        Some(true) => "在線",
                        Some(false) => "離線",
                        None => "未知",
                    }}
                </span>
            </div>
            <dl class="mt-2.5 grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-1.5 text-xs">
                <dt class="text-slate-500">"裝置段協定"</dt>
                <dd class="truncate text-right font-mono text-slate-200">{sensor_line(|s| s.link.clone())}</dd>
                <dt class="text-slate-500">"最後上報"</dt>
                <dd class="text-right tabular-nums text-slate-200">
                    {move || age.get().flatten().map_or("—".to_string(), |ms| format!("{ms} ms 前"))}
                </dd>
                <dt class="text-slate-500">"CoAP 往返"</dt>
                <dd class="text-right tabular-nums text-slate-200">
                    {transport_line(|t| fmt_rtt(t.rtt_us))}
                </dd>
                <dt class="text-slate-500">"上報大小"</dt>
                <dd class="text-right text-slate-200">
                    {transport_line(|t| fmt_size_compare(t.report_cbor_bytes, t.report_json_bytes))}
                </dd>
                <dt class="text-slate-500">"握手次數"</dt>
                <dd class="text-right tabular-nums text-slate-200">{transport_line(|t| t.handshakes.to_string())}</dd>
                <dt class="text-slate-500">"對端憑證指紋"</dt>
                <dd class="truncate text-right font-mono text-slate-200">
                    {transport_line(|t| short_fingerprint(&t.peer_sha256))}
                </dd>
                <dt class="text-slate-500">"已收上報／遲到丟棄"</dt>
                <dd class="text-right tabular-nums text-slate-200">
                    {sensor_line(|s| format!("{} ／ {}", s.reports_received, s.reports_stale))}
                </dd>
                <dt class="text-slate-500">"控制器版本・運行"</dt>
                <dd class="truncate text-right tabular-nums text-slate-200">
                    {ctrl_line(|c| format!("{} ・ {}", c.version, fmt_uptime(c.uptime_s)))}
                </dd>
                <dt class="text-slate-500">"SSE 連線數"</dt>
                <dd class="text-right tabular-nums text-slate-200">{ctrl_line(|c| c.sse_clients.to_string())}</dd>
            </dl>
        </Panel>
    }
}

// ---------------------------------------------------------------- 效能

#[component]
fn Metric(
    label: &'static str,
    #[prop(into)] value: Signal<String>,
    #[prop(optional)] unit: &'static str,
    #[prop(into)] sub: Signal<String>,
) -> impl IntoView {
    view! {
        <div class="rounded-lg border border-white/[0.06] bg-ink-900/60 p-3">
            <p class="stat-label">{label}</p>
            <p class="mt-1 flex items-baseline gap-1">
                <span class="text-2xl font-bold leading-none tabular-nums text-slate-50">{move || { let v = value.get(); if v.is_empty() { "—".to_string() } else { v } }}</span>
                <span class="text-xs text-slate-400">{unit}</span>
            </p>
            <p class="mt-1.5 text-[11px] leading-snug text-slate-500">{move || sub.get()}</p>
        </div>
    }
}

#[component]
pub fn PerfPanel() -> impl IntoView {
    let sig = expect_context::<Sig>();
    let lat_last = Signal::derive(move || fmt_num(sig.latency_last.get(), 0));
    let lat_sub = Signal::derive(move || {
        let n = sig.latency_n.get();
        if n == 0 {
            "等待時鐘差量測與第一筆推播".to_string()
        } else {
            format!("近 {n} 筆平均 {} ms", fmt_num(sig.latency_avg.get(), 1))
        }
    });
    let fps = Signal::derive(move || fmt_num(sig.fps.get().map(|f| f.median_fps), 0));
    let fps_sub = Signal::derive(move || match sig.fps.get() {
        Some(f) => format!(
            "最近 2 秒中位數（{} 幀），p95 幀間隔 {:.1} ms。瀏覽器實測，受螢幕更新率限制",
            f.n, f.p95_ms
        ),
        None => "量測中（收集最近 2 秒的幀間隔）".to_string(),
    });
    let frame = Signal::derive(move || match sig.frame.get() {
        Some(f) => format!("{:.1}", f.p50_ms),
        None => "—".to_string(),
    });
    let frame_sub = Signal::derive(move || match sig.frame.get() {
        Some(f) => format!(
            "p99 {:.1} ms・最大 {:.1} ms（更新＋繪製）",
            f.p99_ms, f.max_ms
        ),
        None => "量測中".to_string(),
    });
    let clock_line = Signal::derive(move || match sig.clock.get() {
        Some(c) => format!(
            "時鐘差 {:+.0} ms（取 RTT 最小樣本：{:.0} ms，每 30 秒重估）",
            c.offset_ms, c.rtt_ms
        ),
        None => "時鐘差：尚未量到".to_string(),
    });
    view! {
        <Panel title="效能實測" hint="全部由瀏覽器即時量測" class="order-5 lg:order-none">
            <div class="grid grid-cols-2 gap-2">
                <Metric label="SSE 推播延遲" value=lat_last unit="ms" sub=lat_sub />
                <Metric label="動畫幀率（中位數）" value=fps unit="fps" sub=fps_sub />
                <Metric label="每幀耗時 p50" value=frame unit="ms" sub=frame_sub />
                <Metric
                    label="推播延遲樣本"
                    value=Signal::derive(move || sig.latency_n.get().to_string())
                    unit="筆"
                    sub=Signal::derive(|| "最近 60 筆滾動".to_string())
                />
            </div>
            <p class="mt-2.5 text-[11px] leading-snug text-slate-500">
                {move || clock_line.get()}
                "。延遲 = 本機時間 + 時鐘差 − 伺服器送出時間，誤差約 ±RTT/2。"
            </p>
        </Panel>
    }
}

// ---------------------------------------------------------------- 事件紀錄

fn kind_style(k: EventKind) -> (&'static str, &'static str) {
    match k {
        EventKind::Phase => ("號誌", "bg-slate-400/15 text-slate-300"),
        EventKind::Ambulance => ("救護車", "bg-amb-red/20 text-red-300"),
        EventKind::Pedestrian => ("行人", "bg-sig-yellow/15 text-sig-yellow"),
        EventKind::Mode => ("模式", "bg-sky-400/15 text-sky-300"),
        EventKind::Scenario => ("情境", "bg-teal-400/15 text-teal-300"),
        EventKind::Sensor => ("感知", "bg-orange-400/15 text-orange-300"),
        EventKind::System => ("系統", "bg-zinc-400/15 text-zinc-300"),
        EventKind::Layout => ("配置", "bg-emerald-400/15 text-emerald-300"),
    }
}

#[component]
pub fn EventsPanel() -> impl IntoView {
    let sig = expect_context::<Sig>();
    let events = sig.events;
    view! {
        <Panel
            title="事件紀錄"
            hint="最近 20 筆"
            class="order-7 lg:order-none lg:flex lg:min-h-[160px] lg:grow lg:basis-0 lg:flex-col"
        >
            <Show
                when=move || !events.with(Vec::is_empty)
                fallback=|| view! { <p class="py-4 text-center text-xs text-slate-500">"等待事件…"</p> }
            >
                <ul class="max-h-[340px] divide-y divide-white/[0.05] overflow-y-auto pr-1 lg:max-h-none lg:min-h-0 lg:flex-1">
                    <For each=move || events.get() key=|e| e.id let:ev>
                        {
                            let (label, tone) = kind_style(ev.kind);
                            view! {
                                <li class="event-row flex items-start gap-2.5 py-1.5 text-[13px]">
                                    <span class="mt-0.5 w-[58px] flex-none font-mono text-[11px] tabular-nums text-slate-500">
                                        {clock_hms(ev.server_ms)}
                                    </span>
                                    <span class=format!("mt-px flex-none rounded px-1.5 py-0.5 text-[11px] font-medium {tone}")>
                                        {label}
                                    </span>
                                    <span class="min-w-0 flex-1 leading-snug text-slate-300">
                                        {ev.junction.map(|j| format!("［{}］", j.label())).unwrap_or_default()}
                                        {ev.text}
                                    </span>
                                </li>
                            }
                        }
                    </For>
                </ul>
            </Show>
        </Panel>
    }
}

// ---------------------------------------------------------------- 頁尾與通知

#[component]
pub fn DocsFooter() -> impl IntoView {
    view! {
        <footer class="mt-2 flex flex-col items-center gap-2 border-t border-white/[0.06] pb-4 pt-6 text-center">
            <p class="text-xs text-slate-500">"技術版本、通訊協定、資料格式與演算法說明"</p>
            <a
                href="/docs.html"
                target="_blank"
                rel="noopener"
                class="docs-btn"
            >
                "技術文件"
                <span aria-hidden="true">"↗"</span>
                <span class="sr-only">"（另開新分頁）"</span>
            </a>
        </footer>
    }
}

#[component]
pub fn Toasts() -> impl IntoView {
    let sig = expect_context::<Sig>();
    view! {
        <div
            class="pointer-events-none fixed inset-x-3 bottom-3 z-50 flex flex-col items-center gap-2 sm:inset-x-auto sm:right-5 sm:bottom-5 sm:items-end"
            aria-live="polite"
        >
            <For each=move || sig.toasts.get() key=|t| t.id let:t>
                <div class=match t.kind {
                    ToastKind::Ok => "toast border-sig-green/40 text-slate-100",
                    ToastKind::Err => "toast border-sig-red/50 text-slate-100",
                    ToastKind::Locked => "toast border-sig-yellow/60 text-slate-100",
                }>
                    <span class=match t.kind {
                        ToastKind::Ok => "mt-1 h-2 w-2 flex-none rounded-full bg-sig-green",
                        ToastKind::Err => "mt-1 h-2 w-2 flex-none rounded-full bg-sig-red",
                        ToastKind::Locked => "mt-1 h-2 w-2 flex-none rounded-full bg-sig-yellow",
                    }></span>
                    <span>{t.text}</span>
                </div>
            </For>
        </div>
    }
}
