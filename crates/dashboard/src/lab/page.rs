//! 路口實驗室分頁：兩種設計並排比較、結論、收合區。
//!
//! 由上到下：頁首（與即時頁同一個路名牌）→ 要比什麼 → 控制列 → 兩張平面圖與即時數字 → 目前差距（手機排在圖上面並黏頂）→
//! 兩句結論（載入後自動在背景算）→ 收合區（全部比較、自己設計、模型說明、參考資料）。

use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use leptos::prelude::*;
use signalforge_shared::lab::ScenarioResult;

use super::compare_ui::{ComparePanel, LimitsList, SourcesList};
use super::fields::CiteBox;
use super::form_ui::CustomForm;
use super::gap::{Tally, gap_sentence};
use super::headline::{Claim, headline, headline_scenarios};
use super::oplog;
use super::pairs::{
    FLOW_MAX_PCT, FLOW_MIN_PCT, FLOW_STEP_PCT, Focus, PRESETS, Peak, TPL_GROUPS, pct_factor,
    preset, step_pct, template_label,
};
use super::runner::{AliveSv, Cmp, run_scenarios};
use super::runtime::{Live, SideLive, SimCtl, drop_sim};
use super::sources::tpl_key;
use super::topics::{TOPICS, Topic};
use crate::gesture;

/// 頁首：與即時頁同一個綠底白框路名牌與導覽；這一頁是離線的，沒有連線狀態。
#[component]
fn LabHeader() -> impl IntoView {
    view! {
        <header class="mx-auto max-w-[1600px] px-4 pt-3 sm:px-6 sm:pt-4">
            <div class="flex flex-wrap items-center gap-x-2 gap-y-0 sm:gap-x-8">
                <div class="roadsign">
                    <div class="roadsign-in">
                        <h1 class="text-lead font-bold tracking-wide sm:text-head">"中正交流道 智慧號誌"</h1>
                        <p class="num text-note leading-snug sm:tracking-wide">"SignalForge Zhongzheng Interchange"</p>
                    </div>
                </div>
                <nav class="flex w-full flex-wrap items-center gap-x-6 lg:w-auto" aria-label="頁面">
                    <a class="nav-link" href="#/">
                        "即時路況"
                    </a>
                    <a class="nav-link" href="#/lab" aria-current="page">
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
            </div>
        </header>
    }
}

