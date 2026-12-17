//! 儀表板的 Leptos 元件（控制區在 `controls.rs`，實驗區在 `experiment.rs`）。
//! 文字數據用 signal；畫布由 `app.rs` 的主迴圈直接更新。

use leptos::prelude::*;
use signalforge_shared::api::{EventKind, IntersectionState, LiveState};
use signalforge_shared::geo::{Junction, Link};
use signalforge_shared::types::{Direction, SignalState};
use wasm_bindgen::JsValue;

use crate::link_fmt::{fmt_rtt, fmt_size_compare, short_fingerprint};
use crate::net::ConnStatus;
use crate::scene::{countdown_is_cap, countdown_text};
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

/// 號誌狀態的文字與剩餘秒數。
pub fn signal_view(inter: &IntersectionState) -> (String, u8) {
    let label = |p: u8| {
        inter
            .phases
            .get(usize::from(p))
            .map_or(String::new(), |p| p.label.clone())
    };
    let rem = inter.signal.remaining();
    match inter.signal {
        SignalState::Green { phase, .. } => (format!("綠燈，{}", label(phase)), rem),
        SignalState::Yellow { phase, .. } => (format!("黃燈，{}", label(phase)), rem),
        SignalState::AllRed { .. } => ("全紅清空".to_string(), rem),
        SignalState::Pedestrian { .. } => ("行人時相（全紅）".to_string(), rem),
        SignalState::Ambulance { phase, .. } => (format!("救護車優先，{}", label(phase)), rem),
    }
}

fn live_map<T: Send + Sync + 'static>(
    sig: Sig,
    f: impl Fn(&LiveState) -> T + Send + Sync + 'static,
) -> Signal<Option<T>> {
    let live = sig.live;
    Signal::derive(move || live.with(|l| l.as_ref().map(&f)))
}

// ---------------------------------------------------------------- 頁首：路名牌、導覽、連線狀態

#[component]
pub fn Header() -> impl IntoView {
    view! {
        <header class="mx-auto max-w-[1600px] px-4 pt-3 sm:px-6 sm:pt-4">
            <div class="flex flex-wrap items-center gap-x-2 gap-y-0 sm:gap-x-8">
                <div class="roadsign">
                    <div class="roadsign-in">
                        <h1 class="text-lead font-bold tracking-wide sm:text-head">"中正交流道 智慧號誌"</h1>
                        <p class="num text-note leading-snug sm:tracking-wide">"SignalForge Zhongzheng Interchange"</p>
                    </div>
                </div>
                <nav class="order-3 flex w-full flex-wrap items-center gap-x-6 lg:order-2 lg:w-auto" aria-label="頁面">
                    <a class="nav-link" href="#/" aria-current="page">
                        "即時路況"
                    </a>
                    <a class="nav-link" href="#/lab">
                        "路口實驗室"
                    </a>
                    <a class="nav-link" href="/docs.html" target="_blank" rel="noopener">
                        "技術文件"
                        <span class="sr-only">"（另開新分頁）"</span>
                    </a>
                    <a class="nav-link" href="/guide.html" target="_blank" rel="noopener">"使用說明"<span class="sr-only">"（另開新分頁）"</span></a>
                    <a class="nav-link" href="/slides/" target="_blank" rel="noopener">
                        "簡報"
                        <span class="sr-only">"（另開新分頁）"</span>
                    </a>
                </nav>
                <ConnBadge />
            </div>
        </header>
    }
}

