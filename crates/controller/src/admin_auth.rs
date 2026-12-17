//! 後台登入驗證：Cloudflare Access（Google 登入）簽發的 JWT，網站程式再驗一次。
//!
//! 規則（移植自 kbs0830.com 雷達資料頁）：
//!
//! - 讀 `Cf-Access-Jwt-Assertion` 標頭；JWT header 的 `alg` 必須是 `RS256`、要有 `kid`。
//! - 公鑰從 `https://<team>.cloudflareaccess.com/cdn-cgi/access/certs` 抓（JWKS，只收 `kty=RSA`），
//!   快取一小時；遇到不認得的 `kid` 最多每分鐘重抓一次；抓取逾時 5 秒。
//! - 驗：簽章（RSASSA-PKCS1-v1_5 SHA-256）、`iss`、`aud`（字串或陣列）、`exp`、`nbf`（容許 60 秒）、
//!   `email` 必須是站長信箱（不分大小寫）或完整網域 `@nkust.edu.tw`。
//! - 本機請求直接放行（沒有任何 Cloudflare 標頭、連線來源是 loopback、`Host` 是 loopback 位址加埠）。
//! - 三個環境變數沒設齊：外部一律拒絕，本機照常。
//!
//! 驗不過一律回 `None`；[`require_admin`] 把它變成 404，不透露有後台。
//! 時間與 JWKS 來源都可注入，測試不連網。

use std::collections::HashMap;
use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rsa::sha2::Sha256;
use rsa::{BoxedUint, PublicKey};
use serde_json::Value;
use tokio::sync::Mutex;

use crate::audit::{self, Audit};
use crate::config::LocalRole;

/// 允許登入的學校網域（完整比對）。
const NKUST_DOMAIN: &str = "nkust.edu.tw";
/// JWKS 快取時間（秒）。
const JWKS_TTL_SECS: u64 = 3600;
/// 兩次抓取 JWKS 的最短間隔（秒），不管是過期重抓還是遇到不認得的 kid。
const JWKS_MIN_REFETCH_SECS: u64 = 60;
/// 抓 JWKS 的逾時。
const FETCH_TIMEOUT: Duration = Duration::from_secs(5);
/// `nbf` 容許的時鐘誤差（秒）。
const NBF_LEEWAY_SECS: u64 = 60;
/// Cloudflare Access 放在請求上的 JWT 標頭。
pub const JWT_HEADER: &str = "cf-access-jwt-assertion";

/// 通過驗證的身分。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdminIdentity {
    /// 本機請求（沒經過 Cloudflare）。
    Local,
    /// 站長本人。
    Owner { email: String },
    /// `@nkust.edu.tw` 的使用者。
    Nkust { email: String },
}

impl AdminIdentity {
    /// 給畫面與紀錄用的標籤（不含密碼類資訊；email 只有 Access 驗過的那個）。
    pub fn label(&self) -> &str {
        match self {
            Self::Local => "local",
            Self::Owner { email } | Self::Nkust { email } => email,
        }
    }
}

/// 後台驗證設定（三個環境變數）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdminAuthConfig {
    /// Cloudflare Zero Trust 團隊名稱（`<team>.cloudflareaccess.com`）。
    pub team: String,
    /// Access 應用程式的 AUD tag。
    pub aud: String,
    /// 站長 email（不分大小寫）。
    pub admin_email: String,
}

impl AdminAuthConfig {
    /// 從 `CF_ACCESS_TEAM`、`CF_ACCESS_AUD`、`ADMIN_EMAIL` 讀（來源可注入：行程環境變數與 env 檔）；
    /// 任一個沒設或是空的就回 `None`。
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Option<Self> {
        let pick = |k: &str| {
            get(k)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        Some(Self {
            team: pick("CF_ACCESS_TEAM")?,
            aud: pick("CF_ACCESS_AUD")?,
            admin_email: pick("ADMIN_EMAIL")?,
        })
    }

    fn issuer(&self) -> String {
        format!("https://{}.cloudflareaccess.com", self.team)
    }
}

/// JWKS 來源（可注入）。回傳原始 JSON 本文。
pub trait JwksSource: Send + Sync {
    fn fetch(&self) -> Pin<Box<dyn Future<Output = Result<String, String>> + Send + '_>>;
}

/// 真的連到 Cloudflare 抓 JWKS（同步的 ureq 放進 `spawn_blocking`，逾時 5 秒）。
pub struct HttpJwksSource {
    url: String,
}

impl HttpJwksSource {
    pub fn new(team: &str) -> Self {
        Self {
            url: format!("https://{team}.cloudflareaccess.com/cdn-cgi/access/certs"),
        }
    }
}

/// 抓 JWKS 用的 HTTP 客戶端。
///
/// ureq 3 預設的 TLS 是 rustls；我們只開了 `native-tls` 功能，所以一定要明確指定，
/// 否則一連 https 就 panic（2026-12-15 正式站實際發生：後台登入後一律 404）。
///
/// 根憑證也要明確指定用作業系統的（`PlatformVerifier`）。ureq 3 的預設是內附的 Mozilla 清單（`WebPki`），
/// 搭配 native-tls 時會關掉系統內建的根憑證、只認那份清單；Windows 替 Cloudflare 組出來的憑證鏈，
/// 收尾的根不在清單裡，就回「unable to find any user-specified roots in the final cert chain」，
/// JWKS 抓不到，後台登入後一律被拒（2026-12-16 正式站實際發生，底下有要連網的測試可重現）。
fn jwks_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(FETCH_TIMEOUT))
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .into()
}

