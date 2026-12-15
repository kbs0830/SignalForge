//! DTLS 1.3 傳輸（裝置段）。
//!
//! 底層用純 Rust 的 `dimpl`（Sans-IO 狀態機），這裡負責把它接到 Tokio 的 `UdpSocket`，並強制三件事：
//!
//! 1. **只走 DTLS 1.3**：用 `Dtls::new_13`，並把 DTLS 1.2 的 cipher suite 清空；握手完成時再檢查一次協商出的版本。
//! 2. **雙向憑證驗證＋SHA-256 指紋釘選**：dimpl 只用對端憑證驗證握手簽章，不做 PKI 驗證，
//!    所以對端憑證的 SHA-256 必須在這裡自己比對（見 [`Session`] 的 `PeerCert` 處理）。
//!    server 一律要求 client 出示憑證；指紋不符或沒收到憑證，握手視為失敗，應用資料不會送到上層。
//! 3. **不留明文路徑**：沒有任何 API 可以送出未加密資料。
//!
//! 對外以「整個 datagram」為單位收送，一筆 [`DtlsClient::send`] 對應一筆 [`DtlsServer::recv`]。

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use dimpl::{Dtls, DtlsCertificate, Output};
use p256::ecdsa::SigningKey;
use p256::elliptic_curve::Generate;
use p256::pkcs8::{DecodePrivateKey, EncodePrivateKey, EncodePublicKey};
use sha2::{Digest, Sha256};
use tokio::net::UdpSocket;
use tokio::sync::{broadcast, mpsc, oneshot};
use tracing::{debug, info, trace, warn};
use x509_cert::builder::{Builder, CertificateBuilder, profile::BuilderProfile};
use x509_cert::der::Encode;
use x509_cert::name::Name;
use x509_cert::serial_number::SerialNumber;
use x509_cert::spki::SubjectPublicKeyInfoOwned;
use x509_cert::time::Validity;

pub use dimpl::ProtocolVersion;

/// 憑證 SHA-256 指紋（32 位元組）。
pub type Fingerprint = [u8; 32];

/// 環境變數名稱：自己的憑證（DER 的 base64）。
pub const ENV_CERT: &str = "SF_DTLS_CERT_B64";
/// 環境變數名稱：自己的私鑰（PKCS#8 DER 的 base64）。
pub const ENV_KEY: &str = "SF_DTLS_KEY_B64";
/// 環境變數名稱：對端憑證的 SHA-256 指紋（64 個十六進位字元）。
pub const ENV_PEER_SHA256: &str = "SF_DTLS_PEER_SHA256";

/// 單筆應用資料的上限（位元組）。
///
/// dimpl 預設 MTU 為 1150，扣掉 DTLS 1.3 密文紀錄的標頭、內層 content type 與 16 位元組驗證標籤後，
/// 保守取 1100；超過直接回錯，不分片（CoAP 訊息本來就要小於 MTU）。
pub const MAX_PAYLOAD: usize = 1100;

/// 同時進行中、**已通過 cookie** 的新握手上限。
///
/// 通過 cookie 表示對端真的收得到我們送去的 HelloRetryRequest（來源位址不是偽造的），
/// 這個池子只給這種握手用。滿了就踢人，不拒絕新來的：優先踢「占最多名額的 IP」裡最舊的一個，
/// 名額數相同時踢全域最舊的（見 [`DtlsServer`] 的說明）。
/// 每個 IP 另有 [`MAX_VERIFIED_PER_IP`] 的上限，所以單一主機占不滿這個池子。
pub const MAX_PENDING_HANDSHAKES: usize = 64;

/// 同一個來源 IP 同時存在的、**已通過 cookie** 的新握手上限。
///
/// 一台收得到回覆的真實主機可以換很多來源埠，各自通過 cookie 卻不完成握手，把別的 IP 正在進行的握手擠出去。
/// 感知層一個位址同時最多一到兩個握手（重連時新舊各一個），取 4 留一倍多的餘裕；
/// 超過時踢掉該 IP 自己最舊的那個，不動別的 IP。
pub const MAX_VERIFIED_PER_IP: usize = 4;

/// 同時存在、**尚未通過 cookie** 的新握手上限（全域）。
///
/// 偽造來源位址的 ClientHello 只會停在這個池子裡，不占 [`MAX_PENDING_HANDSHAKES`] 的名額。
/// 合法 client 的第二個 ClientHello（帶 cookie）一個往返內就會到，所以即使洪水把池子填滿，
/// 「踢掉最舊的」也不會讓合法 client 被擋在門外。每個會話都是一個完整的 dimpl 狀態機，所以數量必須設上限。
pub const MAX_UNVERIFIED_HANDSHAKES: usize = 128;

/// 同一個來源 IP 同時存在的尚未通過 cookie 的新握手上限。
///
/// 超過時踢掉該 IP 最舊的那個。作用是讓「單一主機換來源埠狂送」只能擠掉自己的會話，
/// 不會把全域池子洗光；對偽造任意 IP 的攻擊者沒有幫助（那一類靠全域上限與短逾時）。
pub const MAX_UNVERIFIED_PER_IP: usize = 8;

/// 尚未通過 cookie 的新握手存活時間。
///
/// 正常握手只要一個往返就會帶著 cookie 回來；5 秒涵蓋 HelloRetryRequest 掉一兩次包後靠重傳補回來的情況
/// （server 重傳間隔從 1 秒起倍增），又短到偽造來源的垃圾會話很快就被清掉。
/// 逾時後若 client 才帶著舊 cookie 回來，cookie 對不上會被拒絕，client 重連即可。
pub const UNVERIFIED_TTL: Duration = Duration::from_secs(5);

/// 傳輸層錯誤。訊息裡不會出現金鑰、憑證或環境變數的值。
#[derive(Debug, thiserror::Error)]
pub enum LinkError {
    /// 必要的環境變數沒有設定。
    #[error("環境變數 {0} 未設定")]
    MissingVar(&'static str),
    /// 環境變數有設定，但格式不對。
    #[error("環境變數 {name} 格式不正確：{reason}")]
    InvalidVar {
        /// 變數名稱。
        name: &'static str,
        /// 哪裡不對（固定文字，不含變數的值）。
        reason: &'static str,
    },
    /// 讀不到環境檔。
    #[error("無法讀取環境檔 {path}（{kind}）")]
    EnvFile {
        /// 檔案路徑。
        path: String,
        /// I/O 錯誤種類。
        kind: io::ErrorKind,
    },
    /// 環境檔某一行不是 `KEY=VALUE`。
    #[error("環境檔第 {line} 行格式不正確（需為 KEY=VALUE）")]
    EnvFileSyntax {
        /// 行號（從 1 起算）。
        line: usize,
    },
    /// 產生憑證或私鑰失敗。
    #[error("產生憑證失敗：{0}")]
    Generate(String),
    /// 對端憑證的 SHA-256 與釘選的指紋不同。
    #[error("對端憑證指紋與釘選值不符")]
    PinMismatch,
    /// 握手過程沒有收到對端憑證。
    #[error("握手完成但未收到對端憑證")]
    NoPeerCertificate,
    /// 協商出來的不是 DTLS 1.3（不降級，直接失敗）。
    #[error("協商出的協定版本不是 DTLS 1.3")]
    NotDtls13,
    /// 握手沒有在時限內完成。
    #[error("握手逾時")]
    HandshakeTimeout,
    /// dimpl 回報的錯誤。
    #[error("DTLS 錯誤：{0}")]
    Dtls(String),
    /// Socket I/O 錯誤。
    #[error("I/O 錯誤：{0}")]
    Io(#[from] io::Error),
    /// 連線已關閉（對端 close_notify、本地關閉，或背景工作已結束）。
    #[error("連線已關閉")]
    Closed,
    /// 沒有與該位址建立好的連線。
    #[error("沒有與 {0} 建立好的連線")]
    NoSession(SocketAddr),
    /// 單筆訊息超過 [`MAX_PAYLOAD`]。
    #[error("訊息過長（{len} 位元組，上限 {max}）")]
    TooLarge {
        /// 實際長度。
        len: usize,
        /// 上限。
        max: usize,
    },
}

impl From<dimpl::Error> for LinkError {
    fn from(e: dimpl::Error) -> Self {
        match e {
            // 握手逾時與重傳用盡都歸到同一類，上層只需要知道「對端沒有回應或拒絕了」。
            dimpl::Error::Timeout(_) => LinkError::HandshakeTimeout,
            other => LinkError::Dtls(other.to_string()),
        }
    }
}

// ---------------------------------------------------------------------------
// 身分（憑證＋私鑰）與指紋
// ---------------------------------------------------------------------------

/// 計算憑證 DER 的 SHA-256 指紋。
pub fn fingerprint_of(cert_der: &[u8]) -> Fingerprint {
    Sha256::digest(cert_der).into()
}

/// 指紋轉小寫十六進位字串（64 字元）。
pub fn fingerprint_hex(fp: &Fingerprint) -> String {
    let mut s = String::with_capacity(64);
    for b in fp {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// 解析 64 個十六進位字元（大小寫皆可）為指紋；格式不對回傳 `None`。
pub fn parse_fingerprint_hex(text: &str) -> Option<Fingerprint> {
    let text = text.trim();
    if text.len() != 64 || !text.is_ascii() {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

/// 本機身分：ECDSA P-256 憑證與私鑰（皆為 DER）。
#[derive(Clone)]
pub struct Identity {
    cert_der: Vec<u8>,
    key_der: Vec<u8>,
}

impl fmt::Debug for Identity {
    // 不印出任何金鑰內容，只印指紋。
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Identity")
            .field("fingerprint", &fingerprint_hex(&self.fingerprint()))
            .finish_non_exhaustive()
    }
}

/// 沒有任何擴充欄位的自簽憑證樣板：issuer 與 subject 相同。
struct SelfSignedProfile(Name);

impl BuilderProfile for SelfSignedProfile {
    fn get_issuer(&self, subject: &Name) -> Name {
        subject.clone()
    }

    fn get_subject(&self) -> Name {
        self.0.clone()
    }

    fn build_extensions(
        &self,
        _spk: x509_cert::spki::SubjectPublicKeyInfoRef<'_>,
        _issuer_spk: x509_cert::spki::SubjectPublicKeyInfoRef<'_>,
        _tbs: &x509_cert::certificate::TbsCertificate,
    ) -> x509_cert::builder::Result<Vec<x509_cert::ext::Extension>> {
        Ok(Vec::new())
    }
}

/// 自簽憑證有效期：20 年。dimpl 不檢查有效期，釘選靠指紋；放長只是避免日後誤以為過期。
const CERT_VALIDITY: Duration = Duration::from_secs(20 * 365 * 24 * 3600);

impl Identity {
    /// 產生新的 ECDSA P-256 自簽憑證與私鑰（純 Rust，不需要 C 工具鏈）。
    pub fn generate() -> Result<Self, LinkError> {
        let gen_err =
            |what: &str, e: &dyn fmt::Display| LinkError::Generate(format!("{what}：{e}"));

        let signing_key = SigningKey::generate();
        let key_der = signing_key
            .to_pkcs8_der()
            .map_err(|e| gen_err("編碼私鑰", &e))?
            .as_bytes()
            .to_vec();

        let spki_der = signing_key
            .verifying_key()
            .to_public_key_der()
            .map_err(|e| gen_err("編碼公鑰", &e))?;
        let spki =
            <SubjectPublicKeyInfoOwned as x509_cert::der::Decode>::from_der(spki_der.as_bytes())
                .map_err(|e| gen_err("解析公鑰", &e))?;

        // 序號：16 位元組隨機，最高位元清 0 保持為正數，最低位元設 1 避免全零。
        let mut serial_bytes = <[u8; 16]>::generate();
        serial_bytes[0] &= 0x7F;
        serial_bytes[15] |= 0x01;
        let serial = SerialNumber::new(&serial_bytes).map_err(|e| gen_err("產生序號", &e))?;

        let validity = Validity::from_now(CERT_VALIDITY).map_err(|e| gen_err("設定有效期", &e))?;
        let subject = <Name as std::str::FromStr>::from_str("CN=SignalForge Device,O=SignalForge")
            .map_err(|e| gen_err("設定主體名稱", &e))?;

        let builder = CertificateBuilder::new(SelfSignedProfile(subject), serial, validity, spki)
            .map_err(|e| gen_err("建立憑證", &e))?;
        let cert = builder
            .build::<_, p256::ecdsa::DerSignature>(&signing_key)
            .map_err(|e| gen_err("簽署憑證", &e))?;
        let cert_der = cert.to_der().map_err(|e| gen_err("編碼憑證", &e))?;

        Ok(Self { cert_der, key_der })
    }

    /// 由既有的 DER 建立（會檢查私鑰是 PKCS#8 的 P-256 金鑰、且與憑證內的公鑰相符）。
    pub fn from_der(cert_der: Vec<u8>, key_der: Vec<u8>) -> Result<Self, LinkError> {
        let key = SigningKey::from_pkcs8_der(&key_der).map_err(|_| LinkError::InvalidVar {
            name: ENV_KEY,
            reason: "不是 PKCS#8 格式的 P-256 私鑰",
        })?;
        let cert = <x509_cert::Certificate as x509_cert::der::Decode>::from_der(&cert_der)
            .map_err(|_| LinkError::InvalidVar {
                name: ENV_CERT,
                reason: "不是有效的 X.509 憑證 DER",
            })?;
        let cert_pub = cert
            .tbs_certificate()
            .subject_public_key_info()
            .subject_public_key
            .raw_bytes();
        let key_pub = key.verifying_key().to_sec1_point(false);
        if cert_pub != key_pub.as_bytes() {
            return Err(LinkError::InvalidVar {
                name: ENV_KEY,
                reason: "私鑰與憑證不是同一對",
            });
        }
        Ok(Self { cert_der, key_der })
    }

    /// 憑證 DER。
    pub fn cert_der(&self) -> &[u8] {
        &self.cert_der
    }

    /// 私鑰 DER（PKCS#8）。只給寫入 `secrets/` 用，呼叫端不可印出或記錄。
    pub fn key_der(&self) -> &[u8] {
        &self.key_der
    }

    /// 憑證 DER 的 SHA-256。
    pub fn fingerprint(&self) -> Fingerprint {
        fingerprint_of(&self.cert_der)
    }
}

// ---------------------------------------------------------------------------
// 設定
// ---------------------------------------------------------------------------

/// 握手計時參數。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timing {
    /// 第一次重傳等待時間（之後倍增，含 ±25% 抖動）。
    pub flight_start_rto: Duration,
    /// 每一批握手訊息的最多重傳次數。
    pub flight_retries: usize,
    /// 整個握手的時限。
    pub handshake_timeout: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            flight_start_rto: Duration::from_secs(1),
            flight_retries: 4,
            handshake_timeout: Duration::from_secs(20),
        }
    }
}

/// DTLS 設定：自己的身分、對端憑證指紋、計時參數。
#[derive(Clone)]
pub struct DtlsConfig {
    identity: Identity,
    peer_sha256: Fingerprint,
    timing: Timing,
    /// 覆寫 dimpl 的 AEAD 加密次數上限（到了就自動 KeyUpdate）；`None` 用 dimpl 預設值。
    aead_encryption_limit: Option<u64>,
}

impl fmt::Debug for DtlsConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DtlsConfig")
            .field("identity", &self.identity)
            .field("peer_sha256", &fingerprint_hex(&self.peer_sha256))
            .field("timing", &self.timing)
            .field("aead_encryption_limit", &self.aead_encryption_limit)
            .finish()
    }
}

