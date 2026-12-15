//! 前台控制區：給觀眾玩的按鈕。所有觀眾共用同一個路口，畫面上有註明。
//!
//! - 模式、情境、改善前／改善後、救護車、行人：單擊就送。
//! - 車流設定（流量、兩個轉向比例、隨機事件）：先改草稿，顯示與目前設定的差異，按「套用」才一起送出。
//! - 每個端點有各自的冷卻倒數（來自 `LiveState.cooldown`，429 時再讀後端回的剩餘秒數）。
//! - 失敗時 toast 顯示後端回的訊息；423 Locked 另外標成「控制已鎖定」並停用按鈕。
//!
//! 配時參數、模擬感知層斷線、重置不放在前台（之後在後台頁）。

use std::future::Future;
use std::time::Duration;

use leptos::prelude::*;
use leptos::task::spawn_local;
use signalforge_shared::api::{AmbulanceRequest, ControlOk, ModeRequest, ScenarioRequest};
use signalforge_shared::geo::Layout;
use signalforge_shared::traffic::{
    DEST_PCT_MAX, TrafficSettings, VOLUME_PCT_MAX, VOLUME_PCT_MIN, VOLUME_PCT_STEP,
};
use signalforge_shared::types::{Direction, Mode, Scenario};

use crate::anim::perf_now;
use crate::net::{CtlError, post_empty, post_json};
use crate::state::{Sig, ToastKind, toast};
use crate::ui::Panel;

const API_MODE: &str = "/api/control/mode";
const API_SCENARIO: &str = "/api/control/scenario";
const API_AMBULANCE: &str = "/api/control/ambulance";
const API_PEDESTRIAN: &str = "/api/control/pedestrian";
const API_TRAFFIC: &str = "/api/control/traffic";

/// 本機冷卻格的索引（與 `Sig::local_cd` 對應）。
const CD_AMBULANCE: usize = 0;
const CD_SCENARIO: usize = 1;
const CD_TRAFFIC: usize = 2;
const CD_PEDESTRIAN: usize = 3;
const CD_MODE: usize = 4;

/// 423 之後停用控制多久，之後允許再試一次（後端解鎖後不必重新整理頁面）。
const LOCK_RECHECK_S: u64 = 30;

/// 冷卻剩餘秒數：伺服器回報的（每秒更新）與本機記到的 429 剩餘時間，取大的。
fn cooldown_left(sig: Sig, idx: usize, server: u32) -> u32 {
    let local = ((sig.local_cd.get()[idx] - sig.tick_ms.get()) / 1000.0)
        .ceil()
        .max(0.0) as u32;
    server.max(local)
}

/// 送出一個控制請求，結果用 toast 告訴使用者；429 記下剩餘秒數，423 鎖定控制。
fn act(
    sig: Sig,
    cd_idx: usize,
    fut: impl Future<Output = Result<ControlOk, CtlError>> + 'static,
    on_ok: impl FnOnce() + 'static,
) {
    if sig.busy.get_untracked() {
        return;
    }
    sig.busy.set(true);
    spawn_local(async move {
        match fut.await {
            Ok(ok) => {
                sig.locked.set(None);
                toast(sig, ToastKind::Ok, ok.message);
                on_ok();
            }
            Err(e) => match e.status {
                423 => {
                    let msg = e.message.clone();
                    sig.locked.set(Some(msg.clone()));
                    toast(sig, ToastKind::Locked, msg.clone());
                    set_timeout(
                        move || {
                            if sig.locked.get_untracked().as_deref() == Some(msg.as_str()) {
                                sig.locked.set(None);
                            }
                        },
                        Duration::from_secs(LOCK_RECHECK_S),
                    );
                }
                429 => {
                    if let Some(s) = e.retry_after_s {
                        sig.local_cd.update(|c| {
                            c[cd_idx] = perf_now() + f64::from(s) * 1000.0;
                        });
                    }
                    toast(sig, ToastKind::Err, e.message);
                }
                _ => toast(sig, ToastKind::Err, e.message),
            },
        }
        sig.busy.set(false);
    });
}

/// 後台是否鎖定了前台控制（隨 SSE 推來的 `controls_locked`）。
fn server_locked(sig: Sig) -> bool {
    sig.live
        .with(|l| l.as_ref().is_some_and(|s| s.controls_locked))
}

/// 控制是否被停用：正在送請求，或被後端鎖定（狀態推播或 423 回應）。
fn blocked(sig: Sig) -> bool {
    sig.busy.get() || sig.locked.get().is_some() || server_locked(sig)
}

