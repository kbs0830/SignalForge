//! 儀表板的 Leptos 元件。文字數據用 signal；畫布與進度條由 `app.rs` 的主迴圈直接更新。

use std::cell::Cell;
use std::future::Future;
use std::rc::Rc;
use std::time::Duration;

use leptos::prelude::*;
use leptos::task::spawn_local;
use signalforge_shared::{
    Direction, Mode, Scenario, SignalState,
    api::{AmbulanceRequest, ControlOk, EventKind, LiveState, ModeRequest, ScenarioRequest},
};
use wasm_bindgen::JsValue;

use crate::anim::{perf_now, prefers_reduced_motion};
use crate::exp_fmt::{fmt_int, fmt_ms, fmt_speedup};
use crate::link_fmt::{fmt_rtt, fmt_size_compare, short_fingerprint};
use crate::net::{ConnStatus, post_empty, post_json};
use crate::state::{Refs, Sig, ToastKind, toast};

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

fn fmt_kb(bytes: f64) -> String {
    let kb = bytes / 1024.0;
    if kb >= 100.0 {
        format!("{kb:.0} KB")
    } else {
        format!("{kb:.1} KB")
    }
}

fn fmt_protocol(p: &str) -> String {
    match p {
        "h3" => "HTTP/3（QUIC）".to_string(),
        "h2" => "HTTP/2".to_string(),
        "http/1.1" => "HTTP/1.1".to_string(),
        other => other.to_string(),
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

#[derive(Clone)]
struct PhaseView {
    name: String,
    /// 進度條顏色（Tailwind class）。
    bar: &'static str,
    dot: &'static str,
}

fn phase_view(s: &SignalState) -> PhaseView {
    let (name, bar, dot) = match *s {
        SignalState::NorthSouthGreen { .. } => {
            ("南北向綠燈".to_string(), "bg-sig-green", "bg-sig-green")
        }
        SignalState::NorthSouthYellow { .. } => {
            ("南北向黃燈".to_string(), "bg-sig-yellow", "bg-sig-yellow")
        }
        SignalState::EastWestGreen { .. } => {
            ("東西向綠燈".to_string(), "bg-sig-green", "bg-sig-green")
        }
        SignalState::EastWestYellow { .. } => {
            ("東西向黃燈".to_string(), "bg-sig-yellow", "bg-sig-yellow")
        }
        SignalState::PedestrianPhase { .. } => (
            "行人時相（四向紅燈）".to_string(),
            "bg-sky-300",
            "bg-sky-300",
        ),
        SignalState::AmbulancePriority { direction, .. } => (
            format!("救護車優先・{}向綠燈", direction.label()),
            "bg-amb-blue",
            "bg-amb-blue",
        ),
        SignalState::AllRed { .. } => ("全紅淨空".to_string(), "bg-sig-red", "bg-sig-red"),
    };
    PhaseView { name, bar, dot }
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

/// 數字變動時平滑過渡（約 0.45 秒）。尊重「減少動態」設定。
#[component]
fn AnimNum(
    #[prop(into)] value: Signal<Option<f64>>,
    #[prop(default = 0)] decimals: usize,
) -> impl IntoView {
    let shown = RwSignal::new(value.get_untracked());
    let generation = Rc::new(Cell::new(0u32));
    Effect::new(move |_| {
        let target = value.get();
        let from = shown.get_untracked();
        match (from, target) {
            (Some(f), Some(t)) if (f - t).abs() > 1e-9 && !prefers_reduced_motion() => {
                tween(shown, generation.clone(), f, t);
            }
            _ => {
                generation.set(generation.get().wrapping_add(1));
                shown.set(target);
            }
        }
    });
    view! { <span class="tabular-nums">{move || fmt_num(shown.get(), decimals)}</span> }
}

fn tween(shown: RwSignal<Option<f64>>, generation: Rc<Cell<u32>>, from: f64, to: f64) {
    const DURATION_MS: f64 = 450.0;
    let id = generation.get().wrapping_add(1);
    generation.set(id);
    let start = perf_now();
    fn step(
        shown: RwSignal<Option<f64>>,
        generation: Rc<Cell<u32>>,
        id: u32,
        start: f64,
        from: f64,
        to: f64,
    ) {
        request_animation_frame(move || {
            if generation.get() != id {
                return;
            }
            let t = ((perf_now() - start) / DURATION_MS).clamp(0.0, 1.0);
            let eased = 1.0 - (1.0 - t).powi(3);
            shown.set(Some(from + (to - from) * eased));
            if t < 1.0 {
                step(shown, generation, id, start, from, to);
            }
        });
    }
    step(shown, generation, id, start, from, to);
}

/// 把一個控制請求跑起來，結果用 toast 告訴使用者。
fn act(sig: Sig, fut: impl Future<Output = Result<ControlOk, String>> + 'static) {
    if sig.busy.get_untracked() {
        return;
    }
    sig.busy.set(true);
    spawn_local(async move {
        match fut.await {
            Ok(ok) => toast(sig, ToastKind::Ok, ok.message),
            Err(message) => toast(sig, ToastKind::Err, message),
        }
        sig.busy.set(false);
    });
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
                    <svg
                        class="h-8 w-8 flex-none"
                        viewBox="0 0 32 32"
                        aria-hidden="true"
                    >
                        <rect x="9" y="2" width="14" height="28" rx="5" fill="#0b1015" stroke="#3a4754" stroke-width="1.5" />
                        <circle cx="16" cy="9" r="3.2" fill="#ff4d4f" />
                        <circle cx="16" cy="16" r="3.2" fill="#6b5a1f" />
                        <circle cx="16" cy="23" r="3.2" fill="#2fd68b" />
                    </svg>
                    <div class="min-w-0 leading-tight">
                        <h1 class="truncate text-[15px] font-semibold tracking-wide text-slate-100 sm:text-base">
                            "SignalForge "
                            <span class="font-medium text-slate-400">"訊號鍛造場"</span>
                        </h1>
                        <p class="truncate text-[11px] text-slate-500 sm:text-xs">"邊緣運算智慧號誌系統"</p>
                    </div>
                </div>
                <div class="flex flex-none items-center gap-3">
                    <span class="hidden text-xs tabular-nums text-slate-500 sm:inline">
                        {move || tick.get().map(|t| format!("tick {t}")).unwrap_or_default()}
                    </span>
                    <ConnBadge />
                </div>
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
                    ConnStatus::Connecting => "border-sig-yellow/30 bg-sig-yellow/10 text-sig-yellow",
                    ConnStatus::Reconnecting => "border-sig-yellow/40 bg-sig-yellow/10 text-sig-yellow",
                };
                format!("inline-flex items-center gap-2 rounded-full border px-3 py-1 text-xs font-medium {tone}")
            }
        >
            <span
                class=move || {
                    match conn.get() {
                        ConnStatus::Connected => "h-2 w-2 rounded-full bg-sig-green",
                        ConnStatus::Connecting => "h-2 w-2 rounded-full bg-sig-yellow blink",
                        ConnStatus::Reconnecting => "h-2 w-2 rounded-full bg-sig-yellow blink",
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

    let lost = Memo::new(move |_| {
        sig.live.with(|l| l.is_some()) && sig.conn.get() != ConnStatus::Connected
    });
    let offline = Memo::new(move |_| {
        sig.live
            .with(|l| l.as_ref().is_some_and(|s| !s.sensor.online))
    });
    let offline_age = live_map(sig, |s| s.sensor.last_report_age_ms);
    let amb = live_map(sig, |s| s.ambulance);
    let amb_on = Memo::new(move |_| amb.get().flatten().is_some());
    let amb_ew = Memo::new(move |_| {
        amb.get()
            .flatten()
            .is_some_and(|a| a.direction == Direction::EastWest)
    });
    let ped_phase = live_map(sig, |s| match s.signal {
        SignalState::PedestrianPhase { remaining } => Some(remaining),
        _ => None,
    });
    let ped_active = Memo::new(move |_| ped_phase.get().flatten().is_some());
    let ped_wait = Memo::new(move |_| {
        sig.live.with(|l| {
            l.as_ref().is_some_and(|s| {
                s.pedestrian_pending && !matches!(s.signal, SignalState::PedestrianPhase { .. })
            })
        })
    });
    let surge = live_map(sig, |s| s.sensor.surge_left_s);
    let surge_on = Memo::new(move |_| surge.get().is_some_and(|n| n > 0));

    view! {
        <div class="flex flex-col gap-2">
            <Show when=move || lost.get()>
                <div role="alert" class="banner border-sig-yellow/40 bg-sig-yellow/10 text-sig-yellow">
                    <span class="mt-0.5 h-2 w-2 flex-none rounded-full bg-sig-yellow blink"></span>
                    <div>
                        <p class="font-semibold">"與控制器的即時連線中斷"</p>
                        <p class="text-xs text-slate-300">"畫面已暫停更新，顯示的是斷線前的最後一筆資料；正在自動重連。"</p>
                    </div>
                </div>
            </Show>

            <Show when=move || offline.get()>
                <div role="alert" class="banner border-sig-red/50 bg-sig-red/10 text-sig-red">
                    <svg class="h-5 w-5 flex-none" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                        <path d="M2 8.8a15 15 0 0 1 20 0M5 12.5a10 10 0 0 1 14 0M8.5 16.2a5 5 0 0 1 7 0" />
                        <path d="M3 3l18 18" />
                    </svg>
                    <div>
                        <p class="font-semibold">"感知離線"</p>
                        <p class="text-xs text-slate-300">
                            {move || match offline_age.get().flatten() {
                                Some(ms) => format!("排隊數字是最後一筆（{} 秒前），不是即時資料；感知層恢復上報後會自動更新。", ms / 1000),
                                None => "還沒收到過感知層的上報，排隊數字不是即時資料。".to_string(),
                            }}
                        </p>
                    </div>
                </div>
            </Show>

            <Show when=move || amb_on.get()>
                <div role="alert" class="banner amb-banner text-slate-100">
                    <svg class="amb-arrow h-6 w-6 flex-none" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                        <path d=move || {
                            if amb_ew.get() {
                                "M3 12h18M3 12l4-4M3 12l4 4M21 12l-4-4M21 12l-4 4"
                            } else {
                                "M12 3v18M12 3l-4 4M12 3l4 4M12 21l-4-4M12 21l4-4"
                            }
                        } />
                    </svg>
                    <div class="min-w-0">
                        <p class="font-semibold">
                            {move || amb.get().flatten().map(|a| format!("救護車優先｜{}向", a.direction.label())).unwrap_or_default()}
                        </p>
                        <p class="text-xs text-slate-300">
                            {move || amb.get().flatten().map(|a| {
                                if a.prioritized {
                                    format!("號誌已為救護車讓路，已等待 {} 秒。", a.waited_s)
                                } else {
                                    format!("固定配時不提供優先，救護車等候綠燈（已等待 {} 秒）。", a.waited_s)
                                }
                            }).unwrap_or_default()}
                        </p>
                    </div>
                </div>
            </Show>

            <Show when=move || ped_active.get()>
                <div class="banner border-sky-300/40 bg-sky-300/10 text-sky-200">
                    <svg class="h-5 w-5 flex-none" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                        <circle cx="13" cy="4.5" r="1.8" />
                        <path d="M9 21l2.2-6.5L9 12.5l1.2-4.2 3.6 1.7 2.2 2.8M11.2 14.5l3 2.3L15 21" />
                    </svg>
                    <div>
                        <p class="font-semibold">
                            {move || format!("行人時相：四向紅燈，行人通行中（剩 {} 秒）", ped_phase.get().flatten().unwrap_or(0))}
                        </p>
                    </div>
                </div>
            </Show>

            <Show when=move || ped_wait.get()>
                <div class="banner border-sig-yellow/30 bg-sig-yellow/[0.07] text-sig-yellow">
                    <span class="mt-0.5 h-2 w-2 flex-none rounded-full bg-sig-yellow blink"></span>
                    <p class="font-medium">"行人按鈕已按下，下一個週期會插入行人時相"</p>
                </div>
            </Show>

            <Show when=move || surge_on.get()>
                <div class="banner border-sig-yellow/40 bg-sig-yellow/10 text-sig-yellow">
                    <svg class="h-5 w-5 flex-none" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                        <path d="M3 17l6-6 4 4 8-8M15 7h6v6" />
                    </svg>
                    <div>
                        <p class="font-semibold">
                            {move || format!("突發壅塞：南北向車流暴增，剩餘 {} 秒", surge.get().unwrap_or(0))}
                        </p>
                    </div>
                </div>
            </Show>
        </div>
    }
}

// ---------------------------------------------------------------- 路口場景與倒數

#[component]
pub fn ScenePanel() -> impl IntoView {
    let sig = expect_context::<Sig>();
    let refs = expect_context::<Refs>();
    let phase = live_map(sig, |s| phase_view(&s.signal));
    let remaining = live_map(sig, |s| s.signal.remaining());
    let total = live_map(sig, |s| s.phase_total_s);
    let bar_class = move || {
        let color = phase.get().map_or("bg-ink-600", |p| p.bar);
        format!("h-full w-full origin-left rounded-full {color}")
    };
    let dot_class = move || {
        let color = phase.get().map_or("bg-ink-600", |p| p.dot);
        format!("h-2.5 w-2.5 flex-none rounded-full {color}")
    };

    view! {
        <section class="panel order-1 min-w-0 p-2 sm:p-3 lg:order-none">
            <div class="scene-wrap">
                <canvas
                    node_ref=refs.scene
                    class="block h-full w-full rounded-lg"
                    role="img"
                    aria-label="十字路口俯視圖：即時顯示號誌、排隊車輛、行人與救護車"
                ></canvas>
            </div>
            <div class="mx-auto mt-3 px-1 sm:px-2" style="max-width: min(100%, max(360px, calc(100svh - 13rem)))">
                <div class="flex items-center justify-between gap-3">
                    <div class="flex min-w-0 items-center gap-2.5">
                        <span class=dot_class></span>
                        <span class="truncate text-sm font-semibold text-slate-100 sm:text-base">
                            {move || phase.get().map(|p| p.name).unwrap_or_else(|| "等待資料".to_string())}
                        </span>
                    </div>
                    <div class="flex flex-none items-baseline gap-1 text-slate-100">
                        <span class="text-2xl font-bold tabular-nums sm:text-3xl">
                            {move || remaining.get().map_or("—".to_string(), |r| r.to_string())}
                        </span>
                        <span class="text-xs text-slate-400">"秒"</span>
                    </div>
                </div>
                <div class="mt-2 h-2.5 overflow-hidden rounded-full bg-ink-700" role="progressbar" aria-label="目前時相剩餘時間">
                    <div node_ref=refs.bar class=bar_class style="transform: scaleX(0)"></div>
                </div>
                <p class="mt-1.5 text-[11px] text-slate-500">
                    {move || total.get().map_or(String::new(), |t| format!("此時相全長 {t} 秒"))}
                </p>
            </div>
        </section>
    }
}

// ---------------------------------------------------------------- 數據卡

#[component]
fn Stat(
    label: &'static str,
    #[prop(into)] value: Signal<Option<f64>>,
    #[prop(default = 0)] decimals: usize,
    #[prop(optional)] unit: &'static str,
    #[prop(optional)] accent: &'static str,
    #[prop(optional, into)] sub: Option<Signal<String>>,
) -> impl IntoView {
    view! {
        <div class="panel relative overflow-hidden p-3">
            <span class=format!("absolute inset-y-0 left-0 w-[3px] {accent}")></span>
            <p class="stat-label">{label}</p>
            <p class="mt-1 flex items-baseline gap-1">
                <span class="text-[26px] font-bold leading-none text-slate-50"><AnimNum value decimals /></span>
                <span class="text-xs text-slate-400">{unit}</span>
            </p>
            <p class="mt-1.5 min-h-4 truncate text-[11px] text-slate-500">
                {move || sub.map(|s| s.get()).unwrap_or_default()}
            </p>
        </div>
    }
}

#[component]
pub fn StatsPanel() -> impl IntoView {
    let sig = expect_context::<Sig>();

    let q_ns = live_map(sig, |s| f64::from(s.queues.ns));
    let q_ew = live_map(sig, |s| f64::from(s.queues.ew));
    let passed = live_map(sig, |s| (s.passed.ns + s.passed.ew) as f64);
    let passed_sub = Signal::derive(move || {
        sig.live
            .with(|l| {
                l.as_ref()
                    .map(|s| format!("南北 {} ・ 東西 {}", s.passed.ns, s.passed.ew))
            })
            .unwrap_or_default()
    });
    let wait_all = live_map(sig, |s| {
        avg_wait(
            s.total_wait_s.ns + s.total_wait_s.ew,
            s.passed.ns + s.passed.ew,
        )
    });
    let wait_all = Signal::derive(move || wait_all.get().flatten());
    let wait_sub = Signal::derive(move || {
        sig.live
            .with(|l| {
                l.as_ref().map(|s| {
                    format!(
                        "南北 {} ・ 東西 {} 秒",
                        fmt_num(avg_wait(s.total_wait_s.ns, s.passed.ns), 1),
                        fmt_num(avg_wait(s.total_wait_s.ew, s.passed.ew), 1),
                    )
                })
            })
            .unwrap_or_default()
    });
    let max_q = live_map(sig, |s| f64::from(s.max_queue.ns.max(s.max_queue.ew)));
    let max_sub = Signal::derive(move || {
        sig.live
            .with(|l| {
                l.as_ref()
                    .map(|s| format!("南北 {} ・ 東西 {}", s.max_queue.ns, s.max_queue.ew))
            })
            .unwrap_or_default()
    });
    let amb_transit = live_map(sig, |s| s.last_ambulance_transit_s.map(f64::from));
    let amb_transit = Signal::derive(move || amb_transit.get().flatten());
    let amb_sub = Signal::derive(move || {
        if amb_transit.get().is_some() {
            "從到達到通過".to_string()
        } else {
            "尚無紀錄".to_string()
        }
    });

    view! {
        <div class="order-2 grid min-w-0 grid-cols-2 gap-2 lg:order-none">
            <Stat label="南北排隊" value=q_ns unit="輛" accent="bg-ns" />
            <Stat label="東西排隊" value=q_ew unit="輛" accent="bg-ew" />
            <Stat label="累計通過" value=passed unit="輛" sub=passed_sub />
            <Stat label="平均等待" value=wait_all decimals=1 unit="秒" sub=wait_sub />
            <Stat label="最大排隊" value=max_q unit="輛" sub=max_sub />
            <Stat label="最近救護車通過" value=amb_transit unit="秒" sub=amb_sub />
            <ModeCard />
            <HealthCard />
        </div>
    }
}

#[component]
fn ModeCard() -> impl IntoView {
    let sig = expect_context::<Sig>();
    let mode = live_map(sig, |s| s.mode);
    let applied = live_map(sig, |s| s.sensor.scenario_applied);
    let desired = live_map(sig, |s| s.scenario_desired);
    let switching = Memo::new(
        move |_| matches!((applied.get(), desired.get()), (Some(Some(a)), Some(d)) if a != d),
    );

    view! {
        <div class="panel col-span-2 grid grid-cols-2 gap-3 p-3">
            <div>
                <p class="stat-label">"配時模式"</p>
                <p class="mt-1 text-base font-semibold text-slate-50">
                    {move || mode.get().map_or("—", Mode::label)}
                </p>
            </div>
            <div>
                <p class="stat-label">"目前情境（Pi 實際套用）"</p>
                <p class="mt-1 flex flex-wrap items-center gap-x-2 text-base font-semibold text-slate-50">
                    {move || match applied.get() {
                        Some(Some(sc)) => sc.label().to_string(),
                        Some(None) => "等待感知層".to_string(),
                        None => "—".to_string(),
                    }}
                    <Show when=move || switching.get()>
                        <span class="rounded-full bg-sig-yellow/15 px-2 py-0.5 text-[11px] font-medium text-sig-yellow">
                            {move || format!("切換中 → {}", desired.get().map_or("", Scenario::label))}
                        </span>
                    </Show>
                </p>
            </div>
        </div>
    }
}

#[component]
fn HealthCard() -> impl IntoView {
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
    // transport 為 None（感知層還沒連上過）或健康資料未到時顯示「—」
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
    let transport_title =
        move |f: fn(&signalforge_shared::api::TransportInfo) -> String| move || transport_line(f)();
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
        <div class="panel col-span-2 p-3">
            <div class="flex items-center justify-between gap-2">
                <p class="stat-label">"系統健康狀態"</p>
                <span class=move || {
                    match online.get() {
                        Some(true) => "inline-flex items-center gap-1.5 text-xs font-medium text-sig-green",
                        Some(false) => "inline-flex items-center gap-1.5 text-xs font-medium text-sig-red",
                        None => "inline-flex items-center gap-1.5 text-xs font-medium text-slate-500",
                    }
                }>
                    <span class=move || {
                        match online.get() {
                            Some(true) => "h-2 w-2 rounded-full bg-sig-green",
                            Some(false) => "h-2 w-2 rounded-full bg-sig-red blink",
                            None => "h-2 w-2 rounded-full bg-slate-600",
                        }
                    }></span>
                    {move || match online.get() {
                        Some(true) => "感知層在線",
                        Some(false) => "感知層離線",
                        None => "感知層未知",
                    }}
                </span>
            </div>
            <dl class="mt-2.5 grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-1.5 text-xs">
                <dt class="text-slate-500">"感知層連線"</dt>
                <dd class="truncate text-right font-mono text-slate-200">{sensor_line(|s| s.link.clone())}</dd>
                <dt class="text-slate-500">"最後上報"</dt>
                <dd class="text-right tabular-nums text-slate-200">
                    {move || age.get().flatten().map_or("—".to_string(), |ms| format!("{ms} ms 前"))}
                </dd>
                <dt class="text-slate-500">"已收上報／遲到丟棄"</dt>
                <dd class="text-right tabular-nums text-slate-200">
                    {sensor_line(|s| format!("{} ／ {}", s.reports_received, s.reports_stale))}
                </dd>
                <dt class="text-slate-500">"對端位址"</dt>
                <dd class="truncate text-right font-mono text-slate-200" title=transport_title(|t| t.peer.clone())>
                    {transport_line(|t| t.peer.clone())}
                </dd>
                <dt class="text-slate-500">"對端憑證指紋"</dt>
                <dd
                    class="truncate text-right font-mono text-slate-200"
                    title=transport_title(|t| t.peer_sha256.clone())
                >
                    {transport_line(|t| short_fingerprint(&t.peer_sha256))}
                </dd>
                <dt class="text-slate-500">"握手次數"</dt>
                <dd class="text-right tabular-nums text-slate-200">{transport_line(|t| t.handshakes.to_string())}</dd>
                <dt class="text-slate-500">"回應大小"</dt>
                <dd class="text-right tabular-nums text-slate-200">
                    {transport_line(|t| format!("{} B", t.ack_cbor_bytes))}
                </dd>
                <dt class="text-slate-500">"感知層版本・運行"</dt>
                <dd class="truncate text-right tabular-nums text-slate-200">
                    {sensor_line(|s| match (&s.version, s.uptime_s) {
                        (Some(v), Some(u)) => format!("{v} ・ {}", fmt_uptime(u)),
                        (Some(v), None) => v.clone(),
                        _ => "—".to_string(),
                    })}
                </dd>
                <dt class="text-slate-500">"控制器版本・運行"</dt>
                <dd class="truncate text-right tabular-nums text-slate-200">
                    {ctrl_line(|c| format!("{} ・ {}", c.version, fmt_uptime(c.uptime_s)))}
                </dd>
                <dt class="text-slate-500">"SSE 連線數"</dt>
                <dd class="text-right tabular-nums text-slate-200">{ctrl_line(|c| c.sse_clients.to_string())}</dd>
            </dl>
        </div>
    }
}

// ---------------------------------------------------------------- 控制區

#[component]
fn Opt(
    #[prop(into)] label: String,
    #[prop(optional, into)] note: Option<Signal<String>>,
    #[prop(into)] selected: Signal<bool>,
    #[prop(into)] disabled: Signal<bool>,
    on_click: Callback<()>,
) -> impl IntoView {
    view! {
        <button
            type="button"
            class="opt"
            class:opt-on=move || selected.get()
            aria-pressed=move || selected.get().to_string()
            disabled=move || disabled.get()
            on:click=move |_| on_click.run(())
        >
            <span class="opt-dot"></span>
            <span class="min-w-0 flex-1">
                <span class="block truncate font-medium">{label}</span>
                <span class="block truncate text-[11px] font-normal text-slate-400">
                    {move || note.map(|n| n.get()).unwrap_or_default()}
                </span>
            </span>
        </button>
    }
}

#[component]
pub fn ControlPanel() -> impl IntoView {
    let sig = expect_context::<Sig>();
    let busy = Signal::derive(move || sig.busy.get());

    let mode = live_map(sig, |s| s.mode);
    let applied = live_map(sig, |s| s.sensor.scenario_applied);
    let desired = live_map(sig, |s| s.scenario_desired);
    let cool_scn = live_map(sig, |s| s.cooldown.scenario_s);
    let cool_amb = live_map(sig, |s| s.cooldown.ambulance_s);
    let ped_pending = live_map(sig, |s| s.pedestrian_pending);
    let amb = live_map(sig, |s| s.ambulance.map(|a| a.direction));

    let confirm_reset = RwSignal::new(false);

    let mode_opt = move |m: Mode, note: &'static str| {
        view! {
            <Opt
                label=m.label()
                note=Signal::derive(move || note.to_string())
                selected=Signal::derive(move || mode.get() == Some(m))
                disabled=busy
                on_click=Callback::new(move |()| {
                    if mode.get_untracked() != Some(m) {
                        act(sig, post_json("/api/control/mode", ModeRequest { mode: m }));
                    }
                })
            />
        }
    };

    let scenario_opt = move |sc: Scenario, note: &'static str| {
        let state_note = Signal::derive(move || {
            let cool = cool_scn.get().unwrap_or(0);
            let is_applied = applied.get().flatten() == Some(sc);
            let is_pending =
                desired.get() == Some(sc) && !is_applied && applied.get().flatten().is_some();
            if is_pending {
                "切換中，等待 Pi 套用…".to_string()
            } else if cool > 0 && !is_applied {
                format!("冷卻中，{cool} 秒後可切換")
            } else if is_applied {
                format!("套用中・{note}")
            } else {
                note.to_string()
            }
        });
        view! {
            <Opt
                label=sc.label()
                note=state_note
                selected=Signal::derive(move || applied.get().flatten() == Some(sc))
                disabled=Signal::derive(move || {
                    busy.get() || cool_scn.get().unwrap_or(0) > 0 || applied.get().flatten() == Some(sc)
                })
                on_click=Callback::new(move |()| {
                    act(sig, post_json("/api/control/scenario", ScenarioRequest { scenario: sc }));
                })
            />
        }
    };

    let amb_opt = move |d: Direction| {
        let note = Signal::derive(move || {
            let cool = cool_amb.get().unwrap_or(0);
            if amb.get().flatten() == Some(d) {
                "事件進行中".to_string()
            } else if cool > 0 {
                format!("冷卻中，{cool} 秒後可再叫")
            } else {
                "從該方向派出一台".to_string()
            }
        });
        view! {
            <Opt
                label=format!("{}向救護車", d.label())
                note=note
                selected=Signal::derive(move || amb.get().flatten() == Some(d))
                disabled=Signal::derive(move || busy.get() || cool_amb.get().unwrap_or(0) > 0)
                on_click=Callback::new(move |()| {
                    act(sig, post_json("/api/control/ambulance", AmbulanceRequest { direction: d }));
                })
            />
        }
    };

    view! {
        <Panel title="控制區" hint="操作後畫面以實際回報為準" class="order-3 lg:order-none">
            <div class="flex flex-col gap-4">
                <div>
                    <p class="stat-label mb-1.5">"配時模式"</p>
                    <div class="grid grid-cols-2 gap-2">
                        {mode_opt(Mode::Fixed, "各 30 秒，不優先救護車")}
                        {mode_opt(Mode::Smart, "依排隊動態調整")}
                    </div>
                </div>
                <div>
                    <p class="stat-label mb-1.5">"車流情境"</p>
                    <div class="grid gap-2 sm:grid-cols-3 lg:grid-cols-1 xl:grid-cols-1">
                        {scenario_opt(Scenario::PeakAsymmetric, "南北 0.30／東西 0.10 輛/秒")}
                        {scenario_opt(Scenario::OffPeakBalanced, "兩向各 0.12 輛/秒")}
                        {scenario_opt(Scenario::Surge, "南北暴增，自動恢復")}
                    </div>
                </div>
                <div>
                    <p class="stat-label mb-1.5">"救護車優先"</p>
                    <div class="grid grid-cols-2 gap-2">
                        {amb_opt(Direction::NorthSouth)}
                        {amb_opt(Direction::EastWest)}
                    </div>
                </div>
                <div class="grid grid-cols-2 gap-2">
                    <Opt
                        label="行人按鈕"
                        note=Signal::derive(move || {
                            if ped_pending.get() == Some(true) {
                                "已排入，下個週期通行".to_string()
                            } else {
                                "插入一次行人時相".to_string()
                            }
                        })
                        selected=Signal::derive(move || ped_pending.get() == Some(true))
                        disabled=Signal::derive(move || busy.get() || ped_pending.get() == Some(true))
                        on_click=Callback::new(move |()| act(sig, post_empty("/api/control/pedestrian")))
                    />
                    <button
                        type="button"
                        class="opt opt-danger"
                        class:opt-armed=move || confirm_reset.get()
                        disabled=move || busy.get()
                        on:click=move |_| {
                            if confirm_reset.get_untracked() {
                                confirm_reset.set(false);
                                act(sig, post_empty("/api/control/reset"));
                            } else {
                                confirm_reset.set(true);
                                set_timeout(move || confirm_reset.set(false), Duration::from_secs(3));
                            }
                        }
                    >
                        <span class="opt-dot"></span>
                        <span class="min-w-0 flex-1">
                            <span class="block truncate font-medium">
                                {move || if confirm_reset.get() { "再按一次確認重置" } else { "重置模擬" }}
                            </span>
                            <span class="block truncate text-[11px] font-normal text-slate-400">"清空排隊與累計數字"</span>
                        </span>
                    </button>
                </div>
            </div>
        </Panel>
    }
}

