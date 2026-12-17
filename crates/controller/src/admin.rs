//! 後台：頁面（`GET /admin`）與管理 API（`/api/admin/*`）。
//!
//! 整個 router 在 [`crate::admin_auth::require_admin`] 後面：Cloudflare Access 簽的 JWT 驗不過就回 404
//! （不透露有後台），本機請求放行。通過後身分放在 request extensions（[`AdminIdentity`]）。
//!
//! - `GET /api/admin/overview`：桌機主機數值、Pi 數值（經 CoAP 回報）、controller 內部統計、登入身分。
//! - `POST /api/admin/lock`：鎖定或解鎖公開的控制端點（鎖定時公開端點回 423）。
//! - `POST /api/admin/lab`：開放或關閉路口實驗室頁面（`{"open": true|false}`，預設開放）。
//! - `POST /api/admin/timing`、`/sensor-outage`、`/reset`：從公開端點搬過來的管理操作。
//! - `POST /api/admin/experiments/run`：跑對照實驗（後台身分驗過就能跑，不需管理 token）。
//! - `GET /api/admin/audit?limit=N`：最新 N 筆（預設 50、上限 200）登入與操作紀錄，新的在前。
//! - `POST /api/admin/logout`：只記一筆登出（頁面接著導向 Cloudflare Access 的登出網址）。
//!
//! 每個會改變狀態的端點成功時要呼叫 [`crate::audit::Audit::action`] 記一筆（新增端點時照做）。
//!
//! 後台操作**不受 20 秒冷卻與控制鎖限制**（引擎收到 `admin` 標記），但每種操作有 2 秒防連點；
//! 沒有每 IP 限流（身分已經驗過）。
//!
//! 防跨站請求偽造（CSRF）：本機請求不需登入就放行，所以桌機上任何網頁都能對 `127.0.0.1` 送表單；
//! 因此所有非 GET 的後台請求都要帶 [`CSRF_HEADER`]（跨站的簡單請求帶不了自訂標頭，
//! 要帶就得先過 CORS 預檢，而本服務不開 CORS），且 `Sec-Fetch-Site` 有的話必須是 `same-origin`。
//!
//! 權限：`@nkust.edu.tw` 帳號與站長一樣可以操作（使用者 2026-12-15 決定，見 PLAN）。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::rejection::JsonRejection;
use axum::extract::{Extension, Query, Request, State};
use axum::http::{HeaderMap, HeaderName, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use signalforge_shared::Scenario;
use signalforge_shared::api::ExperimentRequest;
use signalforge_shared::geo::Layout;
use signalforge_shared::pi::{PiHealth, ThrottleFlags};
use signalforge_shared::traffic::TimingSetting;

use crate::admin_auth::AdminIdentity;
use crate::audit::{Audit, LIMIT_DEFAULT};
use crate::config::Config;
use crate::engine::{Control, EngineHandle, EngineStats, now_ms};
use crate::experiment::ExperimentService;
use crate::experiment::store::DB_FILE;
use crate::host_metrics::{HostMetrics, HostSnapshot};
use crate::http::{
    Limiter, api_error, bad_body, control_result, engine_unavailable, experiment_error, no_store,
};

/// 後台頁面（單一 HTML，CSS／JS 內嵌，不載入任何外部資源）。
const ADMIN_HTML: &str = include_str!("../assets/admin.html");

/// 後台頁面送出操作時帶的標頭（值固定為 `1`），用來擋跨站請求偽造。
pub const CSRF_HEADER: &str = "x-signalforge-admin";

/// 同一種後台操作的最短間隔（防連點）。
const DEBOUNCE: Duration = Duration::from_secs(2);
/// Pi 數值超過這麼久沒更新就算過期（controller 每 10 秒收到一次）。
const PI_STALE_AFTER_MS: u64 = 30_000;

/// 後台各處理函式共用的狀態。
pub struct AdminState {
    engine: EngineHandle,
    experiments: ExperimentService,
    host: Arc<HostMetrics>,
    limiter: Arc<Limiter>,
    data_dir: PathBuf,
    limits: LimitsView,
    audit: Arc<Audit>,
    /// 各操作上一次通過防連點的時間。
    last_action: Mutex<HashMap<&'static str, Instant>>,
}

impl AdminState {
    pub fn new(
        engine: EngineHandle,
        experiments: ExperimentService,
        host: Arc<HostMetrics>,
        limiter: Arc<Limiter>,
        cfg: &Config,
        audit: Arc<Audit>,
    ) -> Self {
        Self {
            engine,
            data_dir: experiments.data_dir().to_path_buf(),
            experiments,
            host,
            limiter,
            limits: LimitsView {
                per_ip_per_minute: cfg.limits.per_ip_per_minute,
                per_ip_burst: cfg.limits.per_ip_burst,
                cooldown_s: cfg.limits.cooldown_s,
                outage_s: cfg.limits.outage_s,
                outage_cooldown_s: cfg.limits.outage_cooldown_s,
            },
            audit,
            last_action: Mutex::new(HashMap::new()),
        }
    }

    /// 防連點：同一種操作 2 秒內再來回 429（`too_fast`）。通過就記下時間。
    #[allow(clippy::result_large_err)] // Response 本來就是回給 axum 的，沒必要為了 lint 包一層
    fn debounce(&self, action: &'static str) -> Result<(), Response> {
        let mut map = self
            .last_action
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let now = Instant::now();
        if let Some(prev) = map.get(action) {
            let since = now.saturating_duration_since(*prev);
            if since < DEBOUNCE {
                let wait = (DEBOUNCE - since).as_secs_f64().ceil() as u32;
                return Err(api_error(
                    StatusCode::TOO_MANY_REQUESTS,
                    "too_fast",
                    "操作太快，請稍候一下再按".to_owned(),
                    Some(wait.max(1)),
                ));
            }
        }
        map.insert(action, now);
        Ok(())
    }
}

/// 自己帶 state，所以可以合併進任何 state 型別的 router。
pub fn router<S>(state: Arc<AdminState>) -> Router<S>
where
    S: Clone + Send + Sync + 'static,
{
    Router::new()
        .route("/admin", get(page))
        .route("/admin/", get(page))
        .route("/api/admin/overview", get(overview))
        .route("/api/admin/lock", post(set_lock))
        .route("/api/admin/lab", post(set_lab))
        .route("/api/admin/timing", post(set_timing))
        .route("/api/admin/sensor-outage", post(sensor_outage))
        .route("/api/admin/reset", post(reset))
        .route("/api/admin/experiments/run", post(run_experiment))
        .route("/api/admin/audit", get(audit_log))
        .route("/api/admin/logout", post(logout))
        .with_state(state)
        .layer(middleware::from_fn(csrf_guard))
}

/// 非 GET／HEAD 的後台請求：要有 [`CSRF_HEADER`]: 1，且 `Sec-Fetch-Site` 若有必須是 `same-origin`，否則 403。
async fn csrf_guard(req: Request, next: Next) -> Response {
    if req.method() == Method::GET || req.method() == Method::HEAD {
        return next.run(req).await;
    }
    let headers = req.headers();
    let marked = headers.get(CSRF_HEADER).is_some_and(|v| v == "1");
    let same_site = headers
        .get("sec-fetch-site")
        .is_none_or(|v| v == "same-origin");
    if marked && same_site {
        next.run(req).await
    } else {
        api_error(
            StatusCode::FORBIDDEN,
            "csrf",
            "請從後台頁面操作".to_owned(),
            None,
        )
    }
}

/// 後台頁面：不快取、不給別的網站嵌進 iframe、腳本與樣式只准同源（頁面用內嵌的 script／style）。
async fn page() -> Response {
    (
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::X_FRAME_OPTIONS, "DENY"),
            (header::REFERRER_POLICY, "no-referrer"),
            (
                HeaderName::from_static("content-security-policy"),
                "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; \
                 connect-src 'self'; img-src data:; base-uri 'none'; form-action 'none'; \
                 frame-ancestors 'none'",
            ),
        ],
        Html(ADMIN_HTML),
    )
        .into_response()
}