impl JwksSource for HttpJwksSource {
    fn fetch(&self) -> Pin<Box<dyn Future<Output = Result<String, String>> + Send + '_>> {
        let url = self.url.clone();
        Box::pin(async move {
            let job = tokio::task::spawn_blocking(move || {
                let agent = jwks_agent();
                let mut resp = agent.get(&url).call().map_err(|e| e.to_string())?;
                resp.body_mut()
                    .with_config()
                    .limit(256 * 1024)
                    .read_to_string()
                    .map_err(|e| e.to_string())
            });
            match tokio::time::timeout(FETCH_TIMEOUT + Duration::from_secs(1), job).await {
                Ok(Ok(r)) => r,
                Ok(Err(e)) => Err(e.to_string()),
                Err(_) => Err("抓取 JWKS 逾時".to_string()),
            }
        })
    }
}

#[derive(Default)]
struct JwksState {
    keys: HashMap<String, PublicKey>,
    /// 上次成功抓取的時間（unix 秒）。
    fetched_at: Option<u64>,
    /// 上次嘗試抓取的時間（成功或失敗都算，用來限制頻率）。
    last_attempt: Option<u64>,
}

type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

/// 後台驗證器。放進 axum 的 state（`Arc<AdminAuth>`）。
pub struct AdminAuth {
    config: Option<AdminAuthConfig>,
    source: Arc<dyn JwksSource>,
    clock: Clock,
    jwks: Mutex<JwksState>,
    /// 登入與被拒的紀錄（可選；測試與沒有資料目錄時為 `None`）。
    audit: Option<Arc<Audit>>,
    /// 本機存取被當成什麼身分（只降不升）。
    local_role: LocalRole,
}

/// 驗證 JWT 時順便記下、給紀錄用的資訊（不含 JWT 本身）。
#[derive(Default)]
struct JwtMeta {
    /// JWT 的簽發時間（沒有 `iat` 就用 `exp`），拿來辨識「同一張 JWT」。
    stamp: Option<String>,
    /// 簽章與其他檢查都過、但帳號不在允許名單時，那個帳號。
    not_allowed: Option<String>,
}

impl AdminAuth {
    /// 正式用：真的連 Cloudflare、用系統時間。`config` 為 `None` 時外部一律拒絕。
    pub fn new(config: Option<AdminAuthConfig>) -> Self {
        let source: Arc<dyn JwksSource> = match &config {
            Some(c) => Arc::new(HttpJwksSource::new(&c.team)),
            None => Arc::new(NoSource),
        };
        Self::with_parts(config, source, Arc::new(system_now))
    }

    /// 可注入 JWKS 來源與時鐘（單位：unix 秒）。
    pub fn with_parts(
        config: Option<AdminAuthConfig>,
        source: Arc<dyn JwksSource>,
        clock: Clock,
    ) -> Self {
        Self {
            config,
            source,
            clock,
            jwks: Mutex::new(JwksState::default()),
            audit: None,
            local_role: LocalRole::Owner,
        }
    }

    /// 本機存取當成哪種身分（`admin.local_role`）。
    pub fn with_local_role(mut self, role: LocalRole) -> Self {
        self.local_role = role;
        self
    }

    /// 站長信箱（`ADMIN_EMAIL`）；沒設定驗證時為 `None`。
    pub fn owner_email(&self) -> Option<&str> {
        self.config.as_ref().map(|c| c.admin_email.as_str())
    }

    /// 接上後台紀錄：登入（JWT 第一次被看到）、本機存取、被拒都會寫進去。
    pub fn with_audit(mut self, audit: Arc<Audit>) -> Self {
        self.audit = Some(audit);
        self
    }