#[component]
pub fn LabPage() -> impl IntoView {
    let ctl = SimCtl::new();
    oplog::init();
    let results: RwSignal<Vec<ScenarioResult>> = RwSignal::new(Vec::new());
    let head_status = RwSignal::new(Cmp::Idle);
    let head_alive: AliveSv = StoredValue::new_local(Arc::new(AtomicBool::new(true)));
    // 各題目自己的結論：選到那一題才算（5 個種子 × 3 個流量檔 × 2 邊），算過的留著
    let topic_states: Vec<TopicState> = TOPICS
        .iter()
        .map(|t| TopicState {
            topic: t,
            results: RwSignal::new(Vec::new()),
            status: RwSignal::new(Cmp::Idle),
            alive: StoredValue::new_local(Arc::new(AtomicBool::new(true))),
        })
        .collect();

    let alive = Arc::new(AtomicBool::new(true));
    let topic_states_cleanup = topic_states.clone();
    {
        let a = alive.clone();
        on_cleanup(move || {
            a.store(false, Ordering::Relaxed);
            let _ = head_alive.try_with_value(|h| h.store(false, Ordering::Relaxed));
            for st in &topic_states_cleanup {
                let _ = st
                    .alive
                    .try_with_value(|h| h.store(false, Ordering::Relaxed));
            }
            drop_sim(ctl);
        });
    }
    ctl.select();
    ctl.start_loop(alive);

    // 結論：頁面畫出來之後自動在背景算（分批，不卡動畫）
    set_timeout(
        move || run_scenarios(headline_scenarios(), results, head_status, head_alive),
        Duration::from_millis(400),
    );

    // 選到有自己結論的題目時才在背景算（每題只算一次；算過的情境會略過）
    for st in topic_states.clone() {
        Effect::new(move |_| {
            if ctl.preset.get() == st.topic.id && matches!(st.status.get_untracked(), Cmp::Idle) {
                run_scenarios((st.topic.scenarios)(), st.results, st.status, st.alive);
            }
        });
    }

    // 兩個畫布掛上之後各掛一次手勢（拖曳、滾輪、雙指）；兩張圖共用同一個視角，一起動
    for canvas in [ctl.canvas_a, ctl.canvas_b] {
        let attached = Cell::new(false);
        Effect::new(move |_| {
            if let Some(c) = canvas.get()
                && !attached.replace(true)
            {
                gesture::attach(&c, ctl.view);
            }
        });
    }

    view! {
        <div class="min-h-dvh">
            <LabHeader />
            <main class="mx-auto flex max-w-[1600px] flex-col gap-14 px-4 pb-16 pt-2 sm:px-6 sm:pt-3">
                <section class="blk flex flex-col" aria-labelledby="lab-compare">
                    <h2 id="lab-compare" class="sr-only">
                        "同一批車，兩種設計"
                    </h2>
                    <div class="order-1">
                        <PresetRow ctl=ctl />
                    </div>
                    <div class="order-2">
                        <ControlRow ctl=ctl />
                    </div>
                    <div class="order-4">
                        <Duo ctl=ctl />
                    </div>
                    // 結論句：桌機在兩張圖正下方，手機因為圖是直排，改排在圖上面並黏在螢幕頂端
                    <div class="sticky top-0 z-10 order-3 bg-pave py-2 lg:static lg:order-5 lg:py-0">
                        <GapStrip ctl=ctl />
                    </div>
                    <div class="order-6">
                        <LegendLine ctl=ctl />
                    </div>
                </section>
                <Conclusion results=results status=head_status flow_pct=ctl.flow_pct />
                {move || {
                    let id = ctl.preset.get();
                    topic_states
                        .iter()
                        .find(|st| st.topic.id == id)
                        .copied()
                        .map(|st| view! { <TopicConclusion st=st /> })
                }}
                <Folds ctl=ctl results=results />
            </main>
        </div>
    }
}

// ---------------------------------------------------------------- 要比什麼

#[component]
fn PresetRow(ctl: SimCtl) -> impl IntoView {
    let pick = move |id: &'static str| {
        ctl.preset.set(id);
        ctl.select();
        oplog::topic(id);
    };
    let btn = move |id: &'static str, label: &'static str| {
        view! {
            <button
                type="button"
                class=move || {
                    if ctl.preset.get() == id {
                        "sw sw-on ml-0 !rounded text-left !whitespace-normal"
                    } else {
                        "sw ml-0 !rounded text-left !whitespace-normal"
                    }
                }
                aria-pressed=move || (ctl.preset.get() == id).to_string()
                on:click=move |_| pick(id)
            >
                {label}
            </button>
        }
    };
    view! {
        <div class="mt-3 lg:mt-2">
            // 手機：一個下拉選單，省掉七顆直排的按鈕
            <select
                class="field w-full sm:hidden"
                aria-label="要比什麼"
                prop:value=move || ctl.preset.get()
                on:change=move |ev| {
                    let v = event_target_value(&ev);
                    if let Some(p) = PRESETS.iter().find(|p| p.id == v) {
                        pick(p.id);
                    }
                }
            >
                {PRESETS
                    .iter()
                    .map(|p| view! { <option value=p.id>{p.label}</option> })
                    .collect_view()}
                {move || {
                    (ctl.preset.get() == "form")
                        .then(|| view! { <option value="form">"自己設計的路口"</option> })
                }}
            </select>
            <div class="hidden grid-cols-2 gap-2 sm:grid lg:grid-cols-4">
                {PRESETS.iter().map(|p| btn(p.id, p.label)).collect_view()}
            </div>
            <p class="mt-2 text-body">
                {move || {
                    preset(ctl.preset.get())
                        .map_or("自己設計的路口放在右邊，和左邊原本的路口比。", |p| p.blurb)
                }}
            </p>
            {move || (ctl.preset.get() == "custom").then(|| view! { <PickTwo ctl=ctl /> })}
            {move || {
                ctl.err.get().map(|e| view! { <p role="alert" class="strip strip-red mt-3">{e}</p> })
            }}
        </div>
    }
}