// ---------- 總覽 ----------

#[derive(Serialize)]
struct Overview<'a> {
    server_ms: u64,
    identity: IdentityView,
    /// 桌機主機（controller 所在的機器）。
    host: HostSnapshot,
    pi: PiView,
    controller: ControllerView<'a>,
    engine: &'a EngineStats,
}

#[derive(Serialize)]
struct IdentityView {
    /// `local`（本機）、`owner`（站長）、`nkust`（學校）。
    kind: &'static str,
    /// 登入的 email（本機為 `local`）。只回給驗過身分的本人。
    label: String,
}

fn identity_view(id: &AdminIdentity) -> IdentityView {
    IdentityView {
        kind: match id {
            AdminIdentity::Local => "local",
            AdminIdentity::Owner { .. } => "owner",
            AdminIdentity::Nkust { .. } => "nkust",
        },
        label: id.label().to_owned(),
    }
}

#[derive(Serialize)]
struct PiView {
    /// 有沒有收到 Pi 的數值（感知層是舊版、還沒連上、或在 Windows 上跑模擬器、所有欄位都讀不到，都是 `false`）。
    reporting: bool,
    /// 資料多舊（毫秒，以 controller 收到的時間算）。
    age_ms: Option<u64>,
    /// 超過 30 秒沒更新。
    stale: bool,
    data: Option<PiHealth>,
    throttle: ThrottleView,
}