    /// 驗證一個請求。通過回身分，否則 `None`。
    /// `peer` 是 TCP 連線的對端位址（`ConnectInfo`）。
    pub async fn authenticate(
        &self,
        headers: &HeaderMap,
        peer: Option<SocketAddr>,
    ) -> Option<AdminIdentity> {
        if is_local_request(headers, peer) && self.local_role != LocalRole::Anonymous {
            if let Some(a) = &self.audit {
                a.local_access();
            }
            return Some(if self.local_role == LocalRole::Operator {
                // 測試用：本機當操作員。帳號不是信箱，不會出現在帳號清單
                AdminIdentity::Nkust {
                    email: "local-operator".to_owned(),
                }
            } else {
                AdminIdentity::Local
            });
        }
        // 沒帶 JWT 的外部請求（掃描器）不記錄，避免被灌爆
        let token = headers.get(JWT_HEADER)?.to_str().ok()?;
        let mut meta = JwtMeta::default();
        let id = match self.config.as_ref() {
            Some(config) => self.verify_jwt(config, token, &mut meta).await,
            None => None,
        };
        if let Some(a) = &self.audit {
            let source = audit::source_of(headers);
            match &id {
                Some(i) => a.login(
                    i.label(),
                    crate::access::Role::label_of(i),
                    meta.stamp.as_deref().unwrap_or("?"),
                    &source,
                ),
                None if self.config.is_none() => a.denied("後台驗證未設定", None, "", &source),
                None => match &meta.not_allowed {
                    Some(email) => a.denied("帳號不在允許名單", Some(email), "", &source),
                    None => a.denied("JWT 驗證失敗", None, "", &source),
                },
            }
        }
        id
    }

    async fn verify_jwt(
        &self,
        config: &AdminAuthConfig,
        token: &str,
        meta: &mut JwtMeta,
    ) -> Option<AdminIdentity> {
        let mut parts = token.split('.');
        let (h, p, s) = (parts.next()?, parts.next()?, parts.next()?);
        if parts.next().is_some() {
            return None;
        }
        let header: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(h).ok()?).ok()?;
        if header.get("alg")?.as_str()? != "RS256" {
            return None;
        }
        let kid = header.get("kid")?.as_str()?;
        let key = self.key_for(kid).await?;

        let sig = URL_SAFE_NO_PAD.decode(s).ok()?;
        let signed = format!("{h}.{p}");
        key.pkcs1v15_verify::<Sha256>(signed.as_bytes(), &sig)
            .ok()?;

        let claims: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(p).ok()?).ok()?;
        let now = (self.clock)();
        if claims.get("iss")?.as_str()? != config.issuer() {
            return None;
        }
        let aud_ok = match claims.get("aud")? {
            Value::String(a) => a == &config.aud,
            Value::Array(list) => list.iter().any(|a| a.as_str() == Some(&config.aud)),
            _ => false,
        };
        if !aud_ok {
            return None;
        }
        let exp = claims.get("exp")?.as_f64()?;
        if exp <= now as f64 {
            return None;
        }
        if let Some(nbf) = claims.get("nbf")
            && nbf.as_f64()? > (now + NBF_LEEWAY_SECS) as f64
        {
            return None;
        }
        meta.stamp = claims
            .get("iat")
            .or_else(|| claims.get("exp"))
            .and_then(Value::as_f64)
            .map(|t| format!("{t:.0}"));
        let email = claims.get("email")?.as_str()?;
        if email.eq_ignore_ascii_case(&config.admin_email) {
            Some(AdminIdentity::Owner {
                email: email.to_string(),
            })
        } else if is_nkust_email(email) {
            Some(AdminIdentity::Nkust {
                email: email.to_string(),
            })
        } else {
            meta.not_allowed = Some(email.to_string());
            None
        }
    }

    /// 取 `kid` 對應的公鑰。快取一小時；不認得的 kid 或過期時重抓，但兩次抓取至少隔一分鐘。
    async fn key_for(&self, kid: &str) -> Option<PublicKey> {
        let mut st = self.jwks.lock().await;
        let now = (self.clock)();
        let stale = st
            .fetched_at
            .is_none_or(|t| now.saturating_sub(t) >= JWKS_TTL_SECS);
        let known = st.keys.contains_key(kid);
        if stale || !known {
            let may_fetch = st
                .last_attempt
                .is_none_or(|t| now.saturating_sub(t) >= JWKS_MIN_REFETCH_SECS);
            if may_fetch {
                st.last_attempt = Some(now);
                match self.source.fetch().await {
                    Ok(body) => match parse_jwks(&body) {
                        Some(keys) => {
                            st.keys = keys;
                            st.fetched_at = Some(now);
                        }
                        None => tracing::warn!("後台驗證：JWKS 格式不對"),
                    },
                    Err(e) => tracing::warn!("後台驗證：抓 JWKS 失敗：{e}"),
                }
            }
        }
        // 抓取失敗時仍沿用舊的快取（金鑰輪替很少，簽章與 aud／exp 照樣驗）。
        st.keys.get(kid).cloned()
    }
}

struct NoSource;

impl JwksSource for NoSource {
    fn fetch(&self) -> Pin<Box<dyn Future<Output = Result<String, String>> + Send + '_>> {
        Box::pin(async { Err("沒有設定 Cloudflare Access".to_string()) })
    }
}