/// 「自己選」：A、B 各一個下拉選單，依類別分組列出全部模板。
#[component]
fn PickTwo(ctl: SimCtl) -> impl IntoView {
    let options = || {
        TPL_GROUPS
            .iter()
            .map(|(title, ids)| {
                let opts = ids
                    .iter()
                    .map(|id| view! { <option value=*id>{template_label(id)}</option> })
                    .collect_view();
                view! { <optgroup label=*title>{opts}</optgroup> }
            })
            .collect_view()
    };
    let one = move |tag: &'static str, bg: &'static str, sig: RwSignal<String>| {
        view! {
            <div class="min-w-0">
                <label class="flex min-w-0 items-center gap-2">
                    <span class="tag" style=format!("background:{bg}")>
                        {tag}
                    </span>
                    <select
                        class="field min-w-0 flex-1"
                        prop:value=move || sig.get()
                        on:change=move |ev| {
                            sig.set(event_target_value(&ev));
                            ctl.select();
                            oplog::custom();
                        }
                    >
                        {options()}
                    </select>
                </label>
                <CiteBox key=Signal::derive(move || tpl_key(&sig.get())) />
            </div>
        }
    };
    view! {
        <div class="mt-3 grid gap-3 sm:grid-cols-2">
            {one("A", COLOR_A, ctl.pick_a)} {one("B", COLOR_B, ctl.pick_b)}
        </div>
    }
}

/// 名牌色塊：A 灰、B 藍（與結論的成對長條同一組顏色）。
const COLOR_A: &str = "#7b8189";
const COLOR_B: &str = "#114b9b";

// ---------------------------------------------------------------- 控制列

fn flow_note() -> String {
    format!(
        "離峰＝模板流量 ×0.5、尖峰＝×1.3，是假設的倍率，不是實測。車流量可以用 －／＋ 自己調，{FLOW_MIN_PCT}% 到 {FLOW_MAX_PCT}%，一格 {FLOW_STEP_PCT}%；兩邊用同一個倍率。"
    )
}