/// 降頻旗標：這台 Pi 沒有 `get_throttled` 檔時 `available` 是 `false`，畫面要顯示「此裝置不提供」而不是 0。
#[derive(Serialize)]
struct ThrottleView {
    available: bool,
    raw: Option<u32>,
    /// 全部旗標的中文說明，一個旗標一句；全部正常是空陣列。
    flags: Vec<&'static str>,
    any_now: bool,
}

fn pi_view(stats: &EngineStats) -> PiView {
    let throttle = match stats.pi.as_ref().and_then(|p| p.throttled) {
        Some(raw) => {
            let f = ThrottleFlags::decode(raw);
            ThrottleView {
                available: true,
                raw: Some(raw),
                flags: f.describe(),
                any_now: f.any_now(),
            }
        }
        None => ThrottleView {
            available: false,
            raw: None,
            flags: Vec::new(),
            any_now: false,
        },
    };
    PiView {
        // 收到的數值全是缺值（例如在 Windows 上跑模擬器）等於沒有 Pi 的資料
        reporting: stats.pi.as_ref().is_some_and(|p| *p != PiHealth::default()),
        age_ms: stats.pi_age_ms,
        stale: stats.pi_age_ms.is_none_or(|a| a > PI_STALE_AFTER_MS),
        data: stats.pi.clone(),
        throttle,
    }
}

#[derive(Serialize)]
struct LimitsView {
    per_ip_per_minute: u32,
    per_ip_burst: u32,
    cooldown_s: u32,
    outage_s: u32,
    outage_cooldown_s: u32,
}

#[derive(Serialize)]
struct ControllerView<'a> {
    version: &'static str,
    /// 目前的 SSE 連線數。
    sse_clients: u32,
    /// 累計被每 IP 限流擋下的次數。
    rate_limited_total: u64,
    /// 限流表裡目前記著的來源 IP 數（最近有打控制端點、還沒被定期清掉的）。
    tracked_ips: usize,
    /// 實驗資料庫（含 WAL）的位元組數；讀不到為 `None`。
    db_bytes: Option<u64>,
    limits: &'a LimitsView,
}

async fn overview(
    State(st): State<Arc<AdminState>>,
    Extension(identity): Extension<AdminIdentity>,
) -> Response {
    let Some(stats) = st.engine.admin_stats().await else {
        return engine_unavailable();
    };
    let db_bytes = db_size(&st.data_dir).await;
    let out = Overview {
        server_ms: now_ms(),
        identity: identity_view(&identity),
        host: st.host.snapshot(),
        pi: pi_view(&stats),
        controller: ControllerView {
            version: env!("CARGO_PKG_VERSION"),
            sse_clients: st.engine.sse_clients(),
            rate_limited_total: st.limiter.blocked(),
            tracked_ips: st.limiter.tracked_ips(),
            db_bytes,
            limits: &st.limits,
        },
        engine: &stats,
    };
    no_store(Json(out))
}

