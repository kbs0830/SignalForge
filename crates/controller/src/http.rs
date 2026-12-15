//! HTTP API、SSE 推播、儀表板靜態檔（規格第 7、8 節）。
//!
//! 展示期間控制端點不驗 token（要讓老師也能按），防濫用做在這裡：
//! 每 IP 限流在本檔，救護車與情境的 20 秒全站冷卻在引擎裡。
//!
//! 對照實驗端點（`/api/experiments*`）：`POST /api/experiments/run` 必須驗管理 token（沒設定或太短回 403、
//! 錯 token 回 401），列表與匯出公開唯讀，三者都走每 IP 限流。

use std::convert::Infallible;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::rejection::{JsonRejection, PathRejection, QueryRejection};
use axum::extract::{ConnectInfo, Path, Query, Request, State};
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
    AmbulanceRequest, ApiError, ControlOk, ExperimentList, ExperimentRequest, ExportQuery,
    GeometryResponse, Health, ModeRequest, PEER_HIDDEN, ScenarioRequest,
};
use signalforge_shared::geo::GeometryView;
use signalforge_shared::traffic::{TimingSetting, TrafficSettings};
use tokio::io::AsyncReadExt;
use tokio_stream::wrappers::{BroadcastStream, WatchStream};
use tower_http::compression::CompressionLayer;
use tower_http::services::ServeDir;

use crate::config::{Config, LimitsConfig};
use crate::engine::{Control, ControlError, EngineHandle, now_ms};
use crate::experiment::auth::AdminAuth;
use crate::experiment::{ExperimentError, ExperimentService};

/// SSE 心跳間隔：避免 Cloudflare Tunnel 中間層把閒置連線切掉。
const SSE_PING: Duration = Duration::from_secs(15);

/// 匯出檔串流時每次讀多少位元組。
const EXPORT_CHUNK: usize = 64 * 1024;

#[derive(Clone)]
struct AppState {
    engine: EngineHandle,
    /// `GET /api/geometry` 的連接段參數（來自設定檔；車道配置則取引擎目前的）。
    link_travel_s: u32,
    link_storage_per_lane: u32,
    experiments: ExperimentService,
    admin: Arc<AdminAuth>,
}

pub fn router(
    engine: EngineHandle,
    experiments: ExperimentService,
    admin: AdminAuth,
    cfg: &Config,
) -> Router {
    let admin = Arc::new(admin);
    let limiter = Arc::new(Limiter::new(&cfg.limits));
    tokio::spawn(limiter.clone().cleanup_loop());

    let control = Router::new()
        .route("/mode", post(set_mode))
        .route("/scenario", post(set_scenario))
        .route("/ambulance", post(ambulance))
        .route("/pedestrian", post(pedestrian))
        .route("/reset", post(reset))
        .route("/traffic", post(set_traffic))
        .route("/timing", post(set_timing))
        .route("/sensor-outage", post(sensor_outage))
        .route_layer(middleware::from_fn_with_state(limiter.clone(), rate_limit));

    // 執行實驗：先過每 IP 限流（外層），再驗管理 token（內層），最後才解析 body
    let run = Router::new()
        .route("/api/experiments/run", post(run_experiment))
        .route_layer(middleware::from_fn_with_state(admin.clone(), require_admin))
        .route_layer(middleware::from_fn_with_state(limiter.clone(), rate_limit));

    // 匯出要讀檔並傳出整個檔案：公開唯讀，但同樣走每 IP 限流，避免被連續下載拖慢本機
    let export = Router::new()
        .route("/api/experiments/{id}/export", get(export_experiment))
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
        .route("/api/geometry", get(get_geometry))
        .route("/api/experiments", get(list_experiments))
        .merge(export)
        .merge(run)
        .nest("/api/control", control)
        .fallback_service(ServeDir::new(&cfg.server.static_dir))
        // 壓縮傳輸（WASM、JS、CSS、JSON）；預設不壓 SSE，不會造成推播被緩衝
        .layer(CompressionLayer::new())
        .with_state(AppState {
            engine,
            link_travel_s: cfg.sim.link_travel_s,
            link_storage_per_lane: cfg.sim.link_storage_per_lane,
            experiments,
            admin,
        })
}

// ---------- 狀態與健康 ----------

async fn get_state(State(app): State<AppState>) -> Response {
    match app.engine.snapshot().await {
        Some(snapshot) => no_store(Json(snapshot)),
        None => engine_unavailable(),
    }
}

/// 幾何快照（供儀表板畫路網）：車道配置取引擎目前的，連接段行駛時間與儲車量來自設定檔。
async fn get_geometry(State(app): State<AppState>) -> Response {
    let layout = app.engine.watch_state().borrow().layout;
    no_store(Json(GeometryResponse {
        layout,
        geometry: GeometryView::build(app.link_travel_s, app.link_storage_per_lane),
    }))
}

async fn get_health(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    let mut health = (**app.engine.watch_health().borrow()).clone();
    // 儀表板用這個時間估算它與伺服器的時鐘差，必須是回應當下的時間
    health.server_ms = now_ms();
    if is_external_visitor(peer, &headers) {
        hide_lan_address(&mut health);
    }
    no_store(Json(health))
}

/// 是不是經公開網址（Cloudflare Tunnel）進來的外部訪客：連線來自 loopback（cloudflared）
/// 且帶 `CF-Connecting-IP`。與限流判斷來源的方式相同；本機直接開（沒有該標頭）不算。
fn is_external_visitor(peer: SocketAddr, headers: &HeaderMap) -> bool {
    peer.ip().is_loopback() && headers.contains_key("cf-connecting-ip")
}