/// 連線狀態：一個燈點加文字，靠右。
#[component]
fn ConnBadge() -> impl IntoView {
    let sig = expect_context::<Sig>();
    let conn = sig.conn;
    view! {
        <p role="status" class="order-2 ml-auto inline-flex items-center gap-2 text-body font-medium lg:order-3">
            <span
                class=move || match conn.get() {
                    ConnStatus::Connected => "h-3 w-3 rounded-full bg-lamp-green",
                    _ => "h-3 w-3 rounded-full bg-lamp-yellow blink",
                }
            ></span>
            {move || conn.get().label()}
        </p>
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
                <p class="strip mt-4" role="status">
                    <span class="font-bold">{title}</span>
                    "：" {text}
                </p>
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
                    // 救護車從路線起點開過來：接近中（approach_s > 0）、在停止線前、已進連接段三種階段
                    let at = match a.junction {
                        Some(j) if a.approach_s > 0 => {
                            format!("接近{}，約 {} 秒後到停止線", j.label(), a.approach_s)
                        }
                        Some(j) => format!("目前在{}停止線", j.label()),
                        // 資料還沒到齊（剛派出、還沒進任何路口）不能說成連接段；只有中正一路路線、
                        // 已經過了一陣子才是真的在連接段上
                        None if a.direction == Direction::EastWest && a.waited_s > 0 => {
                            "目前在連接段上".to_string()
                        }
                        None => "救護車已出發".to_string(),
                    };
                    let status = if a.prioritized {
                        "號誌正在讓路"
                    } else {
                        "固定配時不優先，照常等綠燈"
                    };
                    view! {
                        <p class="strip strip-red mt-4" role="status">
                            <span class="font-bold">"救護車通過中，" {route}</span>
                            "　" {at} "，" {status} "，已出現 " <span class="num">{a.waited_s}</span> " 秒（含行駛與等燈）"
                        </p>
                    }
                })
        }}
        {move || {
            offline
                .get()
                .filter(|(off, _)| *off)
                .map(|(_, left)| {
                    view! {
                        <p class="strip strip-red mt-4" role="status">
                            <span class="font-bold">"感知層離線"</span>
                            "：排隊數字是最後一筆，號誌退回固定秒數。"
                            {(left > 0).then(|| format!("（模擬斷線剩 {left} 秒）"))}
                        </p>
                    }
                })
        }}
    }
}

// ---------------------------------------------------------------- 地圖

/// 地圖旁的小按鈕（視角、縮放）。
fn corner_btn(
    label: &'static str,
    aria: &'static str,
    on: impl Fn() -> bool + Send + Sync + 'static,
    disabled: impl Fn() -> bool + Send + Sync + 'static,
    click: impl Fn() + 'static,
) -> impl IntoView {
    let on = std::sync::Arc::new(on);
    let on2 = on.clone();
    view! {
        <button
            type="button"
            class=move || if on() { "sw sw-sm sw-on" } else { "sw sw-sm" }
            aria-label=aria
            aria-pressed=move || on2().to_string()
            prop:disabled=disabled
            on:click=move |_| click()
        >
            {label}
        </button>
    }
}

#[component]
pub fn ScenePanel() -> impl IntoView {
    let sig = expect_context::<Sig>();
    let refs = expect_context::<Refs>();
    let view_btn = move |label: &'static str, v: View| {
        corner_btn(
            label,
            label,
            move || sig.view.get() == v,
            || false,
            move || {
                sig.view.set(v);
                crate::gesture::reset(refs.scene.get_untracked(), sig.user_view);
            },
        )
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
        corner_btn(
            label,
            aria,
            || false,
            || false,
            move || {
                if let Some(c) = refs.scene.get_untracked() {
                    crate::gesture::zoom_by(&c, sig.user_view, factor);
                }
            },
        )
    };
    view! {
        <section class="min-w-0" aria-label="交流道即時畫面">
            <div class="mb-1.5 flex flex-wrap items-center justify-between gap-x-4 gap-y-2">
                <div class="sw-group" role="group" aria-label="場景鏡頭">
                    {view_btn("全景", View::Full)}
                    {view_btn("西側路口", View::West)}
                    {view_btn("東側路口", View::East)}
                </div>
                <div class="sw-group hidden sm:flex" role="group" aria-label="縮放與平移">
                    {zoom_btn("＋", "放大", 1.4)}
                    {zoom_btn("－", "縮小", 1.0 / 1.4)}
                    {corner_btn(
                        "重設",
                        "回到預設視角",
                        || false,
                        move || sig.user_view.get().is_default(),
                        move || crate::gesture::reset(refs.scene.get_untracked(), sig.user_view),
                    )}
                </div>
            </div>
            <div class=move || if sig.view.get() == View::Full { "map-wrap max-sm:aspect-[4/3]" } else { "map-wrap map-zoom" }>
                <canvas
                    node_ref=refs.scene
                    class="block h-full w-full cursor-grab touch-pan-y"
                    role="img"
                    aria-label="中正路交流道俯視動畫：兩個路口、連接段、下匝道與平面側車道的車流與號誌"
                ></canvas>
            </div>
        </section>
    }
}

