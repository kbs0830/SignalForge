//! 與 controller 的通訊：REST（fetch）與 SSE（EventSource）。
//! 即時資料只走 SSE，不使用 WebSocket。所有路徑都是相對路徑，由同源的 controller 提供。

use std::rc::Rc;

use gloo_net::http::Request;
use serde::Serialize;
use serde::de::DeserializeOwned;
use signalforge_shared::api::{
    ApiError, ControlOk, ExperimentList, GeometryResponse, Health, LiveEvent, LiveState,
    StateSnapshot,
};
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use web_sys::{EventSource, MessageEvent};

use crate::anim::wall_now;
use crate::perf::ClockSample;
use crate::session::{Session, parse_me};

pub const API_ME: &str = "/api/admin/me";
pub const API_STATE: &str = "/api/state";
pub const API_STREAM: &str = "/api/stream";
pub const API_HEALTH: &str = "/api/health";
pub const API_GEOMETRY: &str = "/api/geometry";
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

pub async fn fetch_geometry() -> Result<GeometryResponse, String> {
    get_json(API_GEOMETRY).await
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

// ---------------------------------------------------------------- 控制請求

/// 控制請求失敗的原因：`message` 直接是後端回的文字（沒有就用通用說明），給 toast 用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CtlError {
    pub message: String,
    /// 429（冷卻或限流）時後端回的剩餘秒數。
    pub retry_after_s: Option<u32>,
    pub status: u16,
    /// 後端的錯誤代碼（`blocked`、`locked`…）；本機錯誤與沒有代碼時是空字串。
    pub code: String,
}

impl CtlError {
    fn local(message: String) -> Self {
        Self {
            message,
            retry_after_s: None,
            status: 0,
            code: String::new(),
        }
    }
}

/// 登入後的控制請求都要帶的標頭（後端用來擋跨站請求）。
const CSRF_HEADER: (&str, &str) = ("x-signalforge-admin", "1");

/// 送出控制請求。成功回傳伺服器的訊息；失敗回傳後端的錯誤內容。
/// `redirect: manual`：沒登入時 Cloudflare 會回 302 轉去別的網域，不跟著轉，
/// 拿到 opaqueredirect（status 0）就當成登入已過期（對應 401）。
async fn send_control(request: Result<Request, gloo_net::Error>) -> Result<ControlOk, CtlError> {
    let request = request.map_err(|e| CtlError::local(format!("無法建立請求：{e}")))?;
    let resp = request
        .send()
        .await
        .map_err(|e| CtlError::local(format!("無法連線到控制器：{e}")))?;
    let status = resp.status();
    if status == 0 {
        return Err(CtlError {
            message: "登入已過期，請重新登入".to_owned(),
            retry_after_s: None,
            status: 401,
            code: "login_required".to_owned(),
        });
    }
    if resp.ok() {
        return resp
            .json::<ControlOk>()
            .await
            .map_err(|e| CtlError::local(format!("回應格式錯誤：{e}")));
    }
    let text = resp.text().await.unwrap_or_default();
    Err(match serde_json::from_str::<ApiError>(&text) {
        Ok(e) if !e.message.is_empty() => CtlError {
            message: e.message,
            retry_after_s: e.retry_after_s,
            status,
            code: e.error,
        },
        _ => CtlError {
            message: format!("操作失敗（HTTP {status}）"),
            retry_after_s: None,
            status,
            code: String::new(),
        },
    })
}

/// 帶 JSON body 的控制請求。
pub async fn post_json<B: Serialize>(path: &str, body: B) -> Result<ControlOk, CtlError> {
    send_control(
        Request::post(path)
            .header("Accept", "application/json")
            .header(CSRF_HEADER.0, CSRF_HEADER.1)
            .cache(web_sys::RequestCache::NoStore)
            .redirect(web_sys::RequestRedirect::Manual)
            .json(&body),
    )
    .await
}

/// 沒有 body 的控制請求。
pub async fn post_empty(path: &str) -> Result<ControlOk, CtlError> {
    send_control(
        Request::post(path)
            .header("Accept", "application/json")
            .header(CSRF_HEADER.0, CSRF_HEADER.1)
            .cache(web_sys::RequestCache::NoStore)
            .redirect(web_sys::RequestRedirect::Manual)
            .build(),
    )
    .await
}

/// 查登入狀態。任何不是「200 且內容正確」的結果（轉址、404、網路錯誤、解析失敗）都是訪客。
/// `redirect: manual`：正式站沒登入時會被轉去登入頁（別的網域），跟著轉會在主控台噴 CORS 錯誤。
pub async fn fetch_me() -> Session {
    let resp = Request::get(API_ME)
        .cache(web_sys::RequestCache::NoStore)
        .redirect(web_sys::RequestRedirect::Manual)
        .header("Accept", "application/json")
        .send()
        .await;
    let Ok(resp) = resp else {
        return Session::GUEST;
    };
    let status = resp.status();
    if status != 200 {
        return Session::GUEST;
    }
    let text = resp.text().await.unwrap_or_default();
    parse_me(status, &text)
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
