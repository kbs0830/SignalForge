//! HTTP API、SSE 推播、儀表板靜態檔（規格第 7、8 節）。
//!
//! 展示期間控制端點不驗 token（要讓老師也能按），防濫用做在這裡：
//! 每 IP 限流在本檔，救護車與情境的 20 秒全站冷卻在引擎裡。

use std::convert::Infallible;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::stream::{self, StreamExt};
use governor::clock::{Clock, DefaultClock};
use governor::{DefaultKeyedRateLimiter, Quota, RateLimiter};
use serde::Serialize;
use signalforge_shared::api::{
    AmbulanceRequest, ApiError, ControlOk, ModeRequest, ScenarioRequest,
};
use tokio_stream::wrappers::{BroadcastStream, WatchStream};
use tower_http::compression::CompressionLayer;
use tower_http::services::ServeDir;

use crate::config::{Config, LimitsConfig};
use crate::engine::{Control, ControlError, EngineHandle, now_ms};

/// SSE 心跳間隔：避免 Cloudflare Tunnel 中間層把閒置連線切掉。
const SSE_PING: Duration = Duration::from_secs(15);

#[derive(Clone)]
struct AppState {
    engine: EngineHandle,
}

pub fn router(engine: EngineHandle, cfg: &Config) -> Router {
    let limiter = Arc::new(Limiter::new(&cfg.limits));
    tokio::spawn(limiter.clone().cleanup_loop());

    let control = Router::new()
        .route("/mode", post(set_mode))
        .route("/scenario", post(set_scenario))
        .route("/ambulance", post(ambulance))
        .route("/pedestrian", post(pedestrian))
        .route("/reset", post(reset))
        .route_layer(middleware::from_fn_with_state(limiter, rate_limit));

    if !cfg.server.static_dir.join("index.html").exists() {
        tracing::warn!(
            dir = %cfg.server.static_dir.display(),
            "找不到儀表板靜態檔，請先在 crates/dashboard 執行 trunk build --release"
        );
    }

    Router::new()
        .route("/api/state", get(get_state))
        .route("/api/stream", get(stream_sse))
        .route("/api/health", get(get_health))
        .nest("/api/control", control)
        .fallback_service(ServeDir::new(&cfg.server.static_dir))
        // 壓縮傳輸（WASM、JS、CSS、JSON）；預設不壓 SSE，不會造成推播被緩衝
        .layer(CompressionLayer::new())
        .with_state(AppState { engine })
}

// ---------- 狀態與健康 ----------

async fn get_state(State(app): State<AppState>) -> Response {
    match app.engine.snapshot().await {
        Some(snapshot) => no_store(Json(snapshot)),
        None => engine_unavailable(),
    }
}

async fn get_health(State(app): State<AppState>) -> Response {
    let mut health = (**app.engine.watch_health().borrow()).clone();
    // 儀表板用這個時間估算它與伺服器的時鐘差，必須是回應當下的時間
    health.server_ms = now_ms();
    no_store(Json(health))
}

fn no_store(body: impl IntoResponse) -> Response {
    ([(header::CACHE_CONTROL, "no-store")], body).into_response()
}

// ---------- SSE ----------

async fn stream_sse(State(app): State<AppState>) -> Response {
    let guard = app.engine.sse_guard();
    // watch 一訂閱就先送出目前的值，新開的頁面不用等下一秒
    let states = WatchStream::new(app.engine.watch_state()).map(|s| sse_event("state", &*s));
    let health = WatchStream::new(app.engine.watch_health()).map(|h| sse_event("health", &*h));
    let events = BroadcastStream::new(app.engine.subscribe_events()).filter_map(|r| async move {
        r.ok().map(|e| sse_event("event", &*e).id(e.id.to_string()))
    });

    let merged = stream::select(stream::select(states, health), events).map(move |event| {
        let _connected = &guard;
        Ok::<_, Infallible>(event)
    });
    let sse = Sse::new(merged).keep_alive(KeepAlive::new().interval(SSE_PING).text("ping"));

    (
        [
            // no-transform 與 X-Accel-Buffering 防止中間層緩衝，造成畫面延遲或凍結
            (header::CACHE_CONTROL, "no-cache, no-transform"),
            (HeaderName::from_static("x-accel-buffering"), "no"),
        ],
        sse,
    )
        .into_response()
}

fn sse_event(name: &str, value: &impl Serialize) -> Event {
    let data = serde_json::to_string(value).unwrap_or_else(|_| "{}".to_owned());
    Event::default().event(name).data(data)
}

// ---------- 控制 ----------

async fn set_mode(State(app): State<AppState>, Json(req): Json<ModeRequest>) -> Response {
    control(&app, Control::SetMode(req.mode)).await
}

async fn set_scenario(State(app): State<AppState>, Json(req): Json<ScenarioRequest>) -> Response {
    control(&app, Control::SetScenario(req.scenario)).await
}

async fn ambulance(State(app): State<AppState>, Json(req): Json<AmbulanceRequest>) -> Response {
    control(&app, Control::Ambulance(req.direction)).await
}

async fn pedestrian(State(app): State<AppState>) -> Response {
    control(&app, Control::Pedestrian).await
}

async fn reset(State(app): State<AppState>) -> Response {
    control(&app, Control::Reset).await
}

async fn control(app: &AppState, c: Control) -> Response {
    match app.engine.control(c).await {
        Some(Ok(message)) => Json(ControlOk { ok: true, message }).into_response(),
        Some(Err(ControlError::Cooldown { retry_after_s })) => api_error(
            StatusCode::TOO_MANY_REQUESTS,
            "cooldown",
            format!("冷卻中，請 {retry_after_s} 秒後再試"),
            Some(retry_after_s),
        ),
        Some(Err(ControlError::AmbulanceBusy)) => api_error(
            StatusCode::CONFLICT,
            "ambulance_busy",
            "已有救護車事件進行中".to_owned(),
            None,
        ),
        None => engine_unavailable(),
    }
}

