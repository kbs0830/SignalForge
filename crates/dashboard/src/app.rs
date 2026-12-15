//! 根元件與資料流接線：快照、SSE、時鐘差、動畫主迴圈。

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use leptos::prelude::*;
use leptos::task::spawn_local;
use signalforge_shared::api::{LiveState, StateSnapshot};

use crate::anim::{frame_loop, perf_now, wall_now};
use crate::experiment::{ExperimentPanel, refresh_experiments};
use crate::gfx::{context_2d, fit_canvas};
use crate::net::{
    ConnStatus, StreamHandlers, fetch_health_timed, fetch_snapshot, open_stream,
    read_transport_info,
};
use crate::state::{Refs, Rt, RtRef, Sig};
use crate::ui::{
    Banners, ChartPanel, ControlPanel, EventsPanel, FeaturesPanel, Header, PerfPanel, ScenePanel,
    StatsPanel, Toasts,
};

/// 超過這麼久沒收到 `state`（正常每秒一筆）就當作連線卡死，主動重連。
const STALL_MS: f64 = 6000.0;
const CLOCK_SYNC_EVERY_MS: i32 = 30_000;

#[component]
pub fn App() -> impl IntoView {
    let sig = Sig::new();
    let refs = Refs::new();
    provide_context(sig);
    provide_context(refs);

    let rt: RtRef = Rc::new(RefCell::new(Rt::new()));
    boot(&rt, sig, refs);

    view! {
        <div class="min-h-dvh">
            <Header />
            <main class="mx-auto flex max-w-[1520px] flex-col gap-3 px-3 pb-12 pt-3 sm:px-5 lg:gap-4">
                <Banners />
                <div class="flex flex-col gap-3 lg:grid lg:grid-cols-[minmax(0,1fr)_minmax(360px,420px)] lg:items-stretch lg:gap-4">
                    <div class="contents min-w-0 lg:flex lg:flex-col lg:gap-4">
                        <ScenePanel />
                        <ChartPanel />
                        <EventsPanel />
                    </div>
                    <div class="contents min-w-0 lg:flex lg:flex-col lg:gap-4">
                        <StatsPanel />
                        <ControlPanel />
                        <PerfPanel />
                    </div>
                </div>
                <ExperimentPanel />
                <FeaturesPanel />
            </main>
            <Toasts />
        </div>
    }
}

fn boot(rt: &RtRef, sig: Sig, refs: Refs) {
    start_frame_loop(rt.clone(), sig, refs);
    connect(rt.clone(), sig);
    refresh_experiments(sig);

    // 開頁先抓一次快照：把折線圖填滿、場景擺好
    {
        let rt = rt.clone();
        spawn_local(async move {
            match fetch_snapshot().await {
                Ok(snap) => apply_snapshot(&rt, sig, snap, true),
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

    // 傳輸協定與 WASM 大小：頁面載入一陣子後讀（Performance API 要等資源完成）
    set_timeout(
        move || sig.transport.set(read_transport_info()),
        Duration::from_millis(1500),
    );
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

/// `initial`：開頁快照，同時擺好場景；重連後的補抓只更新折線圖歷史。
fn apply_snapshot(rt: &RtRef, sig: Sig, snap: StateSnapshot, initial: bool) {
    let now = perf_now();
    let apply_state = initial && rt.borrow().state_recv_ms == 0.0;
    {
        let mut r = rt.borrow_mut();
        if initial && !r.chart.is_empty() {
            // SSE 已經先送來資料了，只補上更早的歷史，不覆蓋
            r.chart.merge_history(&snap.history);
        } else {
            r.chart.set_history(&snap.history, now);
        }
    }
    if apply_state {
        handle_state(rt, sig, snap.state, false);
    }
}

/// `measure`：只有 SSE 推播的狀態才拿來量延遲，快照是 HTTP 回應，不算推播。
fn handle_state(rt: &RtRef, sig: Sig, st: LiveState, measure: bool) {
    let now = perf_now();
    let wall = wall_now();
    let lat = {
        let mut r = rt.borrow_mut();
        r.scene.on_state(&st);
        r.chart.push(st.tick, st.queues.ns, st.queues.ew, now);
        r.state_recv_ms = now;
        r.remaining = f64::from(st.signal.remaining());
        r.total = f64::from(st.phase_total_s);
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
        on_open: {
            let rt = rt.clone();
            Rc::new(move || {
                let resync = sig.ever_connected.get_untracked();
                sig.ever_connected.set(true);
                sig.conn.set(ConnStatus::Connected);
                if resync {
                    // 斷線期間錯過的歷史重新補抓
                    let rt = rt.clone();
                    spawn_local(async move {
                        if let Ok(snap) = fetch_snapshot().await {
                            apply_snapshot(&rt, sig, snap, false);
                        }
                    });
                }
            })
        },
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
        on_health: Rc::new(move |h| {
            sig.health.set(Some(h));
            sig.transport.set(read_transport_info());
        }),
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

// ---------------------------------------------------------------- 主動畫迴圈

fn start_frame_loop(rt: RtRef, sig: Sig, refs: Refs) {
    let mut last_ts: Option<f64> = None;
    let mut draw_ema: Option<f64> = None;
    frame_loop(move |ts| {
        let raw = last_ts.map_or(0.0, |l| (ts - l) / 1000.0);
        last_ts = Some(ts);
        // 單幀最多推進 50 ms，避免切換分頁後瞬間跳一大段；中斷超過 1 秒就直接就位
        let dt = raw.clamp(0.0, 0.05);
        let resumed = raw > 1.0;

        let t0 = perf_now();
        let fps = {
            let mut guard = rt.borrow_mut();
            let r = &mut *guard;
            if resumed {
                r.scene.settle();
                r.fps.restart();
            }
            r.scene.update(dt);

            if let Some(canvas) = refs.scene.get_untracked() {
                r.renderer.draw(&canvas, &r.scene);
            }
            if let Some(canvas) = refs.chart.get_untracked() {
                if r.chart_ctx.is_none() {
                    r.chart_ctx = context_2d(&canvas);
                }
                if let (Some(ctx), Some(fit)) = (r.chart_ctx.as_ref(), fit_canvas(&canvas)) {
                    r.chart.draw(ctx, fit, t0, dt);
                }
            }
            if let Some(bar) = refs.bar.get_untracked() {
                let frac = if r.total > 0.0 && r.state_recv_ms > 0.0 {
                    // 收到狀態後經過的時間（最多 1 秒，之後等下一筆）連續遞減
                    let elapsed = ((t0 - r.state_recv_ms) / 1000.0).clamp(0.0, 1.0);
                    ((r.remaining - elapsed) / r.total).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let el: &web_sys::HtmlElement = bar.as_ref();
                let _ = el
                    .style()
                    .set_property("transform", &format!("scaleX({frac:.4})"));
            }
            r.fps.frame(ts)
        };

        let spent = perf_now() - t0;
        draw_ema = Some(draw_ema.map_or(spent, |e| e + (spent - e) * 0.1));
        if let Some(fps) = fps {
            sig.fps.set(Some(fps));
            sig.draw_ms.set(draw_ema);
        }
    });
}