#[component]
fn ControlRow(ctl: SimCtl) -> impl IntoView {
    let peak_btn = move |p: Peak| {
        view! {
            <button
                type="button"
                class=move || if ctl.flow_pct.get() == p.pct() { "sw sw-on" } else { "sw" }
                aria-pressed=move || (ctl.flow_pct.get() == p.pct()).to_string()
                on:click=move |_| {
                    ctl.flow_pct.set(p.pct());
                    ctl.reload();
                    oplog::flow_preset(p.pct());
                }
            >
                {p.label()}
            </button>
        }
    };
    let speed_btn = move |label: &'static str, v: f64| {
        view! {
            <button
                type="button"
                class=move || if (ctl.speed.get() - v).abs() < 1e-9 { "sw sw-on" } else { "sw" }
                aria-pressed=move || ((ctl.speed.get() - v).abs() < 1e-9).to_string()
                on:click=move |_| {
                    ctl.set_speed(v);
                    oplog::speed(v);
                }
            >
                {label}
            </button>
        }
    };
    // 車流量一次增減一格；到範圍的兩端就停住
    let step = move |up: bool| {
        let cur = ctl.flow_pct.get_untracked();
        let next = step_pct(cur, up);
        if next != cur {
            ctl.flow_pct.set(next);
            ctl.reload();
            oplog::flow_pct(next);
        }
    };
    // 比較運算寫在 view! 外面（`>=` 放在屬性裡會被巨集當成標籤結尾）
    let at_min = move || ctl.flow_pct.get() <= FLOW_MIN_PCT;
    let at_max = move || ctl.flow_pct.get() >= FLOW_MAX_PCT;
    view! {
        <div class="mt-3 flex flex-wrap items-center gap-x-6 gap-y-2">
            <div class="flex items-center gap-2 max-sm:w-full">
                <span class="text-body font-bold max-sm:hidden">"車流"</span>
                <div class="sw-group max-sm:flex-1" role="group" aria-label="車流">
                    {Peak::ALL.into_iter().map(peak_btn).collect_view()}
                </div>
            </div>
            <div class="max-sm:w-full">
                <div class="sw-group" style="flex-wrap:nowrap" role="group" aria-label="車流量">
                    <button
                        type="button"
                        class="sw"
                        style="flex:0 0 3.25rem"
                        aria-label=format!("車流量減 {FLOW_STEP_PCT}%")
                        disabled=at_min
                        on:click=move |_| step(false)
                    >
                        "－"
                    </button>
                    <span
                        class="sw num"
                        style="display:inline-flex;align-items:center;justify-content:center;flex:1 0 9.5rem;cursor:default;font-weight:700"
                        role="status"
                    >
                        {move || format!("車流量 {}%", ctl.flow_pct.get())}
                    </span>
                    <button
                        type="button"
                        class="sw"
                        style="flex:0 0 3.25rem"
                        aria-label=format!("車流量加 {FLOW_STEP_PCT}%")
                        disabled=at_max
                        on:click=move |_| step(true)
                    >
                        "＋"
                    </button>
                </div>
            </div>
            <div class="flex items-center gap-2">
                <span class="text-body font-bold max-sm:hidden">"速度"</span>
                <div class="sw-group sw-big" role="group" aria-label="速度">
                    {speed_btn("1×", 1.0)} {speed_btn("4×", 4.0)} {speed_btn("16×", 16.0)} {speed_btn("32×", 32.0)}
                </div>
            </div>
            <div class="flex flex-wrap gap-2">
                <button
                    type="button"
                    class="quiet max-sm:!px-3"
                    aria-pressed=move || ctl.paused.get().to_string()
                    on:click=move |_| {
                        ctl.paused.update(|p| *p = !*p);
                        oplog::pause(ctl.paused.get_untracked());
                    }
                >
                    {move || if ctl.paused.get() { "繼續" } else { "暫停" }}
                </button>
                <button
                    type="button"
                    class="quiet max-sm:!px-3"
                    on:click=move |_| {
                        ctl.reload();
                        oplog::restart();
                    }
                >
                    "重來"
                </button>
                // 只有縮放或平移過才出現，平常不佔位子
                <button
                    type="button"
                    class=move || {
                        if ctl.view.get().is_default() {
                            "quiet hidden"
                        } else {
                            "quiet max-sm:!px-3"
                        }
                    }
                    disabled=move || ctl.view.get().is_default()
                    on:click=move |_| gesture::reset(ctl.canvas_a.get_untracked(), ctl.view)
                >
                    "回到預設視角"
                </button>
            </div>
            <p class="note min-w-[16rem] flex-1 max-sm:hidden">
                {flow_note()} "兩邊同一個種子、同一組車流、同步的模擬時間。"
            </p>
        </div>
        <p class="note mt-2 sm:hidden">{flow_note()}</p>
        // 裝置算不過來時照實說：實際推進的倍速低於按鈕上的倍速，就在這裡寫出實際值
        {move || {
            ctl.perf
                .get()
                .and_then(|p| {
                    p.eff_speed
                        .filter(|e| *e < p.speed * 0.9)
                        .map(|e| (e, p.speed))
                })
                .map(|(e, nominal)| {
                    view! {
                        <p class="note mt-2" role="status">
                            {format!(
                                "這台裝置算不過來：選了 {nominal:.0}×，實際只推進到約 {e:.1}×（畫面幀率不到 10 fps 時，每幀最多推進 0.1 秒真實時間的量）。",
                            )}
                        </p>
                    }
                })
        }}
    }
}

// ---------------------------------------------------------------- 兩張圖與即時數字

#[component]
fn Duo(ctl: SimCtl) -> impl IntoView {
    view! {
        <div class="mt-3 grid gap-x-6 gap-y-6 lg:grid-cols-2">
            <SideView ctl=ctl idx=0 />
            <SideView ctl=ctl idx=1 />
        </div>
    }
}

fn side_of(l: &Live, idx: usize) -> SideLive {
    if idx == 0 { l.a } else { l.b }
}