fn engine_unavailable() -> Response {
    api_error(
        StatusCode::SERVICE_UNAVAILABLE,
        "engine_unavailable",
        "控制引擎沒有回應".to_owned(),
        None,
    )
}

fn api_error(
    status: StatusCode,
    code: &str,
    message: String,
    retry_after_s: Option<u32>,
) -> Response {
    let body = Json(ApiError {
        error: code.to_owned(),
        message,
        retry_after_s,
    });
    let mut response = (status, body).into_response();
    if let Some(secs) = retry_after_s {
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from(secs));
    }
    response
}

// ---------- 每 IP 限流 ----------

struct Limiter {
    inner: DefaultKeyedRateLimiter<IpAddr>,
    clock: DefaultClock,
}

impl Limiter {
    fn new(cfg: &LimitsConfig) -> Self {
        let per_minute = NonZeroU32::new(cfg.per_ip_per_minute).unwrap_or(NonZeroU32::MIN);
        let burst = NonZeroU32::new(cfg.per_ip_burst).unwrap_or(NonZeroU32::MIN);
        Self {
            inner: RateLimiter::keyed(Quota::per_minute(per_minute).allow_burst(burst)),
            clock: DefaultClock::default(),
        }
    }

    /// 定期清掉很久沒出現的 IP，避免表一直長大。
    async fn cleanup_loop(self: Arc<Self>) {
        let mut interval = tokio::time::interval(Duration::from_secs(60));
        loop {
            interval.tick().await;
            self.inner.retain_recent();
        }
    }
}

async fn rate_limit(
    State(limiter): State<Arc<Limiter>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    request: Request,
    next: Next,
) -> Response {
    let ip = client_ip(peer, request.headers());
    match limiter.inner.check_key(&rate_limit_key(ip)) {
        Ok(()) => next.run(request).await,
        Err(not_until) => {
            let wait = not_until.wait_time_from(limiter.clock.now());
            let secs = (wait.as_secs_f64().ceil() as u32).max(1);
            tracing::warn!(%ip, "控制端點限流");
            api_error(
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                "操作太頻繁，請稍後再試".to_owned(),
                Some(secs),
            )
        }
    }
}

/// 限流用的來源 IP。經 Cloudflare Tunnel 的請求在這裡看起來全部來自本機的 cloudflared，
/// 所以只有連線來自 loopback 時才採信 `CF-Connecting-IP`。
fn client_ip(peer: SocketAddr, headers: &HeaderMap) -> IpAddr {
    if peer.ip().is_loopback()
        && let Some(ip) = headers
            .get("cf-connecting-ip")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse().ok())
    {
        return ip;
    }
    peer.ip()
}

/// 限流用的 key：IPv4 不變；IPv4-mapped IPv6 轉回 IPv4；其餘 IPv6 只取 /64 前綴。
/// IPv6 使用者通常握有整段 /64，若以完整位址當 key，換位址就等於換一份額度。
fn rate_limit_key(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(_) => ip,
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => IpAddr::V6(Ipv6Addr::from(u128::from(v6) & (!0u128 << 64))),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn 同一個_64_的_ipv6_位址共用同一個限流_key() {
        assert_eq!(
            rate_limit_key(ip("2001:db8:1:2::1")),
            rate_limit_key(ip("2001:db8:1:2:ffff:eeee:dddd:cccc"))
        );
        assert_eq!(rate_limit_key(ip("2001:db8:1:2::1")), ip("2001:db8:1:2::"));
    }

    #[test]
    fn 不同_64_的_ipv6_位址限流_key_不同() {
        assert_ne!(
            rate_limit_key(ip("2001:db8:1:2::1")),
            rate_limit_key(ip("2001:db8:1:3::1"))
        );
    }

    #[test]
    fn ipv4_限流_key_不變() {
        assert_eq!(rate_limit_key(ip("203.0.113.9")), ip("203.0.113.9"));
    }

    #[test]
    fn ipv4_mapped_ipv6_轉成_ipv4() {
        assert_eq!(rate_limit_key(ip("::ffff:203.0.113.9")), ip("203.0.113.9"));
    }

    fn headers(cf: Option<&str>) -> HeaderMap {
        let mut h = HeaderMap::new();
        if let Some(v) = cf {
            h.insert("cf-connecting-ip", HeaderValue::from_str(v).unwrap());
        }
        h
    }

    #[test]
    fn 經_tunnel_的請求用_cf_connecting_ip() {
        let local: SocketAddr = "127.0.0.1:50000".parse().unwrap();
        let ip = client_ip(local, &headers(Some("203.0.113.9")));
        assert_eq!(ip, "203.0.113.9".parse::<IpAddr>().unwrap());
        // IPv6 也要能解析
        let ip = client_ip(local, &headers(Some("2001:db8::1")));
        assert_eq!(ip, "2001:db8::1".parse::<IpAddr>().unwrap());
    }

    #[test]
    fn 非本機連線不採信標頭_避免偽造繞過限流() {
        let remote: SocketAddr = "192.168.50.20:50000".parse().unwrap();
        let ip = client_ip(remote, &headers(Some("203.0.113.9")));
        assert_eq!(ip, remote.ip());
    }

    #[test]
    fn 沒有標頭或格式不對就用連線位址() {
        let local: SocketAddr = "127.0.0.1:50000".parse().unwrap();
        assert_eq!(client_ip(local, &headers(None)), local.ip());
        assert_eq!(client_ip(local, &headers(Some("not-an-ip"))), local.ip());
    }
}