fn decode_b64_var(name: &'static str, value: &str) -> Result<Vec<u8>, LinkError> {
    BASE64
        .decode(value.trim())
        .map_err(|_| LinkError::InvalidVar {
            name,
            reason: "不是有效的 base64",
        })
}

impl DtlsConfig {
    /// 直接由身分與對端指紋建立（測試與程式內使用）。
    pub fn new(identity: Identity, peer_sha256: Fingerprint) -> Self {
        Self {
            identity,
            peer_sha256,
            timing: Timing::default(),
            aead_encryption_limit: None,
        }
    }

    /// 取代計時參數。
    pub fn with_timing(mut self, timing: Timing) -> Self {
        self.timing = timing;
        self
    }

    /// 調低 AEAD 加密次數上限，讓連線更早自動 KeyUpdate（主要給測試用，正式執行維持 dimpl 預設的 2^23）。
    ///
    /// dimpl 在這一端送出的紀錄數到達上限（再往下抖動至 3/4）時會自己發起 KeyUpdate，
    /// 之後的資料紀錄 epoch 會遞增（3、4、5、6…）。
    pub fn with_aead_encryption_limit(mut self, limit: u64) -> Self {
        self.aead_encryption_limit = Some(limit.max(1));
        self
    }

    /// 本機憑證指紋。
    pub fn local_fingerprint(&self) -> Fingerprint {
        self.identity.fingerprint()
    }

    /// 釘選的對端憑證指紋。
    pub fn peer_fingerprint(&self) -> Fingerprint {
        self.peer_sha256
    }

    /// 由「名稱到值」的查詢函式建立；錯誤訊息只含變數名稱。
    fn from_lookup<F>(get: F) -> Result<Self, LinkError>
    where
        F: Fn(&'static str) -> Option<String>,
    {
        let cert_b64 = get(ENV_CERT).ok_or(LinkError::MissingVar(ENV_CERT))?;
        let key_b64 = get(ENV_KEY).ok_or(LinkError::MissingVar(ENV_KEY))?;
        let peer_hex = get(ENV_PEER_SHA256).ok_or(LinkError::MissingVar(ENV_PEER_SHA256))?;

        let cert_der = decode_b64_var(ENV_CERT, &cert_b64)?;
        let key_der = decode_b64_var(ENV_KEY, &key_b64)?;
        let peer_sha256 = parse_fingerprint_hex(&peer_hex).ok_or(LinkError::InvalidVar {
            name: ENV_PEER_SHA256,
            reason: "需為 64 個十六進位字元",
        })?;
        Ok(Self::new(
            Identity::from_der(cert_der, key_der)?,
            peer_sha256,
        ))
    }

    /// 從環境變數 `SF_DTLS_CERT_B64`、`SF_DTLS_KEY_B64`、`SF_DTLS_PEER_SHA256` 讀取。
    pub fn from_env() -> Result<Self, LinkError> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    /// 從「每行一個 `KEY=VALUE`」的檔案讀取（與 systemd 的 `EnvironmentFile=` 同一種格式）。
    ///
    /// 空行與 `#` 開頭的行會略過；值可以用成對的單引號或雙引號包起來。
    /// 只讀這個檔案，不看行程的環境變數。
    pub fn from_env_file(path: impl AsRef<Path>) -> Result<Self, LinkError> {
        let map = read_env_file(path)?;
        Self::from_lookup(|name| map.get(name).cloned())
    }

    fn build_dimpl(&self) -> Result<Arc<dimpl::Config>, LinkError> {
        let mut builder = dimpl::Config::builder()
            // 不降級：把 DTLS 1.2 的 cipher suite 全部關掉，只剩 DTLS 1.3。
            .dtls12_cipher_suites(&[])
            // server 一律要求 client 憑證（雙向驗證）；對 client 角色沒有影響。
            .require_client_certificate(true)
            // 要求 cookie 往返（DTLS 1.3 的 HelloRetryRequest），擋掉偽造來源位址的放大與耗資源。
            .use_server_cookie(true)
            .flight_start_rto(self.timing.flight_start_rto)
            .flight_retries(self.timing.flight_retries)
            .handshake_timeout(self.timing.handshake_timeout);
        if let Some(limit) = self.aead_encryption_limit {
            builder = builder.aead_encryption_limit(limit);
        }
        Ok(Arc::new(builder.build()?))
    }
}

/// 讀取「每行一個 `KEY=VALUE`」的環境檔，回傳名稱到值的對照表。
///
/// 格式與 [`DtlsConfig::from_env_file`] 相同（systemd `EnvironmentFile=` 的子集）。
/// 給需要從同一個檔案讀其他設定（例如模擬器的 `SF_SIM_*`）的程式沿用；
/// 錯誤只含檔案路徑與行號，不含檔案內容。
pub fn read_env_file(path: impl AsRef<Path>) -> Result<HashMap<String, String>, LinkError> {
    let path = path.as_ref();
    let text = std::fs::read_to_string(path).map_err(|e| LinkError::EnvFile {
        path: path.display().to_string(),
        kind: e.kind(),
    })?;
    parse_env_file(&text)
}

/// 解析 `KEY=VALUE` 檔案內容。錯誤只回報行號，不回報內容。
fn parse_env_file(text: &str) -> Result<HashMap<String, String>, LinkError> {
    let mut map = HashMap::new();
    for (i, raw) in text.lines().enumerate() {
        // 去掉 BOM 與前後空白
        let line = raw.trim_start_matches('\u{feff}').trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line
            .strip_prefix("export ")
            .map(str::trim_start)
            .unwrap_or(line);
        let Some((key, value)) = line.split_once('=') else {
            return Err(LinkError::EnvFileSyntax { line: i + 1 });
        };
        let key = key.trim();
        if key.is_empty() {
            return Err(LinkError::EnvFileSyntax { line: i + 1 });
        }
        let mut value = value.trim();
        for quote in ['"', '\''] {
            if value.len() >= 2 && value.starts_with(quote) && value.ends_with(quote) {
                value = &value[1..value.len() - 1];
                break;
            }
        }
        map.insert(key.to_owned(), value.to_owned());
    }
    Ok(map)
}

// ---------------------------------------------------------------------------
// Sans-IO 會話：包住一個 dimpl::Dtls，負責指紋釘選與「未驗證就不交付資料」
// ---------------------------------------------------------------------------

/// 設定在所有會話之間共用的部分。
struct Shared {
    dimpl: Arc<dimpl::Config>,
    certificate: DtlsCertificate,
    pin: Fingerprint,
}

impl Shared {
    fn new(cfg: &DtlsConfig) -> Result<Arc<Self>, LinkError> {
        Ok(Arc::new(Self {
            dimpl: cfg.build_dimpl()?,
            certificate: DtlsCertificate {
                certificate: cfg.identity.cert_der.clone(),
                private_key: cfg.identity.key_der.clone(),
            },
            pin: cfg.peer_sha256,
        }))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Handshaking,
    Established,
}

/// 一次 [`Session::drain`] 的產出。
#[derive(Default)]
struct Drained {
    /// 要送到對端的 datagram。
    packets: Vec<Vec<u8>>,
    /// 已通過驗證、可以交給上層的應用資料。
    app: Vec<Vec<u8>>,
    /// 這一輪剛完成握手。
    established_now: bool,
    /// 對端送了 close_notify。
    peer_closed: bool,
}

/// 會話編號來源：全程式遞增，所以編號大小就是建立順序（server 用來決定「最舊」）。
static NEXT_SESSION_ID: AtomicU64 = AtomicU64::new(1);

/// 單一連線的狀態機。任何錯誤都是致命的：呼叫端必須丟棄這個會話。
struct Session {
    dtls: Dtls,
    shared: Arc<Shared>,
    /// 會話編號（遞增）。
    id: u64,
    /// 建立時間。
    created: Instant,
    /// 只對 server 端有意義：這個會話是否已通過 cookie（對端確實收得到我們送出的 HelloRetryRequest）。
    ///
    /// 判斷依據是 dimpl 輸出的封包：dimpl 的 DTLS 1.3 server 在 `use_server_cookie(true)` 時，
    /// 第一個沒有 cookie 的 ClientHello 只會回 HelloRetryRequest（ServerHello 的 random 是 RFC 8446 §4.1.3 的固定值）；
    /// 只有 ClientHello 帶著正確 cookie（HMAC，密鑰是這個會話自己的隨機值）才會往下送出真正的 ServerHello
    /// （dimpl `dtls13/server.rs` 的 `await_client_hello`）。所以「送出了 random 不是固定值的 ServerHello」
    /// 等價於「cookie 驗證通過」，而且攻擊者無法偽造 server 的輸出。client 端會話不用這個欄位，固定為 `true`。
    cookie_verified: bool,
    phase: Phase,
    peer_fp: Option<Fingerprint>,
    /// 握手完成時 dimpl 回報的協商版本（只會是 DTLS 1.3，否則握手已失敗）。
    version: Option<ProtocolVersion>,
    /// dimpl 要求的下一個喚醒時間。
    next_timeout: Option<Instant>,
    buf: Vec<u8>,
}

impl Session {
    fn new(shared: &Arc<Shared>, client: bool, now: Instant) -> Self {
        let mut dtls = Dtls::new_13(shared.dimpl.clone(), shared.certificate.clone(), now);
        if client {
            dtls.set_active(true);
        }
        Self {
            dtls,
            shared: shared.clone(),
            id: NEXT_SESSION_ID.fetch_add(1, Ordering::Relaxed),
            created: now,
            cookie_verified: client,
            phase: Phase::Handshaking,
            peer_fp: None,
            version: None,
            next_timeout: None,
            buf: vec![0u8; 2048],
        }
    }