// ---------------------------------------------------------------- 小元件

#[component]
fn Card(
    title: &'static str,
    #[prop(into, optional)] cooldown: Signal<u32>,
    children: Children,
) -> impl IntoView {
    view! {
        <div class="rounded-xl border border-white/[0.07] bg-ink-900/50 p-3">
            <div class="mb-2 flex items-center justify-between gap-2">
                <h3 class="text-[13px] font-semibold text-slate-100">{title}</h3>
                {move || {
                    let c = cooldown.get();
                    (c > 0)
                        .then(|| {
                            view! {
                                <span class="cd-chip" role="timer" aria-label=format!("冷卻剩 {c} 秒")>
                                    "冷卻 " {c} " 秒"
                                </span>
                            }
                        })
                }}
            </div>
            {children()}
        </div>
    }
}

fn rows_diff(cur: &TrafficSettings, want: &TrafficSettings) -> Vec<String> {
    let mut v = Vec::new();
    if cur.volume_pct != want.volume_pct {
        v.push(format!("車流量 {}% → {}%", cur.volume_pct, want.volume_pct));
    }
    if cur.offramp_right_pct != want.offramp_right_pct {
        v.push(format!(
            "下匝道右轉 {}% → {}%",
            cur.offramp_right_pct, want.offramp_right_pct
        ));
    }
    if cur.frontage_onramp_pct != want.frontage_onramp_pct {
        v.push(format!(
            "平面側車道上國道 {}% → {}%",
            cur.frontage_onramp_pct, want.frontage_onramp_pct
        ));
    }
    if cur.random_pedestrians != want.random_pedestrians {
        v.push(format!(
            "隨機行人 {} → {}",
            on_off(cur.random_pedestrians),
            on_off(want.random_pedestrians)
        ));
    }
    if cur.random_ambulances != want.random_ambulances {
        v.push(format!(
            "隨機救護車 {} → {}",
            on_off(cur.random_ambulances),
            on_off(want.random_ambulances)
        ));
    }
    v
}

const fn on_off(b: bool) -> &'static str {
    if b { "開" } else { "關" }
}

// ---------------------------------------------------------------- 控制面板