// ---------------------------------------------------------------- 數據帶

#[component]
fn Kpi(
    label: &'static str,
    #[prop(into)] value: Signal<String>,
    #[prop(optional)] unit: &'static str,
    #[prop(optional)] tip: &'static str,
) -> impl IntoView {
    view! {
        <div class="kpi" title=tip>
            <dt class="kpi-label">{label}</dt>
            <dd>
                <span class="kpi-val">{move || value.get()}</span>
                <span class="kpi-unit">{unit}</span>
            </dd>
        </div>
    }
}

/// 單一路口的平均等待（秒）：切換過情境就是本情境的數字，沒切換過是全部累計。
fn junction_avg_wait(s: &LiveState, epoch: Option<&crate::epoch::Epoch>, i: usize) -> Option<f64> {
    match epoch {
        Some(e) => e.since(s, i).avg_wait_s,
        None => avg_wait(s.intersections[i].total_wait_s, s.intersections[i].passed),
    }
}

/// 兩個路口合起來的平均等待：各路口「通過數 × 平均等待」加總再除以總通過數。
/// 切換過情境就是本情境的數字，沒切換過是全部累計。
fn combined_avg_wait(s: &LiveState, epoch: Option<&crate::epoch::Epoch>) -> Option<f64> {
    let (mut wait, mut passed) = (0.0, 0_u64);
    for i in 0..2 {
        match epoch {
            Some(e) => {
                let x = e.since(s, i);
                passed += x.passed;
                wait += x.avg_wait_s.unwrap_or(0.0) * x.passed as f64;
            }
            None => {
                passed += s.intersections[i].passed;
                wait += s.intersections[i].total_wait_s as f64;
            }
        }
    }
    (passed > 0).then(|| wait / passed as f64)
}

