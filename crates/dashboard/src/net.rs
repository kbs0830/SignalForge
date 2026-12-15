//! 與 controller 的通訊：REST（fetch）與 SSE（EventSource）。
//! 即時資料只走 SSE，不使用 WebSocket。所有路徑都是相對路徑，由同源的 controller 提供。

use std::rc::Rc;

use gloo_net::http::Request;
use serde::de::DeserializeOwned;
use signalforge_shared::api::{Health, LiveEvent, LiveState, StateSnapshot};
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use web_sys::{EventSource, MessageEvent};

use crate::anim::wall_now;
use crate::perf::ClockSample;

pub const API_STATE: &str = "/api/state";
pub const API_STREAM: &str = "/api/stream";
pub const API_HEALTH: &str = "/api/health";

async fn get_json<T: DeserializeOwned>(url: &str) -> Result<T, String> {
    let resp = Request::get(url)
        .cache(web_sys::RequestCache::NoStore)
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|e| format!("無法連線到控制器：{e}"))?;
    if !resp.ok() {
        return Err(format!("{url} 回應 HTTP {}", resp.status()));
    }
    resp.json::<T>()
        .await
        .map_err(|e| format!("{url} 回應格式錯誤：{e}"))
}

pub async fn fetch_snapshot() -> Result<StateSnapshot, String> {
    get_json(API_STATE).await
}

/// 打一次 `/api/health`，同時量時鐘差：記錄請求前後的 `Date.now()`。
pub async fn fetch_health_timed() -> Result<(Health, ClockSample), String> {
    let t0 = wall_now();
    let health: Health = get_json(API_HEALTH).await?;
    let t1 = wall_now();
    let sample = ClockSample::from_exchange(t0, t1, health.server_ms as f64);
    Ok((health, sample))
}

// ---------------------------------------------------------------- SSE

/// 連線狀態：頁首顯示用。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnStatus {
    Connecting,
    Connected,
    Reconnecting,
}

impl ConnStatus {
    pub const fn label(self) -> &'static str {
        match self {
            ConnStatus::Connecting => "連線中",
            ConnStatus::Connected => "已連線",
            ConnStatus::Reconnecting => "重連中",
        }
    }
}

/// 串流事件的處理函式。全部在瀏覽器主執行緒呼叫，不需要 `Send`。
#[derive(Clone)]
pub struct StreamHandlers {
    pub on_open: Rc<dyn Fn()>,
    /// 參數：EventSource 是否已經永久關閉（`true` 要自己重連，`false` 瀏覽器會自動重連）。
    pub on_error: Rc<dyn Fn(bool)>,
    pub on_state: Rc<dyn Fn(LiveState)>,
    pub on_event: Rc<dyn Fn(LiveEvent)>,
    pub on_health: Rc<dyn Fn(Health)>,
}

/// 持有 EventSource 與它的事件監聽；丟掉就關閉連線。
pub struct Stream {
    es: EventSource,
    _closures: Vec<Closure<dyn FnMut(JsValue)>>,
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.es.set_onopen(None);
        self.es.set_onerror(None);
        self.es.close();
    }
}

fn parse<T: DeserializeOwned>(ev: &JsValue, name: &str) -> Option<T> {
    let data = ev.dyn_ref::<MessageEvent>()?.data().as_string()?;
    match serde_json::from_str(&data) {
        Ok(v) => Some(v),
        Err(e) => {
            web_sys::console::warn_1(&format!("SSE {name} 事件格式錯誤：{e}").into());
            None
        }
    }
}

/// 開一條 SSE。具名事件：`state`、`event`、`health`。
pub fn open_stream(h: &StreamHandlers) -> Result<Stream, JsValue> {
    let es = EventSource::new(API_STREAM)?;
    let mut closures: Vec<Closure<dyn FnMut(JsValue)>> = Vec::new();

    {
        let on_open = h.on_open.clone();
        let cb = Closure::<dyn FnMut(JsValue)>::new(move |_| on_open());
        es.set_onopen(Some(cb.as_ref().unchecked_ref()));
        closures.push(cb);
    }
    {
        let on_error = h.on_error.clone();
        let es2 = es.clone();
        let cb = Closure::<dyn FnMut(JsValue)>::new(move |_| {
            // readyState 2＝CLOSED：瀏覽器放棄了（例如伺服器回了非 200），要我們自己重連
            on_error(es2.ready_state() == EventSource::CLOSED);
        });
        es.set_onerror(Some(cb.as_ref().unchecked_ref()));
        closures.push(cb);
    }
    {
        let f = h.on_state.clone();
        let cb = Closure::<dyn FnMut(JsValue)>::new(move |ev| {
            if let Some(v) = parse::<LiveState>(&ev, "state") {
                f(v);
            }
        });
        es.add_event_listener_with_callback("state", cb.as_ref().unchecked_ref())?;
        closures.push(cb);
    }
    {
        let f = h.on_event.clone();
        let cb = Closure::<dyn FnMut(JsValue)>::new(move |ev| {
            if let Some(v) = parse::<LiveEvent>(&ev, "event") {
                f(v);
            }
        });
        es.add_event_listener_with_callback("event", cb.as_ref().unchecked_ref())?;
        closures.push(cb);
    }
    {
        let f = h.on_health.clone();
        let cb = Closure::<dyn FnMut(JsValue)>::new(move |ev| {
            if let Some(v) = parse::<Health>(&ev, "health") {
                f(v);
            }
        });
        es.add_event_listener_with_callback("health", cb.as_ref().unchecked_ref())?;
        closures.push(cb);
    }

    Ok(Stream {
        es,
        _closures: closures,
    })
}