/// 外部訪客不該看到感知層的區網位址。
fn hide_lan_address(health: &mut Health) {
    if let Some(t) = &mut health.sensor.transport {
        PEER_HIDDEN.clone_into(&mut t.peer);
    }
}

fn no_store(body: impl IntoResponse) -> Response {
    ([(header::CACHE_CONTROL, "no-store")], body).into_response()
}

// ---------- SSE ----------

async fn stream_sse(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    let guard = app.engine.sse_guard();
    // 每條連線各自判斷是不是外部訪客：外部訪客的 health 事件不帶感知層的區網位址
    let external = is_external_visitor(peer, &headers);
    // watch 一訂閱就先送出目前的值，新開的頁面不用等下一秒
    let states = WatchStream::new(app.engine.watch_state()).map(|s| sse_event("state", &*s));
    let health = WatchStream::new(app.engine.watch_health()).map(move |h| {
        if external {
            let mut redacted = (*h).clone();
            hide_lan_address(&mut redacted);
            sse_event("health", &redacted)
        } else {
            sse_event("health", &*h)
        }
    });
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

/// 車流設定：一次送整組（volume_pct、offramp_right_pct、frontage_onramp_pct、layout、
/// random_pedestrians、random_ambulances），一起生效。
async fn set_traffic(
    State(app): State<AppState>,
    body: Result<Json<TrafficSettings>, JsonRejection>,
) -> Response {
    match body {
        Ok(Json(t)) => control(&app, Control::SetTraffic(t)).await,
        Err(e) => bad_body(
            "需要整組車流設定：volume_pct、offramp_right_pct、frontage_onramp_pct、layout、random_pedestrians、random_ambulances",
            &e,
        ),
    }
}

/// 配時設定：fixed_green_s、smart_max_green_s、fixed_offset_s。
async fn set_timing(
    State(app): State<AppState>,
    body: Result<Json<TimingSetting>, JsonRejection>,
) -> Response {
    match body {
        Ok(Json(t)) => control(&app, Control::SetTiming(t)).await,
        Err(e) => bad_body(
            "需要 fixed_green_s、smart_max_green_s 與 fixed_offset_s",
            &e,
        ),
    }
}

/// 模擬感知層斷線（沒有 body）。
async fn sensor_outage(State(app): State<AppState>) -> Response {
    control(&app, Control::SensorOutage).await
}

fn bad_body(what: &str, e: &JsonRejection) -> Response {
    api_error(
        StatusCode::BAD_REQUEST,
        "invalid_request",
        format!("請求內容不合法（{what}）：{}", e.body_text()),
        None,
    )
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
        Some(Err(ControlError::Invalid(message))) => {
            api_error(StatusCode::BAD_REQUEST, "invalid_request", message, None)
        }
        Some(Err(ControlError::SensorOutdated)) => api_error(
            StatusCode::CONFLICT,
            "sensor_outdated",
            "感知層是舊版（協定版本不符），不認得新的車流設定，請先更新感知層".to_owned(),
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

// ---------- 對照實驗 ----------

/// 驗證管理 token。沒設定 token 時端點關閉（403），帶錯一律 401，不透露錯在哪。
async fn require_admin(
    State(admin): State<Arc<AdminAuth>>,
    request: Request,
    next: Next,
) -> Response {
    if !admin.enabled() {
        return api_error(
            StatusCode::FORBIDDEN,
            "experiments_disabled",
            "未設定管理 token，實驗端點關閉".to_owned(),
            None,
        );
    }
    let presented = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok());
    if !admin.verify(presented) {
        let mut response = api_error(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "未授權".to_owned(),
            None,
        );
        response
            .headers_mut()
            .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        return response;
    }
    next.run(request).await
}

async fn run_experiment(
    State(app): State<AppState>,
    body: Result<Json<ExperimentRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(json) => json,
        Err(e) => {
            return api_error(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                format!(
                    "請求內容不是合法的實驗參數（需要 scenario、seed，可選 duration_s、ambulance_every_s、layout）：{}",
                    e.body_text()
                ),
                None,
            );
        }
    };
    match app.experiments.run(req).await {
        Ok(summary) => no_store(Json(summary)),
        Err(e) => experiment_error(e),
    }
}

fn experiment_error(e: ExperimentError) -> Response {
    match e {
        ExperimentError::Invalid(message) => {
            api_error(StatusCode::BAD_REQUEST, "invalid_request", message, None)
        }
        ExperimentError::Busy => api_error(
            StatusCode::CONFLICT,
            "experiment_busy",
            "已有實驗在執行，請等它跑完再試".to_owned(),
            None,
        ),
        ExperimentError::Internal(e) => {
            tracing::error!(error = %format!("{e:#}"), "實驗執行失敗");
            api_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "experiment_failed",
                "實驗執行失敗，詳見伺服器紀錄".to_owned(),
                None,
            )
        }
    }
}

async fn list_experiments(State(app): State<AppState>) -> Response {
    match app.experiments.list().await {
        Ok(experiments) => no_store(Json(ExperimentList {
            run_enabled: app.admin.enabled(),
            experiments,
        })),
        Err(e) => experiment_error(ExperimentError::Internal(e)),
    }
}