#[component]
pub fn KpiBand() -> impl IntoView {
    let sig = expect_context::<Sig>();
    let refs = expect_context::<Refs>();
    let (epoch, live) = (sig.epoch, sig.live);
    // 走勢圖的 x 軸是模擬秒，內插「現在」要知道倍速
    Effect::new(move |_| crate::chart::set_speed(sig.speed()));
    let q = |i: usize| {
        Signal::derive(move || {
            live.with(|l| {
                l.as_ref().map_or("—".to_string(), |s| {
                    s.intersections[i].queue_len().to_string()
                })
            })
        })
    };
    let avg = Signal::derive(move || {
        live.with(|l| {
            l.as_ref().map_or("—".to_string(), |s| {
                fmt_num(combined_avg_wait(s, epoch.get().as_ref()), 0)
            })
        })
    });
    // 西側、東側各自的平均等待（和上面的合併數字同一個統計範圍）
    let avg_split = Signal::derive(move || {
        live.with(|l| {
            l.as_ref().map_or(String::new(), |s| {
                let e = epoch.get();
                let one = |i: usize| fmt_num(junction_avg_wait(s, e.as_ref(), i), 0);
                format!("西側 {} 秒・東側 {} 秒", one(0), one(1))
            })
        })
    });
    let link = Signal::derive(move || {
        live.with(|l| {
            l.as_ref().map_or("—".to_string(), |s| {
                let (a, b) = (s.link.get(Link::Eastbound), s.link.get(Link::Westbound));
                format!("{}/{}", a.occupancy + b.occupancy, a.capacity + b.capacity)
            })
        })
    });
    // 匝道回堵：與地圖右上角的膠囊讀同一個函式（epoch::ramp_secs），數字一定一樣；
    // controller 在道路配置或車流情境變更、重置時歸零。
    let ramp = Signal::derive(move || {
        live.with(|l| {
            l.as_ref().map_or("—".to_string(), |s| {
                crate::epoch::ramp_secs(s).to_string()
            })
        })
    });
    let ramp_now = Signal::derive(move || {
        live.with(|l| l.as_ref().map_or(0, crate::epoch::ramp_overflow_now))
    });
    let ramp_tip = Signal::derive(move || {
        live.with(|l| {
            let per_lane = l.as_ref().map_or(0, |s| s.intersections[0].ramp_capacity_per_lane);
            format!(
                "下匝道排隊超過停等區（目前每車道可停 {per_lane} 台）的秒數，也就是排隊回堵到國道的時間；從切換情境起累計"
            )
        })
    });
    view! {
        <section class="blk mt-8" aria-label="即時數據">
            <dl class="grid grid-cols-2 gap-x-6 gap-y-5 pt-2 lg:grid-cols-[repeat(5,minmax(0,1fr))_15rem]">
                <Kpi label="西側排隊" value=q(0) unit="輛" tip="西側路口各進入車道的排隊車輛總數" />
                <Kpi label="東側排隊" value=q(1) unit="輛" tip="東側路口各進入車道的排隊車輛總數" />
                <div
                    class="kpi"
                    title="兩個路口通過車輛的平均等待（模擬秒，不受倍速影響）；切換情境後從切換那一刻重新累計"
                >
                    <dt class="kpi-label">"平均等待"</dt>
                    <dd>
                        <span class="kpi-val">{move || avg.get()}</span>
                        <span class="kpi-unit">"秒"</span>
                    </dd>
                    <dd class="kpi-label">{move || avg_split.get()}</dd>
                </div>
                <Kpi
                    label="連接段"
                    value=link
                    tip="連接段占用／容量：行駛中的車加下游路口被供車來向的排隊，滿載時上游要在停止線等"
                />
                <div class="kpi" title=move || ramp_tip.get()>
                    <dt class="kpi-label">"匝道回堵"</dt>
                    <dd>
                        <span class="kpi-val">{move || ramp.get()}</span>
                        <span class="kpi-unit">"秒"</span>
                        {move || {
                            let n = ramp_now.get();
                            (n > 0)
                                .then(|| view! { <span class="kpi-unit text-stop-red">{format!("　現在溢出 {n} 輛")}</span> })
                        }}
                    </dd>
                    <dd class="kpi-label">"目前設定累計，換配置、情境或重置車輛歸零"</dd>
                </div>
                <div class="kpi col-span-2 lg:col-span-1">
                    <dt class="kpi-label flex flex-wrap items-center justify-between gap-x-3">
                        <span>"排隊走勢，模擬近 3 分鐘"</span>
                        <span class="inline-flex items-center gap-3">
                            <span class="inline-flex items-center gap-1">
                                <span class="inline-block h-[3px] w-4" style="background:#114b9b"></span>
                                "西"
                            </span>
                            <span class="inline-flex items-center gap-1">
                                <span class="inline-block h-[3px] w-4" style="background:#24272b"></span>
                                "東"
                            </span>
                        </span>
                    </dt>
                    <dd class="mt-1">
                        <canvas
                            node_ref=refs.chart
                            class="block h-14 w-full"
                            role="img"
                            aria-label="兩個路口總排隊台數的走勢小圖，模擬時間最近三分鐘"
                        ></canvas>
                    </dd>
                </div>
            </dl>
        </section>
    }
}

// ---------------------------------------------------------------- 資料流