/// 實驗資料庫檔（含 `-wal`、`-shm`）的總位元組數；主檔不存在回 `None`。
async fn db_size(dir: &std::path::Path) -> Option<u64> {
    let main = tokio::fs::metadata(dir.join(DB_FILE)).await.ok()?.len();
    let mut total = main;
    for suffix in ["-wal", "-shm"] {
        let name = format!("{DB_FILE}{suffix}");
        if let Ok(m) = tokio::fs::metadata(dir.join(name)).await {
            total += m.len();
        }
    }
    Some(total)
}

// ---------- 管理操作 ----------

#[derive(Debug, Deserialize)]
struct LockRequest {
    locked: bool,
}

async fn set_lock(
    State(st): State<Arc<AdminState>>,
    Extension(identity): Extension<AdminIdentity>,
    headers: HeaderMap,
    body: Result<Json<LockRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return bad_body("需要 {\"locked\": true|false}", &e),
    };
    if let Err(r) = st.debounce("lock") {
        return r;
    }
    tracing::info!(
        who = identity_view(&identity).kind,
        locked = req.locked,
        "後台：控制鎖"
    );
    let resp = control_result(
        st.engine
            .control_admin(Control::SetLocked(req.locked))
            .await,
    );
    if resp.status().is_success() {
        let what = if req.locked {
            "鎖定前台控制"
        } else {
            "解鎖前台控制"
        };
        st.audit.action(&identity, &headers, what);
    }
    resp
}

#[derive(Debug, Deserialize)]
struct LabRequest {
    open: bool,
}

/// 開放或關閉路口實驗室頁面（前端依 `LiveState.lab_open` 切換；預設開放，重啟後也是開放）。
async fn set_lab(
    State(st): State<Arc<AdminState>>,
    Extension(identity): Extension<AdminIdentity>,
    headers: HeaderMap,
    body: Result<Json<LabRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return bad_body("需要 {\"open\": true|false}", &e),
    };
    if let Err(r) = st.debounce("lab") {
        return r;
    }
    tracing::info!(
        who = identity_view(&identity).kind,
        open = req.open,
        "後台：路口實驗室"
    );
    let resp = control_result(st.engine.control_admin(Control::SetLabOpen(req.open)).await);
    if resp.status().is_success() {
        let what = if req.open {
            "開放路口實驗室"
        } else {
            "關閉路口實驗室"
        };
        st.audit.action(&identity, &headers, what);
    }
    resp
}

async fn set_timing(
    State(st): State<Arc<AdminState>>,
    Extension(identity): Extension<AdminIdentity>,
    headers: HeaderMap,
    body: Result<Json<TimingSetting>, JsonRejection>,
) -> Response {
    let Json(t) = match body {
        Ok(b) => b,
        Err(e) => {
            return bad_body(
                "需要 fixed_green_s、smart_max_green_s 與 fixed_offset_s",
                &e,
            );
        }
    };
    if let Err(r) = st.debounce("timing") {
        return r;
    }
    tracing::info!(who = identity_view(&identity).kind, "後台：配時設定");
    let resp = control_result(st.engine.control_admin(Control::SetTiming(t)).await);
    if resp.status().is_success() {
        let what = format!(
            "套用配時：固定 {}／智慧最長 {}／相位差 {}",
            t.fixed_green_s, t.smart_max_green_s, t.fixed_offset_s
        );
        st.audit.action(&identity, &headers, what);
    }
    resp
}

/// 模擬感知層斷線（沒有 body）。
async fn sensor_outage(
    State(st): State<Arc<AdminState>>,
    Extension(identity): Extension<AdminIdentity>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = st.debounce("sensor-outage") {
        return r;
    }
    tracing::info!(who = identity_view(&identity).kind, "後台：模擬斷線");
    let resp = control_result(st.engine.control_admin(Control::SensorOutage).await);
    if resp.status().is_success() {
        st.audit.action(&identity, &headers, "模擬感知層斷線");
    }
    resp
}

async fn reset(
    State(st): State<Arc<AdminState>>,
    Extension(identity): Extension<AdminIdentity>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = st.debounce("reset") {
        return r;
    }
    tracing::info!(who = identity_view(&identity).kind, "後台：重置");
    let resp = control_result(st.engine.control_admin(Control::Reset).await);
    if resp.status().is_success() {
        st.audit.action(&identity, &headers, "重置展示");
    }
    resp
}