fn system_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// 解 JWKS：只收 `kty=RSA` 且有 `kid`、`n`、`e` 的項目。至少要有一把才算成功。
fn parse_jwks(body: &str) -> Option<HashMap<String, PublicKey>> {
    let v: Value = serde_json::from_str(body).ok()?;
    let mut out = HashMap::new();
    for k in v.get("keys")?.as_array()? {
        if k.get("kty").and_then(Value::as_str) != Some("RSA") {
            continue;
        }
        let (Some(kid), Some(n), Some(e)) = (
            k.get("kid").and_then(Value::as_str),
            k.get("n").and_then(Value::as_str),
            k.get("e").and_then(Value::as_str),
        ) else {
            continue;
        };
        let (Ok(n), Ok(e)) = (URL_SAFE_NO_PAD.decode(n), URL_SAFE_NO_PAD.decode(e)) else {
            continue;
        };
        let (Ok(n), Ok(e)) = (
            BoxedUint::from_be_slice(&n, (n.len() * 8) as u32),
            BoxedUint::from_be_slice(&e, (e.len() * 8).max(64) as u32),
        ) else {
            continue;
        };
        if let Ok(key) = PublicKey::new(n, e) {
            out.insert(kid.to_string(), key);
        }
    }
    (!out.is_empty()).then_some(out)
}

/// `email` 是不是完整的 `@nkust.edu.tw`。
/// 小寫、去頭尾空白後用 `@` 切，必須剛好兩段、前段非空且不含空白、後段等於網域。
pub fn is_nkust_email(email: &str) -> bool {
    let e = email.trim().to_lowercase();
    let mut it = e.split('@');
    let (Some(local), Some(domain), None) = (it.next(), it.next(), it.next()) else {
        return false;
    };
    !local.is_empty() && !local.chars().any(char::is_whitespace) && domain == NKUST_DOMAIN
}

/// 是不是本機請求：沒有 `cf-connecting-ip`、也沒有 `cf-ipcountry`，連線來源是 loopback，
/// 且 `Host` 是 `127.0.0.1:<埠>`、`localhost:<埠>`、`[::1]:<埠>` 之一（防 DNS rebinding）。
pub fn is_local_request(headers: &HeaderMap, peer: Option<SocketAddr>) -> bool {
    if headers.contains_key("cf-connecting-ip") || headers.contains_key("cf-ipcountry") {
        return false;
    }
    if !peer.is_some_and(|p| p.ip().is_loopback()) {
        return false;
    }
    let Some(host) = headers.get(header::HOST).and_then(|h| h.to_str().ok()) else {
        return false;
    };
    let host = host.trim().to_ascii_lowercase();
    ["127.0.0.1:", "localhost:", "[::1]:"].iter().any(|prefix| {
        host.strip_prefix(prefix)
            .is_some_and(|port| !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()))
    })
}

/// 前台控制端點（`/api/control/*`）的登入檢查：只有本機存取放行（開發、測試站、離線備援都靠它），
/// 外部請求（含經 Tunnel 的）一律 401 `login_required`。本機是否算數沿用 [`is_local_request`]；
/// `admin.local_role = anonymous` 時本機也當成沒登入。
pub async fn require_local_or_login(
    State(role): State<LocalRole>,
    req: Request,
    next: Next,
) -> Response {
    let peer = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0);
    if role != LocalRole::Anonymous && is_local_request(req.headers(), peer) {
        next.run(req).await
    } else {
        crate::http::api_error(
            StatusCode::UNAUTHORIZED,
            "login_required",
            "請先登入（限高科大帳號）".to_owned(),
            None,
        )
    }
}