fn transport_text(
    health: RwSignal<Option<signalforge_shared::api::Health>>,
    f: fn(&signalforge_shared::api::TransportInfo) -> String,
) -> Signal<String> {
    Signal::derive(move || {
        health.with(|h| {
            h.as_ref()
                .and_then(|h| h.sensor.transport.as_ref())
                .map_or_else(|| "—".to_string(), f)
        })
    })
}

#[component]
fn FlowNode(
    name: &'static str,
    role: &'static str,
    #[prop(optional)] children: Option<Children>,
) -> impl IntoView {
    view! {
        <li class="min-w-0 lg:flex-none">
            <p class="text-lead font-bold">{name}</p>
            <p class="note">{role}</p>
            {children.map(|c| c())}
        </li>
    }
}

/// 兩個節點之間的一段：一條粗線（和節點名稱同高），線下面是實測數字與它的說明。
#[component]
fn FlowLink(
    #[prop(into)] label: Signal<String>,
    #[prop(into)] value: Signal<String>,
    caption: &'static str,
) -> impl IntoView {
    view! {
        <li class="ml-1 flex min-w-0 flex-col border-l-2 border-asphalt py-1 pl-4 lg:ml-0 lg:flex-1 lg:border-l-0 lg:py-0 lg:pl-0">
            <div class="flow-line mt-[12px] hidden lg:block"></div>
            <p class="num text-figure font-bold lg:mt-2">{move || value.get()}</p>
            <p class="note">{caption}"，" {move || label.get()}</p>
        </li>
    }
}

#[component]
pub fn FlowStrip() -> impl IntoView {
    let sig = expect_context::<Sig>();
    let health = sig.health;
    let proto = Signal::derive(move || {
        health.with(|h| {
            h.as_ref()
                .and_then(|h| h.sensor.transport.as_ref())
                .map_or_else(
                    || "CoAP／DTLS／CBOR".to_string(),
                    |t| format!("CoAP／{}／CBOR", t.dtls_version),
                )
        })
    });
    let size = transport_text(health, |t| format!("{} B", t.report_cbor_bytes));
    let lat = Signal::derive(move || match fmt_num(sig.latency_last.get(), 0) {
        v if v == "—" => v,
        v => format!("{v} ms"),
    });
    let fps = Signal::derive(move || match fmt_num(sig.fps.get().map(|f| f.avg_fps), 0) {
        v if v == "—" => v,
        v => format!("{v} fps"),
    });
    view! {
        <section class="blk mt-14" aria-label="資料怎麼來的">
            <h2 class="blk-title">"資料怎麼來的"</h2>
            <ol class="mt-3 flex flex-col gap-2 lg:flex-row lg:items-start lg:gap-5">
                <FlowNode name="樹莓派" role="感知層" />
                <FlowLink label=proto value=size caption="每筆上報大小" />
                <FlowNode name="控制器" role="邊緣" />
                <FlowLink label="SSE" value=lat caption="推播延遲" />
                <FlowNode name="你的瀏覽器" role="畫面">
                    <p class="num text-figure font-bold">{move || fps.get()}</p>
                    <p class="note">"畫面幀率（近 1 秒平均）"</p>
                </FlowNode>
            </ol>
            <p class="note mt-2">
                "三個數字都是即時量到的：上報大小來自控制器回報，延遲與幀率由這個瀏覽器量測。"
            </p>
        </section>
    }
}

// ---------------------------------------------------------------- 系統細節

#[component]
fn DlRow(label: &'static str, #[prop(into)] value: Signal<String>) -> impl IntoView {
    view! {
        <dt class="text-asphalt-2">{label}</dt>
        <dd class="num min-w-0 break-words text-right">{move || value.get()}</dd>
    }
}

type JunctionCells = (String, u32, u64, String, u32);

