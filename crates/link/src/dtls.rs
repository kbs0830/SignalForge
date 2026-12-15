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

use std::collections::HashMap;
use std::fmt;
use std::io;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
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

/// 同時進行中的新握手上限（防止偽造來源位址灌爆記憶體）。
const MAX_PENDING_HANDSHAKES: usize = 64;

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
}

impl fmt::Debug for DtlsConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DtlsConfig")
            .field("identity", &self.identity)
            .field("peer_sha256", &fingerprint_hex(&self.peer_sha256))
            .field("timing", &self.timing)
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
        }
    }

    /// 取代計時參數。
    pub fn with_timing(mut self, timing: Timing) -> Self {
        self.timing = timing;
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
        let cfg = dimpl::Config::builder()
            // 不降級：把 DTLS 1.2 的 cipher suite 全部關掉，只剩 DTLS 1.3。
            .dtls12_cipher_suites(&[])
            // server 一律要求 client 憑證（雙向驗證）；對 client 角色沒有影響。
            .require_client_certificate(true)
            // 要求 cookie 往返（DTLS 1.3 的 HelloRetryRequest），擋掉偽造來源位址的放大與耗資源。
            .use_server_cookie(true)
            .flight_start_rto(self.timing.flight_start_rto)
            .flight_retries(self.timing.flight_retries)
            .handshake_timeout(self.timing.handshake_timeout)
            .build()?;
        Ok(Arc::new(cfg))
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

/// 單一連線的狀態機。任何錯誤都是致命的：呼叫端必須丟棄這個會話。
struct Session {
    dtls: Dtls,
    shared: Arc<Shared>,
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
                Output::Packet(p) => out.packets.push(p.to_vec()),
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
}

/// DTLS 1.3 server：以對端 `SocketAddr` 區分連線。
///
/// 同一個對端位址可同時有「使用中」與「新握手中」兩條會話；新握手通過驗證後才取代舊連線，
/// 所以偽造的 ClientHello 無法踢掉既有連線。丟棄時背景工作結束。
pub struct DtlsServer {
    cmd: mpsc::Sender<ServerCmd>,
    incoming: mpsc::Receiver<(SocketAddr, Vec<u8>)>,
    events: broadcast::Sender<ServerEvent>,
    local_addr: SocketAddr,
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
        tokio::spawn(server_task(socket, shared, cmd_rx, app_tx, ev_tx.clone()));
        info!(addr = %local_addr, "DTLS server 開始監聽");
        Ok(Self {
            cmd: cmd_tx,
            incoming: app_rx,
            events: ev_tx,
            local_addr,
        })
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

    /// 把會話的錯誤轉成事件並丟棄該會話。
    fn reject(peer: SocketAddr, e: &LinkError, out: &mut SlotOutput) {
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
                Err(e) => Self::reject(peer, &e, out),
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
                Err(e) => Self::reject(peer, &e, out),
            }
        }
    }

    /// 收到一個 datagram：依紀錄種類決定交給哪條會話。
    fn on_datagram(
        &mut self,
        shared: &Arc<Shared>,
        peer: SocketAddr,
        data: &[u8],
        now: Instant,
        out: &mut SlotOutput,
    ) {
        use crate::inspect::{is_client_hello, is_unified_header, unified_epoch_bits};

        let first = data.first().copied().unwrap_or(0);
        if is_unified_header(first) {
            // 密文紀錄。兩條會話並存時，握手 epoch（2）屬於新握手，其他屬於使用中的連線。
            let to_pending = match (self.active.is_some(), self.pending.is_some()) {
                (true, true) => unified_epoch_bits(first) == 2,
                (false, true) => true,
                _ => false,
            };
            let target = if to_pending {
                &mut self.pending
            } else {
                &mut self.active
            };
            if let Some(s) = target
                && let Err(e) = s.handle_datagram(data, now)
            {
                *target = None;
                Self::reject(peer, &e, out);
            }
            return;
        }

        // 明文紀錄：只有握手（ClientHello 與其重傳）會走這條，一律交給新握手的會話，
        // 不會碰到使用中的連線。
        if self.pending.is_none() {
            if !is_client_hello(data) {
                trace!(peer = %peer, "忽略非 ClientHello 的明文 datagram");
                return;
            }
            self.pending = Some(Session::new(shared, false, now));
        }
        if let Some(s) = &mut self.pending
            && let Err(e) = s.handle_datagram(data, now)
        {
            self.pending = None;
            Self::reject(peer, &e, out);
        }
    }

    /// 時間推進。
    fn on_timeout(&mut self, peer: SocketAddr, now: Instant, out: &mut SlotOutput) {
        for target in [&mut self.pending, &mut self.active] {
            if let Some(s) = target
                && s.next_timeout.is_some_and(|t| t <= now)
                && let Err(e) = s.handle_timeout(now)
            {
                *target = None;
                Self::reject(peer, &e, out);
            }
        }
    }
}