// ---------------------------------------------------------------- 折線圖

#[component]
pub fn ChartPanel() -> impl IntoView {
    let sig = expect_context::<Sig>();
    let refs = expect_context::<Refs>();
    let q_ns = live_map(sig, |s| s.queues.ns);
    let q_ew = live_map(sig, |s| s.queues.ew);

    view! {
        <Panel title="排隊即時變化" hint="最近 3 分鐘・每秒一筆" class="order-4 min-w-0 lg:order-none">
            <div class="mb-2 flex flex-wrap items-center gap-x-5 gap-y-1 text-xs">
                <span class="inline-flex items-center gap-2 text-slate-300">
                    <span class="h-[3px] w-5 rounded-full bg-ns"></span>
                    "南北"
                    <span class="font-semibold tabular-nums text-slate-100">
                        {move || q_ns.get().map_or("—".to_string(), |v| format!("{v} 輛"))}
                    </span>
                </span>
                <span class="inline-flex items-center gap-2 text-slate-300">
                    <span class="h-[3px] w-5 rounded-full bg-ew"></span>
                    "東西"
                    <span class="font-semibold tabular-nums text-slate-100">
                        {move || q_ew.get().map_or("—".to_string(), |v| format!("{v} 輛"))}
                    </span>
                </span>
            </div>
            <canvas
                node_ref=refs.chart
                class="block h-[200px] w-full sm:h-[240px]"
                role="img"
                aria-label="南北與東西排隊數的即時折線圖"
            ></canvas>
        </Panel>
    }
}