#[component]
pub fn ControlPanel() -> impl IntoView {
    let sig = expect_context::<Sig>();
    // 草稿：None ＝ 跟著伺服器目前的設定
    let draft = RwSignal::new(None::<TrafficSettings>);

    let desired = Memo::new(move |_| {
        sig.live
            .with(|l| l.as_ref().map(|s| s.traffic_desired))
            .unwrap_or_default()
    });
    let shown = Memo::new(move |_| draft.get().unwrap_or_else(|| desired.get()));
    // 草稿與伺服器一致了（套用成功、伺服器已更新）就回到「跟著伺服器」
    Effect::new(move |_| {
        let d = desired.get();
        if let Some(cur) = draft.get_untracked()
            && cur == d
        {
            draft.set(None);
        }
    });
    let edit = move |f: Box<dyn Fn(&mut TrafficSettings)>| {
        let mut t = shown.get_untracked();
        f(&mut t);
        // layout 不在草稿裡：永遠用伺服器目前的
        t.layout = desired.get_untracked().layout;
        draft.set(Some(t));
    };
    let diff = Memo::new(move |_| {
        let mut want = shown.get();
        want.layout = desired.get().layout;
        rows_diff(&desired.get(), &want)
    });

    let cd = move |idx: usize, f: fn(&signalforge_shared::api::Cooldowns) -> u32| {
        Signal::derive(move || {
            let server = sig.live.with(|l| l.as_ref().map_or(0, |s| f(&s.cooldown)));
            cooldown_left(sig, idx, server)
        })
    };
    let cd_amb = cd(CD_AMBULANCE, |c| c.ambulance_s);
    let cd_scn = cd(CD_SCENARIO, |c| c.scenario_s);
    let cd_trf = cd(CD_TRAFFIC, |c| c.traffic_s);
    let cd_ped = Signal::derive(move || cooldown_left(sig, CD_PEDESTRIAN, 0));
    let cd_mode = Signal::derive(move || cooldown_left(sig, CD_MODE, 0));

    let mode = Memo::new(move |_| sig.live.with(|l| l.as_ref().map(|s| s.mode)));
    let scenario = Memo::new(move |_| sig.live.with(|l| l.as_ref().map(|s| s.scenario_desired)));
    let amb_active = Memo::new(move |_| {
        sig.live
            .with(|l| l.as_ref().is_some_and(|s| s.ambulance.is_some()))
    });
    let ped_pending = Memo::new(move |_| {
        sig.live
            .with(|l| l.as_ref().is_some_and(|s| s.pedestrian_pending))
    });
    let ready = Memo::new(move |_| sig.live.with(|l| l.is_some()));

    let send_mode = move |m: Mode| {
        act(
            sig,
            CD_MODE,
            post_json(API_MODE, ModeRequest { mode: m }),
            || {},
        );
    };
    let send_scenario = move |s: Scenario| {
        act(
            sig,
            CD_SCENARIO,
            post_json(API_SCENARIO, ScenarioRequest { scenario: s }),
            || {},
        );
    };
    let send_ambulance = move |d: Direction| {
        act(
            sig,
            CD_AMBULANCE,
            post_json(API_AMBULANCE, AmbulanceRequest { direction: d }),
            || {},
        );
    };
    let send_layout = move |l: Layout| {
        let mut t = desired.get_untracked();
        t.layout = l;
        act(sig, CD_TRAFFIC, post_json(API_TRAFFIC, t), || {});
    };
    let apply = move || {
        let mut t = shown.get_untracked();
        t.layout = desired.get_untracked().layout;
        act(sig, CD_TRAFFIC, post_json(API_TRAFFIC, t), || {});
    };

    let seg = move |label: &'static str,
                    on: Signal<bool>,
                    disabled: Signal<bool>,
                    click: Box<dyn Fn()>| {
        view! {
            <button
                type="button"
                class=move || if on.get() { "seg seg-on" } else { "seg" }
                aria-pressed=move || on.get().to_string()
                prop:disabled=move || disabled.get()
                on:click=move |_| click()
            >
                {label}
            </button>
        }
    };
    let off = Signal::derive(move || !ready.get() || blocked(sig));
    let off_cd =
        move |c: Signal<u32>| Signal::derive(move || !ready.get() || blocked(sig) || c.get() > 0);

    view! {
        <Panel title="控制區" hint="觀眾共用" class="order-2 lg:order-none">
            <p class="shared-note" role="note">
                <span class="font-semibold text-amber-200">"所有觀眾共用同一個路口。"</span>
                "你按下去，其他人的畫面也會跟著變；每項操作有冷卻時間，避免互相打架。"
            </p>

            {move || {
                sig.locked
                    .get()
                    .or_else(|| server_locked(sig).then(|| "展示中，控制已鎖定".to_owned()))
                    .map(|m| {
                        view! {
                            <div class="banner mb-3 border-sig-yellow/50 bg-sig-yellow/10 text-amber-100" role="alert">
                                <span class="mt-1 h-2 w-2 flex-none rounded-full bg-sig-yellow"></span>
                                <p>
                                    <span class="font-semibold">"控制已鎖定"</span>
                                    "：" {m}
                                </p>
                            </div>
                        }
                    })
            }}

            <div class="grid gap-3">
                <Card title="號誌模式" cooldown=cd_mode>
                    <div class="seg-group w-full">
                        {seg("智慧配時", Signal::derive(move || mode.get() == Some(Mode::Smart)), off, Box::new(move || send_mode(Mode::Smart)))}
                        {seg("固定配時", Signal::derive(move || mode.get() == Some(Mode::Fixed)), off, Box::new(move || send_mode(Mode::Fixed)))}
                    </div>
                    <p class="hint">"智慧：依排隊、連接段占用調整綠燈並讓救護車優先；固定：每時相固定秒數、不讓路。"</p>
                </Card>

                <Card title="車流情境" cooldown=cd_scn>
                    <div class="grid gap-1.5">
                        {[Scenario::PeakAsymmetric, Scenario::OffPeakBalanced, Scenario::Surge]
                            .into_iter()
                            .map(|sc| {
                                let on = Signal::derive(move || scenario.get() == Some(sc));
                                let dis = off_cd(cd_scn);
                                view! {
                                    <button
                                        type="button"
                                        class=move || if on.get() { "opt opt-on" } else { "opt" }
                                        aria-pressed=move || on.get().to_string()
                                        prop:disabled=move || dis.get() && !on.get()
                                        on:click=move |_| send_scenario(sc)
                                    >
                                        <span class="opt-dot"></span>
                                        <span class="min-w-0 flex-1">
                                            <span class="block">{sc.label()}</span>
                                            <span class="block text-[11px] text-slate-500">
                                                {match sc {
                                                    Scenario::PeakAsymmetric => "下匝道與平面側車道車流大",
                                                    Scenario::OffPeakBalanced => "各進入點車流都小",
                                                    Scenario::Surge => "下匝道車流暫時暴增，之後自動回尖峰",
                                                }}
                                            </span>
                                        </span>
                                    </button>
                                }
                            })
                            .collect_view()}
                    </div>
                </Card>

                <Card title="道路配置" cooldown=cd_trf>
                    <div class="seg-group w-full">
                        {seg(
                            "改善前（現況）",
                            Signal::derive(move || desired.get().layout == Layout::Before),
                            off_cd(cd_trf),
                            Box::new(move || send_layout(Layout::Before)),
                        )}
                        {seg(
                            "改善後",
                            Signal::derive(move || desired.get().layout == Layout::After),
                            off_cd(cd_trf),
                            Box::new(move || send_layout(Layout::After)),
                        )}
                    </div>
                    <p class="hint">
                        "改善後：實體分隔島＋分流時相＋加長匯入段＋行人觸動號誌。與下面的車流設定共用冷卻。"
                    </p>
                </Card>

                <Card title="車流設定" cooldown=cd_trf>
                    <div class="grid gap-3.5">
                        <Slide
                            label="車流量"
                            unit="%"
                            min=VOLUME_PCT_MIN
                            max=VOLUME_PCT_MAX
                            step=VOLUME_PCT_STEP
                            value=Signal::derive(move || shown.get().volume_pct)
                            applied=Signal::derive(move || desired.get().volume_pct)
                            disabled=off
                            on_input=Callback::new(move |v: u16| edit(Box::new(move |t| t.volume_pct = v)))
                        />
                        <Slide
                            label="下匝道右轉中正一路"
                            unit="%"
                            min=0
                            max=u16::from(DEST_PCT_MAX)
                            step=5
                            value=Signal::derive(move || u16::from(shown.get().offramp_right_pct))
                            applied=Signal::derive(move || u16::from(desired.get().offramp_right_pct))
                            disabled=off
                            on_input=Callback::new(move |v: u16| edit(Box::new(move |t| t.offramp_right_pct = v as u8)))
                        />
                        <Slide
                            label="平面側車道直行上國道"
                            unit="%"
                            min=0
                            max=u16::from(DEST_PCT_MAX)
                            step=5
                            value=Signal::derive(move || u16::from(shown.get().frontage_onramp_pct))
                            applied=Signal::derive(move || u16::from(desired.get().frontage_onramp_pct))
                            disabled=off
                            on_input=Callback::new(move |v: u16| edit(Box::new(move |t| t.frontage_onramp_pct = v as u8)))
                        />
                        <div class="grid gap-1.5 sm:grid-cols-2">
                            <Toggle
                                label="隨機行人"
                                on=Signal::derive(move || shown.get().random_pedestrians)
                                disabled=off
                                click=Callback::new(move |_| edit(Box::new(|t| t.random_pedestrians = !t.random_pedestrians)))
                            />
                            <Toggle
                                label="隨機救護車"
                                on=Signal::derive(move || shown.get().random_ambulances)
                                disabled=off
                                click=Callback::new(move |_| edit(Box::new(|t| t.random_ambulances = !t.random_ambulances)))
                            />
                        </div>
                    </div>

                    {move || {
                        let d = diff.get();
                        (!d.is_empty())
                            .then(|| {
                                view! {
                                    <div class="diff-box" role="status">
                                        <p class="mb-1 text-[11px] font-semibold tracking-wide text-sky-200">"尚未套用的變更"</p>
                                        <ul class="space-y-0.5 text-xs text-slate-200">
                                            {d.into_iter().map(|t| view! { <li class="tabular-nums">{t}</li> }).collect_view()}
                                        </ul>
                                    </div>
                                }
                            })
                    }}
                    <div class="mt-3 flex gap-2">
                        <button
                            type="button"
                            class="btn-primary flex-1"
                            prop:disabled=move || diff.get().is_empty() || off_cd(cd_trf).get()
                            on:click=move |_| apply()
                        >
                            {move || {
                                let c = cd_trf.get();
                                if c > 0 { format!("冷卻中 {c} 秒") } else { "套用".to_string() }
                            }}
                        </button>
                        <button
                            type="button"
                            class="btn-ghost"
                            prop:disabled=move || diff.get().is_empty()
                            on:click=move |_| draft.set(None)
                        >
                            "還原"
                        </button>
                    </div>
                </Card>

                <Card title="救護車與行人" cooldown=cd_amb>
                    <div class="grid gap-1.5">
                        <button
                            type="button"
                            class="opt"
                            prop:disabled=move || off_cd(cd_amb).get() || amb_active.get()
                            on:click=move |_| send_ambulance(Direction::NorthSouth)
                        >
                            <span class="amb-dot"></span>
                            <span class="min-w-0 flex-1">
                                <span class="block">"叫救護車・下匝道路線"</span>
                                <span class="block text-[11px] text-slate-500">"從下匝道直行武營路，只過西側路口"</span>
                            </span>
                        </button>
                        <button
                            type="button"
                            class="opt"
                            prop:disabled=move || off_cd(cd_amb).get() || amb_active.get()
                            on:click=move |_| send_ambulance(Direction::EastWest)
                        >
                            <span class="amb-dot"></span>
                            <span class="min-w-0 flex-1">
                                <span class="block">"叫救護車・中正一路路線"</span>
                                <span class="block text-[11px] text-slate-500">"一路往東，經連接段通過兩個路口"</span>
                            </span>
                        </button>
                        {move || {
                            amb_active
                                .get()
                                .then(|| view! { <p class="hint">"已有救護車事件進行中，結束後才能再叫。"</p> })
                        }}
                        <button
                            type="button"
                            class="opt mt-1"
                            prop:disabled=move || off_cd(cd_ped).get() || ped_pending.get()
                            on:click=move |_| act(sig, CD_PEDESTRIAN, post_empty(API_PEDESTRIAN), || {})
                        >
                            <span class="ped-dot"></span>
                            <span class="min-w-0 flex-1">
                                <span class="block">
                                    {move || if ped_pending.get() { "行人鈕已受理，等待行人時相…" } else { "按行人鈕" }}
                                </span>
                                <span class="block text-[11px] text-slate-500">
                                    "改善前：西側路口全紅讓行人過；改善後：只暫停右轉車流"
                                </span>
                            </span>
                        </button>
                    </div>
                </Card>
            </div>
        </Panel>
    }
}