/// 跑一次對照實驗。同步等它跑完才回應（時長越長越久）；同時只能跑一個（409）。
async fn run_experiment(
    State(st): State<Arc<AdminState>>,
    Extension(identity): Extension<AdminIdentity>,
    headers: HeaderMap,
    body: Result<Json<ExperimentRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => {
            return bad_body(
                "需要 scenario、seed，可選 duration_s、ambulance_every_s、layout",
                &e,
            );
        }
    };
    if let Err(r) = st.debounce("experiment") {
        return r;
    }
    tracing::info!(who = identity_view(&identity).kind, scenario = ?req.scenario, seed = req.seed, "後台：跑對照實驗");
    match st.experiments.run(req).await {
        Ok(summary) => {
            let scenario = match req.scenario {
                Scenario::PeakAsymmetric => "尖峰不對稱",
                Scenario::OffPeakBalanced => "離峰均衡",
                _ => "其他情境",
            };
            let layout = match req.layout {
                Layout::Before => "現況",
                Layout::After => "改善後",
            };
            let what = format!(
                "執行實驗：情境 {scenario}、配置 {layout}、{} 秒、種子 {}",
                req.duration_s, req.seed
            );
            st.audit.action(&identity, &headers, what);
            no_store(Json(summary))
        }
        Err(e) => experiment_error(e),
    }
}

// ---------- 紀錄與登出 ----------

#[derive(Debug, Deserialize)]
struct AuditQuery {
    limit: Option<usize>,
}

/// 最新的登入與操作紀錄（新的在前）。
async fn audit_log(State(st): State<Arc<AdminState>>, Query(q): Query<AuditQuery>) -> Response {
    let limit = q.limit.unwrap_or(LIMIT_DEFAULT);
    let audit = st.audit.clone();
    match tokio::task::spawn_blocking(move || audit.recent(limit)).await {
        Ok(records) => no_store(Json(serde_json::json!({ "records": records }))),
        Err(_) => api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "audit_read",
            "讀取紀錄失敗".to_owned(),
            None,
        ),
    }
}