    fn is_established(&self) -> bool {
        self.phase == Phase::Established
    }

    /// 餵入一個收到的 datagram。
    fn handle_datagram(&mut self, data: &[u8], now: Instant) -> Result<(), LinkError> {
        self.dtls.handle_timeout(now)?;
        self.dtls.handle_packet(data)?;
        Ok(())
    }

    /// 時間推進（重傳與逾時）。
    fn handle_timeout(&mut self, now: Instant) -> Result<(), LinkError> {
        self.dtls.handle_timeout(now)?;
        Ok(())
    }

    /// 送出應用資料（握手完成之前 dimpl 會先緩衝，但本模組的上層只在握手後才會呼叫）。
    fn send(&mut self, data: &[u8]) -> Result<(), LinkError> {
        if data.len() > MAX_PAYLOAD {
            return Err(LinkError::TooLarge {
                len: data.len(),
                max: MAX_PAYLOAD,
            });
        }
        if !self.is_established() {
            return Err(LinkError::Closed);
        }
        self.dtls.send_application_data(data)?;
        Ok(())
    }

    /// 優雅關閉（會產生 close_notify，要再 `drain` 才送得出去）。
    fn close(&mut self) {
        let _ = self.dtls.close();
    }

    /// 把 dimpl 目前所有待處理的輸出取乾淨，並在這裡強制執行指紋釘選。
    ///
    /// 出錯時已取出的封包與資料一律丟棄，不會送給對端、也不會交給上層。
    fn drain(&mut self) -> Result<Drained, LinkError> {
        let mut out = Drained::default();
        loop {
            match self.dtls.poll_output(&mut self.buf) {
                Output::Packet(p) => {
                    if !self.cookie_verified
                        && crate::inspect::parse_server_hello(p)
                            .is_some_and(|hello| !hello.is_hello_retry_request)
                    {
                        self.cookie_verified = true;
                    }
                    out.packets.push(p.to_vec());
                }
                Output::BufferTooSmall { needed } => {
                    self.buf.resize(needed, 0);
                }
                Output::Timeout(t) => {
                    self.next_timeout = Some(t);
                    break;
                }
                Output::PeerCert(der) => {
                    // 指紋釘選：對端憑證 DER 的 SHA-256 必須等於設定值。
                    // dimpl 之後會用這張憑證驗證 CertificateVerify 的簽章，確認對端持有對應私鑰。
                    let fp = fingerprint_of(der);
                    if fp != self.shared.pin {
                        return Err(LinkError::PinMismatch);
                    }
                    self.peer_fp = Some(fp);
                }
                Output::Connected => {
                    // 握手完成必須同時滿足：憑證已通過釘選、版本是 DTLS 1.3。
                    if self.peer_fp.is_none() {
                        return Err(LinkError::NoPeerCertificate);
                    }
                    let version = self.dtls.protocol_version();
                    if version != Some(ProtocolVersion::DTLS1_3) {
                        return Err(LinkError::NotDtls13);
                    }
                    self.version = version;
                    self.cookie_verified = true;
                    self.phase = Phase::Established;
                    out.established_now = true;
                }
                Output::ApplicationData(data) => {
                    // 沒有完成驗證就不交付任何資料。
                    if self.phase != Phase::Established {
                        return Err(LinkError::NoPeerCertificate);
                    }
                    out.app.push(data.to_vec());
                }
                Output::CloseNotify => out.peer_closed = true,
                // KeyingMaterial（DTLS-SRTP）與未來新增的輸出用不到。
                _ => {}
            }
        }
        Ok(out)
    }

    fn peer_fingerprint(&self) -> Option<Fingerprint> {
        self.peer_fp
    }

    /// 協商出的版本；尚未完成握手時為預設值（0），不會謊報成 DTLS 1.3。
    fn negotiated_version(&self) -> ProtocolVersion {
        self.version.unwrap_or_default()
    }

    /// client 端：對端是否已確認收到我們最後一批握手訊息。
    ///
    /// DTLS 1.3 的 client 送出 Finished 就會先宣告「已連線」，但 server 可能在驗證 client 憑證時才拒絕。
    /// server 驗證通過後會 ACK 這批訊息，dimpl 隨之停掉重傳計時器（下一次喚醒時間變成約十年後）；
    /// 沒收到 ACK 時計時器仍在倒數。用這個差異判斷 server 真的接受了我們。
    /// 這是依 dimpl 內部行為（`timer.rs` 的 `IDLE_INTERVAL`）做的判斷，不是公開保證；
    /// 若日後行為改變，症狀會是 connect 一律逾時，整合測試會立刻失敗。
    fn handshake_confirmed(&self, now: Instant) -> bool {
        self.is_established()
            && self
                .next_timeout
                .is_none_or(|t| t > now + Duration::from_secs(24 * 3600))
    }
}

// ---------------------------------------------------------------------------
// 共用小工具
// ---------------------------------------------------------------------------

/// Windows 上 UDP 對已關閉的埠送資料，之後的收送會回 `ConnectionReset`（ICMP port unreachable）。
/// 這不代表會話壞掉，忽略即可；握手逾時與重傳負責處理真正的失聯。
fn is_transient_udp_error(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionRefused
    )
}

/// 等到指定時間；沒有時間就永遠等下去。
async fn sleep_until_opt(t: Option<Instant>) {
    match t {
        Some(t) => tokio::time::sleep_until(tokio::time::Instant::from_std(t)).await,
        None => std::future::pending().await,
    }
}

/// 連線建立後的資訊。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionInfo {
    /// 對端憑證指紋（已通過釘選比對）。
    pub peer_fingerprint: Fingerprint,
    /// 協商出的協定版本（一定是 DTLS 1.3，否則握手已失敗）。
    pub version: ProtocolVersion,
}

// ---------------------------------------------------------------------------
// Client
// ---------------------------------------------------------------------------

enum ClientCmd {
    Send {
        data: Vec<u8>,
        reply: oneshot::Sender<Result<(), LinkError>>,
    },
}

/// DTLS 1.3 client：連到一個固定的 server 位址。
///
/// 丟棄時會嘗試送出 `close_notify` 並結束背景工作。
pub struct DtlsClient {
    cmd: mpsc::Sender<ClientCmd>,
    incoming: mpsc::Receiver<Result<Vec<u8>, LinkError>>,
    local_addr: SocketAddr,
    info: SessionInfo,
}

impl fmt::Debug for DtlsClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DtlsClient")
            .field("local_addr", &self.local_addr)
            .field("info", &self.info)
            .finish()
    }
}

impl DtlsClient {
    /// 連到 `server`，握手完成才回傳：我們驗證了 server 的憑證指紋，且 server 也確認收到我們的最後一批訊息
    /// （表示它驗證了我們的憑證指紋）。任何一邊不符都不會回傳成功；超過時限回 [`LinkError::HandshakeTimeout`]。
    pub async fn connect(server: SocketAddr, cfg: DtlsConfig) -> Result<Self, LinkError> {
        let bind: SocketAddr = if server.is_ipv4() {
            "0.0.0.0:0".parse().expect("固定字串")
        } else {
            "[::]:0".parse().expect("固定字串")
        };
        Self::connect_from(bind, server, cfg).await
    }

    /// 同 [`connect`](Self::connect)，但指定本地綁定位址（要固定來源埠時用）。
    pub async fn connect_from(
        local: SocketAddr,
        server: SocketAddr,
        cfg: DtlsConfig,
    ) -> Result<Self, LinkError> {
        let shared = Shared::new(&cfg)?;
        let socket = UdpSocket::bind(local).await?;
        socket.connect(server).await?;
        let local_addr = socket.local_addr()?;

        let session = Session::new(&shared, true, Instant::now());
        let (cmd_tx, cmd_rx) = mpsc::channel(64);
        let (app_tx, app_rx) = mpsc::channel(256);
        let (ready_tx, ready_rx) = oneshot::channel();

        tokio::spawn(client_task(socket, session, cmd_rx, app_tx, ready_tx));

        // 比 dimpl 自己的握手時限多留一點，讓 dimpl 的逾時錯誤優先回報。
        let limit = cfg.timing.handshake_timeout + Duration::from_secs(2);
        let info = match tokio::time::timeout(limit, ready_rx).await {
            Ok(Ok(result)) => result?,
            Ok(Err(_)) => return Err(LinkError::Closed),
            Err(_) => return Err(LinkError::HandshakeTimeout),
        };
        info!(
            server = %server,
            local = %local_addr,
            version = ?info.version,
            peer_sha256 = %fingerprint_hex(&info.peer_fingerprint),
            "DTLS client 握手完成"
        );
        Ok(Self {
            cmd: cmd_tx,
            incoming: app_rx,
            local_addr,
            info,
        })
    }

    /// 本地 UDP 位址（含來源埠）。
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// 握手結果：對端指紋與協定版本。
    pub fn info(&self) -> SessionInfo {
        self.info
    }

    /// 送出一筆訊息（一個 datagram）。長度上限見 [`MAX_PAYLOAD`]。
    pub async fn send(&self, data: &[u8]) -> Result<(), LinkError> {
        if data.len() > MAX_PAYLOAD {
            return Err(LinkError::TooLarge {
                len: data.len(),
                max: MAX_PAYLOAD,
            });
        }
        let (reply, reply_rx) = oneshot::channel();
        self.cmd
            .send(ClientCmd::Send {
                data: data.to_vec(),
                reply,
            })
            .await
            .map_err(|_| LinkError::Closed)?;
        reply_rx.await.map_err(|_| LinkError::Closed)?
    }

