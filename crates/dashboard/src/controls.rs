//! 前台控制區：給觀眾玩的按鈕。所有觀眾共用同一個路口，畫面上有註明。
//!
//! - 模式、情境、改善前／改善後、救護車、行人：單擊就送。
//! - 車流設定（流量、兩個轉向比例、隨機事件）：先改草稿，顯示與目前設定的差異，按「套用」才一起送出。
//! - 每個端點有各自的冷卻倒數（來自 `LiveState.cooldown`，429 時再讀後端回的剩餘秒數）。
//! - 要登入才能操作（訪客全部停用，登入狀態見 `session.rs`）；操作走 `/api/admin/control/*`，後端會記錄帳號。
//! - 失敗時 toast 顯示後端回的訊息；423 Locked 另外標成「控制已鎖定」並停用按鈕。
//!
//! 「重置車輛」要按兩次（第一次變成「再按一次確認」，4 秒內再按才送出）；只清車與統計，設定不變。
//! 配時參數、模擬感知層斷線、完整重置不放在前台（在後台頁）。

use std::future::Future;
use std::time::Duration;

use leptos::prelude::*;
use leptos::task::spawn_local;
use signalforge_shared::api::{
    AmbulanceRequest, ControlOk, ModeRequest, ScenarioRequest, SpeedRequest,
};
use signalforge_shared::geo::Layout;
use signalforge_shared::traffic::{
    DEST_PCT_MAX, TrafficSettings, VOLUME_PCT_MAX, VOLUME_PCT_MIN, VOLUME_PCT_STEP,
};
use signalforge_shared::types::{Direction, Mode, SPEEDS, Scenario};

use crate::anim::perf_now;
use crate::net::{CtlError, post_empty, post_json};
use crate::session::{
    BLOCKED_TEXT, ControlView, EXPIRED_TEXT, Failure, Notice, Session, classify_failure,
    control_view, refresh_session,
};
use crate::state::{Sig, ToastKind, toast};

const API_MODE: &str = "/api/admin/control/mode";
const API_SCENARIO: &str = "/api/admin/control/scenario";
const API_AMBULANCE: &str = "/api/admin/control/ambulance";
const API_PEDESTRIAN: &str = "/api/admin/control/pedestrian";
const API_TRAFFIC: &str = "/api/admin/control/traffic";
const API_SPEED: &str = "/api/admin/control/speed";
const API_RESET_VEHICLES: &str = "/api/admin/control/reset-vehicles";

/// 本機冷卻格的索引（與 `Sig::local_cd` 對應）。
const CD_AMBULANCE: usize = 0;
const CD_SCENARIO: usize = 1;
const CD_TRAFFIC: usize = 2;
const CD_PEDESTRIAN: usize = 3;
const CD_MODE: usize = 4;
const CD_SPEED: usize = 5;
const CD_RESET: usize = 6;