/// axum middleware：驗不過回 404（不透露有後台），通過就把 [`AdminIdentity`] 放進 request extensions。
///
/// 用法：
/// `router.route_layer(middleware::from_fn_with_state(auth, require_admin))`，
/// 且伺服器要用 `into_make_service_with_connect_info::<SocketAddr>()`，否則拿不到對端位址，本機請求就不會放行。
pub async fn require_admin(
    State(auth): State<Arc<AdminAuth>>,
    mut req: Request,
    next: Next,
) -> Response {
    let peer = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0);
    match auth.authenticate(req.headers(), peer).await {
        Some(id) => {
            req.extensions_mut().insert(id);
            next.run(req).await
        }
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex as StdMutex;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU64, Ordering};

    use axum::http::HeaderValue;
    use rand_chacha::ChaCha20Rng;
    use rand_core::SeedableRng;
    use rsa::PrivateKey;
    use rsa::traits::PublicKeyParts;
    use serde_json::json;

    use super::*;

    const TEAM: &str = "testteam";
    const AUD: &str = "aud-tag-123";
    const OWNER: &str = "Owner@Example.com";
    const NOW: u64 = 1_800_000_000;

    fn key(seed: u8) -> &'static PrivateKey {
        static KEYS: OnceLock<Vec<PrivateKey>> = OnceLock::new();
        &KEYS.get_or_init(|| {
            (0u8..2)
                .map(|i| {
                    let mut rng = ChaCha20Rng::from_seed([i + 1; 32]);
                    PrivateKey::new(&mut rng, 1024).expect("產生測試金鑰")
                })
                .collect()
        })[usize::from(seed)]
    }

    fn jwk(kid: &str, k: &PrivateKey) -> Value {
        let public = k.to_public_key();
        json!({
            "kty": "RSA", "kid": kid, "alg": "RS256", "use": "sig",
            "n": URL_SAFE_NO_PAD.encode(public.n().to_be_bytes()),
            "e": URL_SAFE_NO_PAD.encode(public.e().to_be_bytes()),
        })
    }

    fn sign(k: &PrivateKey, header: &Value, claims: &Value) -> String {
        let h = URL_SAFE_NO_PAD.encode(header.to_string());
        let p = URL_SAFE_NO_PAD.encode(claims.to_string());
        let msg = format!("{h}.{p}");
        let sig = k.pkcs1v15_sign::<Sha256>(msg.as_bytes()).expect("簽章");
        format!("{msg}.{}", URL_SAFE_NO_PAD.encode(sig))
    }

    fn good_claims(email: &str) -> Value {
        json!({
            "iss": format!("https://{TEAM}.cloudflareaccess.com"),
            "aud": [AUD],
            "exp": NOW + 600,
            "nbf": NOW - 10,
            "email": email,
        })
    }

    fn rs256(kid: &str) -> Value {
        json!({"alg": "RS256", "kid": kid, "typ": "JWT"})
    }

    /// 假的 JWKS 來源：可換內容、數呼叫次數。
    struct FakeSource {
        body: StdMutex<String>,
        calls: AtomicU64,
    }

    impl FakeSource {
        fn new(keys: &[(&str, &PrivateKey)]) -> Arc<Self> {
            let s = Arc::new(Self {
                body: StdMutex::new(String::new()),
                calls: AtomicU64::new(0),
            });
            s.set(keys);
            s
        }
        fn set(&self, keys: &[(&str, &PrivateKey)]) {
            let list: Vec<Value> = keys.iter().map(|(kid, k)| jwk(kid, k)).collect();
            *self.body.lock().unwrap() = json!({ "keys": list }).to_string();
        }
        fn calls(&self) -> u64 {
            self.calls.load(Ordering::SeqCst)
        }
    }

    impl JwksSource for FakeSource {
        fn fetch(&self) -> Pin<Box<dyn Future<Output = Result<String, String>> + Send + '_>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let body = self.body.lock().unwrap().clone();
            Box::pin(async move { Ok(body) })
        }
    }

    fn setup(src: &Arc<FakeSource>) -> (AdminAuth, Arc<AtomicU64>) {
        let now = Arc::new(AtomicU64::new(NOW));
        let n = now.clone();
        let cfg = AdminAuthConfig {
            team: TEAM.into(),
            aud: AUD.into(),
            admin_email: OWNER.into(),
        };
        let auth = AdminAuth::with_parts(
            Some(cfg),
            src.clone(),
            Arc::new(move || n.load(Ordering::SeqCst)),
        );
        (auth, now)
    }

    fn ext_headers(token: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(
            JWT_HEADER,
            HeaderValue::from_bytes(token.as_bytes()).unwrap(),
        );
        h.insert("cf-connecting-ip", HeaderValue::from_static("203.0.113.9"));
        h.insert(
            header::HOST,
            HeaderValue::from_static("traffic.kbs0830.com"),
        );
        h
    }

    async fn check(auth: &AdminAuth, token: &str) -> Option<AdminIdentity> {
        auth.authenticate(&ext_headers(token), Some("10.0.0.1:5555".parse().unwrap()))
            .await
    }

    #[tokio::test]
    async fn valid_nkust_and_owner() {
        let k = key(0);
        let src = FakeSource::new(&[("k1", k)]);
        let (auth, _) = setup(&src);
        let t = sign(k, &rs256("k1"), &good_claims("Student@NKUST.edu.tw"));
        assert_eq!(
            check(&auth, &t).await,
            Some(AdminIdentity::Nkust {
                email: "Student@NKUST.edu.tw".into()
            })
        );
        let t = sign(k, &rs256("k1"), &good_claims("owner@example.COM"));
        assert!(matches!(
            check(&auth, &t).await,
            Some(AdminIdentity::Owner { .. })
        ));
        // aud 為單一字串也可以
        let mut c = good_claims("a@nkust.edu.tw");
        c["aud"] = json!(AUD);
        assert!(check(&auth, &sign(k, &rs256("k1"), &c)).await.is_some());
        // 沒有 nbf 也可以
        let mut c = good_claims("a@nkust.edu.tw");
        c.as_object_mut().unwrap().remove("nbf");
        assert!(check(&auth, &sign(k, &rs256("k1"), &c)).await.is_some());
        // 同一把金鑰只抓一次
        assert_eq!(src.calls(), 1);
    }

    #[tokio::test]
    async fn other_domains_rejected() {
        let k = key(0);
        let src = FakeSource::new(&[("k1", k)]);
        let (auth, _) = setup(&src);
        for email in [
            "someone@gmail.com",
            "x@evil-nkust.edu.tw",
            "x@nkust.edu.tw.evil.com",
            "a@b@nkust.edu.tw",
            "@nkust.edu.tw",
            "x@sub.nkust.edu.tw",
            "nkust.edu.tw",
        ] {
            let t = sign(k, &rs256("k1"), &good_claims(email));
            assert_eq!(check(&auth, &t).await, None, "{email} 不該通過");
        }
        // email 不是字串
        let mut c = good_claims("a@nkust.edu.tw");
        c["email"] = json!(42);
        assert_eq!(check(&auth, &sign(k, &rs256("k1"), &c)).await, None);
        // 沒有 email
        c.as_object_mut().unwrap().remove("email");
        assert_eq!(check(&auth, &sign(k, &rs256("k1"), &c)).await, None);
    }

    #[test]
    fn nkust_email_rules() {
        assert!(is_nkust_email("a@nkust.edu.tw"));
        assert!(is_nkust_email("  A@NKUST.EDU.TW "));
        assert!(!is_nkust_email("x@evil-nkust.edu.tw"));
        assert!(!is_nkust_email("x@nkust.edu.tw.evil.com"));
        assert!(!is_nkust_email("a@b@nkust.edu.tw"));
        assert!(!is_nkust_email("a b@nkust.edu.tw"));
        assert!(!is_nkust_email("@nkust.edu.tw"));
        assert!(!is_nkust_email(""));
    }

    #[tokio::test]
    async fn bad_claims_rejected() {
        let k = key(0);
        let src = FakeSource::new(&[("k1", k)]);
        let (auth, _) = setup(&src);
        let ok = || good_claims("a@nkust.edu.tw");
        let mut c = ok();
        c["aud"] = json!(["other"]);
        assert_eq!(check(&auth, &sign(k, &rs256("k1"), &c)).await, None, "aud");
        let mut c = ok();
        c["iss"] = json!("https://evil.cloudflareaccess.com");
        assert_eq!(check(&auth, &sign(k, &rs256("k1"), &c)).await, None, "iss");
        let mut c = ok();
        c["exp"] = json!(NOW - 1);
        assert_eq!(check(&auth, &sign(k, &rs256("k1"), &c)).await, None, "exp");
        let mut c = ok();
        c.as_object_mut().unwrap().remove("exp");
        assert_eq!(
            check(&auth, &sign(k, &rs256("k1"), &c)).await,
            None,
            "無 exp"
        );
        // nbf：未來 61 秒不行，未來 60 秒可以（容許 60 秒誤差）
        let mut c = ok();
        c["nbf"] = json!(NOW + 61);
        assert_eq!(check(&auth, &sign(k, &rs256("k1"), &c)).await, None, "nbf");
        let mut c = ok();
        c["nbf"] = json!(NOW + 60);
        assert!(check(&auth, &sign(k, &rs256("k1"), &c)).await.is_some());
    }

    #[tokio::test]
    async fn bad_token_shapes_rejected() {
        let k = key(0);
        let src = FakeSource::new(&[("k1", k)]);
        let (auth, _) = setup(&src);
        let c = good_claims("a@nkust.edu.tw");
        // alg 非 RS256（含 none）
        for alg in ["HS256", "none", "RS384"] {
            let t = sign(k, &json!({"alg": alg, "kid": "k1"}), &c);
            assert_eq!(check(&auth, &t).await, None, "alg {alg}");
        }
        // 沒有 kid
        assert_eq!(
            check(&auth, &sign(k, &json!({"alg": "RS256"}), &c)).await,
            None
        );
        // 簽章是別把金鑰簽的
        assert_eq!(check(&auth, &sign(key(1), &rs256("k1"), &c)).await, None);
        // 竄改 payload
        let t = sign(k, &rs256("k1"), &c);
        let mut parts: Vec<&str> = t.split('.').collect();
        let forged = URL_SAFE_NO_PAD.encode(good_claims("evil@nkust.edu.tw").to_string());
        parts[1] = &forged;
        assert_eq!(check(&auth, &parts.join(".")).await, None);
        // 垃圾
        for junk in ["", "a.b", "a.b.c", "a.b.c.d", "...", "💥"] {
            assert_eq!(check(&auth, junk).await, None, "{junk:?}");
        }
        // 沒帶標頭
        let mut h = ext_headers("x");
        h.remove(JWT_HEADER);
        assert_eq!(
            auth.authenticate(&h, Some("10.0.0.1:1".parse().unwrap()))
                .await,
            None
        );
    }

    #[tokio::test]
    async fn unknown_kid_refetches_at_most_once_a_minute() {
        let (k0, k1) = (key(0), key(1));
        let src = FakeSource::new(&[("k1", k0)]);
        let (auth, now) = setup(&src);
        let c = good_claims("a@nkust.edu.tw");
        assert!(check(&auth, &sign(k0, &rs256("k1"), &c)).await.is_some());
        assert_eq!(src.calls(), 1);

        // 金鑰輪替：新 kid 還沒出現在來源 → 冷卻中不重抓
        let t2 = sign(k1, &rs256("k2"), &c);
        now.store(NOW + 10, Ordering::SeqCst);
        src.set(&[("k1", k0), ("k2", k1)]);
        assert_eq!(check(&auth, &t2).await, None, "距上次抓取不到一分鐘");
        assert_eq!(src.calls(), 1);
        // 反覆送不認得的 kid 也不會多抓
        for _ in 0..5 {
            check(&auth, &t2).await;
        }
        assert_eq!(src.calls(), 1);

        // 滿一分鐘：重抓一次，這次認得了
        now.store(NOW + 61, Ordering::SeqCst);
        let mut c2 = c.clone();
        c2["exp"] = json!(NOW + 600);
        assert!(check(&auth, &sign(k1, &rs256("k2"), &c2)).await.is_some());
        assert_eq!(src.calls(), 2);

        // 真的不存在的 kid：又一個一分鐘內只抓一次
        let bad = sign(k0, &rs256("nope"), &c);
        now.store(NOW + 200, Ordering::SeqCst);
        assert_eq!(check(&auth, &bad).await, None);
        assert_eq!(check(&auth, &bad).await, None);
        assert_eq!(src.calls(), 3);
    }

    #[tokio::test]
    async fn cache_expires_after_an_hour() {
        let k = key(0);
        let src = FakeSource::new(&[("k1", k)]);
        let (auth, now) = setup(&src);
        let mut c = good_claims("a@nkust.edu.tw");
        c["exp"] = json!(NOW + 10_000);
        let t = sign(k, &rs256("k1"), &c);
        assert!(check(&auth, &t).await.is_some());
        now.store(NOW + 3599, Ordering::SeqCst);
        assert!(check(&auth, &t).await.is_some());
        assert_eq!(src.calls(), 1, "一小時內用快取");
        now.store(NOW + 3600, Ordering::SeqCst);
        assert!(check(&auth, &t).await.is_some());
        assert_eq!(src.calls(), 2, "滿一小時重抓");
    }

    #[tokio::test]
    async fn 登入紀錄_同一張_jwt_只記一次_被拒與沒帶_jwt_的處理() {
        use crate::experiment::test_support::temp_dir;
        let k = key(0);
        let src = FakeSource::new(&[("k1", k)]);
        let (auth, _) = setup(&src);
        let dir = temp_dir("auth-audit");
        let audit = Arc::new(Audit::open(&dir));
        let auth = auth.with_audit(audit.clone());

        let mut c = good_claims("someone@nkust.edu.tw");
        c["iat"] = json!(NOW - 5);
        let t1 = sign(k, &rs256("k1"), &c);
        assert!(check(&auth, &t1).await.is_some());
        assert!(check(&auth, &t1).await.is_some());
        // 另一張（簽發時間不同）算再登入一次
        c["iat"] = json!(NOW - 4);
        assert!(check(&auth, &sign(k, &rs256("k1"), &c)).await.is_some());
        let recs = audit.recent(50);
        assert_eq!(recs.len(), 2);
        assert!(recs.iter().all(|r| r.kind == audit::Kind::Login));
        assert_eq!(recs[0].source, "203.0.x.x");

        // 帳號不在名單、驗不過：記被拒，內容不含 JWT
        let bad = sign(k, &rs256("k1"), &good_claims("stranger@example.org"));
        assert!(check(&auth, &bad).await.is_none());
        assert!(check(&auth, "a.b.c").await.is_none());
        let recs = audit.recent(50);
        assert_eq!(recs.len(), 4);
        assert_eq!(recs[1].detail, "帳號不在允許名單");
        assert_eq!(recs[0].detail, "JWT 驗證失敗");
        let raw = std::fs::read_to_string(dir.join(audit::FILE_NAME)).unwrap();
        assert!(!raw.contains(&bad) && !raw.contains("203.0.113.9"));

        // 外部沒帶 JWT：不記
        let mut h = ext_headers("x");
        h.remove(JWT_HEADER);
        assert!(
            auth.authenticate(&h, Some("203.0.113.7:1".parse().unwrap()))
                .await
                .is_none()
        );
        assert_eq!(audit.recent(50).len(), 4);
    }

    #[tokio::test]
    async fn jwks_only_accepts_rsa() {
        let k = key(0);
        let mut ec = jwk("k1", k);
        ec["kty"] = json!("EC");
        let body = json!({"keys": [ec]}).to_string();
        assert!(parse_jwks(&body).is_none());
        assert!(parse_jwks("not json").is_none());
        assert!(parse_jwks(&json!({"keys": [jwk("a", k)]}).to_string()).is_some());
    }

    #[tokio::test]
    async fn missing_config_rejects_external_but_allows_local() {
        let auth = AdminAuth::new(None);
        assert_eq!(check(&auth, "a.b.c").await, None);
        assert_eq!(local_headers_auth(&auth).await, Some(AdminIdentity::Local));
    }

    async fn local_headers_auth(auth: &AdminAuth) -> Option<AdminIdentity> {
        let mut h = HeaderMap::new();
        h.insert(header::HOST, HeaderValue::from_static("127.0.0.1:8787"));
        auth.authenticate(&h, Some("127.0.0.1:50000".parse().unwrap()))
            .await
    }

    #[test]
    fn local_request_detection() {
        let lo: Option<SocketAddr> = Some("127.0.0.1:50000".parse().unwrap());
        let lo6: Option<SocketAddr> = Some("[::1]:50000".parse().unwrap());
        let with_host = |host: &str| {
            let mut h = HeaderMap::new();
            h.insert(header::HOST, HeaderValue::from_str(host).unwrap());
            h
        };
        for host in [
            "127.0.0.1:8787",
            "localhost:8787",
            "[::1]:8787",
            "LOCALHOST:1",
        ] {
            assert!(is_local_request(&with_host(host), lo), "{host}");
        }
        assert!(is_local_request(&with_host("[::1]:8787"), lo6));
        // Host 不對（DNS rebinding）或缺埠
        for host in [
            "evil.com",
            "evil.com:8787",
            "127.0.0.1",
            "localhost",
            "127.0.0.1:",
            "127.0.0.1:80x",
            "localhost.evil.com:8787",
            "traffic.kbs0830.com",
        ] {
            assert!(!is_local_request(&with_host(host), lo), "{host}");
        }
        // 沒有 Host
        assert!(!is_local_request(&HeaderMap::new(), lo));
        // 帶 Cloudflare 標頭
        for name in ["cf-connecting-ip", "cf-ipcountry"] {
            let mut h = with_host("127.0.0.1:8787");
            h.insert(name, HeaderValue::from_static("TW"));
            assert!(!is_local_request(&h, lo), "{name}");
        }
        // 非 loopback 或沒有連線資訊
        let lan: Option<SocketAddr> = Some("192.168.1.5:50000".parse().unwrap());
        assert!(!is_local_request(&with_host("127.0.0.1:8787"), lan));
        assert!(!is_local_request(&with_host("127.0.0.1:8787"), None));
    }

    #[test]
    fn config_needs_all_three() {
        let full = |k: &str| {
            Some(match k {
                "CF_ACCESS_TEAM" => "t".to_string(),
                "CF_ACCESS_AUD" => " a ".to_string(),
                "ADMIN_EMAIL" => "o@x.com".to_string(),
                _ => return None,
            })
        };
        let c = AdminAuthConfig::from_lookup(full).unwrap();
        assert_eq!(c.aud, "a");
        assert!(
            AdminAuthConfig::from_lookup(|k| (k != "ADMIN_EMAIL").then(|| "x".into())).is_none()
        );
        assert!(
            AdminAuthConfig::from_lookup(|k| if k == "CF_ACCESS_AUD" {
                Some("  ".into())
            } else {
                Some("x".into())
            })
            .is_none()
        );
        assert!(AdminAuthConfig::from_lookup(|_| None).is_none());
    }

    #[tokio::test]
    async fn middleware_returns_404_without_login() {
        use axum::Router;
        use axum::body::Body;
        use axum::middleware;
        use axum::routing::get;
        use tower::ServiceExt;

        let auth = Arc::new(AdminAuth::new(None));
        let app = Router::new()
            .route("/admin", get(|| async { "ok" }))
            .route_layer(middleware::from_fn_with_state(auth, require_admin));
        let req = |peer: Option<SocketAddr>| {
            let mut r = axum::http::Request::builder()
                .uri("/admin")
                .header(header::HOST, "127.0.0.1:8787")
                .body(Body::empty())
                .unwrap();
            if let Some(p) = peer {
                r.extensions_mut().insert(ConnectInfo(p));
            }
            r
        };
        let r = app.clone().oneshot(req(None)).await.unwrap();
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
        let r = app
            .clone()
            .oneshot(req(Some("127.0.0.1:1234".parse().unwrap())))
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
    }

    #[test]
    fn jwks_客戶端連_https_不會因為_tls_設定而_panic() {
        // 連一個沒人聽的本機埠：應該是普通的連線錯誤，不能是「provider 沒啟用」的 panic。
        let err = jwks_agent()
            .get("https://127.0.0.1:1/cdn-cgi/access/certs")
            .call()
            .expect_err("沒人聽的埠應該連不上");
        let msg = err.to_string();
        assert!(!msg.contains("provider"), "TLS 設定有誤：{msg}");
    }

    /// 要連網，平常不跑：`cargo test -p signalforge-controller cloudflare_access -- --ignored`。
    ///
    /// 2026-12-16 正式站：根憑證沒指定時 ureq 用內附的 Mozilla 清單，Windows 的 schannel 回
    /// 「unable to find any user-specified roots in the final cert chain」，JWKS 抓不到，後台登入後一律被拒。
    /// 這裡連一個不存在的團隊網域，只看 TLS 過不過；HTTP 狀態碼（例如 404）不算失敗。
    #[test]
    #[ignore = "要連網"]
    fn jwks_客戶端連得上_cloudflare_access() {
        let res = jwks_agent()
            .get("https://example.cloudflareaccess.com/cdn-cgi/access/certs")
            .call();
        match res {
            Ok(_) | Err(ureq::Error::StatusCode(_)) => {}
            Err(e) => panic!("TLS 或連線失敗：{e}"),
        }
    }
}