// ---------------------------------------------------------------- 效能實測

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
                <span class="text-2xl font-bold leading-none tabular-nums text-slate-50">{move || value.get()}</span>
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
    let fps = Signal::derive(move || fmt_num(sig.fps.get(), 0));
    let fps_sub = Signal::derive(move || match sig.draw_ms.get() {
        Some(ms) => format!("每幀繪製與更新 {ms:.1} ms"),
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
                <Metric label="動畫幀率" value=fps unit="fps" sub=fps_sub />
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
            class="order-6 lg:order-none lg:flex lg:min-h-[160px] lg:grow lg:basis-0 lg:flex-col"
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
                                    <span class="min-w-0 flex-1 leading-snug text-slate-300">{ev.text}</span>
                                </li>
                            }
                        }
                    </For>
                </ul>
            </Show>
        </Panel>
    }
}

// ---------------------------------------------------------------- 系統特色

type Facts = Vec<(&'static str, String)>;

#[component]
fn Feature(
    no: &'static str,
    title: &'static str,
    desc: &'static str,
    #[prop(optional, into)] facts: Option<Signal<Facts>>,
) -> impl IntoView {
    view! {
        <li class="flex flex-col gap-2 rounded-xl border border-white/[0.07] bg-ink-850 p-3.5">
            <div class="flex items-baseline gap-2.5">
                <span class="font-mono text-xs tabular-nums text-slate-500">{no}</span>
                <h3 class="text-sm font-semibold text-slate-100">{title}</h3>
            </div>
            <p class="text-[13px] leading-relaxed text-slate-400">{desc}</p>
            {move || {
                facts
                    .map(|f| f.get())
                    .filter(|f| !f.is_empty())
                    .map(|f| {
                        view! {
                            <dl class="mt-auto flex flex-wrap gap-x-4 gap-y-1 border-t border-white/[0.06] pt-2 text-xs">
                                {f
                                    .into_iter()
                                    .map(|(k, v)| {
                                        view! {
                                            <div class="flex items-baseline gap-1.5">
                                                <dt class="text-slate-500">{k}</dt>
                                                <dd class="font-mono tabular-nums text-slate-200">{v}</dd>
                                            </div>
                                        }
                                    })
                                    .collect_view()}
                            </dl>
                        }
                    })
            }}
        </li>
    }
}

#[component]
pub fn FeaturesPanel() -> impl IntoView {
    let sig = expect_context::<Sig>();

    // 1 Rust 全棧：WASM 體積與動畫幀率都是實測
    let rust = Signal::derive(move || {
        let t = sig.transport.get();
        let mut v: Facts = Vec::new();
        if let Some(d) = t.wasm_decoded {
            v.push(("WASM", fmt_kb(d)));
        }
        if let Some(e) = t
            .wasm_encoded
            .filter(|e| t.wasm_decoded.is_some_and(|d| *e < d))
        {
            v.push(("傳輸", fmt_kb(e)));
        }
        if let Some(f) = sig.fps.get() {
            v.push(("幀率", format!("{f:.0} fps")));
        }
        v
    });

    // 2 三層分工
    let layers = Signal::derive(move || {
        let mut v: Facts = Vec::new();
        if let Some(online) = sig.live.with(|l| l.as_ref().map(|s| s.sensor.online)) {
            v.push(("感知層", if online { "在線" } else { "離線" }.to_string()));
        }
        if let Some(h) = sig.health.get() {
            v.push(("控制器", format!("v{}", h.controller.version)));
            v.push(("SSE 客戶端", h.controller.sse_clients.to_string()));
        }
        v
    });

    // 3 CoAP over DTLS 1.3 + CBOR：感知層實際連線方式（全部是 /api/health 的實測值）
    let coap = Signal::derive(move || {
        let mut v: Facts = Vec::new();
        if let Some(h) = sig.health.get() {
            v.push(("連線", h.sensor.link.clone()));
            match &h.sensor.transport {
                Some(t) => {
                    v.push(("加密", t.dtls_version.clone()));
                    v.push((
                        "上報大小",
                        fmt_size_compare(t.report_cbor_bytes, t.report_json_bytes),
                    ));
                    v.push(("CoAP 往返", fmt_rtt(t.rtt_us)));
                }
                None => v.push(("狀態", "等待感知層連線".to_string())),
            }
            v.push(("已收上報", h.sensor.reports_received.to_string()));
            v.push(("遲到丟棄", h.sensor.reports_stale.to_string()));
        }
        v
    });

    // 4 HTTP/3：瀏覽器實際協商到的協定
    let proto = Signal::derive(move || {
        let mut v: Facts = Vec::new();
        if let Some(p) = sig.transport.get().protocol {
            v.push(("此頁協定", fmt_protocol(&p)));
        }
        v
    });

    // 5 SSE
    let sse = Signal::derive(move || {
        let mut v: Facts = Vec::new();
        if let Some(l) = sig.latency_last.get() {
            v.push(("推播延遲", format!("{l:.0} ms")));
        }
        if let Some(a) = sig.latency_avg.get() {
            v.push(("近 60 筆平均", format!("{a:.1} ms")));
        }
        v
    });

    // 6 動態配時：目前模式與這個綠燈時相的秒數（時相開始時依排隊算好的）
    let timing = Signal::derive(move || {
        let mut v: Facts = Vec::new();
        sig.live.with(|l| {
            if let Some(s) = l {
                v.push(("模式", s.mode.label().to_string()));
                if let Some(d) = match s.signal {
                    SignalState::NorthSouthGreen { .. } => Some(Direction::NorthSouth),
                    SignalState::EastWestGreen { .. } => Some(Direction::EastWest),
                    _ => None,
                } {
                    v.push((
                        if d == Direction::NorthSouth {
                            "南北綠燈"
                        } else {
                            "東西綠燈"
                        },
                        format!("{} 秒", s.phase_total_s),
                    ));
                }
            }
        });
        v
    });

    // 7 救護車優先
    let amb = Signal::derive(move || {
        let mut v: Facts = Vec::new();
        if let Some(t) = sig
            .live
            .with(|l| l.as_ref().and_then(|s| s.last_ambulance_transit_s))
        {
            v.push(("最近一次通過", format!("{t} 秒")));
        }
        v
    });

    // 8 實驗可重現：最新一筆實驗的後端實測值；沒有實驗就如實說沒有
    let repro = Signal::derive(move || {
        let mut v: Facts = Vec::new();
        sig.experiments
            .with(|l| match l.as_ref().and_then(|l| l.experiments.first()) {
                Some(e) => {
                    v.push(("最新實驗", format!("#{}", e.id)));
                    v.push(("批次模擬", fmt_ms(e.timings.simulate_ms)));
                    v.push(("加速", fmt_speedup(e.timings.speedup)));
                    v.push((
                        "寫入",
                        format!(
                            "{} 秒＋{} 台",
                            fmt_int(e.tick_rows),
                            fmt_int(e.vehicle_rows)
                        ),
                    ));
                    v.push(("DuckDB", e.duckdb_version.clone()));
                }
                None if l.is_some() => v.push(("狀態", "尚無實驗".to_string())),
                None => {}
            });
        v
    });

    view! {
        <Panel title="系統特色" hint="每項旁邊的數值都是此刻實測">
            <ul class="grid gap-2.5 sm:grid-cols-2 xl:grid-cols-4">
                <Feature no="01" title="Rust 全棧" desc="Pi 模擬器、桌機控制器、瀏覽器前端（WASM）同一種語言，型別共用一份。" facts=rust />
                <Feature no="02" title="邊緣運算三層分工" desc="Pi 只做感知（負載輕、與雷達站共存），配時與實驗放桌機，Cloudflare 只當展示入口。" facts=layers />
                <Feature no="03" title="CoAP over DTLS 1.3 + CBOR" desc="IoT 裝置段的標準協定，加密用最新的 DTLS 1.3，payload 是二進位 CBOR。" facts=coap />
                <Feature no="04" title="HTTP/3 + QUIC" desc="對外走 Cloudflare Tunnel（QUIC 傳輸），邊緣自動提供 HTTP/3。" facts=proto />
                <Feature no="05" title="SSE 即時推播" desc="伺服器單向推播號誌與排隊狀態，斷線自動重連，不需要 WebSocket。" facts=sse />
                <Feature no="06" title="動態配時演算法" desc="綠燈秒數依排隊長度計算，對向塞車提前切換、本向清空提早結束。" facts=timing />
                <Feature no="07" title="救護車優先" desc="黃燈 3 秒、全紅 1 秒的安全過渡後給救護車方向綠燈，結束後補償被中斷的方向。" facts=amb />
                <Feature no="08" title="實驗可重現" desc="同種子固定／智慧對照，寫入 SQLite（WAL）、DuckDB 分析，匯出 Parquet 與 CSV。" facts=repro />
            </ul>
        </Panel>
    }
}

// ---------------------------------------------------------------- 通知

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
                }>
                    <span class=match t.kind {
                        ToastKind::Ok => "mt-1 h-2 w-2 flex-none rounded-full bg-sig-green",
                        ToastKind::Err => "mt-1 h-2 w-2 flex-none rounded-full bg-sig-red",
                    }></span>
                    <span>{t.text}</span>
                </div>
            </For>
        </div>
    }
}