#[component]
fn JunctionRow(junction: Junction) -> impl IntoView {
    let sig = expect_context::<Sig>();
    let i = junction.index();
    let epoch = sig.epoch;
    let row = Signal::derive(move || {
        sig.live.with(|l| {
            l.as_ref().map(|s| {
                let inter = &s.intersections[i];
                let (text, rem) = signal_view(inter);
                let (passed, avg, maxq) = match epoch.get() {
                    Some(e) => {
                        let x = e.since(s, i);
                        (x.passed, x.avg_wait_s, x.max_queue)
                    }
                    None => (
                        inter.passed,
                        avg_wait(inter.total_wait_s, inter.passed),
                        inter.max_queue,
                    ),
                };
                (
                    format!(
                        "{text}　{}",
                        countdown_text(
                            u32::from(rem),
                            countdown_is_cap(
                                s.mode == signalforge_shared::types::Mode::Smart,
                                s.sensor.online,
                                &inter.signal,
                            ),
                        )
                    ),
                    inter.queue_len(),
                    passed,
                    fmt_num(avg, 1),
                    maxq,
                )
            })
        })
    });
    let cell = move |f: fn(&JunctionCells) -> String| {
        move || row.get().map_or("—".to_string(), |r| f(&r))
    };
    view! {
        <tr>
            <th scope="row">{junction.label()}</th>
            <td class="!text-left">{cell(|r| r.0.clone())}</td>
            <td>{cell(|r| r.1.to_string())}</td>
            <td>{cell(|r| r.2.to_string())}</td>
            <td>{cell(|r| r.3.clone())}</td>
            <td>{cell(|r| r.4.to_string())}</td>
        </tr>
    }
}

#[component]
fn LinkRow(link: Link) -> impl IntoView {
    let sig = expect_context::<Sig>();
    let d = live_map(sig, move |s| *s.link.get(link));
    let cell = move |f: fn(&signalforge_shared::api::LinkDirState) -> String| {
        move || d.get().map_or("—".to_string(), |d| f(&d))
    };
    view! {
        <tr>
            <th scope="row">{link.label()}</th>
            <td>{cell(|d| format!("{}／{}", d.occupancy, d.capacity))}</td>
            <td>{cell(|d| d.in_transit.to_string())}</td>
            <td>{cell(|d| format!("{} 秒", d.full_s))}</td>
        </tr>
    }
}