#[component]
fn SideView(ctl: SimCtl, idx: usize) -> impl IntoView {
    let (tag, bg, canvas) = if idx == 0 {
        ("A", COLOR_A, ctl.canvas_a)
    } else {
        ("B", COLOR_B, ctl.canvas_b)
    };
    let name = move || ctl.titles.with(|t| t.names[idx].clone());
    // 數字列：機車那一組換成機車的指標，其餘看全部車輛
    let kpi = move |n: usize| {
        let focus = ctl.titles.with(|t| t.focus);
        let (label, unit): (&'static str, &'static str) = match (focus, n) {
            (Focus::All, 0) => ("已通過", "輛"),
            (Focus::All, 1) => ("平均延滯", "秒"),
            (Focus::All, 2) => ("目前排隊", "輛"),
            (Focus::All, _) => ("衝突", "次"),
            (Focus::Ring, 0) => ("已通過", "輛"),
            (Focus::Ring, 1) => ("平均延滯", "秒"),
            (Focus::Ring, 2) => ("目前排隊", "輛"),
            (Focus::Ring, _) => ("環內換道", "次"),
            (Focus::Moto, 0) => ("機車數", "輛"),
            (Focus::Moto, 1) => ("機車平均延滯", "秒"),
            (Focus::Moto, 2) => ("機車排隊", "輛"),
            (Focus::Moto, _) => ("涉機車衝突", "次"),
            (Focus::Curb, 0) => ("已通過", "輛"),
            (Focus::Curb, 1) => ("平均延滯", "秒"),
            (Focus::Curb, 2) => ("目前排隊", "輛"),
            (Focus::Curb, 3) => ("被擋住的車", "輛"),
            (Focus::Curb, 4) => ("被擋車平均停滯", "秒"),
            (Focus::Curb, _) => ("完成臨停", "次"),
        };
        let val = move |s: &SideLive| match (focus, n) {
            (Focus::All, 0) => s.passed.to_string(),
            (Focus::All, 1) => format!("{:.1}", s.delay_s),
            (Focus::All, 2) => s.queue.to_string(),
            (Focus::All, _) => s.conflicts.to_string(),
            (Focus::Ring, 0) => s.passed.to_string(),
            (Focus::Ring, 1) => format!("{:.1}", s.delay_s),
            (Focus::Ring, 2) => s.queue.to_string(),
            (Focus::Ring, _) => s.ring_changes.to_string(),
            (Focus::Moto, 0) => s.moto_n.to_string(),
            (Focus::Moto, 1) => format!("{:.1}", s.moto_delay_s),
            (Focus::Moto, 2) => s.moto_queue.to_string(),
            (Focus::Moto, _) => s.moto_conflicts.to_string(),
            (Focus::Curb, 0) => s.passed.to_string(),
            (Focus::Curb, 1) => format!("{:.1}", s.delay_s),
            (Focus::Curb, 2) => s.queue.to_string(),
            (Focus::Curb, 3) => s.curb_blocked.to_string(),
            (Focus::Curb, 4) => format!("{:.1}", s.curb_blocked_mean_wait()),
            (Focus::Curb, _) => s.curb_stops.to_string(),
        };
        view! {
            <div class="kpi">
                <p class="kpi-label">{label}</p>
                <p>
                    <span class="kpi-val">
                        {move || ctl.live.with(|l| l.as_ref().map_or_else(|| "—".to_string(), |l| val(&side_of(l, idx))))}
                    </span>
                    <span class="kpi-unit">{unit}</span>
                </p>
            </div>
        }
    };
    view! {
        <div class="min-w-0">
            <div class="mb-1.5 flex min-w-0 items-center gap-2">
                <span class="tag" style=format!("background:{bg}")>
                    {tag}
                </span>
                <h3 class="min-w-0 truncate text-lead font-bold">{name}</h3>
            </div>
            <div class="lab-wrap">
                <canvas
                    node_ref=canvas
                    class="block h-full w-full cursor-grab touch-pan-y"
                    role="img"
                    aria-label=move || format!("{tag} 側路口平面圖：{}", name())
                ></canvas>
            </div>
            <div class="mt-2 grid grid-cols-2 gap-x-4 gap-y-2 sm:grid-cols-4">
                {move || {
                    let n = if ctl.titles.with(|t| t.focus) == Focus::Curb { 6 } else { 4 };
                    (0..n).map(kpi).collect_view()
                }}
            </div>
            {move || {
                let n = ctl.live.with(|l| l.as_ref().map_or(0, |l| side_of(l, idx).forced));
                (n > 0)
                    .then(|| {
                        view! {
                            <p class="note mt-2" role="status">
                                {format!(
                                    "這次有 {n} 輛車是互相等待太久、誰也走不了，才由模型放行的（本專題的假設，不是實際的交通規則）。"
                                )}
                            </p>
                        }
                    })
            }}
        </div>
    }
}