    /// 收下一筆訊息。連線結束時回傳原因（之後再呼叫一律回 [`LinkError::Closed`]）。
    pub async fn recv(&mut self) -> Result<Vec<u8>, LinkError> {
        match self.incoming.recv().await {
            Some(result) => result,
            None => Err(LinkError::Closed),
        }
    }
}

async fn client_task(
    socket: UdpSocket,
    session: Session,
    cmd_rx: mpsc::Receiver<ClientCmd>,
    app_tx: mpsc::Sender<Result<Vec<u8>, LinkError>>,
    ready: oneshot::Sender<Result<SessionInfo, LinkError>>,
) {
    let mut ready = Some(ready);
    let result = client_loop(&socket, session, cmd_rx, &app_tx, &mut ready).await;
    if let Err(e) = result {
        debug!(error = %e, "DTLS client 背景工作結束");
        match ready.take() {
            Some(r) => {
                let _ = r.send(Err(e));
            }
            None => {
                let _ = app_tx.send(Err(e)).await;
            }
        }
    }
}

async fn client_loop(
    socket: &UdpSocket,
    mut session: Session,
    mut cmd_rx: mpsc::Receiver<ClientCmd>,
    app_tx: &mpsc::Sender<Result<Vec<u8>, LinkError>>,
    ready: &mut Option<oneshot::Sender<Result<SessionInfo, LinkError>>>,
) -> Result<(), LinkError> {
    let mut rbuf = vec![0u8; 4096];
    let mut closing = false;
    loop {
        let drained = session.drain()?;
        for p in &drained.packets {
            send_connected(socket, p).await?;
        }
        for data in drained.app {
            trace!(bytes = data.len(), "DTLS client 收到應用資料");
            if app_tx.send(Ok(data)).await.is_err() {
                return Ok(()); // 上層已不收資料
            }
        }
        // 握手完成還不夠：要等 server 確認收到我們的最後一批訊息（代表它也驗證通過了我們的憑證）。
        if ready.is_some()
            && session.handshake_confirmed(Instant::now())
            && let Some(r) = ready.take()
        {
            let info = SessionInfo {
                peer_fingerprint: session
                    .peer_fingerprint()
                    .ok_or(LinkError::NoPeerCertificate)?,
                version: session.negotiated_version(),
            };
            let _ = r.send(Ok(info));
        }
        if drained.peer_closed {
            return Err(LinkError::Closed);
        }
        if closing {
            return Ok(());
        }

        tokio::select! {
            r = socket.recv(&mut rbuf) => match r {
                Ok(n) => session.handle_datagram(&rbuf[..n], Instant::now())?,
                Err(e) if is_transient_udp_error(&e) => {}
                Err(e) => return Err(e.into()),
            },
            _ = sleep_until_opt(session.next_timeout) => session.handle_timeout(Instant::now())?,
            cmd = cmd_rx.recv() => match cmd {
                Some(ClientCmd::Send { data, reply }) => {
                    let _ = reply.send(session.send(&data));
                }
                None => {
                    // 上層已丟棄 client：送出 close_notify 後結束。
                    session.close();
                    closing = true;
                }
            },
        }
    }
}

async fn send_connected(socket: &UdpSocket, packet: &[u8]) -> Result<(), LinkError> {
    match socket.send(packet).await {
        Ok(_) => Ok(()),
        Err(e) if is_transient_udp_error(&e) => Ok(()),
        Err(e) => Err(e.into()),
    }
}

// ---------------------------------------------------------------------------
// Server
// ---------------------------------------------------------------------------

/// server 端事件（給監控與測試用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerEvent {
    /// 某個對端完成握手（雙向驗證都通過）。
    Connected {
        /// 對端位址。
        peer: SocketAddr,
        /// 對端憑證指紋。
        fingerprint: Fingerprint,
        /// 協定版本。
        version: ProtocolVersion,
    },
    /// 某個對端的握手或連線失敗，已丟棄。
    Rejected {
        /// 對端位址。
        peer: SocketAddr,
        /// 原因（不含任何金鑰內容）。
        reason: String,
    },
    /// 對端正常關閉。
    Closed {
        /// 對端位址。
        peer: SocketAddr,
    },
}

enum ServerCmd {
    SendTo {
        peer: SocketAddr,
        data: Vec<u8>,
        reply: oneshot::Sender<Result<(), LinkError>>,
    },
    Stats {
        reply: oneshot::Sender<ServerStats>,
    },
}

/// server 目前的會話數量（診斷與測試用）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ServerStats {
    /// 已完成握手、使用中的連線數。
    pub active: usize,
    /// 尚未通過 cookie 的新握手數（上限 [`MAX_UNVERIFIED_HANDSHAKES`]）。
    pub pending_unverified: usize,
    /// 已通過 cookie、握手進行中的數量（上限 [`MAX_PENDING_HANDSHAKES`]）。
    pub pending_verified: usize,
}

/// DTLS 1.3 server：以對端 `SocketAddr` 區分連線。
///
/// 同一個對端位址可同時有「使用中」與「新握手中」兩條會話；新握手通過驗證後才取代舊連線，
/// 所以偽造的 ClientHello 無法踢掉既有連線。丟棄時背景工作結束。
///
/// 新握手分兩個池子，防止偽造來源位址的 ClientHello 洪水占滿名額：
/// - 尚未通過 cookie（server 只回了 HelloRetryRequest）：上限 [`MAX_UNVERIFIED_HANDSHAKES`]、
///   同一來源 IP 上限 [`MAX_UNVERIFIED_PER_IP`]、存活 [`UNVERIFIED_TTL`]；滿了踢最舊的，不拒絕新來的。
/// - 已通過 cookie（對端確實收得到回覆）：全域上限 [`MAX_PENDING_HANDSHAKES`]、同一來源 IP 上限 [`MAX_VERIFIED_PER_IP`]。
///   IP 自己超過上限就踢它自己最舊的；全域滿了踢「占最多名額的 IP」裡最舊的（一樣多時踢全域最舊的），不拒絕新來的。
pub struct DtlsServer {
    cmd: mpsc::Sender<ServerCmd>,
    incoming: mpsc::Receiver<(SocketAddr, Vec<u8>)>,
    events: broadcast::Sender<ServerEvent>,
    local_addr: SocketAddr,
    inbound_gate: Arc<AtomicBool>,
}

impl fmt::Debug for DtlsServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DtlsServer")
            .field("local_addr", &self.local_addr)
            .finish_non_exhaustive()
    }
}

impl DtlsServer {
    /// 綁定位址並開始接受握手。要臨時埠就傳 `127.0.0.1:0`，再用 [`local_addr`](Self::local_addr) 取實際埠。
    pub async fn bind(addr: SocketAddr, cfg: DtlsConfig) -> Result<Self, LinkError> {
        let shared = Shared::new(&cfg)?;
        let socket = UdpSocket::bind(addr).await?;
        let local_addr = socket.local_addr()?;
        let (cmd_tx, cmd_rx) = mpsc::channel(64);
        let (app_tx, app_rx) = mpsc::channel(1024);
        let (ev_tx, _) = broadcast::channel(64);
        let inbound_gate = Arc::new(AtomicBool::new(false));
        tokio::spawn(server_task(
            socket,
            shared,
            cmd_rx,
            app_tx,
            ev_tx.clone(),
            inbound_gate.clone(),
        ));
        info!(addr = %local_addr, "DTLS server 開始監聽");
        Ok(Self {
            cmd: cmd_tx,
            incoming: app_rx,
            events: ev_tx,
            local_addr,
            inbound_gate,
        })
    }

    /// 入口閘門：設成 `true` 時，socket 收到的所有 datagram 在進入 DTLS 之前就丟掉
    /// （握手封包、資料封包一視同仁，像真的斷線）；設回 `false` 就恢復。展示「模擬感知層斷線」用。
    pub fn inbound_gate(&self) -> Arc<AtomicBool> {
        self.inbound_gate.clone()
    }

    /// 實際綁定的位址。
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// 訂閱連線事件（要在握手前訂閱才收得到該次事件）。
    pub fn subscribe(&self) -> broadcast::Receiver<ServerEvent> {
        self.events.subscribe()
    }

    /// 收下一筆訊息與其來源位址。只有通過驗證的連線的資料才會出現在這裡。
    pub async fn recv(&mut self) -> Result<(SocketAddr, Vec<u8>), LinkError> {
        self.incoming.recv().await.ok_or(LinkError::Closed)
    }

    /// 讀取目前的會話數量（診斷與測試用）。
    pub async fn stats(&self) -> Result<ServerStats, LinkError> {
        let (reply, reply_rx) = oneshot::channel();
        self.cmd
            .send(ServerCmd::Stats { reply })
            .await
            .map_err(|_| LinkError::Closed)?;
        reply_rx.await.map_err(|_| LinkError::Closed)
    }

    /// 送一筆訊息給已連線的對端；沒有該對端的連線回 [`LinkError::NoSession`]。
    pub async fn send_to(&self, peer: SocketAddr, data: &[u8]) -> Result<(), LinkError> {
        if data.len() > MAX_PAYLOAD {
            return Err(LinkError::TooLarge {
                len: data.len(),
                max: MAX_PAYLOAD,
            });
        }
        let (reply, reply_rx) = oneshot::channel();
        self.cmd
            .send(ServerCmd::SendTo {
                peer,
                data: data.to_vec(),
                reply,
            })
            .await
            .map_err(|_| LinkError::Closed)?;
        reply_rx.await.map_err(|_| LinkError::Closed)?
    }
}

/// 一個 datagram 該交給同一個對端位址上的哪些會話。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Route {
    /// 沒有任何會話可收。
    Drop,
    /// 只給使用中的連線。
    Active,
    /// 只給新握手中的會話（沒有 pending 而且是 ClientHello 時，由呼叫端新建）。
    Pending,
    /// 兩條會話都給，沒有對應金鑰的那條解密失敗就會把紀錄丟掉。
    Both,
}

/// 依 datagram 的第一個位元組與兩條會話是否存在，決定交給誰（純函式，方便窮舉測試）。
///
/// - 明文紀錄（握手，也就是 ClientHello 與其重傳）：一律給新握手的會話，不會碰到使用中的連線。
/// - unified header（密文）：
///   - 只有一條會話：給那一條。
///   - 兩條並存：epoch 位元為 2 的兩條都給，其餘給使用中的連線。
///     握手 epoch 是 2，但使用中的連線經過 KeyUpdate 後 epoch 會遞增（3、4、5、6…），epoch 6 的低兩位元也是 2，
///     只看位元無法分辨，所以兩條都給。
///
/// 「兩條都給」安全的依據（dimpl 0.9.0 原始碼）：
/// - 收到解不開的密文紀錄時，`dtls13/incoming.rs` 的 `parse_buffer` 只回 `Ok(None)` 靜默丟棄
///   （註解引 RFC 9147 §4.5.2），不產生 alert、不關閉連線、也沒有累計失敗次數的計數器。
/// - 重播視窗只在解密成功後才更新（同檔案 `replay_update`，另有 `window.rs` 的測試 `failed_auth_does_not_advance_window`）；
///   解密之前的 `replay_check`、`resolve_epoch`、`resolve_sequence` 都是唯讀。
/// - 對序號的解密（`decrypt_sequence_number`）只改這一份 datagram 的暫存副本。
/// - 尚未有金鑰的握手會話收到密文紀錄：`dtls13/engine.rs` 的 `parse_packet` 直接丟掉。
fn route_datagram(first: u8, has_active: bool, has_pending: bool) -> Route {
    use crate::inspect::{is_unified_header, unified_epoch_bits};

    if !is_unified_header(first) {
        return Route::Pending;
    }
    match (has_active, has_pending) {
        (false, false) => Route::Drop,
        (true, false) => Route::Active,
        (false, true) => Route::Pending,
        (true, true) if unified_epoch_bits(first) == 2 => Route::Both,
        (true, true) => Route::Active,
    }
}