#[component]
pub fn SystemDetails() -> impl IntoView {
    let sig = expect_context::<Sig>();
    let health = sig.health;
    let online = live_map(sig, |s| s.sensor.online);
    let scope = Signal::derive(move || match (sig.epoch.get(), sig.live.get()) {
        (Some(e), Some(s)) => format!(
            "統計範圍：本情境「{}」累計模擬時間 {} 秒，切換情境時重新起算。",
            e.scenario.label(),
            e.secs(&s)
        ),
        _ => "統計範圍：全部累計，自感知層啟動或重置起算；切換情境後改為從切換那一刻起算。"
            .to_string(),
    });
    let sensor = move |f: fn(&signalforge_shared::api::SensorHealth) -> String| {
        Signal::derive(move || {
            health.with(|h| h.as_ref().map_or_else(|| "—".to_string(), |h| f(&h.sensor)))
        })
    };
    let ctrl = move |f: fn(&signalforge_shared::api::ControllerHealth) -> String| {
        Signal::derive(move || {
            health.with(|h| {
                h.as_ref()
                    .map_or_else(|| "—".to_string(), |h| f(&h.controller))
            })
        })
    };
    let age = Signal::derive(move || {
        sig.live.with(|l| {
            l.as_ref()
                .and_then(|s| s.sensor.last_report_age_ms)
                .map_or("—".to_string(), |ms| format!("{ms} ms 前"))
        })
    });
    let lat = Signal::derive(move || {
        let n = sig.latency_n.get();
        if n == 0 {
            "等待時鐘差量測與第一筆推播".to_string()
        } else {
            format!(
                "{} ms (近 {n} 筆平均 {} ms)",
                fmt_num(sig.latency_last.get(), 0),
                fmt_num(sig.latency_avg.get(), 1)
            )
        }
    });
    let fps = Signal::derive(move || match sig.fps.get() {
        Some(f) => format!(
            "{:.0} fps（近 1 秒平均，{} 幀，p95 間隔 {:.1} ms）",
            f.avg_fps, f.n, f.p95_ms
        ),
        None => "量測中".to_string(),
    });
    let frame = Signal::derive(move || match sig.frame.get() {
        Some(f) => format!(
            "p50 {:.1} ms，p99 {:.1} ms，最大 {:.1} ms",
            f.p50_ms, f.p99_ms, f.max_ms
        ),
        None => "量測中".to_string(),
    });
    let clock = Signal::derive(move || match sig.clock.get() {
        Some(c) => format!(
            "{:+.0} ms (最小 RTT 樣本 {:.0} ms，每 30 秒重估)",
            c.offset_ms, c.rtt_ms
        ),
        None => "尚未量到".to_string(),
    });
    let transport =
        move |f: fn(&signalforge_shared::api::TransportInfo) -> String| transport_text(health, f);
    view! {
        <details class="fold mt-4">
            <summary>"系統細節"</summary>
            <div class="grid gap-x-10 gap-y-8 pb-2 pt-3 lg:grid-cols-[minmax(0,1.6fr)_minmax(0,1fr)_minmax(0,1fr)]">
                <div class="min-w-0">
                    <h3 class="text-lead font-bold">"路口與連接段"</h3>
                    <div class="mt-2 overflow-x-auto">
                        <table class="tbl min-w-[30rem]">
                            <thead>
                                <tr>
                                    <th scope="col">"路口"</th>
                                    <th scope="col">"號誌"</th>
                                    <th scope="col">"排隊"</th>
                                    <th scope="col">"通過"</th>
                                    <th scope="col">"平均等待"</th>
                                    <th scope="col">"最大排隊"</th>
                                </tr>
                            </thead>
                            <tbody>
                                <JunctionRow junction=Junction::W />
                                <JunctionRow junction=Junction::E />
                            </tbody>
                        </table>
                    </div>
                    <div class="mt-4 overflow-x-auto">
                        <table class="tbl min-w-[24rem]">
                            <thead>
                                <tr>
                                    <th scope="col">"連接段"</th>
                                    <th scope="col">"占用／容量"</th>
                                    <th scope="col">"行駛中"</th>
                                    <th scope="col">"累計滿載（自啟動或重置）"</th>
                                </tr>
                            </thead>
                            <tbody>
                                <LinkRow link=Link::Eastbound />
                                <LinkRow link=Link::Westbound />
                            </tbody>
                        </table>
                    </div>
                    <p class="note mt-2">{move || scope.get()}</p>
                    <p class="note mt-1">
                        "「累計滿載」和上面的通過、平均等待起算點不同：它是感知層從啟動或重置起累計的秒數，切換情境不會歸零，所以可以比「本情境累計模擬時間」長。"
                    </p>
                </div>

                <div class="min-w-0">
                    <h3 class="text-lead font-bold">
                        "感知層與裝置段"
                        <span class=move || match online.get() {
                            Some(true) => "ml-3 text-body font-medium",
                            Some(false) => "ml-3 text-body font-bold text-stop-red",
                            None => "ml-3 text-body font-medium text-asphalt-2",
                        }>
                            {move || match online.get() {
                                Some(true) => "在線",
                                Some(false) => "離線",
                                None => "未知",
                            }}
                        </span>
                    </h3>
                    <dl class="mt-2 grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-1.5">
                        <DlRow label="裝置段協定" value=sensor(|s| s.link.clone()) />
                        <DlRow label="最後上報" value=age />
                        <DlRow label="CoAP 往返" value=transport(|t| fmt_rtt(t.rtt_us)) />
                        <DlRow
                            label="上報大小"
                            value=transport(|t| fmt_size_compare(t.report_cbor_bytes, t.report_json_bytes))
                        />
                        <DlRow label="握手次數" value=transport(|t| t.handshakes.to_string()) />
                        <DlRow label="對端憑證指紋" value=transport(|t| short_fingerprint(&t.peer_sha256)) />
                        <DlRow
                            label="已收上報／遲到丟棄"
                            value=sensor(|s| format!("{}／{}", s.reports_received, s.reports_stale))
                        />
                        <DlRow
                            label="控制器版本與運行"
                            value=ctrl(|c| format!("{}，{}", c.version, fmt_uptime(c.uptime_s)))
                        />
                        <DlRow label="SSE 連線數" value=ctrl(|c| c.sse_clients.to_string()) />
                    </dl>
                </div>

                <div class="min-w-0">
                    <h3 class="text-lead font-bold">"瀏覽器實測"</h3>
                    <dl class="mt-2 grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-1.5">
                        <DlRow label="SSE 推播延遲" value=lat />
                        <DlRow label="動畫幀率" value=fps />
                        <DlRow label="每幀耗時" value=frame />
                        <DlRow label="時鐘差" value=clock />
                    </dl>
                    <p class="note mt-2">
                        "延遲 = 本機時間 + 時鐘差 − 伺服器送出時間，誤差約 ±RTT/2；幀率受螢幕更新率限制。"
                    </p>
                </div>
            </div>
        </details>
    }
}