async fn server_task(
    socket: UdpSocket,
    shared: Arc<Shared>,
    mut cmd_rx: mpsc::Receiver<ServerCmd>,
    app_tx: mpsc::Sender<(SocketAddr, Vec<u8>)>,
    events: broadcast::Sender<ServerEvent>,
) {
    let mut peers: HashMap<SocketAddr, Slot> = HashMap::new();
    let mut rbuf = vec![0u8; 4096];

    loop {
        let wake = peers
            .values()
            .flat_map(Slot::sessions)
            .filter_map(|s| s.next_timeout)
            .min();

        // 這一輪被動到的位址與它的輸出。
        let mut touched: Option<(SocketAddr, SlotOutput)> = None;
        let mut timed_out = false;

        tokio::select! {
            r = socket.recv_from(&mut rbuf) => match r {
                Ok((n, peer)) => {
                    let now = Instant::now();
                    let pending_count = peers.values().filter(|s| s.pending.is_some()).count();
                    let is_new_handshake = peers.get(&peer).is_none_or(|s| s.pending.is_none());
                    let first = rbuf.first().copied().unwrap_or(0);
                    // 新握手的名額已滿：只擋「會開新握手」的明文 ClientHello。
                    if !crate::inspect::is_unified_header(first)
                        && is_new_handshake
                        && pending_count >= MAX_PENDING_HANDSHAKES
                    {
                        warn!(peer = %peer, "同時進行的握手數已達上限，丟棄 ClientHello");
                    } else if crate::inspect::is_unified_header(first) && !peers.contains_key(&peer) {
                        trace!(peer = %peer, "忽略未知對端的密文 datagram");
                    } else {
                        let slot = peers.entry(peer).or_default();
                        let mut out = SlotOutput::default();
                        slot.on_datagram(&shared, peer, &rbuf[..n], now, &mut out);
                        touched = Some((peer, out));
                    }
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
                    let result = match peers.get_mut(&peer).and_then(|s| s.active.as_mut()) {
                        Some(s) => s.send(&data),
                        None => Err(LinkError::NoSession(peer)),
                    };
                    let failed = result.is_err();
                    let _ = reply.send(result);
                    if !failed {
                        touched = Some((peer, SlotOutput::default()));
                    }
                }
                None => {
                    // 上層丟棄了 server：對所有使用中的連線送 close_notify 後結束。
                    for (peer, slot) in peers.iter_mut() {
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
            let now = Instant::now();
            let addrs: Vec<SocketAddr> = peers.keys().copied().collect();
            for peer in addrs {
                let mut out = SlotOutput::default();
                if let Some(slot) = peers.get_mut(&peer) {
                    slot.on_timeout(peer, now, &mut out);
                }
                flush_slot(&socket, &mut peers, peer, out, &app_tx, &events).await;
            }
        }
        if let Some((peer, out)) = touched {
            flush_slot(&socket, &mut peers, peer, out, &app_tx, &events).await;
        }
    }
}

/// 取乾淨該位址的會話輸出，送出封包、交付資料、發出事件，位址沒有任何會話時移除。
async fn flush_slot(
    socket: &UdpSocket,
    peers: &mut HashMap<SocketAddr, Slot>,
    peer: SocketAddr,
    mut out: SlotOutput,
    app_tx: &mpsc::Sender<(SocketAddr, Vec<u8>)>,
    events: &broadcast::Sender<ServerEvent>,
) {
    if let Some(slot) = peers.get_mut(&peer) {
        slot.drain(peer, &mut out);
        if slot.is_empty() {
            peers.remove(&peer);
        }
    }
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
}