/// 記帳簿上一個 pending 會話的資料。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Tracked {
    id: u64,
    created: Instant,
    verified: bool,
}

/// 兩個 pending 池子的記帳：尚未通過 cookie 的與已通過 cookie 的，各自依建立順序（會話編號）排列。
///
/// 只記帳、不持有會話；每次動過某個位址的會話後，用 [`reconcile`](Self::reconcile) 對齊該位址目前的狀態。
#[derive(Default)]
struct PendingBook {
    tracked: HashMap<SocketAddr, Tracked>,
    /// 尚未通過 cookie：編號 → (位址, 建立時間)。
    unverified: BTreeMap<u64, (SocketAddr, Instant)>,
    /// 已通過 cookie：編號 → 位址。
    verified: BTreeMap<u64, SocketAddr>,
    unverified_per_ip: HashMap<IpAddr, usize>,
    verified_per_ip: HashMap<IpAddr, usize>,
}

/// 某個 IP 的計數加一或減一，減到 0 就移除該項。
fn bump_count(map: &mut HashMap<IpAddr, usize>, ip: IpAddr, up: bool) {
    if up {
        *map.entry(ip).or_default() += 1;
    } else if let Some(n) = map.get_mut(&ip) {
        *n -= 1;
        if *n == 0 {
            map.remove(&ip);
        }
    }
}

impl PendingBook {
    /// 把 `peer` 的記帳對齊成 `current`（該位址目前的 pending 狀態，沒有就是 `None`）。
    fn reconcile(&mut self, peer: SocketAddr, current: Option<Tracked>) {
        let prev = self.tracked.get(&peer).copied();
        if prev == current {
            return;
        }
        if let Some(p) = prev {
            if p.verified {
                self.verified.remove(&p.id);
                bump_count(&mut self.verified_per_ip, peer.ip(), false);
            } else {
                self.unverified.remove(&p.id);
                bump_count(&mut self.unverified_per_ip, peer.ip(), false);
            }
        }
        match current {
            Some(c) => {
                if c.verified {
                    self.verified.insert(c.id, peer);
                    bump_count(&mut self.verified_per_ip, peer.ip(), true);
                } else {
                    self.unverified.insert(c.id, (peer, c.created));
                    bump_count(&mut self.unverified_per_ip, peer.ip(), true);
                }
                self.tracked.insert(peer, c);
            }
            None => {
                self.tracked.remove(&peer);
            }
        }
    }

    /// 最舊的尚未通過 cookie 的會話何時到期。
    fn unverified_deadline(&self) -> Option<Instant> {
        self.unverified
            .first_key_value()
            .map(|(_, (_, created))| *created + UNVERIFIED_TTL)
    }

    /// 已到期的尚未通過 cookie 的會話（最舊的在前）。
    fn expired(&self, now: Instant) -> Vec<SocketAddr> {
        self.unverified
            .values()
            .take_while(|(_, created)| *created + UNVERIFIED_TTL <= now)
            .map(|(peer, _)| *peer)
            .collect()
    }

    /// 要為來自 `ip` 的新握手（尚未通過 cookie）騰出名額時，該踢掉哪些位址的 pending。
    ///
    /// 該 IP 已滿就踢它最舊的；全域池子已滿就踢全域最舊的。最多各踢一個，足以讓加入新的之後不超過上限。
    fn victims_for_new_unverified(&self, ip: IpAddr) -> Vec<SocketAddr> {
        let mut victims = Vec::new();
        if self.unverified_per_ip.get(&ip).copied().unwrap_or(0) >= MAX_UNVERIFIED_PER_IP
            && let Some((peer, _)) = self.unverified.values().find(|(peer, _)| peer.ip() == ip)
        {
            victims.push(*peer);
        }
        if self.unverified.len() - victims.len() >= MAX_UNVERIFIED_HANDSHAKES
            && let Some((peer, _)) = self
                .unverified
                .values()
                .find(|(peer, _)| !victims.contains(peer))
        {
            victims.push(*peer);
        }
        victims
    }

    /// 已通過 cookie 的池子超過上限時該踢誰（排除剛轉入的 `except`）；沒有超過就回 `None`。
    ///
    /// 1. 轉入者所屬的 IP 超過每 IP 上限：踢那個 IP 自己最舊的。
    /// 2. 全域超過上限：踢「占最多名額的 IP」裡最舊的；名額數相同的 IP 一起比，所以全部一樣多時就是全域最舊的。
    fn verified_victim(&self, except: SocketAddr) -> Option<SocketAddr> {
        let count_of = |ip: &IpAddr| self.verified_per_ip.get(ip).copied().unwrap_or(0);
        if count_of(&except.ip()) > MAX_VERIFIED_PER_IP {
            return self
                .verified
                .values()
                .find(|peer| **peer != except && peer.ip() == except.ip())
                .copied();
        }
        if self.verified.len() <= MAX_PENDING_HANDSHAKES {
            return None;
        }
        let most = self.verified_per_ip.values().copied().max()?;
        self.verified
            .values()
            .find(|peer| **peer != except && count_of(&peer.ip()) == most)
            .copied()
    }
}

/// 同一個對端位址上的會話。
#[derive(Default)]
struct Slot {
    /// 已完成握手、正在使用的連線。
    active: Option<Session>,
    /// 新握手中的連線；通過驗證後取代 `active`。
    pending: Option<Session>,
}

/// 一個位址在一輪處理後要做的外部動作。
#[derive(Default)]
struct SlotOutput {
    packets: Vec<Vec<u8>>,
    app: Vec<Vec<u8>>,
    events: Vec<ServerEvent>,
}

impl Slot {
    fn is_empty(&self) -> bool {
        self.active.is_none() && self.pending.is_none()
    }

    fn sessions(&self) -> impl Iterator<Item = &Session> {
        self.active.iter().chain(self.pending.iter())
    }

    fn pending_meta(&self) -> Option<Tracked> {
        self.pending.as_ref().map(|s| Tracked {
            id: s.id,
            created: s.created,
            verified: s.cookie_verified,
        })
    }

    /// 把會話的錯誤轉成事件並丟棄該會話。
    ///
    /// `quiet` 為真時只記 debug 日誌、不發 `Rejected` 事件：尚未通過 cookie 的會話什麼都還沒證明，
    /// 它們的失敗（亂碼、重傳用盡）多半是偽造來源的洪水，不該灌爆事件通道。
    fn reject(peer: SocketAddr, e: &LinkError, quiet: bool, out: &mut SlotOutput) {
        if quiet {
            debug!(peer = %peer, reason = %e, "尚未通過 cookie 的握手失敗，已丟棄");
            return;
        }
        warn!(peer = %peer, reason = %e, "DTLS 連線被拒絕或失敗");
        out.events.push(ServerEvent::Rejected {
            peer,
            reason: e.to_string(),
        });
    }

    /// 取乾淨兩條會話的輸出；失敗的會話在這裡丟棄，剛完成握手的 pending 在這裡升格。
    fn drain(&mut self, peer: SocketAddr, out: &mut SlotOutput) {
        if let Some(mut s) = self.pending.take() {
            match s.drain() {
                Ok(d) => {
                    out.packets.extend(d.packets);
                    out.app.extend(d.app);
                    if d.peer_closed {
                        out.events.push(ServerEvent::Closed { peer });
                    } else if d.established_now {
                        let fingerprint = s.peer_fingerprint().unwrap_or([0; 32]);
                        info!(
                            peer = %peer,
                            peer_sha256 = %fingerprint_hex(&fingerprint),
                            "DTLS server 握手完成"
                        );
                        out.events.push(ServerEvent::Connected {
                            peer,
                            fingerprint,
                            version: s.negotiated_version(),
                        });
                        // 舊連線（同位址）在新連線通過驗證後才被取代。
                        self.active = Some(s);
                    } else {
                        self.pending = Some(s);
                    }
                }
                Err(e) => Self::reject(peer, &e, !s.cookie_verified, out),
            }
        }
        if let Some(mut s) = self.active.take() {
            match s.drain() {
                Ok(d) => {
                    out.packets.extend(d.packets);
                    out.app.extend(d.app);
                    if d.peer_closed {
                        out.events.push(ServerEvent::Closed { peer });
                    } else {
                        self.active = Some(s);
                    }
                }
                Err(e) => Self::reject(peer, &e, false, out),
            }
        }
    }

    /// 收到一個 datagram：依 [`route_datagram`] 決定交給哪條會話。
    fn on_datagram(
        &mut self,
        shared: &Arc<Shared>,
        peer: SocketAddr,
        data: &[u8],
        now: Instant,
        out: &mut SlotOutput,
    ) {
        let first = data.first().copied().unwrap_or(0);
        match route_datagram(first, self.active.is_some(), self.pending.is_some()) {
            Route::Drop => {}
            Route::Active => self.feed_active(peer, data, now, out),
            Route::Pending => self.feed_pending(shared, peer, data, now, out),
            Route::Both => {
                self.feed_pending(shared, peer, data, now, out);
                self.feed_active(peer, data, now, out);
            }
        }
    }

    fn feed_active(&mut self, peer: SocketAddr, data: &[u8], now: Instant, out: &mut SlotOutput) {
        if let Some(s) = &mut self.active
            && let Err(e) = s.handle_datagram(data, now)
        {
            self.active = None;
            Self::reject(peer, &e, false, out);
        }
    }

    fn feed_pending(
        &mut self,
        shared: &Arc<Shared>,
        peer: SocketAddr,
        data: &[u8],
        now: Instant,
        out: &mut SlotOutput,
    ) {
        if self.pending.is_none() {
            // 只有 ClientHello 能開新握手；其他明文紀錄一律忽略，不會碰到使用中的連線。
            if !crate::inspect::is_client_hello(data) {
                trace!(peer = %peer, "忽略非 ClientHello 的 datagram");
                return;
            }
            self.pending = Some(Session::new(shared, false, now));
        }
        if let Some(s) = &mut self.pending
            && let Err(e) = s.handle_datagram(data, now)
        {
            let quiet = !s.cookie_verified;
            self.pending = None;
            Self::reject(peer, &e, quiet, out);
        }
    }

    /// 時間推進。
    fn on_timeout(&mut self, peer: SocketAddr, now: Instant, out: &mut SlotOutput) {
        for target in [&mut self.pending, &mut self.active] {
            if let Some(s) = target
                && s.next_timeout.is_some_and(|t| t <= now)
                && let Err(e) = s.handle_timeout(now)
            {
                // 尚未通過 cookie 的握手重傳用盡：偽造來源的洪水會大量出現，不發事件。
                let quiet = !s.cookie_verified && matches!(e, LinkError::HandshakeTimeout);
                *target = None;
                Self::reject(peer, &e, quiet, out);
            }
        }
    }
}

/// server 的全部狀態（不含 socket）。純同步、時間由呼叫端傳入，方便不開 socket 直接測試。
struct ServerState {
    shared: Arc<Shared>,
    peers: HashMap<SocketAddr, Slot>,
    book: PendingBook,
    /// 非特定位址一輪處理產生的事件（例如較舊的握手被擠掉），由背景工作取走發出。
    events: Vec<ServerEvent>,
}

impl ServerState {
    fn new(shared: Arc<Shared>) -> Self {
        Self {
            shared,
            peers: HashMap::new(),
            book: PendingBook::default(),
            events: Vec::new(),
        }
    }

    fn stats(&self) -> ServerStats {
        ServerStats {
            active: self.peers.values().filter(|s| s.active.is_some()).count(),
            pending_unverified: self.book.unverified.len(),
            pending_verified: self.book.verified.len(),
        }
    }

