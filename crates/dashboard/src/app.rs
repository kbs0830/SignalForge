//! 根元件與資料流接線：快照、SSE、時鐘差，畫面是暫時的文字狀態頁。

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use leptos::prelude::*;
use leptos::task::spawn_local;
use signalforge_shared::api::{LiveState, StateSnapshot};
use signalforge_shared::geo::{Arm, Junction, Link};
use signalforge_shared::types::SignalState;

use crate::anim::{perf_now, wall_now};
use crate::link_fmt::{fmt_rtt, fmt_size_compare, short_fingerprint};
use crate::net::{ConnStatus, StreamHandlers, fetch_health_timed, fetch_snapshot, open_stream};
use crate::state::{Rt, RtRef, Sig};

/// 超過這麼久沒收到 `state`（正常每秒一筆）就當作連線卡死，主動重連。
const STALL_MS: f64 = 6000.0;
const CLOCK_SYNC_EVERY_MS: i32 = 30_000;

#[component]
pub fn App() -> impl IntoView {
    let sig = Sig::new();
    let rt: RtRef = Rc::new(RefCell::new(Rt::default()));
    boot(&rt, sig);

    view! {
        <main class="mx-auto max-w-3xl px-4 py-6 font-mono text-sm">
            <h1 class="text-lg font-bold">"SignalForge 中正路交流道"</h1>
            <p class="mb-4 text-amber-400">"儀表板重寫中：目前只顯示文字狀態。"</p>
            {move || match sig.live.get() {
                None => view! { <p>"連線狀態：" {sig.conn.get().label()} "，等待第一筆資料…"</p> }
                    .into_any(),
                Some(st) => status_view(sig, &st).into_any(),
            }}
        </main>
    }
}

/// 單一路口目前的時相文字，例如「綠燈 時相 2，剩 12 秒」。
fn signal_text(sig: &SignalState) -> String {
    let remaining = sig.remaining();
    match sig {
        SignalState::Green { phase, .. } => format!("綠燈 時相 {phase}，剩 {remaining} 秒"),
        SignalState::Yellow { phase, .. } => format!("黃燈 時相 {phase}，剩 {remaining} 秒"),
        SignalState::AllRed { .. } => format!("全紅，剩 {remaining} 秒"),
        SignalState::Pedestrian { .. } => format!("行人時相，剩 {remaining} 秒"),
        SignalState::Ambulance { phase, .. } => {
            format!("救護車優先 時相 {phase}，剩 {remaining} 秒")
        }
    }
}

fn opt_ms(v: Option<f64>) -> String {
    v.map_or_else(|| "—".to_string(), |v| format!("{v:.1} ms"))
}

fn status_view(sig: Sig, st: &LiveState) -> impl IntoView + use<> {
    let junctions: Vec<_> = Junction::ALL
        .iter()
        .map(|&j| {
            let i = st.intersection(j);
            let queues: Vec<String> = i
                .arms
                .iter()
                .map(|a| format!("{} {} 台", a.arm.label(), a.queue))
                .collect();
            debug_assert_eq!(i.arms.len(), Arm::ALL.len());
            format!(
                "{}：{}；排隊 {}",
                j.label(),
                signal_text(&i.signal),
                queues.join("、")
            )
        })
        .collect();
    let links: Vec<_> = Link::ALL
        .iter()
        .map(|&l| {
            let d = st.link.get(l);
            format!(
                "{}：占用 {}／{}（行駛中 {}，累計滿載 {} 秒）",
                l.label(),
                d.occupancy,
                d.capacity,
                d.in_transit,
                d.full_s
            )
        })
        .collect();
    let ambulance = st.ambulance.map_or_else(
        || "無".to_string(),
        |a| {
            format!(
                "{}，{}，已等 {} 秒",
                a.direction.label(),
                if a.prioritized {
                    "號誌讓路中"
                } else {
                    "未優先"
                },
                a.waited_s
            )
        },
    );
    let sensor = format!(
        "{}，套用情境 {}",
        if st.sensor.online { "線上" } else { "離線" },
        st.sensor.scenario_applied.map_or("—", |s| s.label()),
    );
    let transport = sig
        .health
        .get()
        .and_then(|h| h.sensor.transport)
        .map_or_else(
            || "尚無".to_string(),
            |t| {
                format!(
                    "{}（{}），握手 {} 次，RTT {}，上報 {}，憑證 {}",
                    t.protocol,
                    t.dtls_version,
                    t.handshakes,
                    fmt_rtt(t.rtt_us),
                    fmt_size_compare(t.report_cbor_bytes, t.report_json_bytes),
                    short_fingerprint(&t.peer_sha256),
                )
            },
        );
    let link_name = sig
        .health
        .get()
        .map_or_else(|| "—".to_string(), |h| h.sensor.link);

    view! {
        <ul class="space-y-1">
            <li>"SSE：" {sig.conn.get().label()}</li>
            <li>"tick：" {st.tick}</li>
            <li>"模式：" {st.mode.label()}</li>
            <li>"情境：" {st.scenario_desired.label()}</li>
            <li>"車道配置：" {format!("{:?}", st.layout)}</li>
            <li>"感測器：" {sensor}</li>
            <li>"裝置段：" {link_name} "；" {transport}</li>
            {junctions.into_iter().map(|t| view! { <li>{t}</li> }).collect_view()}
            {links.into_iter().map(|t| view! { <li>{t}</li> }).collect_view()}
            <li>"交織衝突：" {st.weaving_conflicts} " 次"</li>
            <li>"救護車：" {ambulance}</li>
            <li>
                "推播延遲：最近 " {opt_ms(sig.latency_last.get())} "，平均 "
                {opt_ms(sig.latency_avg.get())} "（" {sig.latency_n.get()} " 筆）"
            </li>
        </ul>
    }
}