/// 滑桿：顯示目前值，與已套用值不同時標出「目前 → 新值」。
#[component]
fn Slide(
    label: &'static str,
    unit: &'static str,
    min: u16,
    max: u16,
    step: u16,
    #[prop(into)] value: Signal<u16>,
    #[prop(into)] applied: Signal<u16>,
    #[prop(into)] disabled: Signal<bool>,
    on_input: Callback<u16>,
) -> impl IntoView {
    view! {
        <label class="block">
            <span class="flex items-baseline justify-between gap-2 text-xs text-slate-300">
                <span>{label}</span>
                <span class="tabular-nums">
                    {move || {
                        let (v, a) = (value.get(), applied.get());
                        if v == a {
                            view! { <span class="font-semibold text-slate-50">{v} {unit}</span> }.into_any()
                        } else {
                            view! {
                                <span class="text-slate-500 line-through">{a} {unit}</span>
                                <span class="ml-1.5 font-semibold text-sky-300">{v} {unit}</span>
                            }
                                .into_any()
                        }
                    }}
                </span>
            </span>
            <input
                type="range"
                class="range"
                min=min
                max=max
                step=step
                prop:value=move || value.get()
                prop:disabled=move || disabled.get()
                aria-label=label
                on:input=move |ev| {
                    if let Ok(v) = event_target_value(&ev).parse::<u16>() {
                        on_input.run(v);
                    }
                }
            />
            <span class="flex justify-between text-[10px] tabular-nums text-slate-600">
                <span>{min} {unit}</span>
                <span>{max} {unit}</span>
            </span>
        </label>
    }
}

#[component]
fn Toggle(
    label: &'static str,
    #[prop(into)] on: Signal<bool>,
    #[prop(into)] disabled: Signal<bool>,
    click: Callback<()>,
) -> impl IntoView {
    view! {
        <button
            type="button"
            role="switch"
            aria-checked=move || on.get().to_string()
            class=move || if on.get() { "opt opt-on" } else { "opt" }
            prop:disabled=move || disabled.get()
            on:click=move |_| click.run(())
        >
            <span class="opt-dot"></span>
            <span class="flex-1">{label}</span>
            <span class="text-[11px] text-slate-400">{move || on_off(on.get())}</span>
        </button>
    }
}