    /// 下一次需要喚醒的時間：任一會話的計時器，或最舊的未通過 cookie 會話的到期時間。
    fn next_wake(&self) -> Option<Instant> {
        let sessions = self
            .peers
            .values()
            .flat_map(Slot::sessions)
            .filter_map(|s| s.next_timeout)
            .min();
        [sessions, self.book.unverified_deadline()]
            .into_iter()
            .flatten()
            .min()
    }

    fn take_events(&mut self) -> Vec<ServerEvent> {
        std::mem::take(&mut self.events)
    }

    /// 收到一個 datagram。回傳該位址這一輪要做的外部動作；被忽略的 datagram 回 `None`。
    fn on_datagram(&mut self, peer: SocketAddr, data: &[u8], now: Instant) -> Option<SlotOutput> {
        use crate::inspect::{is_client_hello, is_unified_header};

        let first = data.first().copied().unwrap_or(0);
        let has_pending = self.peers.get(&peer).is_some_and(|s| s.pending.is_some());
        let opens_handshake = !is_unified_header(first) && !has_pending && is_client_hello(data);
        if opens_handshake {
            // 新握手一律先進「尚未通過 cookie」的池子；滿了就踢最舊的，不拒絕新來的。
            for victim in self.book.victims_for_new_unverified(peer.ip()) {
                debug!(peer = %victim, "尚未通過 cookie 的握手名額已滿，踢掉最舊的");
                self.drop_pending(victim);
            }
        } else if !self.peers.contains_key(&peer) {
            trace!(peer = %peer, "忽略未知對端、又不是新 ClientHello 的 datagram");
            return None;
        }
        let slot = self.peers.entry(peer).or_default();
        let mut out = SlotOutput::default();
        slot.on_datagram(&self.shared, peer, data, now, &mut out);
        self.settle(peer, &mut out);
        Some(out)
    }

    /// 時間推進：先清掉到期的未通過 cookie 會話，再處理有計時器到期的位址。
    fn on_timer(&mut self, now: Instant) -> Vec<(SocketAddr, SlotOutput)> {
        for peer in self.book.expired(now) {
            debug!(peer = %peer, "尚未通過 cookie 的握手逾時，丟棄");
            self.drop_pending(peer);
        }
        let due: Vec<SocketAddr> = self
            .peers
            .iter()
            .filter(|(_, slot)| {
                slot.sessions()
                    .any(|s| s.next_timeout.is_some_and(|t| t <= now))
            })
            .map(|(peer, _)| *peer)
            .collect();
        let mut outs = Vec::with_capacity(due.len());
        for peer in due {
            let mut out = SlotOutput::default();
            if let Some(slot) = self.peers.get_mut(&peer) {
                slot.on_timeout(peer, now, &mut out);
            }
            self.settle(peer, &mut out);
            outs.push((peer, out));
        }
        outs
    }

    /// 送一筆資料給使用中的連線，並回傳該位址要做的外部動作（要送出的密文封包）。
    fn send_active(&mut self, peer: SocketAddr, data: &[u8]) -> Result<SlotOutput, LinkError> {
        let session = self
            .peers
            .get_mut(&peer)
            .and_then(|slot| slot.active.as_mut())
            .ok_or(LinkError::NoSession(peer))?;
        session.send(data)?;
        let mut out = SlotOutput::default();
        self.settle(peer, &mut out);
        Ok(out)
    }

    /// 取乾淨該位址的輸出、對齊記帳，並維持「已通過 cookie」池子的上限。
    fn settle(&mut self, peer: SocketAddr, out: &mut SlotOutput) {
        let tracked = match self.peers.get_mut(&peer) {
            Some(slot) => {
                slot.drain(peer, out);
                let tracked = slot.pending_meta();
                if slot.is_empty() {
                    self.peers.remove(&peer);
                }
                tracked
            }
            None => None,
        };
        self.book.reconcile(peer, tracked);

        // 已通過 cookie 的池子超過上限（每 IP 或全域）：依 `verified_victim` 的規則踢人（不含剛剛才通過的這一個）。
        while let Some(victim) = self.book.verified_victim(peer) {
            warn!(peer = %victim, "同時進行的握手數已達上限，較舊的握手被取代");
            self.events.push(ServerEvent::Rejected {
                peer: victim,
                reason: "同時進行的握手數已達上限，被較新的握手取代".to_owned(),
            });
            self.drop_pending(victim);
        }
    }

    /// 丟掉某位址的新握手會話（不影響它的使用中連線），位址沒有任何會話時移除。
    fn drop_pending(&mut self, peer: SocketAddr) {
        if let Some(slot) = self.peers.get_mut(&peer) {
            slot.pending = None;
            if slot.is_empty() {
                self.peers.remove(&peer);
            }
        }
        self.book.reconcile(peer, None);
    }
}

async fn server_task(
    socket: UdpSocket,
    shared: Arc<Shared>,
    mut cmd_rx: mpsc::Receiver<ServerCmd>,
    app_tx: mpsc::Sender<(SocketAddr, Vec<u8>)>,
    events: broadcast::Sender<ServerEvent>,
    inbound_gate: Arc<AtomicBool>,
) {
    let mut state = ServerState::new(shared);
    let mut rbuf = vec![0u8; 4096];

    loop {
        let wake = state.next_wake();

        // 這一輪被動到的位址與它的輸出。
        let mut touched: Option<(SocketAddr, SlotOutput)> = None;
        let mut timed_out = false;

        tokio::select! {
            r = socket.recv_from(&mut rbuf) => match r {
                // 閘門關著（模擬斷線）：datagram 進 DTLS 之前就丟掉
                Ok(_) if inbound_gate.load(Ordering::Relaxed) => {}
                Ok((n, peer)) => {
                    touched = state
                        .on_datagram(peer, &rbuf[..n], Instant::now())
                        .map(|out| (peer, out));
                }
                Err(e) if is_transient_udp_error(&e) => {}
                Err(e) => {
                    warn!(error = %e, "DTLS server socket 讀取失敗，結束");
                    return;
                }
            },
            _ = sleep_until_opt(wake) => timed_out = true,
            cmd = cmd_rx.recv() => match cmd {
                Some(ServerCmd::SendTo { peer, data, reply }) => {
                    match state.send_active(peer, &data) {
                        Ok(out) => {
                            let _ = reply.send(Ok(()));
                            touched = Some((peer, out));
                        }
                        Err(e) => {
                            let _ = reply.send(Err(e));
                        }
                    }
                }
                Some(ServerCmd::Stats { reply }) => {
                    let _ = reply.send(state.stats());
                }
                None => {
                    // 上層丟棄了 server：對所有使用中的連線送 close_notify 後結束。
                    for (peer, slot) in state.peers.iter_mut() {
                        if let Some(s) = slot.active.as_mut() {
                            s.close();
                            if let Ok(d) = s.drain() {
                                for p in d.packets {
                                    let _ = socket.send_to(&p, peer).await;
                                }
                            }
                        }
                    }
                    return;
                }
            },
        }

        if timed_out {
            for (peer, out) in state.on_timer(Instant::now()) {
                emit(&socket, peer, out, &app_tx, &events).await;
            }
        }
        if let Some((peer, out)) = touched {
            emit(&socket, peer, out, &app_tx, &events).await;
        }
        for ev in state.take_events() {
            let _ = events.send(ev);
        }
    }
}