/// 只記一筆登出。真正的登出（清掉 Access 的 cookie）由頁面接著前往 `/cdn-cgi/access/logout`。
async fn logout(
    State(st): State<Arc<AdminState>>,
    Extension(identity): Extension<AdminIdentity>,
    headers: HeaderMap,
) -> Response {
    st.audit.logout(&identity, &headers);
    no_store(Json(
        serde_json::json!({ "ok": true, "message": "已記錄登出" }),
    ))
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use axum::body::{Body, to_bytes};
    use axum::extract::ConnectInfo;
    use axum::http::HeaderValue;
    use tower::ServiceExt;

    use super::*;
    use crate::admin_auth::AdminAuth as AccessAuth;
    use crate::engine::Engine;
    use crate::experiment::test_support::{TempDir, temp_dir};
    use crate::experiment::{ExperimentService, auth::AdminAuth};

    struct App {
        router: Router,
        _dir: TempDir,
    }

    async fn app() -> App {
        let cfg = Config::default();
        let (engine, handle) = Engine::new(&cfg, "test");
        tokio::spawn(engine.run());
        let dir = temp_dir("admin-audit");
        let experiments = ExperimentService::open(
            dir.to_path_buf(),
            cfg.machine_timing(),
            cfg.sim.sim_config(),
        )
        .await
        .unwrap();
        let router = crate::http::router(
            handle,
            experiments,
            AdminAuth::new(None),
            AccessAuth::new(None),
            HostMetrics::start(),
            &cfg,
        );
        App { router, _dir: dir }
    }

    fn local(method: &str, uri: &str, body: Option<&str>) -> Request {
        let mut b = axum::http::Request::builder()
            .method(method)
            .uri(uri)
            .header(header::HOST, "127.0.0.1:28787")
            .header(CSRF_HEADER, "1");
        if body.is_some() {
            b = b.header(header::CONTENT_TYPE, "application/json");
        }
        let mut r = b
            .body(Body::from(body.unwrap_or_default().to_owned()))
            .unwrap();
        r.extensions_mut().insert(ConnectInfo(
            "127.0.0.1:50000".parse::<SocketAddr>().unwrap(),
        ));
        r
    }

    async fn send(app: &App, r: Request) -> (StatusCode, serde_json::Value) {
        let resp = app.router.clone().oneshot(r).await.unwrap();
        let status = resp.status();
        let bytes = to_bytes(resp.into_body(), 1 << 20).await.unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
        )
    }

    async fn records(app: &App) -> Vec<serde_json::Value> {
        let (s, v) = send(app, local("GET", "/api/admin/audit?limit=200", None)).await;
        assert_eq!(s, StatusCode::OK);
        v["records"].as_array().unwrap().clone()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 紀錄與登出端點_外部無_jwt_是_404() {
        let app = app().await;
        for (method, uri) in [("GET", "/api/admin/audit"), ("POST", "/api/admin/logout")] {
            // 非 loopback
            let mut r = local(method, uri, None);
            r.extensions_mut().insert(ConnectInfo(
                "203.0.113.7:4000".parse::<SocketAddr>().unwrap(),
            ));
            assert_eq!(send(&app, r).await.0, StatusCode::NOT_FOUND, "{uri}");
            // 經 Tunnel 但沒有 JWT
            let mut r = local(method, uri, None);
            r.headers_mut()
                .insert("cf-connecting-ip", HeaderValue::from_static("203.0.113.9"));
            assert_eq!(send(&app, r).await.0, StatusCode::NOT_FOUND, "{uri}");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 本機可讀紀錄_操作與登出都會記() {
        let app = app().await;
        // 本機第一次打後台：記一筆本機存取
        let recs = records(&app).await;
        assert_eq!(recs.len(), 1);
        assert_eq!(recs[0]["kind"], "login");
        assert_eq!(recs[0]["account"], "本機");
        assert_eq!(recs[0]["detail"], "本機存取");

        // 鎖定、解鎖
        let (s, _) = send(
            &app,
            local("POST", "/api/admin/lock", Some(r#"{"locked":true}"#)),
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        // 路口實驗室開關
        let (s, _) = send(
            &app,
            local("POST", "/api/admin/lab", Some(r#"{"open":false}"#)),
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        // 套用配時
        let (s, _) = send(
            &app,
            local(
                "POST",
                "/api/admin/timing",
                Some(r#"{"fixed_green_s":30,"smart_max_green_s":60,"fixed_offset_s":10}"#),
            ),
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        // 同一種操作 2 秒內再來被防連點擋下：不記
        let (s, _) = send(
            &app,
            local("POST", "/api/admin/lock", Some(r#"{"locked":false}"#)),
        )
        .await;
        assert_eq!(s, StatusCode::TOO_MANY_REQUESTS);
        // 沒帶 CSRF 標頭：403，不記
        let mut r = local("POST", "/api/admin/reset", None);
        r.headers_mut().remove(CSRF_HEADER);
        assert_eq!(send(&app, r).await.0, StatusCode::FORBIDDEN);
        let (s, v) = send(&app, local("POST", "/api/admin/logout", None)).await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(v["ok"], true);

        let recs = records(&app).await;
        let texts: Vec<(&str, &str)> = recs
            .iter()
            .map(|r| (r["kind"].as_str().unwrap(), r["detail"].as_str().unwrap()))
            .collect();
        assert_eq!(
            texts,
            [
                ("logout", "登出後台"),
                ("action", "套用配時：固定 30／智慧最長 60／相位差 10"),
                ("action", "關閉路口實驗室"),
                ("action", "鎖定前台控制"),
                ("login", "本機存取"),
            ]
        );
        // limit 與公開端點
        let (_, v) = send(&app, local("GET", "/api/admin/audit?limit=2", None)).await;
        assert_eq!(v["records"].as_array().unwrap().len(), 2);
        for uri in ["/api/state", "/api/health"] {
            let mut r = local("GET", uri, None);
            r.headers_mut().remove(CSRF_HEADER);
            let resp = app.router.clone().oneshot(r).await.unwrap();
            let bytes = to_bytes(resp.into_body(), 1 << 20).await.unwrap();
            let text = String::from_utf8_lossy(&bytes);
            assert!(!text.contains("本機存取") && !text.contains("admin-audit"));
        }
    }
}