async fn export_experiment(
    State(app): State<AppState>,
    id: Result<Path<u64>, PathRejection>,
    query: Result<Query<ExportQuery>, QueryRejection>,
) -> Response {
    let not_found = || {
        api_error(
            StatusCode::NOT_FOUND,
            "not_found",
            "找不到這次實驗或它的匯出檔".to_owned(),
            None,
        )
    };
    // 編號不是數字：一律當作找不到，不透露路徑解析的細節
    let Ok(Path(id)) = id else {
        return not_found();
    };
    let Ok(Query(query)) = query else {
        return api_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "查詢參數不合法：format 必須是 csv 或 parquet，table 必須是 vehicles 或 ticks"
                .to_owned(),
            None,
        );
    };
    let file = match app
        .experiments
        .export_file(id, query.format, query.table)
        .await
    {
        Ok(Some(file)) => file,
        Ok(None) => return not_found(),
        Err(e) => return experiment_error(ExperimentError::Internal(e)),
    };
    let opened = match tokio::fs::File::open(&file.path).await {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return not_found(),
        Err(e) => return experiment_error(ExperimentError::Internal(e.into())),
    };
    // 一塊一塊讀、一塊一塊送；讀到錯誤就送出錯誤並結束，不重試
    let stream = stream::unfold(Some(opened), |state| async move {
        let mut f = state?;
        let mut buf = vec![0u8; EXPORT_CHUNK];
        match f.read(&mut buf).await {
            Ok(0) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((Ok::<_, std::io::Error>(Bytes::from(buf)), Some(f)))
            }
            Err(e) => Some((Err(e), None)),
        }
    });
    let disposition = format!("attachment; filename=\"{}\"", file.filename);
    (
        [
            (header::CONTENT_TYPE, file.content_type.to_owned()),
            (header::CONTENT_DISPOSITION, disposition),
            (header::CONTENT_LENGTH, file.len.to_string()),
            (header::CACHE_CONTROL, "no-store".to_owned()),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()),
        ],
        Body::from_stream(stream),
    )
        .into_response()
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

    use axum::body::to_bytes;
    use signalforge_shared::api::{ExperimentSummary, GeometryResponse};
    use tower::ServiceExt;

    use crate::engine::Engine;
    use crate::experiment::test_support::{TempDir, temp_dir};

    /// 測試用管理 token（32 字元以上）：在測試內自己組出來，不讀任何 secrets。
    const TEST_TOKEN: &str = "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90";

    struct TestApp {
        router: Router,
        experiments: ExperimentService,
        /// 實驗資料夾（最後才釋放，讓資料庫先關檔）。
        dir: TempDir,
    }

    fn bearer(token: &str) -> String {
        format!("Bearer {token}")
    }

    fn run_body(scenario: &str, seed: u64, duration_s: u32) -> String {
        format!(r#"{{"scenario":"{scenario}","seed":{seed},"duration_s":{duration_s}}}"#)
    }

    /// 引擎有跑、實驗資料庫開在暫存資料夾的應用程式；`token` 是管理 token（`None` ＝ 沒設定）。
    async fn test_app(token: Option<&str>) -> TestApp {
        let cfg = Config::default();
        let (engine, handle) = Engine::new(&cfg, "test");
        tokio::spawn(engine.run());
        let dir = temp_dir("http");
        let experiments = ExperimentService::open(
            dir.to_path_buf(),
            cfg.machine_timing(),
            cfg.sim.sim_config(),
        )
        .await
        .unwrap();
        let router = router(handle, experiments.clone(), AdminAuth::new(token), &cfg);
        TestApp {
            router,
            experiments,
            dir,
        }
    }

    fn req(method: &str, uri: &str, auth: Option<&str>, body: Option<&str>) -> Request {
        let mut builder = axum::http::Request::builder().method(method).uri(uri);
        if let Some(a) = auth {
            builder = builder.header(header::AUTHORIZATION, a);
        }
        if body.is_some() {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
        }
        let mut request = builder
            .body(Body::from(body.unwrap_or_default().to_owned()))
            .unwrap();
        request.extensions_mut().insert(ConnectInfo(
            "203.0.113.7:4000".parse::<SocketAddr>().unwrap(),
        ));
        request
    }

    async fn send(app: &TestApp, request: Request) -> (StatusCode, HeaderMap, Bytes) {
        let response = app.router.clone().oneshot(request).await.unwrap();
        let (parts, body) = response.into_parts();
        let bytes = to_bytes(body, 64 * 1024 * 1024).await.unwrap();
        (parts.status, parts.headers, bytes)
    }

    fn api_error_of(bytes: &Bytes) -> ApiError {
        serde_json::from_slice(bytes).unwrap_or_else(|e| panic!("不是 ApiError：{e}"))
    }

    // ---------- 外部訪客看不到感知層的區網位址 ----------

    const LAN_PEER: &str = "192.168.50.77:41234";

    /// 引擎有跑、感知層已握手（對端是區網位址）的應用程式。
    async fn live_app_with_sensor() -> (TestApp, EngineHandle) {
        let cfg = Config::default();
        let (engine, handle) = Engine::new(&cfg, "test");
        tokio::spawn(engine.run());
        let dir = temp_dir("http-live");
        let experiments = ExperimentService::open(
            dir.to_path_buf(),
            cfg.machine_timing(),
            cfg.sim.sim_config(),
        )
        .await
        .unwrap();
        handle
            .handshake(crate::engine::Handshake {
                peer: LAN_PEER.parse().unwrap(),
                peer_sha256: "ab".repeat(32),
                dtls_version: "DTLS 1.3".to_owned(),
            })
            .await;
        let router = router(
            handle.clone(),
            experiments.clone(),
            AdminAuth::new(None),
            &cfg,
        );
        // 握手訊息是非同步處理的：等 health 出現 transport
        let mut rx = handle.watch_health();
        for _ in 0..50 {
            if rx.borrow_and_update().sensor.transport.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        (
            TestApp {
                router,
                experiments,
                dir,
            },
            handle,
        )
    }

    fn get_with(uri: &str, peer: &str, cf_ip: Option<&str>) -> Request {
        let mut builder = axum::http::Request::builder().method("GET").uri(uri);
        if let Some(ip) = cf_ip {
            builder = builder.header("cf-connecting-ip", ip);
        }
        let mut request = builder.body(Body::empty()).unwrap();
        request
            .extensions_mut()
            .insert(ConnectInfo(peer.parse::<SocketAddr>().unwrap()));
        request
    }

    async fn peer_of_health(app: &TestApp, peer: &str, cf_ip: Option<&str>) -> String {
        let (status, _, body) = send(app, get_with("/api/health", peer, cf_ip)).await;
        assert_eq!(status, StatusCode::OK);
        let health: Health = serde_json::from_slice(&body).unwrap();
        health.sensor.transport.expect("已握手").peer
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 健康狀態_外部訪客看不到區網位址_本機直接開照常顯示() {
        let (app, _handle) = live_app_with_sensor().await;
        // 經 Tunnel：連線來自 loopback 且帶 CF-Connecting-IP
        assert_eq!(
            peer_of_health(&app, "127.0.0.1:50000", Some("203.0.113.9")).await,
            PEER_HIDDEN
        );
        assert_eq!(
            peer_of_health(&app, "[::1]:50000", Some("2001:db8::1")).await,
            PEER_HIDDEN
        );
        // 本機直接開（沒有該標頭）：看得到
        assert_eq!(
            peer_of_health(&app, "127.0.0.1:50000", None).await,
            LAN_PEER
        );
        // 非 loopback 的連線帶了標頭也不算 Tunnel（標頭可以偽造，且這種連線本來就在區網內）
        assert_eq!(
            peer_of_health(&app, "192.168.50.20:50000", Some("203.0.113.9")).await,
            LAN_PEER
        );
        // 整份回應裡都不能出現區網位址
        let (_, _, body) = send(
            &app,
            get_with("/api/health", "127.0.0.1:50000", Some("203.0.113.9")),
        )
        .await;
        assert!(!String::from_utf8_lossy(&body).contains("192.168."));
    }

    /// 讀 SSE 直到第一個 `health` 事件完整出現，回傳它的 data。
    async fn first_health_event(app: &TestApp, peer: &str, cf_ip: Option<&str>) -> Health {
        use futures_util::StreamExt;
        let response = app
            .router
            .clone()
            .oneshot(get_with("/api/stream", peer, cf_ip))
            .await
            .unwrap();
        let mut stream = response.into_body().into_data_stream();
        let mut text = String::new();
        let found = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(chunk) = stream.next().await {
                text.push_str(&String::from_utf8_lossy(&chunk.unwrap()));
                if let Some(i) = text.find("event: health") {
                    let rest = &text[i..];
                    if let Some(data) = rest.lines().find_map(|l| l.strip_prefix("data: "))
                        && rest.contains("\n\n")
                    {
                        return Some(data.to_owned());
                    }
                }
            }
            None
        })
        .await
        .expect("5 秒內應收到 health 事件")
        .expect("串流不該先結束");
        serde_json::from_str(&found).unwrap()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn sse_的_health_事件每條連線各自判斷是不是外部訪客() {
        let (app, _handle) = live_app_with_sensor().await;
        let external = first_health_event(&app, "127.0.0.1:50000", Some("203.0.113.9")).await;
        let local = first_health_event(&app, "127.0.0.1:50001", None).await;
        assert_eq!(external.sensor.transport.unwrap().peer, PEER_HIDDEN);
        assert_eq!(local.sensor.transport.unwrap().peer, LAN_PEER);
    }

    #[test]
    fn 外部訪客的判斷與限流一致() {
        let local: SocketAddr = "127.0.0.1:1".parse().unwrap();
        let lan: SocketAddr = "192.168.50.20:1".parse().unwrap();
        assert!(is_external_visitor(local, &headers(Some("203.0.113.9"))));
        assert!(!is_external_visitor(local, &headers(None)));
        assert!(!is_external_visitor(lan, &headers(Some("203.0.113.9"))));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 沒設定_token_實驗端點關閉() {
        let app = test_app(None).await;
        let (status, _, body) = send(
            &app,
            req(
                "POST",
                "/api/experiments/run",
                Some(&bearer(TEST_TOKEN)),
                Some(&run_body("peak_asymmetric", 1, 60)),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let e = api_error_of(&body);
        assert_eq!(e.error, "experiments_disabled");
        assert!(
            e.message.contains("未設定管理 token，實驗端點關閉"),
            "{}",
            e.message
        );

        // 列表仍可讀，並告知 run 沒開
        let (status, _, body) = send(&app, req("GET", "/api/experiments", None, None)).await;
        assert_eq!(status, StatusCode::OK);
        let list: ExperimentList = serde_json::from_slice(&body).unwrap();
        assert!(!list.run_enabled);
        assert!(list.experiments.is_empty());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn token_太短也是關閉() {
        let app = test_app(Some("short-token")).await;
        let (status, _, _) = send(
            &app,
            req(
                "POST",
                "/api/experiments/run",
                Some(&bearer("short-token")),
                Some(&run_body("peak_asymmetric", 1, 60)),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 錯的或沒帶_token_一律_401_不透露差別() {
        let app = test_app(Some(TEST_TOKEN)).await;
        let body = run_body("peak_asymmetric", 1, 60);
        let wrong_same_len = TEST_TOKEN.replace('0', "9");
        let cases: Vec<Option<String>> = vec![
            None,
            Some(String::new()),
            Some("Bearer".to_owned()),
            Some(bearer("")),
            Some(bearer("x")),
            Some(bearer(&wrong_same_len)),
            Some(bearer(&format!("{TEST_TOKEN}x"))),
            Some(bearer(&TEST_TOKEN[1..])),
            Some(format!("Basic {TEST_TOKEN}")),
            Some(TEST_TOKEN.to_owned()),
        ];
        let mut bodies = Vec::new();
        for auth in cases {
            let (status, headers, bytes) = send(
                &app,
                req("POST", "/api/experiments/run", auth.as_deref(), Some(&body)),
            )
            .await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{auth:?}");
            assert_eq!(headers[header::WWW_AUTHENTICATE], "Bearer");
            bodies.push(bytes);
        }
        // 每種錯法的回應內容完全一樣：看不出錯在哪、長度對不對
        assert!(bodies.windows(2).all(|w| w[0] == w[1]));
        assert_eq!(api_error_of(&bodies[0]).error, "unauthorized");
        // 一次實驗都沒跑
        assert!(app.experiments.list().await.unwrap().is_empty());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 驗證在解析內容之前_沒帶_token_的壞_body_也是_401() {
        let app = test_app(Some(TEST_TOKEN)).await;
        let (status, _, _) = send(
            &app,
            req("POST", "/api/experiments/run", None, Some("不是 json")),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 對的_token_跑出摘要_列表與重跑一致() {
        let app = test_app(Some(TEST_TOKEN)).await;
        let auth = bearer(TEST_TOKEN);
        let body = run_body("peak_asymmetric", 20261222, 600);

        let (status, headers, bytes) = send(
            &app,
            req("POST", "/api/experiments/run", Some(&auth), Some(&body)),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "{}",
            String::from_utf8_lossy(&bytes)
        );
        assert_eq!(headers[header::CACHE_CONTROL], "no-store");
        let first: ExperimentSummary = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(first.seed, 20261222);
        assert_eq!(first.duration_s, 600);
        assert_eq!(first.ambulance_every_s, 120, "預設值");
        assert_eq!(first.tick_rows, 1200);
        assert!(first.timings.speedup > 0.0);

        // 不受 20 秒冷卻影響：緊接著再跑一次，結果指標完全相同
        let (status, _, bytes) = send(
            &app,
            req("POST", "/api/experiments/run", Some(&auth), Some(&body)),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let second: ExperimentSummary = serde_json::from_slice(&bytes).unwrap();
        assert_ne!(first.id, second.id);
        assert_eq!(first.fixed, second.fixed);
        assert_eq!(first.smart, second.smart);

        let (_, _, bytes) = send(&app, req("GET", "/api/experiments", None, None)).await;
        let list: ExperimentList = serde_json::from_slice(&bytes).unwrap();
        assert!(list.run_enabled);
        assert_eq!(
            list.experiments.iter().map(|e| e.id).collect::<Vec<_>>(),
            vec![second.id, first.id],
            "新的在前"
        );
        assert_eq!(list.experiments[1], first);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 不合法的實驗請求回_400() {
        let app = test_app(Some(TEST_TOKEN)).await;
        let auth = bearer(TEST_TOKEN);
        let bad = [
            run_body("surge", 1, 600),
            run_body("peak_asymmetric", 1, 59),
            run_body("peak_asymmetric", 1, 3601),
            r#"{"scenario":"off_peak_balanced","seed":1,"ambulance_every_s":3}"#.to_owned(),
            r#"{"scenario":"不存在","seed":1}"#.to_owned(),
            r#"{"seed":1}"#.to_owned(),
            "不是 json".to_owned(),
            String::new(),
        ];
        for body in bad {
            let (status, _, bytes) = send(
                &app,
                req("POST", "/api/experiments/run", Some(&auth), Some(&body)),
            )
            .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            let e = api_error_of(&bytes);
            assert_eq!(e.error, "invalid_request");
            assert!(!e.message.is_empty());
        }
        let (_, _, bytes) = send(
            &app,
            req(
                "POST",
                "/api/experiments/run",
                Some(&auth),
                Some(&run_body("surge", 1, 600)),
            ),
        )
        .await;
        assert!(api_error_of(&bytes).message.contains("暫態"));
        assert!(app.experiments.list().await.unwrap().is_empty());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 已有實驗在跑_第二個請求回_409() {
        let app = test_app(Some(TEST_TOKEN)).await;
        let auth = bearer(TEST_TOKEN);
        let body = run_body("peak_asymmetric", 1, 60);

        // 手動占住名額，等同有實驗在跑
        let guard = app.experiments.try_begin().unwrap();
        let (status, _, bytes) = send(
            &app,
            req("POST", "/api/experiments/run", Some(&auth), Some(&body)),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(api_error_of(&bytes).error, "experiment_busy");
        drop(guard);
        let (status, _, _) = send(
            &app,
            req("POST", "/api/experiments/run", Some(&auth), Some(&body)),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 真正並行的兩個請求_一個_200_一個_409() {
        let app = test_app(Some(TEST_TOKEN)).await;
        let auth = bearer(TEST_TOKEN);
        let a = req(
            "POST",
            "/api/experiments/run",
            Some(&auth),
            Some(&run_body("peak_asymmetric", 1, 600)),
        );
        let b = req(
            "POST",
            "/api/experiments/run",
            Some(&auth),
            Some(&run_body("off_peak_balanced", 2, 600)),
        );
        let ((sa, _, _), (sb, _, _)) = tokio::join!(send(&app, a), send(&app, b));
        let mut got = [sa.as_u16(), sb.as_u16()];
        got.sort_unstable();
        assert_eq!(got, [200, 409]);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 執行實驗仍走每_ip_限流() {
        let app = test_app(Some(TEST_TOKEN)).await;
        let body = run_body("peak_asymmetric", 1, 60);
        let mut statuses = Vec::new();
        // 預設瞬間上限 10 次；亂猜 token 也算次數
        for _ in 0..12 {
            let (status, _, _) = send(
                &app,
                req(
                    "POST",
                    "/api/experiments/run",
                    Some("Bearer wrong-guess"),
                    Some(&body),
                ),
            )
            .await;
            statuses.push(status);
        }
        assert_eq!(statuses[..10], [StatusCode::UNAUTHORIZED; 10]);
        assert_eq!(statuses[10], StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(statuses[11], StatusCode::TOO_MANY_REQUESTS);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 匯出也走每_ip_限流() {
        let app = test_app(None).await;
        let mut statuses = Vec::new();
        // 不存在的編號也算次數：連續猜編號同樣會被擋
        for _ in 0..12 {
            let (status, _, _) = send(
                &app,
                req("GET", "/api/experiments/999/export?format=csv", None, None),
            )
            .await;
            statuses.push(status);
        }
        assert_eq!(statuses[..10], [StatusCode::NOT_FOUND; 10]);
        assert_eq!(statuses[10], StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(statuses[11], StatusCode::TOO_MANY_REQUESTS);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 匯出_標頭與內容() {
        let app = test_app(Some(TEST_TOKEN)).await;
        let (_, _, bytes) = send(
            &app,
            req(
                "POST",
                "/api/experiments/run",
                Some(&bearer(TEST_TOKEN)),
                Some(&run_body("off_peak_balanced", 20261222, 120)),
            ),
        )
        .await;
        let sum: ExperimentSummary = serde_json::from_slice(&bytes).unwrap();
        let id = sum.id;

        let cases = [
            ("csv", "vehicles", "text/csv; charset=utf-8", "csv"),
            ("csv", "ticks", "text/csv; charset=utf-8", "csv"),
            (
                "parquet",
                "vehicles",
                "application/vnd.apache.parquet",
                "parquet",
            ),
            (
                "parquet",
                "ticks",
                "application/vnd.apache.parquet",
                "parquet",
            ),
        ];
        for (format, table, content_type, ext) in cases {
            let uri = format!("/api/experiments/{id}/export?format={format}&table={table}");
            let (status, headers, body) = send(&app, req("GET", &uri, None, None)).await;
            assert_eq!(status, StatusCode::OK, "{uri}");
            assert_eq!(headers[header::CONTENT_TYPE], content_type, "{uri}");
            assert_eq!(
                headers[header::CONTENT_DISPOSITION],
                format!("attachment; filename=\"signalforge-exp{id}-{table}.{ext}\""),
                "{uri}"
            );
            assert_eq!(
                headers[header::CONTENT_LENGTH],
                body.len().to_string(),
                "{uri}"
            );
            assert!(!body.is_empty());
            if format == "parquet" {
                assert_eq!(&body[..4], b"PAR1");
                assert_eq!(&body[body.len() - 4..], b"PAR1");
            } else {
                let text = std::str::from_utf8(&body).unwrap();
                let rows = text.lines().count() as u64 - 1;
                let expect = if table == "ticks" {
                    sum.tick_rows
                } else {
                    sum.vehicle_rows
                };
                assert_eq!(rows, expect, "{uri}");
            }
        }

        // table 預設是 vehicles
        let (status, headers, _) = send(
            &app,
            req(
                "GET",
                &format!("/api/experiments/{id}/export?format=csv"),
                None,
                None,
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            headers[header::CONTENT_DISPOSITION]
                .to_str()
                .unwrap()
                .contains("-vehicles.csv")
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 匯出_不存在的編號_404_壞參數_400_路徑穿越無效() {
        let app = test_app(Some(TEST_TOKEN)).await;
        for uri in [
            "/api/experiments/999/export?format=csv&table=ticks",
            "/api/experiments/0/export?format=csv",
            "/api/experiments/abc/export?format=csv",
            "/api/experiments/..%2F..%2FCargo.toml/export?format=csv",
            "/api/experiments/..%5C..%5Csignalforge.db/export?format=csv",
            "/api/experiments/1%2F..%2F..%2Fx/export?format=parquet",
            "/api/experiments/-1/export?format=csv",
        ] {
            let (status, _, bytes) = send(&app, req("GET", uri, None, None)).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
            assert_eq!(api_error_of(&bytes).error, "not_found", "{uri}");
        }
        // 匯出有每 IP 限流（瞬間 10 次）：換一個新的 app，避免下面這組撞到限流而不是參數檢查
        let app = test_app(Some(TEST_TOKEN)).await;
        for uri in [
            "/api/experiments/1/export",
            "/api/experiments/1/export?format=xlsx",
            "/api/experiments/1/export?format=csv&table=../../etc/passwd",
            "/api/experiments/1/export?format=csv&table=secrets",
        ] {
            let (status, _, bytes) = send(&app, req("GET", uri, None, None)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}");
            assert_eq!(api_error_of(&bytes).error, "invalid_request", "{uri}");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 匯出_檔案被刪掉就_404() {
        let app = test_app(Some(TEST_TOKEN)).await;
        let (_, _, bytes) = send(
            &app,
            req(
                "POST",
                "/api/experiments/run",
                Some(&bearer(TEST_TOKEN)),
                Some(&run_body("peak_asymmetric", 5, 60)),
            ),
        )
        .await;
        let id = serde_json::from_slice::<ExperimentSummary>(&bytes)
            .unwrap()
            .id;
        std::fs::remove_file(
            app.dir
                .join("experiments")
                .join(id.to_string())
                .join("ticks.csv"),
        )
        .unwrap();
        let uri = format!("/api/experiments/{id}/export?format=csv&table=ticks");
        let (status, _, _) = send(&app, req("GET", &uri, None, None)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 實驗請求的_layout_預設改善後_可指定現況_不認得的值回_400() {
        let app = test_app(Some(TEST_TOKEN)).await;
        let auth = bearer(TEST_TOKEN);
        let run = |body: String| {
            req(
                "POST",
                "/api/experiments/run",
                Some(&auth),
                Some(Box::leak(body.into_boxed_str())),
            )
        };

        // 沒給 layout：改善後
        let (status, _, bytes) = send(&app, run(run_body("peak_asymmetric", 20261222, 600))).await;
        assert_eq!(status, StatusCode::OK);
        let after: ExperimentSummary = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(after.layout, Some(signalforge_shared::geo::Layout::After));
        assert_eq!(after.model, "interchange");
        assert_eq!(after.fixed.weaving_conflicts, 0);
        assert_eq!(after.smart.weaving_conflicts, 0);
        assert_eq!(after.fixed.avg_wait_by_route.len(), 12);

        // 現況：同種子同情境，交織衝突出現
        let body = r#"{"scenario":"peak_asymmetric","seed":20261222,"layout":"before"}"#.to_owned();
        let (status, _, bytes) = send(&app, run(body)).await;
        assert_eq!(status, StatusCode::OK);
        let before: ExperimentSummary = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(before.layout, Some(signalforge_shared::geo::Layout::Before));
        assert!(before.fixed.weaving_conflicts > 0);
        assert_ne!(before.fixed, after.fixed);
        // 兩種配置的到達完全相同（同種子、同情境）
        assert_eq!(before.fixed.arrived, after.fixed.arrived);

        // 不認得的 layout
        let body = r#"{"scenario":"peak_asymmetric","seed":1,"layout":"middle"}"#.to_owned();
        let (status, _, bytes) = send(&app, run(body)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(api_error_of(&bytes).error, "invalid_request");
        assert_eq!(
            app.experiments.list().await.unwrap().len(),
            2,
            "壞請求不留紀錄"
        );
    }

    // ---------- 車流設定、配時設定、模擬斷線、幾何 ----------

    const TRAFFIC_OK: &str = r#"{"volume_pct":150,"offramp_right_pct":40,"frontage_onramp_pct":90,"layout":"before","random_pedestrians":false,"random_ambulances":true}"#;

    async fn post_json(
        app: &TestApp,
        uri: &str,
        body: Option<&str>,
    ) -> (StatusCode, HeaderMap, Bytes) {
        send(app, req("POST", uri, None, body)).await
    }

    async fn live_state(app: &TestApp) -> signalforge_shared::api::LiveState {
        let (status, _, body) = send(app, get_with("/api/state", "127.0.0.1:1", None)).await;
        assert_eq!(status, StatusCode::OK);
        serde_json::from_slice::<signalforge_shared::api::StateSnapshot>(&body)
            .unwrap()
            .state
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 車流設定端點_合法_不合法_冷卻() {
        let (app, _h) = live_app_with_sensor().await;

        // 不合法：訊息要具體，狀態碼 400
        for (body, expect) in [
            (
                r#"{"volume_pct":130,"offramp_right_pct":60,"frontage_onramp_pct":75,"layout":"after","random_pedestrians":false,"random_ambulances":false}"#,
                "25%",
            ),
            (
                r#"{"volume_pct":100,"offramp_right_pct":101,"frontage_onramp_pct":75,"layout":"after","random_pedestrians":false,"random_ambulances":false}"#,
                "下匝道右轉",
            ),
            (
                r#"{"volume_pct":100,"offramp_right_pct":60,"frontage_onramp_pct":120,"layout":"after","random_pedestrians":false,"random_ambulances":false}"#,
                "平面側車道直行上國道",
            ),
            (
                r#"{"volume_pct":100,"offramp_right_pct":60,"frontage_onramp_pct":75,"layout":"middle","random_pedestrians":false,"random_ambulances":false}"#,
                "整組車流設定",
            ),
            (r#"{"volume_pct":100}"#, "整組車流設定"),
            ("not json", "整組車流設定"),
        ] {
            let (status, _, bytes) = post_json(&app, "/api/control/traffic", Some(body)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            let e = api_error_of(&bytes);
            assert_eq!(e.error, "invalid_request");
            assert!(e.message.contains(expect), "{}", e.message);
        }
        // 不合法的不占冷卻
        assert_eq!(live_state(&app).await.cooldown.traffic_s, 0);

        // 合法：200、訊息是事件紀錄的文字；狀態裡有 desired、車道配置與冷卻
        let expected = TrafficSettings {
            volume_pct: 150,
            offramp_right_pct: 40,
            frontage_onramp_pct: 90,
            layout: signalforge_shared::geo::Layout::Before,
            random_pedestrians: false,
            random_ambulances: true,
        };
        let (status, _, bytes) = post_json(&app, "/api/control/traffic", Some(TRAFFIC_OK)).await;
        assert_eq!(status, StatusCode::OK);
        let ok: ControlOk = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(ok.message, format!("車流設定：{}", expected.describe()));
        let st = live_state(&app).await;
        assert_eq!(st.traffic_desired, expected);
        assert_eq!(st.layout, signalforge_shared::geo::Layout::Before);
        assert_eq!(st.intersections[0].phases.len(), 2, "現況只有兩個時相");
        assert!(st.cooldown.traffic_s > 0);

        // 冷卻中：429 ＋ Retry-After
        let (status, headers, bytes) =
            post_json(&app, "/api/control/traffic", Some(TRAFFIC_OK)).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        let e = api_error_of(&bytes);
        assert_eq!(e.error, "cooldown");
        assert!(e.retry_after_s.unwrap() > 0);
        assert!(headers.contains_key(header::RETRY_AFTER));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 感知層是舊版時車流設定回_409_sensor_outdated() {
        let (app, handle) = live_app_with_sensor().await;
        // 一筆版本不符的封包被丟棄、之後沒有合法上報：感知層是舊版
        handle.version_rejected().await;
        let (status, _, bytes) = post_json(&app, "/api/control/traffic", Some(TRAFFIC_OK)).await;
        assert_eq!(status, StatusCode::CONFLICT);
        let e = api_error_of(&bytes);
        assert_eq!(e.error, "sensor_outdated");
        assert!(e.message.contains("舊版"), "{}", e.message);
        // 409 不占冷卻，車道配置也沒被改
        let st = live_state(&app).await;
        assert_eq!(st.cooldown.traffic_s, 0);
        assert_eq!(st.layout, signalforge_shared::geo::Layout::After);
        // 計數出現在健康狀態
        let (_, _, body) = send(&app, get_with("/api/health", "127.0.0.1:1", None)).await;
        let health: Health = serde_json::from_slice(&body).unwrap();
        assert_eq!(health.sensor.reports_version_rejected, 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 配時設定端點_合法_不合法_冷卻() {
        let (app, _h) = live_app_with_sensor().await;
        for (body, expect) in [
            (
                r#"{"fixed_green_s":10,"smart_max_green_s":60,"fixed_offset_s":10}"#,
                "固定配時",
            ),
            (
                r#"{"fixed_green_s":30,"smart_max_green_s":65,"fixed_offset_s":10}"#,
                "智慧配時",
            ),
            (
                r#"{"fixed_green_s":30,"smart_max_green_s":60,"fixed_offset_s":7}"#,
                "相位差",
            ),
            (
                r#"{"fixed_green_s":30,"smart_max_green_s":60,"fixed_offset_s":65}"#,
                "相位差",
            ),
            (r#"{"smart_max_green_s":60}"#, "fixed_green_s"),
        ] {
            let (status, _, bytes) = post_json(&app, "/api/control/timing", Some(body)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            let e = api_error_of(&bytes);
            assert_eq!(e.error, "invalid_request");
            assert!(e.message.contains(expect), "{}", e.message);
        }
        let ok = r#"{"fixed_green_s":45,"smart_max_green_s":80,"fixed_offset_s":20}"#;
        let (status, _, _) = post_json(&app, "/api/control/timing", Some(ok)).await;
        assert_eq!(status, StatusCode::OK);
        let st = live_state(&app).await;
        assert_eq!(
            (
                st.timing.fixed_green_s,
                st.timing.smart_max_green_s,
                st.timing.fixed_offset_s
            ),
            (45, 80, 20)
        );
        assert!(st.cooldown.timing_s > 0);
        let (status, _, bytes) = post_json(&app, "/api/control/timing", Some(ok)).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(api_error_of(&bytes).error, "cooldown");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 模擬斷線端點_成功一次_之後冷卻() {
        let (app, _h) = live_app_with_sensor().await;
        let (status, _, bytes) = post_json(&app, "/api/control/sensor-outage", None).await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            serde_json::from_slice::<ControlOk>(&bytes)
                .unwrap()
                .message
                .contains("模擬斷線開始")
        );
        let st = live_state(&app).await;
        assert!(st.outage_left_s > 0 && st.outage_left_s <= 10);
        assert!(st.cooldown.outage_s > 10, "冷卻 60 秒");
        let (status, _, bytes) = post_json(&app, "/api/control/sensor-outage", None).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(api_error_of(&bytes).error, "cooldown");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn reset_端點恢復車流_車道配置與配時預設() {
        let (app, _h) = live_app_with_sensor().await;
        post_json(&app, "/api/control/traffic", Some(TRAFFIC_OK)).await;
        post_json(
            &app,
            "/api/control/timing",
            Some(r#"{"fixed_green_s":45,"smart_max_green_s":80,"fixed_offset_s":20}"#),
        )
        .await;
        assert_eq!(
            live_state(&app).await.layout,
            signalforge_shared::geo::Layout::Before
        );
        let (status, _, _) = post_json(&app, "/api/control/reset", None).await;
        assert_eq!(status, StatusCode::OK);
        let st = live_state(&app).await;
        assert_eq!(st.traffic_desired, TrafficSettings::default());
        assert_eq!(st.timing, TimingSetting::default());
        assert_eq!(st.layout, TrafficSettings::default().layout);
        assert!(st.cooldown.reset_s > 0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 幾何端點回傳目前車道配置與設定檔的連接段參數() {
        let (app, _h) = live_app_with_sensor().await;
        let cfg = Config::default();
        let (status, headers, body) =
            send(&app, get_with("/api/geometry", "127.0.0.1:1", None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers[header::CACHE_CONTROL], "no-store");
        let geo: GeometryResponse = serde_json::from_slice(&body).unwrap();
        assert_eq!(geo.layout, signalforge_shared::geo::Layout::After);
        assert_eq!(
            geo.geometry,
            GeometryView::build(cfg.sim.link_travel_s, cfg.sim.link_storage_per_lane)
        );

        // 切換車道配置後，端點跟著變
        post_json(&app, "/api/control/traffic", Some(TRAFFIC_OK)).await;
        let (_, _, body) = send(&app, get_with("/api/geometry", "127.0.0.1:1", None)).await;
        let geo: GeometryResponse = serde_json::from_slice(&body).unwrap();
        assert_eq!(geo.layout, signalforge_shared::geo::Layout::Before);
    }
}