/// 送出封包、交付資料、發出事件。
async fn emit(
    socket: &UdpSocket,
    peer: SocketAddr,
    out: SlotOutput,
    app_tx: &mpsc::Sender<(SocketAddr, Vec<u8>)>,
    events: &broadcast::Sender<ServerEvent>,
) {
    for p in &out.packets {
        match socket.send_to(p, peer).await {
            Ok(_) => {}
            Err(e) if is_transient_udp_error(&e) => {}
            Err(e) => warn!(peer = %peer, error = %e, "DTLS server 送出失敗"),
        }
    }
    for data in out.app {
        trace!(peer = %peer, bytes = data.len(), "DTLS server 收到應用資料");
        // UDP 本來就可能掉包；上層消費太慢時丟棄並記錄，不讓握手處理被卡住。
        if app_tx.try_send((peer, data)).is_err() {
            warn!(peer = %peer, "上層來不及處理，丟棄一筆資料");
        }
    }
    for ev in out.events {
        let _ = events.send(ev);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 指紋十六進位來回() {
        let fp = fingerprint_of(b"abc");
        let hex = fingerprint_hex(&fp);
        assert_eq!(hex.len(), 64);
        assert_eq!(parse_fingerprint_hex(&hex), Some(fp));
        assert_eq!(parse_fingerprint_hex(&hex.to_uppercase()), Some(fp));
        assert_eq!(parse_fingerprint_hex("zz"), None);
        assert_eq!(parse_fingerprint_hex(&hex[..62]), None);
        // sha256("abc") 的已知值
        assert_eq!(
            hex,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn 環境檔讀成對照表_空行與註解略過_引號去掉() {
        let dir = std::env::temp_dir().join(format!("sf-envfile-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.env");
        std::fs::write(&path, "# 註解\n\nA=1\nexport B=\"two\"\nC='3'\n").unwrap();
        let map = read_env_file(&path).unwrap();
        assert_eq!(map.get("A").map(String::as_str), Some("1"));
        assert_eq!(map.get("B").map(String::as_str), Some("two"));
        assert_eq!(map.get("C").map(String::as_str), Some("3"));
        assert_eq!(map.len(), 3);
        std::fs::write(&path, "沒有等號\n").unwrap();
        assert!(matches!(
            read_env_file(&path),
            Err(LinkError::EnvFileSyntax { line: 1 })
        ));
        std::fs::remove_dir_all(&dir).ok();
        assert!(matches!(
            read_env_file(dir.join("不存在.env")),
            Err(LinkError::EnvFile { .. })
        ));
    }

    #[test]
    fn 產生的身分可以還原且指紋一致() {
        let id = Identity::generate().unwrap();
        let back = Identity::from_der(id.cert_der().to_vec(), id.key_der().to_vec()).unwrap();
        assert_eq!(id.fingerprint(), back.fingerprint());
        let other = Identity::generate().unwrap();
        assert_ne!(id.fingerprint(), other.fingerprint());
    }

    #[test]
    fn 私鑰與憑證不是同一對會被拒絕() {
        let a = Identity::generate().unwrap();
        let b = Identity::generate().unwrap();
        let err = Identity::from_der(a.cert_der().to_vec(), b.key_der().to_vec()).unwrap_err();
        assert!(matches!(err, LinkError::InvalidVar { name: ENV_KEY, .. }));
    }

    fn lookup_of(
        cert: &str,
        key: &str,
        peer: &str,
    ) -> impl Fn(&'static str) -> Option<String> + use<> {
        let map: HashMap<&'static str, String> = [
            (ENV_CERT, cert.to_owned()),
            (ENV_KEY, key.to_owned()),
            (ENV_PEER_SHA256, peer.to_owned()),
        ]
        .into_iter()
        .filter(|(_, v)| !v.is_empty())
        .collect();
        move |name| map.get(name).cloned()
    }

    #[test]
    fn 缺少變數時只報變數名稱() {
        let err = DtlsConfig::from_lookup(lookup_of("", "x", "y")).unwrap_err();
        assert!(matches!(err, LinkError::MissingVar(ENV_CERT)));
        let err = DtlsConfig::from_lookup(lookup_of("x", "", "y")).unwrap_err();
        assert!(matches!(err, LinkError::MissingVar(ENV_KEY)));
        let err = DtlsConfig::from_lookup(lookup_of("x", "y", "")).unwrap_err();
        assert!(matches!(err, LinkError::MissingVar(ENV_PEER_SHA256)));
    }

    #[test]
    fn 格式錯誤的錯誤訊息不含變數的值() {
        let secret_looking = "SUPER-SECRET-VALUE-!!";
        for (cert, key, peer) in [
            (secret_looking, "AAAA", "00"),
            ("AAAA", secret_looking, "00"),
            ("AAAA", "AAAA", secret_looking),
        ] {
            let err = DtlsConfig::from_lookup(lookup_of(cert, key, peer)).unwrap_err();
            let text = format!("{err} / {err:?}");
            assert!(!text.contains(secret_looking), "錯誤訊息洩漏了值：{text}");
        }
    }

    #[test]
    fn 環境檔解析() {
        let text = "\u{feff}# 註解\n\nSF_A=1\nexport SF_B = \"two words\"\n  SF_C='x=y'  \n";
        let map = parse_env_file(text).unwrap();
        assert_eq!(map["SF_A"], "1");
        assert_eq!(map["SF_B"], "two words");
        assert_eq!(map["SF_C"], "x=y");
        let err = parse_env_file("OK=1\n這行沒有等號\n").unwrap_err();
        assert!(matches!(err, LinkError::EnvFileSyntax { line: 2 }));
        assert!(!err.to_string().contains("這行沒有等號"));
    }

    #[test]
    fn 從環境檔載入完整設定() {
        let a = Identity::generate().unwrap();
        let b = Identity::generate().unwrap();
        let dir = std::env::temp_dir().join(format!("sf-link-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.env");
        let text = format!(
            "# test\n{ENV_CERT}={}\n{ENV_KEY}={}\n{ENV_PEER_SHA256}={}\n",
            BASE64.encode(a.cert_der()),
            BASE64.encode(a.key_der()),
            fingerprint_hex(&b.fingerprint()),
        );
        std::fs::write(&path, text).unwrap();
        let cfg = DtlsConfig::from_env_file(&path).unwrap();
        assert_eq!(cfg.local_fingerprint(), a.fingerprint());
        assert_eq!(cfg.peer_fingerprint(), b.fingerprint());
        // 除錯輸出不含私鑰
        let dbg = format!("{cfg:?}");
        assert!(!dbg.contains(&BASE64.encode(a.key_der())));
        std::fs::remove_dir_all(&dir).unwrap();

        let missing = DtlsConfig::from_env_file(dir.join("nope.env")).unwrap_err();
        assert!(matches!(missing, LinkError::EnvFile { .. }));
    }

    // -----------------------------------------------------------------------
    // 封包分派（純函式）
    // -----------------------------------------------------------------------

    /// unified header 第一個位元組：高三位元 001，低兩位元是 epoch 位元，中間的旗標位元任意。
    fn unified_first_byte(epoch_bits: u8, flags: u8) -> u8 {
        0x20 | (flags & 0x1C) | (epoch_bits & 0x03)
    }

    #[test]
    fn 分派_明文紀錄一律給新握手會話() {
        // 明文握手紀錄（content type 22）與其他明文 content type，不論兩條會話是否存在
        for first in [22u8, 20, 21, 23, 25] {
            for (a, p) in [(false, false), (true, false), (false, true), (true, true)] {
                assert_eq!(
                    route_datagram(first, a, p),
                    Route::Pending,
                    "first={first} active={a} pending={p}"
                );
            }
        }
    }

    #[test]
    fn 分派_密文紀錄只有一條會話時給那一條() {
        for bits in 0..4u8 {
            let first = unified_first_byte(bits, 0);
            assert_eq!(
                route_datagram(first, false, false),
                Route::Drop,
                "bits={bits}"
            );
            assert_eq!(
                route_datagram(first, true, false),
                Route::Active,
                "bits={bits}"
            );
            assert_eq!(
                route_datagram(first, false, true),
                Route::Pending,
                "bits={bits}"
            );
        }
    }

    #[test]
    fn 分派_兩條並存時_epoch_位元為2兩條都給_其餘給使用中的連線() {
        for flags in [0x00u8, 0x04, 0x08, 0x0C, 0x10 & 0x1C] {
            for (bits, want) in [
                (0u8, Route::Active),
                (1, Route::Active),
                (2, Route::Both),
                (3, Route::Active),
            ] {
                let first = unified_first_byte(bits, flags);
                assert_eq!(
                    route_datagram(first, true, true),
                    want,
                    "bits={bits} flags={flags:#04x}"
                );
            }
        }
    }

    // -----------------------------------------------------------------------
    // pending 池子與握手（不開 socket：直接驅動 ServerState，時間由測試傳入）
    // -----------------------------------------------------------------------

    /// 一對互相釘選的設定：(server 用, client 用)。
    fn state_configs() -> (DtlsConfig, DtlsConfig) {
        let server_id = Identity::generate().unwrap();
        let client_id = Identity::generate().unwrap();
        let (server_fp, client_fp) = (server_id.fingerprint(), client_id.fingerprint());
        (
            DtlsConfig::new(server_id, client_fp),
            DtlsConfig::new(client_id, server_fp),
        )
    }

    /// server 狀態與 client 端共用設定。
    fn new_state() -> (ServerState, Arc<Shared>) {
        let (server_cfg, client_cfg) = state_configs();
        (
            ServerState::new(Shared::new(&server_cfg).unwrap()),
            Shared::new(&client_cfg).unwrap(),
        )
    }

    /// 測試用的假對端位址：`ip_index` 決定 IP，`port` 決定來源埠。
    fn fake_peer(ip_index: u32, port: u16) -> SocketAddr {
        SocketAddr::from((
            [10, 0, (ip_index >> 8) as u8, (ip_index & 0xFF) as u8],
            port,
        ))
    }

    /// 建立 client 會話並推進一次時鐘（dimpl 的 client 要先 `handle_timeout` 才會送出 ClientHello）。
    fn start_client(client_shared: &Arc<Shared>, now: Instant) -> Session {
        let mut client = Session::new(client_shared, true, now);
        client.handle_timeout(now).unwrap();
        client
    }

    /// 取一個合法格式、沒有 cookie 的 ClientHello（client 第一次送出的 datagram）。
    fn client_hello_of(client_shared: &Arc<Shared>, now: Instant) -> Vec<u8> {
        let mut client = start_client(client_shared, now);
        let mut packets = client.drain().unwrap().packets;
        assert_eq!(packets.len(), 1, "ClientHello 應是單一 datagram");
        packets.remove(0)
    }

    /// 把 client 要送的 datagram 交給 server，回傳 server 的回覆封包。
    fn deliver(
        state: &mut ServerState,
        peer: SocketAddr,
        now: Instant,
        packets: &[Vec<u8>],
    ) -> Vec<Vec<u8>> {
        let mut replies = Vec::new();
        for p in packets {
            if let Some(out) = state.on_datagram(peer, p, now) {
                replies.extend(out.packets);
            }
        }
        replies
    }

    /// 讓 client 會話與 server 狀態互傳封包，直到雙方都沒有新封包。
    fn pump(state: &mut ServerState, client: &mut Session, peer: SocketAddr, now: Instant) {
        let mut to_server = client.drain().unwrap().packets;
        for _ in 0..20 {
            if to_server.is_empty() {
                break;
            }
            let to_client = deliver(state, peer, now, &to_server);
            for p in &to_client {
                client.handle_datagram(p, now).unwrap();
            }
            to_server = client.drain().unwrap().packets;
        }
    }

    /// 做到「server 送出真正的 ServerHello」為止（cookie 已通過），之後不再回應。回傳 client 會話。
    fn handshake_until_cookie_verified(
        state: &mut ServerState,
        client_shared: &Arc<Shared>,
        peer: SocketAddr,
        now: Instant,
    ) -> Session {
        let mut client = start_client(client_shared, now);
        let ch1 = client.drain().unwrap().packets;
        let hrr = deliver(state, peer, now, &ch1);
        for p in &hrr {
            client.handle_datagram(p, now).unwrap();
        }
        let ch2 = client.drain().unwrap().packets;
        deliver(state, peer, now, &ch2);
        client
    }

    #[test]
    fn cookie_通過前後會話分屬不同池子() {
        let (mut state, client_shared) = new_state();
        let now = Instant::now();
        let peer = fake_peer(1, 5000);

        let mut client = start_client(&client_shared, now);
        let ch1 = client.drain().unwrap().packets;

        // 第一個沒有 cookie 的 ClientHello：只回 HelloRetryRequest，會話在「尚未通過 cookie」池
        let hrr = deliver(&mut state, peer, now, &ch1);
        let hello = crate::inspect::parse_server_hello(&hrr[0]).expect("應回 ServerHello 類訊息");
        assert!(
            hello.is_hello_retry_request,
            "第一個回覆應是 HelloRetryRequest"
        );
        assert_eq!(
            state.stats(),
            ServerStats {
                active: 0,
                pending_unverified: 1,
                pending_verified: 0
            }
        );

        // client 帶著 cookie 回來：server 送出真正的 ServerHello，會話換到「已通過 cookie」池
        for p in &hrr {
            client.handle_datagram(p, now).unwrap();
        }
        let ch2 = client.drain().unwrap().packets;
        let flight = deliver(&mut state, peer, now, &ch2);
        let hello = crate::inspect::parse_server_hello(&flight[0]).expect("應回 ServerHello");
        assert!(
            !hello.is_hello_retry_request,
            "cookie 通過後應是真正的 ServerHello"
        );
        assert_eq!(
            state.stats(),
            ServerStats {
                active: 0,
                pending_unverified: 0,
                pending_verified: 1
            }
        );

        // 握手完成：升格為使用中的連線，兩個 pending 池子都清空
        for p in &flight {
            client.handle_datagram(p, now).unwrap();
        }
        pump(&mut state, &mut client, peer, now);
        assert_eq!(
            state.stats(),
            ServerStats {
                active: 1,
                pending_unverified: 0,
                pending_verified: 0
            }
        );
    }

    #[test]
    fn 偽造來源洪水_未通過_cookie_的會話有上限且踢最舊的() {
        let (mut state, client_shared) = new_state();
        let t0 = Instant::now();
        let ch = client_hello_of(&client_shared, t0);

        // 兩個池子上限總和是 192；送 300 個不同來源、各一個沒有 cookie 的 ClientHello（IP 都不同，不碰每 IP 上限）
        let total = 300usize;
        for i in 0..total {
            let now = t0 + Duration::from_millis(i as u64);
            assert!(
                state
                    .on_datagram(fake_peer(i as u32, 5000), &ch, now)
                    .is_some()
            );
            let s = state.stats();
            assert!(s.pending_unverified <= MAX_UNVERIFIED_HANDSHAKES, "{s:?}");
            assert_eq!(s.pending_verified, 0);
        }
        let s = state.stats();
        assert_eq!(s.pending_unverified, MAX_UNVERIFIED_HANDSHAKES);
        // 最舊的被踢掉，最新的還在
        let oldest_kept = total - MAX_UNVERIFIED_HANDSHAKES;
        assert!(!state.peers.contains_key(&fake_peer(0, 5000)));
        assert!(
            !state
                .peers
                .contains_key(&fake_peer(oldest_kept as u32 - 1, 5000))
        );
        assert!(
            state
                .peers
                .contains_key(&fake_peer(oldest_kept as u32, 5000))
        );
        assert!(state.peers.contains_key(&fake_peer(total as u32 - 1, 5000)));
        // 被踢掉的位址整個移除，不留空的 slot
        assert_eq!(state.peers.len(), MAX_UNVERIFIED_HANDSHAKES);
    }

    #[test]
    fn 同一個來源_ip_的未通過_cookie_會話有上限且只踢自己的() {
        let (mut state, client_shared) = new_state();
        let t0 = Instant::now();
        let ch = client_hello_of(&client_shared, t0);

        // 另一個 IP 先放兩個，確認不會被這個 IP 的洪水擠掉
        let bystander_a = fake_peer(900, 1111);
        let bystander_b = fake_peer(900, 2222);
        state.on_datagram(bystander_a, &ch, t0);
        state.on_datagram(bystander_b, &ch, t0);

        // 同一個 IP 換 40 個來源埠
        for i in 0..40u16 {
            let now = t0 + Duration::from_millis(u64::from(i) + 1);
            state.on_datagram(fake_peer(7, 6000 + i), &ch, now);
        }
        let same_ip = state
            .peers
            .keys()
            .filter(|p| p.ip() == fake_peer(7, 0).ip())
            .count();
        assert_eq!(same_ip, MAX_UNVERIFIED_PER_IP);
        // 留下的是最新的幾個
        assert!(state.peers.contains_key(&fake_peer(7, 6039)));
        assert!(!state.peers.contains_key(&fake_peer(7, 6000)));
        assert!(state.peers.contains_key(&bystander_a));
        assert!(state.peers.contains_key(&bystander_b));
        assert_eq!(state.stats().pending_unverified, MAX_UNVERIFIED_PER_IP + 2);
    }

    #[test]
    fn 未通過_cookie_的會話在短逾時後被清掉() {
        let (mut state, client_shared) = new_state();
        let t0 = Instant::now();
        let ch = client_hello_of(&client_shared, t0);

        state.on_datagram(fake_peer(1, 5000), &ch, t0);
        state.on_datagram(fake_peer(2, 5000), &ch, t0 + Duration::from_secs(2));
        assert_eq!(state.stats().pending_unverified, 2);
        // 喚醒時間不會晚於最舊會話的到期時間
        assert!(state.next_wake().unwrap() <= t0 + UNVERIFIED_TTL);

        // 差一點到期：都還在
        state.on_timer(t0 + UNVERIFIED_TTL - Duration::from_millis(1));
        assert_eq!(state.stats().pending_unverified, 2);
        // 最舊的到期：只清它，另一個還在
        state.on_timer(t0 + UNVERIFIED_TTL);
        assert_eq!(state.stats().pending_unverified, 1);
        assert!(!state.peers.contains_key(&fake_peer(1, 5000)));
        assert!(state.peers.contains_key(&fake_peer(2, 5000)));
        // 第二個也到期，全部清空、不留 slot
        state.on_timer(t0 + Duration::from_secs(2) + UNVERIFIED_TTL);
        assert_eq!(state.stats(), ServerStats::default());
        assert!(state.peers.is_empty());
        // 到期是安靜的：不發 Rejected 事件
        assert!(state.take_events().is_empty());
    }

    #[test]
    fn 洪水不影響已通過_cookie_的握手與使用中的連線() {
        let (mut state, client_shared) = new_state();
        let t0 = Instant::now();
        let ch = client_hello_of(&client_shared, t0);

        // 一個已建立的連線、兩個停在「已通過 cookie」的握手
        let established_peer = fake_peer(1, 5000);
        let mut established = start_client(&client_shared, t0);
        pump(&mut state, &mut established, established_peer, t0);
        assert_eq!(state.stats().active, 1);
        let _stalled_a =
            handshake_until_cookie_verified(&mut state, &client_shared, fake_peer(2, 5000), t0);
        let _stalled_b =
            handshake_until_cookie_verified(&mut state, &client_shared, fake_peer(3, 5000), t0);
        assert_eq!(state.stats().pending_verified, 2);

        // 洪水（偽造來源）打滿「尚未通過 cookie」的池子，而且同一個位址的 active 也被打了無 cookie 的 ClientHello
        for i in 0..400u32 {
            state.on_datagram(
                fake_peer(100 + i, 7000),
                &ch,
                t0 + Duration::from_millis(u64::from(i)),
            );
        }
        state.on_datagram(established_peer, &ch, t0 + Duration::from_millis(500));

        let s = state.stats();
        assert_eq!(s.active, 1, "使用中的連線不受影響");
        assert_eq!(s.pending_verified, 2, "已通過 cookie 的握手不受影響");
        assert_eq!(s.pending_unverified, MAX_UNVERIFIED_HANDSHAKES);
        // 同一位址的偽造 ClientHello 只會多出一個 pending，使用中的連線照樣能送資料
        assert!(state.peers[&established_peer].active.is_some());
        assert!(state.peers[&established_peer].pending.is_some());
        let out = state.send_active(established_peer, b"still-alive").unwrap();
        assert!(!out.packets.is_empty());
    }

    #[test]
    fn 已通過_cookie_的池子滿了踢最舊的而且發事件() {
        let (mut state, client_shared) = new_state();
        let t0 = Instant::now();
        let mut clients = Vec::new();
        for i in 0..=MAX_PENDING_HANDSHAKES as u32 {
            let now = t0 + Duration::from_millis(u64::from(i));
            clients.push(handshake_until_cookie_verified(
                &mut state,
                &client_shared,
                fake_peer(i, 5000),
                now,
            ));
            assert!(state.stats().pending_verified <= MAX_PENDING_HANDSHAKES);
        }
        let s = state.stats();
        assert_eq!(s.pending_verified, MAX_PENDING_HANDSHAKES);
        assert_eq!(s.pending_unverified, 0);
        // 最舊的（第 0 個）被擠掉，最新的在
        assert!(!state.peers.contains_key(&fake_peer(0, 5000)));
        assert!(
            state
                .peers
                .contains_key(&fake_peer(MAX_PENDING_HANDSHAKES as u32, 5000))
        );
        let events = state.take_events();
        assert!(
            events.iter().any(
                |e| matches!(e, ServerEvent::Rejected { peer, .. } if *peer == fake_peer(0, 5000))
            ),
            "被擠掉的握手應發 Rejected 事件：{events:?}"
        );
    }

    #[test]
    fn 已通過_cookie_的會話同一個_ip_有上限且只踢自己的() {
        let (mut state, client_shared) = new_state();
        let t0 = Instant::now();
        // 另一個 IP 早先已通過 cookie 的握手
        let bystander = fake_peer(1, 5000);
        let _keep = handshake_until_cookie_verified(&mut state, &client_shared, bystander, t0);

        // 同一個 IP 換 20 個埠，每個都通過 cookie 但不完成握手
        let mut clients = Vec::new();
        for i in 0..20u16 {
            let now = t0 + Duration::from_millis(u64::from(i) + 1);
            clients.push(handshake_until_cookie_verified(
                &mut state,
                &client_shared,
                fake_peer(7, 6000 + i),
                now,
            ));
            assert!(
                state.book.verified_per_ip[&fake_peer(7, 0).ip()] <= MAX_VERIFIED_PER_IP,
                "第 {i} 個之後超過每 IP 上限"
            );
        }
        let same_ip: Vec<u16> = state
            .peers
            .keys()
            .filter(|p| p.ip() == fake_peer(7, 0).ip())
            .map(|p| p.port())
            .collect();
        assert_eq!(same_ip.len(), MAX_VERIFIED_PER_IP, "{same_ip:?}");
        // 留下的是最新的幾個
        for i in 20 - MAX_VERIFIED_PER_IP as u16..20 {
            assert!(state.peers.contains_key(&fake_peer(7, 6000 + i)));
        }
        assert!(
            state.peers.contains_key(&bystander),
            "別的 IP 的握手不受影響"
        );
        assert_eq!(state.stats().pending_verified, MAX_VERIFIED_PER_IP + 1);
        // 被踢掉的 verified 會話都發了 Rejected
        let rejected = state
            .take_events()
            .iter()
            .filter(|e| matches!(e, ServerEvent::Rejected { peer, .. } if peer.ip() == fake_peer(7, 0).ip()))
            .count();
        assert_eq!(rejected, 20 - MAX_VERIFIED_PER_IP);
    }

    #[test]
    fn 已通過_cookie_的全域池子滿了踢占最多名額的_ip_裡最舊的() {
        let (mut state, client_shared) = new_state();
        let t0 = Instant::now();
        let mut clients = Vec::new();
        let mut n = 0u64;
        let mut verify = |state: &mut ServerState, peer: SocketAddr| {
            n += 1;
            clients.push(handshake_until_cookie_verified(
                state,
                &client_shared,
                peer,
                t0 + Duration::from_millis(n),
            ));
        };

        // 全域最舊的：單獨一個 IP 的一個握手
        let global_oldest = fake_peer(1, 5000);
        verify(&mut state, global_oldest);
        // 占最多名額的 IP：4 個（剛好是每 IP 上限），它最舊的那個不是全域最舊
        for i in 0..MAX_VERIFIED_PER_IP as u16 {
            verify(&mut state, fake_peer(2, 6000 + i));
        }
        // 其餘各占一個名額的 IP，把全域池子填到剛好滿
        let singles = MAX_PENDING_HANDSHAKES - 1 - MAX_VERIFIED_PER_IP;
        for i in 0..singles as u32 {
            verify(&mut state, fake_peer(10 + i, 5000));
        }
        assert_eq!(state.stats().pending_verified, MAX_PENDING_HANDSHAKES);
        assert!(state.take_events().is_empty(), "還沒滿，不應有人被踢");

        // 再來一個新 IP 的握手：踢的是「占最多名額的 IP」裡最舊的，不是全域最舊的
        let newcomer = fake_peer(100, 5000);
        verify(&mut state, newcomer);
        assert_eq!(state.stats().pending_verified, MAX_PENDING_HANDSHAKES);
        assert!(!state.peers.contains_key(&fake_peer(2, 6000)));
        assert!(state.peers.contains_key(&fake_peer(2, 6001)));
        assert!(state.peers.contains_key(&global_oldest));
        assert!(state.peers.contains_key(&newcomer));
        let events = state.take_events();
        assert_eq!(events.len(), 1, "{events:?}");
        assert!(
            matches!(&events[0], ServerEvent::Rejected { peer, .. } if *peer == fake_peer(2, 6000)),
            "{events:?}"
        );
    }

    #[test]
    fn 已有使用中連線的位址收到無_cookie_的_clienthello_不影響連線() {
        let (mut state, client_shared) = new_state();
        let now = Instant::now();
        let peer = fake_peer(1, 5000);
        let ch = client_hello_of(&client_shared, now);

        let mut client = start_client(&client_shared, now);
        pump(&mut state, &mut client, peer, now);
        assert_eq!(state.stats().active, 1);

        // 偽造的 ClientHello：只多一個尚未通過 cookie 的 pending，active 不動
        let out = state.on_datagram(peer, &ch, now).unwrap();
        assert!(!out.packets.is_empty(), "pending 會回 HelloRetryRequest");
        assert!(
            out.events.is_empty(),
            "不應有 Connected／Closed／Rejected：{:?}",
            out.events
        );
        assert_eq!(
            state.stats(),
            ServerStats {
                active: 1,
                pending_unverified: 1,
                pending_verified: 0
            }
        );

        // 使用中的連線雙向都還能收送資料
        client.send(b"c2s").unwrap();
        let drained = client.drain().unwrap();
        let mut got = Vec::new();
        for p in &drained.packets {
            got.extend(state.on_datagram(peer, p, now).unwrap().app);
        }
        assert_eq!(got, vec![b"c2s".to_vec()]);
        let out = state.send_active(peer, b"s2c").unwrap();
        for p in &out.packets {
            client.handle_datagram(p, now).unwrap();
        }
        assert_eq!(client.drain().unwrap().app, vec![b"s2c".to_vec()]);
    }
}