/// 目前差距：由兩邊即時數字算出的一句話。
#[component]
fn GapStrip(ctl: SimCtl) -> impl IntoView {
    let gap = move || {
        let t = ctl.titles.get();
        if t.focus == Focus::Curb {
            let (live_t, a, b) = ctl.live.with(|l| {
                l.map_or((0.0, SideLive::default(), SideLive::default()), |l| {
                    (l.t, l.a, l.b)
                })
            });
            return super::curb::live_sentence(&t.names[0], &t.names[1], &a, &b, live_t);
        }
        let (live_t, a, b) = ctl.live.with(|l| {
            l.map_or((0.0, Tally::default(), Tally::default()), |l| {
                (l.t, l.a.tally(t.focus), l.b.tally(t.focus))
            })
        });
        let subject = if t.focus == Focus::Moto { "機車" } else { "" };
        gap_sentence(
            subject,
            &t.names[0],
            &t.names[1],
            &a,
            &b,
            live_t,
            t.same_flow,
        )
    };
    // 資料夠了卻看不出差別時，補上模型文件寫的原因
    let why = move || {
        let flat = gap().flat;
        preset(ctl.preset.get())
            .map(|p| p.why_flat)
            .filter(|w| flat && !w.is_empty())
    };
    view! {
        <div class="lg:mt-3">
            <p class="strip text-lead font-bold" role="status" aria-live="off">
                {move || gap().text}
            </p>
            {move || why().map(|w| view! { <p class="note mt-2">{w}</p> })}
        </div>
    }
}

/// 一行精簡圖例：只列畫面上真的出現的車種與標記。
#[component]
fn LegendLine(ctl: SimCtl) -> impl IntoView {
    let chip = |color: &'static str, text: &'static str| {
        view! {
            <span class="inline-flex items-center gap-1.5">
                <i class="inline-block h-3 w-3" style=format!("background:{color}")></i>
                {text}
            </span>
        }
    };
    view! {
        <p class="note mt-2 flex flex-wrap items-center gap-x-4 gap-y-1">
            {move || {
                let pr = ctl.titles.with(|t| t.present);
                let any = |f: fn(&super::render::Present) -> bool| pr.iter().any(f);
                view! {
                    {chip("#6F8196", "汽車")}
                    {any(|p| p.moto).then(|| chip("#C8651B", "機車"))}
                    {any(|p| p.bike).then(|| chip("#138F8A", "自行車"))}
                    {any(|p| p.signal).then(|| chip("#1FA85B", "號誌燈（亮的是現在的燈色）"))}
                    {any(|p| p.stop_sign).then(|| chip("#C4161C", "停車標誌"))}
                    {any(|p| p.yield_sign).then(|| chip("#FFFFFF", "讓路標誌"))}
                    {any(|p| p.wait_box).then(|| chip("#F5F5F0", "機車待轉區"))}
                    {any(|p| p.moto_box).then(|| chip("#F5F5F0", "機車停等區"))}
                    {any(|p| p.bike_path).then(|| chip("#B5533C", "自行車道"))}
                    {chip("#E5342B", "衝突發生處")}
                }
            }}
        </p>
    }
}

// ---------------------------------------------------------------- 結論

