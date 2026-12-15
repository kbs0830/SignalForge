//! 與 controller 的通訊：REST（fetch）與 SSE（EventSource）。
//! 即時資料只走 SSE，不使用 WebSocket。所有路徑都是相對路徑，由同源的 controller 提供。

use std::rc::Rc;

use gloo_net::http::Request;
use serde::{Serialize, de::DeserializeOwned};
use signalforge_shared::api::{
    ApiError, ControlOk, ExperimentList, Health, LiveEvent, LiveState, StateSnapshot,
};
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use web_sys::{EventSource, MessageEvent};

use crate::anim::wall_now;
use crate::perf::ClockSample;

pub const API_STATE: &str = "/api/state";
pub const API_STREAM: &str = "/api/stream";
pub const API_HEALTH: &str = "/api/health";
pub const API_EXPERIMENTS: &str = "/api/experiments";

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

pub async fn fetch_experiments() -> Result<ExperimentList, String> {
    get_json(API_EXPERIMENTS).await
}

/// 打一次 `/api/health`，同時量時鐘差：記錄請求前後的 `Date.now()`。
pub async fn fetch_health_timed() -> Result<(Health, ClockSample), String> {
    let t0 = wall_now();
    let health: Health = get_json(API_HEALTH).await?;
    let t1 = wall_now();
    let sample = ClockSample::from_exchange(t0, t1, health.server_ms as f64);
    Ok((health, sample))
}

/// 送出控制請求。成功回傳伺服器的訊息；失敗回傳要給使用者看的文字（toast 用）。
async fn send_control(request: Result<Request, gloo_net::Error>) -> Result<ControlOk, String> {
    let request = request.map_err(|e| format!("無法建立請求：{e}"))?;
    let resp = request
        .send()
        .await
        .map_err(|e| format!("無法連線到控制器：{e}"))?;
    let status = resp.status();
    if resp.ok() {
        return resp
            .json::<ControlOk>()
            .await
            .map_err(|e| format!("回應格式錯誤：{e}"));
    }
    let text = resp.text().await.unwrap_or_default();
    Err(match serde_json::from_str::<ApiError>(&text) {
        Ok(e) if !e.message.is_empty() => e.message,
        _ => format!("操作失敗（HTTP {status}）"),
    })
}

/// 帶 JSON body 的控制請求（模式、情境、救護車）。
pub async fn post_json<B: Serialize>(path: &str, body: B) -> Result<ControlOk, String> {
    send_control(
        Request::post(path)
            .header("Accept", "application/json")
            .json(&body),
    )
    .await
}

/// 沒有 body 的控制請求（行人、重置）。
pub async fn post_empty(path: &str) -> Result<ControlOk, String> {
    send_control(
        Request::post(path)
            .header("Accept", "application/json")
            .build(),
    )
    .await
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

// ---------------------------------------------------------------- 傳輸資訊

/// 從 Performance API 讀到的實測傳輸資訊。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TransportInfo {
    /// 載入頁面時協商到的協定，例如 `h3`、`h2`、`http/1.1`。
    pub protocol: Option<String>,
    /// WASM 解壓後大小（位元組）。
    pub wasm_decoded: Option<f64>,
    /// WASM 傳輸大小（位元組，壓縮後）。
    pub wasm_encoded: Option<f64>,
}

fn get_str(obj: &JsValue, key: &str) -> Option<String> {
    js_sys::Reflect::get(obj, &key.into())
        .ok()?
        .as_string()
        .filter(|s| !s.is_empty())
}

fn get_num(obj: &JsValue, key: &str) -> Option<f64> {
    js_sys::Reflect::get(obj, &key.into())
        .ok()?
        .as_f64()
        .filter(|v| *v > 0.0)
}

/// 讀 `PerformanceNavigationTiming`、`PerformanceResourceTiming`，不發任何網路請求。
pub fn read_transport_info() -> TransportInfo {
    let mut info = TransportInfo::default();
    let Some(perf) = web_sys::window().and_then(|w| w.performance()) else {
        return info;
    };

    for entry in perf.get_entries_by_type("navigation").iter() {
        info.protocol = get_str(&entry, "nextHopProtocol");
    }
    for entry in perf.get_entries_by_type("resource").iter() {
        let Some(name) = get_str(&entry, "name") else {
            continue;
        };
        let path = name.split(['?', '#']).next().unwrap_or(&name);
        if path.ends_with(".wasm") {
            info.wasm_decoded = get_num(&entry, "decodedBodySize");
            info.wasm_encoded = get_num(&entry, "encodedBodySize");
            if info.protocol.is_none() {
                info.protocol = get_str(&entry, "nextHopProtocol");
            }
        }
    }
    info
}