/// 「重置車輛」第一次按下後，多久內再按一次才算確認。
const RESET_CONFIRM_S: u64 = 4;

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
    // 訪客按停用的按鈕也不可以送出請求（保險：按鈕本來就停用）
    if sig.busy.get_untracked() || !sig.session.get_untracked().logged_in() {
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
            Err(e) => match classify_failure(e.status, &e.code) {
                Failure::LoginExpired => {
                    sig.session.set(Session::GUEST);
                    toast(sig, ToastKind::Err, EXPIRED_TEXT);
                }
                Failure::Blocked => {
                    refresh_session(sig);
                    toast(sig, ToastKind::Err, BLOCKED_TEXT);
                }
                Failure::Locked => {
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
                Failure::RateLimited => {
                    if let Some(s) = e.retry_after_s {
                        sig.local_cd.update(|c| {
                            c[cd_idx] = perf_now() + f64::from(s) * 1000.0;
                        });
                    }
                    toast(sig, ToastKind::Err, e.message);
                }
                Failure::Other => toast(sig, ToastKind::Err, e.message),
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

/// 目前身分看到的控制區（站長不受前台鎖定限制）。
fn cview(sig: Sig) -> ControlView {
    control_view(
        sig.session.get(),
        sig.locked.get().is_some() || server_locked(sig),
    )
}

/// 控制是否被停用：正在送請求，或沒登入、被停用、被鎖定。
fn blocked(sig: Sig) -> bool {
    sig.busy.get() || !cview(sig).enabled
}

// ---------------------------------------------------------------- 小元件

/// 一列控制：左邊名稱，右邊按鈕；冷卻中時在按鈕下面標出剩幾秒（標線黃粗底線）。
#[component]
fn Row(
    label: &'static str,
    #[prop(into, optional)] cooldown: Signal<u32>,
    children: Children,
) -> impl IntoView {
    view! {
        <div class="grid grid-cols-[2.9rem_minmax(0,1fr)] items-start gap-x-2">
            <h3 class="pt-[0.6rem] text-body font-bold">{label}</h3>
            <div class="min-w-0">
                {children()}
                {move || {
                    let c = cooldown.get();
                    (c > 0)
                        .then(|| {
                            view! {
                                <p class="mt-1.5">
                                    <span class="cd" role="timer" aria-label=format!("冷卻剩 {c} 秒")>
                                        "冷卻 " {c} " 秒"
                                    </span>
                                </p>
                            }
                        })
                }}
            </div>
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
    let cd_speed = Signal::derive(move || cooldown_left(sig, CD_SPEED, 0));
    let cd_reset = cd(CD_RESET, |c| c.reset_vehicles_s);
    // 兩段確認：armed 為 true 時再按一次才送出；用世代編號讓舊的計時器不會取消新的確認狀態
    let armed = RwSignal::new(false);
    let armed_gen = RwSignal::new(0_u32);
    let click_reset = move || {
        if !armed.get_untracked() {
            armed.set(true);
            let g = armed_gen.get_untracked().wrapping_add(1);
            armed_gen.set(g);
            set_timeout(
                move || {
                    if armed_gen.get_untracked() == g {
                        armed.set(false);
                    }
                },
                Duration::from_secs(RESET_CONFIRM_S),
            );
            return;
        }
        armed.set(false);
        armed_gen.update(|g| *g = g.wrapping_add(1));
        act(sig, CD_RESET, post_empty(API_RESET_VEHICLES), || {});
    };

    let mode = Memo::new(move |_| sig.live.with(|l| l.as_ref().map(|s| s.mode)));
    let speed = Memo::new(move |_| sig.live.with(|l| l.as_ref().map(|s| s.speed)));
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
    let send_speed = move |k: u8| {
        act(
            sig,
            CD_SPEED,
            post_json(API_SPEED, SpeedRequest { speed: k }),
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
                    tip: &'static str,
                    click: Box<dyn Fn()>| {
        view! {
            <button
                type="button"
                class=move || if on.get() { "sw sw-on" } else { "sw" }
                title=tip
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

    let amb_btn = move |dir: Direction, dest: &'static str, tip: &'static str| {
        view! {
            <button
                type="button"
                class="act act-act"
                title=tip
                aria-label=format!("救護車：{dest}")
                prop:disabled=move || off_cd(cd_amb).get() || amb_active.get()
                on:click=move |_| send_ambulance(dir)
            >
                <span class="block text-note">"救護車"</span>
                <span class="block font-bold">{dest}</span>
            </button>
        }
    };

    view! {
        <section class="blk" aria-labelledby="ctl-title">
            <div class="flex flex-wrap items-baseline justify-between gap-x-4 gap-y-0.5">
                <h2 id="ctl-title" class="blk-title">"控制"</h2>
                {move || {
                    let v = cview(sig);
                    (!v.show_login).then(|| view! { <p class="note">{v.caption}</p> })
                }}
            </div>

            {move || {
                let v = cview(sig);
                v.show_login
                    .then(|| {
                        view! {
                            <div class="strip mt-3 flex flex-wrap items-center justify-between gap-x-3 gap-y-2">
                                <p>{v.caption}</p>
                                <a
                                    class="go inline-flex items-center"
                                    href="/admin/login"
                                >
                                    "登入"
                                </a>
                            </div>
                        }
                    })
            }}
            {move || {
                let v = cview(sig);
                (v.show_admin)
                    .then(|| {
                        view! {
                            <p class="mt-2 flex flex-wrap gap-2">
                                <a
                                    class="linkbtn"
                                    href="/admin"
                                    target="_blank"
                                    rel="noopener"
                                >
                                    "後台"
                                    <span class="sr-only">"（另開新分頁）"</span>
                                </a>
                                {v
                                    .show_logout
                                    .then(|| {
                                        view! {
                                            <a class="linkbtn" href="/cdn-cgi/access/logout">
                                                "登出"
                                            </a>
                                        }
                                    })}
                            </p>
                        }
                    })
            }}

            {move || match cview(sig).notice {
                Notice::None => None,
                Notice::Blocked => {
                    Some(
                        view! {
                            <p class="strip strip-red mt-3" role="alert">
                                <span class="font-bold">"已停用"</span>
                                "：" {BLOCKED_TEXT}
                            </p>
                        }
                            .into_any(),
                    )
                }
                Notice::Locked => {
                    let m = sig
                        .locked
                        .get()
                        .unwrap_or_else(|| "展示中，控制已鎖定".to_owned());
                    Some(
                        view! {
                            <p class="strip strip-red mt-3" role="alert">
                                <span class="font-bold">"控制已鎖定"</span>
                                "：" {m}
                            </p>
                        }
                            .into_any(),
                    )
                }
            }}

            <div class="mt-2.5 grid gap-2">
                <Row label="號誌" cooldown=cd_mode>
                    <div class="sw-group">
                        {seg(
                            "智慧配時",
                            Signal::derive(move || mode.get() == Some(Mode::Smart)),
                            off,
                            "依排隊與連接段占用調整綠燈，並讓救護車優先",
                            Box::new(move || send_mode(Mode::Smart)),
                        )}
                        {seg(
                            "固定配時",
                            Signal::derive(move || mode.get() == Some(Mode::Fixed)),
                            off,
                            "每個時相固定秒數，不讓路給救護車",
                            Box::new(move || send_mode(Mode::Fixed)),
                        )}
                    </div>
                </Row>

                <Row label="速度" cooldown=cd_speed>
                    <div class="sw-group sw-big">
                        {SPEEDS
                            .into_iter()
                            .map(|k| {
                                let name = match k {
                                    1 => "1×",
                                    2 => "2×",
                                    4 => "4×",
                                    8 => "8×",
                                    16 => "16×",
                                    _ => "32×",
                                };
                                let tip = if k == 1 {
                                    "正常速度：模擬 1 秒等於現實 1 秒"
                                } else {
                                    "加速：每一步仍是模擬 1 秒，現實時間走得比較快；燈號秒數、排隊與等待時間都是模擬秒"
                                };
                                seg(
                                    name,
                                    Signal::derive(move || speed.get() == Some(k)),
                                    off_cd(cd_speed),
                                    tip,
                                    Box::new(move || send_speed(k)),
                                )
                            })
                            .collect_view()}
                    </div>
                </Row>

                <Row label="車流" cooldown=cd_scn>
                    <div class="sw-group">
                        {[Scenario::PeakAsymmetric, Scenario::OffPeakBalanced, Scenario::Surge]
                            .into_iter()
                            .map(|sc| {
                                let (name, tip) = match sc {
                                    Scenario::PeakAsymmetric => ("尖峰", "尖峰不對稱：下匝道與平面側車道車流大"),
                                    Scenario::OffPeakBalanced => ("離峰", "離峰均衡：各進入點車流都小"),
                                    Scenario::Surge => ("突發壅塞", "下匝道車流暫時暴增 60 模擬秒，之後感知層自動回尖峰"),
                                };
                                let on = Signal::derive(move || scenario.get() == Some(sc));
                                seg(
                                    name,
                                    on,
                                    Signal::derive(move || off.get() || (cd_scn.get() > 0 && !on.get())),
                                    tip,
                                    Box::new(move || send_scenario(sc)),
                                )
                            })
                            .collect_view()}
                    </div>
                    <p class="note mt-1.5">
                        "突發壅塞：下匝道車流暴增 60 模擬秒（4× 約 15 秒），之後感知層自動回到尖峰；按鈕會一直亮著，要自己再選別的情境。"
                    </p>
                </Row>

                <Row label="道路" cooldown=cd_trf>
                    <div class="sw-group">
                        {seg(
                            "改善前",
                            Signal::derive(move || desired.get().layout == Layout::Before),
                            off_cd(cd_trf),
                            "現況：平面側車道、下匝道、中正路直行、左轉專用四個時相輪流放行；下匝道停等區短，排隊容易回堵到國道",
                            Box::new(move || send_layout(Layout::Before)),
                        )}
                        {seg(
                            "改善後",
                            Signal::derive(move || desired.get().layout == Layout::After),
                            off_cd(cd_trf),
                            "右轉專用車道加右轉箭頭燈、加長下匝道停等區、行人觸動號誌；與進階設定共用冷卻",
                            Box::new(move || send_layout(Layout::After)),
                        )}
                    </div>
                </Row>
            </div>

            <div class="mt-2.5 grid grid-cols-3 gap-2">
                {amb_btn(
                    Direction::NorthSouth,
                    "下匝道",
                    "從下匝道直行武營路，只經過西側路口",
                )}
                {amb_btn(
                    Direction::EastWest,
                    "中正一路",
                    "一路往東，經連接段通過兩個路口",
                )}
                <button
                    type="button"
                    class="act act-act font-bold"
                    title="改善前：西側路口全紅讓行人過；改善後：只暫停右轉車流"
                    prop:disabled=move || off_cd(cd_ped).get() || ped_pending.get()
                    on:click=move |_| act(sig, CD_PEDESTRIAN, post_empty(API_PEDESTRIAN), || {})
                >
                    {move || if ped_pending.get() { "行人已受理" } else { "行人" }}
                </button>
            </div>
            {move || {
                (amb_active.get() || cd_amb.get() > 0)
                    .then(|| {
                        view! {
                            <p class="note mt-1.5">
                                {move || {
                                    if amb_active.get() {
                                        "已有救護車事件進行中，結束後才能再叫。".to_string()
                                    } else {
                                        format!("救護車冷卻 {} 秒", cd_amb.get())
                                    }
                                }}
                            </p>
                        }
                    })
            }}

            <div class="mt-2 grid">
                <button
                    type="button"
                    class=move || {
                        if armed.get() {
                            "act act-act font-bold border-b-[3px] border-line-yellow"
                        } else {
                            "act act-act font-bold"
                        }
                    }
                    title="清掉兩個路口與連接段的車、排隊和累計統計；模式、情境、道路、車流與配時設定都不變"
                    prop:disabled=move || off_cd(cd_reset).get()
                    on:click=move |_| click_reset()
                >
                    {move || if armed.get() { "再按一次確認" } else { "重置車輛" }}
                </button>
            </div>
            {move || {
                let c = cd_reset.get();
                (c > 0)
                    .then(|| {
                        view! {
                            <p class="mt-1.5">
                                <span class="cd" role="timer" aria-label=format!("重置車輛冷卻剩 {c} 秒")>
                                    "重置車輛冷卻 " {c} " 秒"
                                </span>
                            </p>
                        }
                    })
            }}

            <details class="fold mt-1">
                <summary>"進階設定"</summary>
                <div class="grid gap-3 pb-1 pt-1">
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
                    <div class="sw-group">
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

                    {move || {
                        let d = diff.get();
                        (!d.is_empty())
                            .then(|| {
                                view! {
                                    <div class="strip" role="status">
                                        <p class="note font-bold text-asphalt">"尚未套用的變更"</p>
                                        <ul class="num mt-0.5">
                                            {d.into_iter().map(|t| view! { <li>{t}</li> }).collect_view()}
                                        </ul>
                                    </div>
                                }
                            })
                    }}
                    <div class="flex flex-wrap items-center gap-2">
                        <button
                            type="button"
                            class="go"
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
                            class="quiet"
                            prop:disabled=move || diff.get().is_empty()
                            on:click=move |_| draft.set(None)
                        >
                            "還原"
                        </button>
                    </div>
                </div>
            </details>
        </section>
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
            <span class="flex items-baseline justify-between gap-2 text-body">
                <span>{label}</span>
                <span class="num">
                    {move || {
                        let (v, a) = (value.get(), applied.get());
                        if v == a {
                            view! { <span class="font-bold">{v} {unit}</span> }.into_any()
                        } else {
                            view! {
                                <span class="text-asphalt-2 line-through">{a} {unit}</span>
                                <span class="ml-1.5 border-b-[3px] border-line-yellow font-bold">{v} {unit}</span>
                            }
                                .into_any()
                        }
                    }}
                </span>
            </span>
            <input
                type="range"
                class="rng"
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
            <span class="num flex justify-between text-note text-asphalt-2">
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
            class=move || if on.get() { "sw sw-on" } else { "sw" }
            prop:disabled=move || disabled.get()
            on:click=move |_| click.run(())
        >
            {label}
            "　"
            {move || on_off(on.get())}
        </button>
    }
}