#[component]
fn Conclusion(
    results: RwSignal<Vec<ScenarioResult>>,
    status: RwSignal<Cmp>,
    flow_pct: RwSignal<u32>,
) -> impl IntoView {
    view! {
        <section class="blk" aria-labelledby="lab-conclusion">
            <h2 id="lab-conclusion" class="blk-title">
                "結論"
            </h2>
            {move || match status.get() {
                Cmp::Running { p, done, total } => {
                    view! {
                        <div class="mt-3" role="status">
                            <div
                                class="h-2 bg-kerb"
                                role="progressbar"
                                aria-valuemin="0"
                                aria-valuemax="100"
                                aria-valuenow=format!("{:.0}", p * 100.0)
                            >
                                <div class="h-full bg-sign-green" style=format!("width:{:.1}%", p * 100.0)></div>
                            </div>
                            <p class="note mt-1">
                                {format!("正在算第 {} ／{} 組（5 個種子各 600 秒）", done + 1, total)}
                            </p>
                        </div>
                    }
                        .into_any()
                }
                _ => ().into_any(),
            }}
            // 上面的車流切到離峰或尖峰時，這裡的數字不會跟著變
            <p class="note mt-3">
                {move || match flow_pct.get() {
                    100 => "結論用平常流量（×1.0）算。".to_string(),
                    p => {
                        let name = Peak::ALL
                            .into_iter()
                            .find(|k| k.pct() == p)
                            .map_or_else(|| "車流量".to_string(), |k| k.label().to_string());
                        format!(
                            "上面的{name}現在是 {p}%（×{}），畫面和數字列用這個流量；這裡的結論仍然用平常流量（×1.0）算，不會跟著變。",
                            pct_factor(p),
                        )
                    }
                }}
            </p>
            {move || {
                let h = results.with(|r| headline(r));
                view! {
                    <div class="mt-4 grid gap-10 lg:grid-cols-2">
                        <ClaimView title="標誌標線的重要" claim=h.marking />
                        <ClaimView title="燈號控制的影響" claim=h.signal />
                    </div>
                }
            }}
            <p class="note mt-6">
                "模型結果：5 個固定種子（1–5）各跑 600 秒的平均，數字是這台裝置剛剛算出來的，不是實地量測。"
                {move || match status.get() {
                    Cmp::Done { secs, runs } if runs > 0 => format!("這一批花了 {secs:.1} 秒。"),
                    _ => String::new(),
                }}
            </p>
        </section>
    }
}

/// 一個有自己結論的題目：算結論要用的狀態（結果、進度、背景工作是否還活著）。
#[derive(Clone, Copy)]
struct TopicState {
    topic: &'static Topic,
    results: RwSignal<Vec<ScenarioResult>>,
    status: RwSignal<Cmp>,
    alive: AliveSv,
}

/// 題目的結論：離峰、平常、尖峰各一組（固定種子 1–5、各 600 秒的平均）。
#[component]
fn TopicConclusion(st: TopicState) -> impl IntoView {
    let TopicState {
        topic,
        results,
        status,
        ..
    } = st;
    view! {
        <section class="blk" aria-labelledby="lab-topic">
            <h2 id="lab-topic" class="blk-title">
                {topic.heading}
            </h2>
            {move || match status.get() {
                Cmp::Running { p, done, total } => {
                    view! {
                        <div class="mt-3" role="status">
                            <div
                                class="h-2 bg-kerb"
                                role="progressbar"
                                aria-valuemin="0"
                                aria-valuemax="100"
                                aria-valuenow=format!("{:.0}", p * 100.0)
                            >
                                <div class="h-full bg-sign-green" style=format!("width:{:.1}%", p * 100.0)></div>
                            </div>
                            <p class="note mt-1">
                                {format!("正在算第 {} ／{} 組（5 個種子各 600 秒）", done + 1, total)}
                            </p>
                        </div>
                    }
                        .into_any()
                }
                _ => ().into_any(),
            }}
            <p class="note mt-3">
                "這一段的結論固定用離峰（50%）、平常（100%）、尖峰（130%）三個流量算，不會跟著上面的車流量變。"
            </p>
            <div class="mt-4">
                {move || {
                    let c = results.with(|r| (topic.claim)(r));
                    view! { <ClaimView title=topic.claim_title claim=c /> }
                }}
            </div>
            <p class="note mt-6">
                "模型結果：5 個固定種子（1–5）各跑 600 秒的平均，數字是這台裝置剛剛算出來的，不是實地量測。"
                {move || match status.get() {
                    Cmp::Done { secs, runs } if runs > 0 => format!("這一批花了 {secs:.1} 秒。"),
                    _ => String::new(),
                }}
            </p>
        </section>
    }
}