fn boot(rt: &RtRef, sig: Sig) {
    connect(rt.clone(), sig);

    // 開頁先抓一次快照：不用等第一筆 SSE
    {
        let rt = rt.clone();
        spawn_local(async move {
            match fetch_snapshot().await {
                Ok(snap) => apply_snapshot(&rt, sig, snap),
                Err(e) => web_sys::console::warn_1(&format!("取得快照失敗：{e}").into()),
            }
        });
    }

    // 時鐘差：開頁連量幾次，之後每 30 秒重估一次
    {
        let rt = rt.clone();
        spawn_local(async move {
            for gap in [0, 400, 400] {
                sleep_ms(gap).await;
                clock_sample(&rt, sig).await;
            }
            loop {
                sleep_ms(CLOCK_SYNC_EVERY_MS).await;
                clock_sample(&rt, sig).await;
            }
        });
    }

    // 看門狗：SSE 卡住（半開連線、中間層切斷）時主動重連
    {
        let rt = rt.clone();
        set_interval(
            move || {
                let stalled = {
                    let r = rt.borrow();
                    r.stream.is_some()
                        && sig.conn.get_untracked() == ConnStatus::Connected
                        && r.state_recv_ms > 0.0
                        && perf_now() - r.state_recv_ms > STALL_MS
                };
                if stalled {
                    web_sys::console::warn_1(&"SSE 超過 6 秒沒有資料，重新連線".into());
                    reconnect(&rt, sig);
                }
            },
            Duration::from_secs(2),
        );
    }
}

async fn sleep_ms(ms: i32) {
    let promise = js_sys::Promise::new(&mut |resolve, _| {
        if let Some(w) = web_sys::window() {
            let _ = w.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms);
        }
    });
    let _ = wasm_bindgen_futures::JsFuture::from(promise).await;
}

async fn clock_sample(rt: &RtRef, sig: Sig) {
    match fetch_health_timed().await {
        Ok((health, sample)) => {
            let best = {
                let mut r = rt.borrow_mut();
                r.clock.add(sample);
                r.clock.best()
            };
            sig.clock.set(best);
            sig.health.set(Some(health));
        }
        Err(e) => web_sys::console::warn_1(&format!("量測時鐘差失敗：{e}").into()),
    }
}

// ---------------------------------------------------------------- 資料進來

fn apply_snapshot(rt: &RtRef, sig: Sig, snap: StateSnapshot) {
    // SSE 已經先送來資料就不覆蓋
    if rt.borrow().state_recv_ms == 0.0 {
        handle_state(rt, sig, snap.state, false);
    }
}

/// `measure`：只有 SSE 推播的狀態才拿來量延遲，快照是 HTTP 回應，不算推播。
fn handle_state(rt: &RtRef, sig: Sig, st: LiveState, measure: bool) {
    let now = perf_now();
    let wall = wall_now();
    let lat = {
        let mut r = rt.borrow_mut();
        r.state_recv_ms = now;
        if measure && let Some(ms) = r.clock.latency_ms(wall, st.server_ms as f64) {
            // 時鐘差有 ±RTT/2 的誤差，量到負值當 0
            r.lat.push(ms.max(0.0));
            Some((r.lat.last(), r.lat.avg(), r.lat.len()))
        } else {
            None
        }
    };
    if let Some((last, avg, n)) = lat {
        sig.latency_last.set(last);
        sig.latency_avg.set(avg);
        sig.latency_n.set(n);
    }
    sig.live.set(Some(st));
}

// ---------------------------------------------------------------- SSE 連線管理

fn connect(rt: RtRef, sig: Sig) {
    let handlers = StreamHandlers {
        on_open: Rc::new(move || {
            sig.ever_connected.set(true);
            sig.conn.set(ConnStatus::Connected);
        }),
        on_error: {
            let rt = rt.clone();
            Rc::new(move |closed| {
                sig.conn.set(ConnStatus::Reconnecting);
                if closed {
                    // 瀏覽器放棄重連了（例如伺服器回了錯誤）：自己重開。延後做，別在回呼裡丟掉自己
                    let rt = rt.clone();
                    set_timeout(move || reconnect(&rt, sig), Duration::from_millis(1500));
                }
            })
        },
        on_state: {
            let rt = rt.clone();
            Rc::new(move |st| handle_state(&rt, sig, st, true))
        },
        on_event: Rc::new(move |ev| {
            sig.events.update(|v| {
                if v.iter().any(|e| e.id == ev.id) {
                    return;
                }
                v.insert(0, ev);
                v.truncate(20);
            });
        }),
        on_health: Rc::new(move |h| sig.health.set(Some(h))),
    };

    match open_stream(&handlers) {
        Ok(stream) => rt.borrow_mut().stream = Some(stream),
        Err(e) => {
            web_sys::console::warn_1(&e);
            sig.conn.set(ConnStatus::Reconnecting);
            let rt = rt.clone();
            set_timeout(move || reconnect(&rt, sig), Duration::from_secs(3));
        }
    }
}

fn reconnect(rt: &RtRef, sig: Sig) {
    // 先丟掉舊連線（Drop 會關閉 EventSource），再開新的
    let old = rt.borrow_mut().stream.take();
    drop(old);
    sig.conn.set(if sig.ever_connected.get_untracked() {
        ConnStatus::Reconnecting
    } else {
        ConnStatus::Connecting
    });
    connect(rt.clone(), sig);
}