// ---------------------------------------------------------------- 事件紀錄

fn kind_label(k: EventKind) -> &'static str {
    match k {
        EventKind::Phase => "號誌",
        EventKind::Ambulance => "救護車",
        EventKind::Pedestrian => "行人",
        EventKind::Mode => "模式",
        EventKind::Scenario => "情境",
        EventKind::Sensor => "感知",
        EventKind::System => "系統",
        EventKind::Layout => "配置",
    }
}

fn event_row(ev: signalforge_shared::api::LiveEvent) -> impl IntoView {
    // 內文已經帶路口名稱時，不再重複標在上面
    let junction = ev
        .junction
        .map(|j| j.label())
        .filter(|l| !ev.text.contains(l));
    view! {
        <li class="border-b border-kerb py-2">
            <p class="note flex items-baseline gap-x-2">
                <span class="num">{clock_hms(ev.server_ms)}</span>
                <span class="font-bold text-asphalt">{kind_label(ev.kind)}</span>
                {junction.map(|l| view! { <span>{l}</span> })}
            </p>
            <p class="leading-snug">{ev.text}</p>
        </li>
    }
}

#[component]
pub fn EventsPanel() -> impl IntoView {
    let sig = expect_context::<Sig>();
    let events = sig.events;
    view! {
        <section class="mt-6" aria-label="事件">
            <h2 class="text-lead font-bold">"最近事件"</h2>
            <Show
                when=move || !events.with(Vec::is_empty)
                fallback=|| view! { <p class="note py-2">"等待事件"</p> }
            >
                <ul class="mt-1 border-t border-kerb">
                    {move || {
                        // 只列 2 筆：桌機上這一欄不能比地圖高，否則事件一多就把下面的數字帶擠出第一屏
                        events.with(|v| v.iter().take(2).cloned().map(event_row).collect_view())
                    }}
                </ul>
                <details class="fold">
                    <summary>"全部事件"</summary>
                    <ul class="max-h-[340px] overflow-y-auto border-t border-kerb pr-1">
                        <For each=move || events.get() key=|e| e.id let:ev>
                            {event_row(ev)}
                        </For>
                    </ul>
                </details>
            </Show>
        </section>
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
                <div
                    class="toast"
                    style=match t.kind {
                        ToastKind::Ok => "",
                        ToastKind::Err => "border-color:#c4161c",
                        ToastKind::Locked => "border-color:#f4b400",
                    }
                >
                    <span
                        class="mt-[0.45rem] h-3 w-3 flex-none rounded-full"
                        style=match t.kind {
                            ToastKind::Ok => "background:#2fd68b",
                            ToastKind::Err => "background:#ff4d4f",
                            ToastKind::Locked => "background:#ffc93d",
                        }
                    ></span>
                    <span>{t.text}</span>
                </div>
            </For>
        </div>
    }
}