#[component]
fn ClaimView(title: &'static str, claim: Option<Claim>) -> impl IntoView {
    view! {
        <div class="min-w-0">
            <h3 class="text-lead font-bold">{title}</h3>
            {match claim {
                None => {
                    view! { <p class="mt-2 text-lead text-asphalt-2">"算出來之後，這裡會出現一句結論。"</p> }
                        .into_any()
                }
                Some(c) => {
                    let rows = c
                        .rows
                        .iter()
                        .map(|r| {
                            let max = r.a.max(r.b).max(1e-9);
                            let bar = move |name: &'static str, v: f64, cls: &'static str| {
                                view! {
                                    <div class="flex items-center gap-2">
                                        <span class="note w-28 flex-none">{name}</span>
                                        <div class=format!("bar {cls}") style=format!("width:{:.1}%", (v / max * 70.0).max(0.5))></div>
                                        <span class="num text-body font-bold">{format!("{v:.1}")}</span>
                                    </div>
                                }
                            };
                            view! {
                                <div class="mt-3">
                                    <p class="note">{r.metric}</p>
                                    <div class="mt-1 space-y-1">
                                        {bar(r.a_name, r.a, "bar-before")} {bar(r.b_name, r.b, "bar-after")}
                                    </div>
                                </div>
                            }
                        })
                        .collect_view();
                    let notes = c.notes.iter().map(|n| view! { <li>{n.clone()}</li> }).collect_view();
                    let details = c
                        .details
                        .iter()
                        .map(|d| view! { <li>{d.clone()}</li> })
                        .collect_view();
                    view! {
                        <p class="mt-2 text-head font-bold">{c.text.clone()}</p>
                        <ul class="mt-3 list-disc space-y-1 pl-5 text-body">{details}</ul>
                        <div class="mt-3">{rows}</div>
                        <ul class="note mt-3 list-disc space-y-1 pl-5">{notes}</ul>
                    }
                        .into_any()
                }
            }}
        </div>
    }
}

// ---------------------------------------------------------------- 收合區

#[component]
fn Folds(ctl: SimCtl, results: RwSignal<Vec<ScenarioResult>>) -> impl IntoView {
    view! {
        <div class="flex flex-col gap-2">
            <details class="fold blk">
                <summary>"全部比較（標誌標線、燈號控制、各國設計）"</summary>
                <div class="pb-4 pt-2">
                    <ComparePanel results=results />
                </div>
            </details>
            <details class="fold blk">
                <summary>"自己設計一個路口"</summary>
                <div class="pb-4 pt-2">
                    <CustomForm ctl=ctl />
                </div>
            </details>
            <details class="fold blk">
                <summary>"模型說明與限制"</summary>
                <div class="pb-4 pt-2">
                    <LimitsList />
                    <PerfNote ctl=ctl />
                </div>
            </details>
            <details class="fold blk">
                <summary>"參考資料出處"</summary>
                <div class="pb-4 pt-2">
                    <SourcesList />
                </div>
            </details>
        </div>
    }
}

/// 這台裝置的實測效能（兩邊模擬＋繪圖）。
#[component]
fn PerfNote(ctl: SimCtl) -> impl IntoView {
    view! {
        <p class="note mt-6">
            {move || match ctl.perf.get() {
                None => "這台裝置的每幀耗時：量測中…".to_string(),
                Some(p) => {
                    format!(
                        "這台裝置實測（{:.0}×，兩邊模擬加繪圖）：每幀 p50 {:.2} ms、p99 {:.2} ms；中位數拆開：模擬 {:.2} ms、繪圖 {:.2} ms{}{}。",
                        p.speed,
                        p.frame.p50_ms,
                        p.frame.p99_ms,
                        p.step_p50,
                        p.draw_p50,
                        p.fps.map(|f| format!("；{f:.0} fps（近 1 秒平均）")).unwrap_or_default(),
                        p.eff_speed
                            .map(|e| format!("；實際推進約 {e:.1}×"))
                            .unwrap_or_default(),
                    )
                }
            }}
        </p>
    }
}
