//! 後台的登入與操作紀錄：附加式 JSON Lines 檔（`<data_dir>/admin-audit.jsonl`），一行一筆。
//!
//! - 只寫在 controller 的資料目錄；不出現在任何公開端點，只有通過後台驗證的 `GET /api/admin/audit` 讀得到。
//! - 檔案超過 1 MB 就改名成 `.1`（只留一份舊檔，舊的 `.1` 被蓋掉）再開新檔。
//! - 寫入失敗只記一行警告，不影響後台操作。寫入靠一把鎖串起來（併發安全）；每筆都是一次短的附加寫入。
//! - 來源位址只留前段：IPv4 留前兩段（`203.0.x.x`），IPv6 留前三組（`2001:db8:1::`）；不存完整位址。
//!
//! 事件定義：
//! - `login`：Access 驗證是無狀態的（每個請求都帶 JWT），所以「登入」＝「這張 JWT 第一次被看到」，
//!   以（帳號、JWT 簽發時間）在記憶體去重（最多 500 筆，滿了丟最舊的）。controller 重啟後
//!   同一張 JWT 會再記一次，這是可以接受的誤差。本機沒有登入這件事：第一次打後台時記一筆「本機存取」，
//!   30 分鐘內不重複。
//! - `denied`：帶了 JWT 但驗不過或帳號不在名單。沒帶 JWT 的外部請求（掃描器）不記。每分鐘最多記 10 筆，
//!   超過的丟掉，下一分鐘（有任何紀錄動作時）補一筆「另有 N 筆被拒未記」。
//! - `action`：每個會改變狀態的後台端點成功時記一筆（呼叫 [`Audit::action`]）。
//! - `logout`：後台頁面按登出時呼叫 `POST /api/admin/logout` 記一筆。

use std::collections::{HashSet, VecDeque};
use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Write};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::http::HeaderMap;
use serde::{Deserialize, Serialize};

use crate::access::Role;
use crate::admin_auth::AdminIdentity;

/// 紀錄檔名（放在資料目錄）。
pub const FILE_NAME: &str = "admin-audit.jsonl";
/// 超過這個大小就輪替。
const MAX_BYTES: u64 = 1024 * 1024;
/// 登入去重表上限。
const LOGIN_DEDUPE_MAX: usize = 500;
/// 本機存取重複記錄的最短間隔。
const LOCAL_EVERY_MS: u64 = 30 * 60 * 1000;
/// 每分鐘最多記幾筆被拒。
const DENIED_PER_MINUTE: u32 = 10;
/// 讀取筆數上限與預設。
pub const LIMIT_MAX: usize = 200;
pub const LIMIT_DEFAULT: usize = 50;

/// 本機的帳號與來源都寫這個。
const LOCAL: &str = "本機";
/// 讀不出來源位址時寫這個。
const UNKNOWN: &str = "未知";

/// 紀錄類型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Login,
    Logout,
    Denied,
    Action,
}

/// 一筆紀錄。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// UTC，RFC 3339（例如 `2026-12-17T08:30:00Z`）。
    pub ts: String,
    pub kind: Kind,
    /// Access JWT 裡的信箱；本機寫「本機」。
    pub account: String,
    /// 角色：站長／操作員／本機；舊紀錄沒有這個欄位（讀成空字串），被拒但身分不明的也是空字串。
    #[serde(default)]
    pub role: String,
    /// 位址前段；本機寫「本機」。
    pub source: String,
    /// 人看得懂的內容。
    pub detail: String,
}

/// 時鐘（unix 毫秒），測試可注入。
type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

#[derive(Default)]
struct Mem {
    seen: HashSet<String>,
    order: VecDeque<String>,
    local_last_ms: Option<u64>,
    denied_minute: u64,
    denied_count: u32,
    denied_dropped: u32,
}

pub struct Audit {
    path: PathBuf,
    max_bytes: u64,
    clock: Clock,
    /// 寫檔鎖：同一時間只有一個寫入者（含輪替）。
    io: Mutex<()>,
    mem: Mutex<Mem>,
}

impl Audit {
    /// 正式用：紀錄檔放在 `data_dir`。
    pub fn open(data_dir: &Path) -> Self {
        Self::with_parts(data_dir.join(FILE_NAME), MAX_BYTES, Arc::new(system_ms))
    }

    pub fn with_parts(path: PathBuf, max_bytes: u64, clock: Clock) -> Self {
        Self {
            path,
            max_bytes,
            clock,
            io: Mutex::new(()),
            mem: Mutex::new(Mem::default()),
        }
    }

    fn now_ms(&self) -> u64 {
        (self.clock)()
    }

    // ---------- 寫入 ----------

    /// 登入：同一組（帳號、`stamp`）只記一次。`stamp` 是 JWT 的簽發時間字串。
    pub fn login(&self, account: &str, role: &str, stamp: &str, source: &str) {
        self.flush_denied_summary();
        let key = format!("{account}|{stamp}");
        {
            let mut m = lock(&self.mem);
            if m.seen.contains(&key) {
                return;
            }
            m.seen.insert(key.clone());
            m.order.push_back(key);
            while m.order.len() > LOGIN_DEDUPE_MAX {
                if let Some(old) = m.order.pop_front() {
                    m.seen.remove(&old);
                }
            }
        }
        self.append(Kind::Login, account, role, source, "登入後台".to_owned());
    }

    /// 本機存取：第一次記一筆，30 分鐘內不重複。
    pub fn local_access(&self) {
        let now = self.now_ms();
        {
            let mut m = lock(&self.mem);
            if m.local_last_ms
                .is_some_and(|t| now.saturating_sub(t) < LOCAL_EVERY_MS)
            {
                return;
            }
            m.local_last_ms = Some(now);
        }
        self.flush_denied_summary();
        self.append(Kind::Login, LOCAL, LOCAL, LOCAL, "本機存取".to_owned());
    }

    /// 被拒：`reason` 只寫原因類別，不可帶 JWT 內容。每分鐘最多 10 筆。
    pub fn denied(&self, reason: &str, account: Option<&str>, role: &str, source: &str) {
        self.flush_denied_summary();
        let minute = self.now_ms() / 60_000;
        {
            let mut m = lock(&self.mem);
            if m.denied_minute != minute {
                m.denied_minute = minute;
                m.denied_count = 0;
            }
            if m.denied_count >= DENIED_PER_MINUTE {
                m.denied_dropped += 1;
                return;
            }
            m.denied_count += 1;
        }
        self.append(
            Kind::Denied,
            account.unwrap_or(UNKNOWN),
            role,
            source,
            reason.to_owned(),
        );
    }

    /// 後台操作成功（會改變狀態的端點都呼叫這個）。`detail` 用人看得懂的中文。
    pub fn action(&self, who: &AdminIdentity, headers: &HeaderMap, detail: impl Into<String>) {
        self.flush_denied_summary();
        let (account, source) = who_and_source(who, headers);
        let role = Role::label_of(who);
        self.append(Kind::Action, &account, role, &source, detail.into());
    }

    pub fn logout(&self, who: &AdminIdentity, headers: &HeaderMap) {
        self.flush_denied_summary();
        let (account, source) = who_and_source(who, headers);
        let role = Role::label_of(who);
        self.append(Kind::Logout, &account, role, &source, "登出後台".to_owned());
    }

    /// 上一個一分鐘窗口有丟掉的被拒筆數：補一筆摘要。
    fn flush_denied_summary(&self) {
        let minute = self.now_ms() / 60_000;
        let dropped = {
            let mut m = lock(&self.mem);
            if m.denied_dropped == 0 || m.denied_minute == minute {
                return;
            }
            std::mem::take(&mut m.denied_dropped)
        };
        self.append(
            Kind::Denied,
            "—",
            "",
            "—",
            format!("另有 {dropped} 筆被拒未記"),
        );
    }

    fn append(&self, kind: Kind, account: &str, role: &str, source: &str, detail: String) {
        let rec = Record {
            ts: rfc3339(self.now_ms()),
            kind,
            account: account.to_owned(),
            role: role.to_owned(),
            source: source.to_owned(),
            detail,
        };
        if let Err(e) = self.write_line(&rec) {
            tracing::warn!("後台紀錄寫入失敗：{e}");
        }
    }

    fn write_line(&self, rec: &Record) -> std::io::Result<()> {
        let mut line = serde_json::to_string(rec).map_err(std::io::Error::other)?;
        line.push('\n');
        let _guard = lock(&self.io);
        if std::fs::metadata(&self.path).is_ok_and(|m| m.len() + line.len() as u64 > self.max_bytes)
        {
            let old = rotated_path(&self.path);
            // Windows 的 rename 不會蓋掉既有檔案，先刪舊的
            let _ = std::fs::remove_file(&old);
            std::fs::rename(&self.path, &old)?;
        }
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        f.write_all(line.as_bytes())
    }

    // ---------- 讀取 ----------

    /// 最新的 `limit` 筆（新的在前）。`limit` 夾在 1..=200。壞掉的行略過。
    pub fn recent(&self, limit: usize) -> Vec<Record> {
        self.read_newest(limit.clamp(1, LIMIT_MAX))
    }

    /// 兩個檔裡所有的紀錄（新的在前），給整理帳號清單用。
    pub fn scan(&self) -> Vec<Record> {
        self.read_newest(usize::MAX)
    }

    fn read_newest(&self, limit: usize) -> Vec<Record> {
        self.flush_denied_summary();
        let _guard = lock(&self.io);
        let mut out = Vec::new();
        // 先讀現行檔，不夠再讀舊檔
        for path in [self.path.clone(), rotated_path(&self.path)] {
            let Ok(f) = std::fs::File::open(&path) else {
                continue;
            };
            let mut recs: Vec<Record> = BufReader::new(f)
                .lines()
                .map_while(Result::ok)
                .filter_map(|l| serde_json::from_str(&l).ok())
                .collect();
            recs.reverse();
            out.extend(recs);
            if out.len() >= limit {
                break;
            }
        }
        out.truncate(limit);
        out
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn rotated_path(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".1");
    PathBuf::from(s)
}

fn system_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// 這個身分的（帳號，來源）。本機兩個都是「本機」。
fn who_and_source(who: &AdminIdentity, headers: &HeaderMap) -> (String, String) {
    match who {
        AdminIdentity::Local => (LOCAL.to_owned(), LOCAL.to_owned()),
        other => (other.label().to_owned(), source_of(headers)),
    }
}

/// 外部請求的來源：`cf-connecting-ip` 的前段；沒有或讀不懂寫「未知」。
pub fn source_of(headers: &HeaderMap) -> String {
    headers
        .get("cf-connecting-ip")
        .and_then(|v| v.to_str().ok())
        .map_or_else(|| UNKNOWN.to_owned(), mask_ip)
}

/// 位址只留前段：IPv4 前兩段，IPv6 前三組。
pub fn mask_ip(raw: &str) -> String {
    match raw.trim().parse::<IpAddr>() {
        Ok(IpAddr::V4(v4)) => {
            let o = v4.octets();
            format!("{}.{}.x.x", o[0], o[1])
        }
        Ok(IpAddr::V6(v6)) => {
            let s = v6.segments();
            format!("{:x}:{:x}:{:x}::", s[0], s[1], s[2])
        }
        Err(_) => UNKNOWN.to_owned(),
    }
}

/// unix 毫秒 → `YYYY-MM-DDTHH:MM:SSZ`（UTC；日期換算用 Howard Hinnant 的 civil_from_days）。
fn rfc3339(ms: u64) -> String {
    let secs = ms / 1000;
    let days = i64::try_from(secs / 86_400).unwrap_or(0);
    let rem = secs % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use axum::http::HeaderValue;

    use super::*;
    use crate::experiment::test_support::{TempDir, temp_dir};

    /// 2026-12-17T00:00:00Z
    const T0: u64 = 1_797_465_600_000;

    fn make(max_bytes: u64) -> (TempDir, Audit, Arc<AtomicU64>) {
        let dir = temp_dir("audit");
        let now = Arc::new(AtomicU64::new(T0));
        let n = now.clone();
        let a = Audit::with_parts(
            dir.join(FILE_NAME),
            max_bytes,
            Arc::new(move || n.load(Ordering::SeqCst)),
        );
        (dir, a, now)
    }

    fn owner() -> AdminIdentity {
        AdminIdentity::Owner {
            email: "someone@example.com".into(),
        }
    }

    fn ext_headers() -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert("cf-connecting-ip", HeaderValue::from_static("203.0.113.9"));
        h
    }

    #[test]
    fn rfc3339_格式() {
        assert_eq!(rfc3339(T0), "2026-12-17T00:00:00Z");
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
        // 閏日與一天內的時間
        assert_eq!(rfc3339(1_709_210_096_000), "2024-02-29T12:34:56Z");
    }

    #[test]
    fn 位址只留前段() {
        assert_eq!(mask_ip("203.0.113.9"), "203.0.x.x");
        assert_eq!(mask_ip("2001:db8:abcd:12:3456::1"), "2001:db8:abcd::");
        assert_eq!(mask_ip("not an ip"), UNKNOWN);
        assert_eq!(source_of(&HeaderMap::new()), UNKNOWN);
        assert_eq!(source_of(&ext_headers()), "203.0.x.x");
    }

    #[test]
    fn 寫入後讀得回來_新的在前_欄位正確() {
        let (_d, a, now) = make(MAX_BYTES);
        a.action(&owner(), &ext_headers(), "鎖定前台控制");
        now.fetch_add(1000, Ordering::SeqCst);
        a.action(&AdminIdentity::Local, &HeaderMap::new(), "重置展示");
        now.fetch_add(1000, Ordering::SeqCst);
        a.logout(&owner(), &ext_headers());

        let r = a.recent(50);
        assert_eq!(r.len(), 3);
        assert_eq!(r[0].kind, Kind::Logout);
        assert_eq!(r[1].detail, "重置展示");
        assert_eq!(
            (r[1].account.as_str(), r[1].source.as_str()),
            ("本機", "本機")
        );
        assert_eq!(r[2].account, "someone@example.com");
        assert_eq!(r[2].source, "203.0.x.x");
        assert_eq!(r[2].ts, "2026-12-17T00:00:00Z");
        // limit 生效
        assert_eq!(a.recent(2).len(), 2);
        assert_eq!(a.recent(2)[0].kind, Kind::Logout);
        // 檔案裡沒有完整位址
        let raw = std::fs::read_to_string(&a.path).unwrap();
        assert!(!raw.contains("203.0.113.9"));
    }

    #[test]
    fn 超過大小輪替_只留一份舊檔() {
        let (_d, a, _) = make(600);
        for i in 0..30 {
            a.action(
                &AdminIdentity::Local,
                &HeaderMap::new(),
                format!("操作 {i}"),
            );
        }
        let old = rotated_path(&a.path);
        assert!(old.exists(), "應該有 .1 舊檔");
        assert!(!rotated_path(&old).exists(), "只留一份舊檔");
        assert!(std::fs::metadata(&a.path).unwrap().len() <= 600);
        // 讀取先新檔後舊檔，順序仍是新的在前
        let r = a.recent(200);
        assert_eq!(r[0].detail, "操作 29");
        assert!(r.len() > 5 && r.len() <= 30);
        for w in r.windows(2) {
            let n = |x: &Record| x.detail.trim_start_matches("操作 ").parse::<i32>().unwrap();
            assert_eq!(n(&w[0]), n(&w[1]) + 1);
        }
    }

    #[test]
    fn 被拒每分鐘最多十筆_下一分鐘補摘要() {
        let (_d, a, now) = make(MAX_BYTES);
        for _ in 0..25 {
            a.denied("JWT 驗證失敗", None, "", "203.0.x.x");
        }
        assert_eq!(a.recent(200).len(), 10);
        // 同一分鐘內讀取不補摘要
        now.fetch_add(61_000, Ordering::SeqCst);
        let r = a.recent(200);
        assert_eq!(r.len(), 11);
        assert_eq!(r[0].detail, "另有 15 筆被拒未記");
        // 新的一分鐘又可以記
        a.denied("帳號不在允許名單", Some("x@example.com"), "", "203.0.x.x");
        assert_eq!(a.recent(200).len(), 12);
    }

    #[test]
    fn 本機存取三十分鐘內只記一筆() {
        let (_d, a, now) = make(MAX_BYTES);
        a.local_access();
        now.fetch_add(29 * 60_000, Ordering::SeqCst);
        a.local_access();
        assert_eq!(a.recent(10).len(), 1);
        now.fetch_add(2 * 60_000, Ordering::SeqCst);
        a.local_access();
        let r = a.recent(10);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].detail, "本機存取");
        assert_eq!(r[0].kind, Kind::Login);
    }

    #[test]
    fn 登入去重_表有上限() {
        let (_d, a, _) = make(MAX_BYTES);
        a.login("a@example.com", "操作員", "100", "203.0.x.x");
        a.login("a@example.com", "操作員", "100", "203.0.x.x");
        assert_eq!(a.recent(10).len(), 1);
        a.login("a@example.com", "操作員", "101", "203.0.x.x");
        assert_eq!(a.recent(10).len(), 2);
        // 塞滿：表不會超過上限，最舊的被丟掉後同一張 JWT 會再記一次
        for i in 0..LOGIN_DEDUPE_MAX {
            a.login("b@example.com", "操作員", &i.to_string(), "203.0.x.x");
        }
        {
            let m = lock(&a.mem);
            assert_eq!(m.order.len(), LOGIN_DEDUPE_MAX);
            assert_eq!(m.seen.len(), LOGIN_DEDUPE_MAX);
        }
        let before = a.recent(200).len();
        a.login("a@example.com", "操作員", "100", "203.0.x.x");
        assert_eq!(a.recent(200).len(), (before + 1).min(LIMIT_MAX));
    }

    #[test]
    fn 舊格式紀錄沒有角色欄位也讀得回來() {
        let (_d, a, _) = make(MAX_BYTES);
        let old = r#"{"ts":"2026-12-16T00:00:00Z","kind":"action","account":"someone@example.com","source":"203.0.x.x","detail":"重置展示"}"#;
        std::fs::write(&a.path, format!("{old}\n")).unwrap();
        a.action(&owner(), &ext_headers(), "鎖定前台控制");
        let r = a.recent(10);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].role, "站長");
        assert_eq!(r[1].role, "");
        assert_eq!(a.scan().len(), 2);
    }

    #[test]
    fn 寫入失敗不會_panic() {
        let dir = temp_dir("audit-bad");
        // 路徑是個資料夾：開檔一定失敗
        let a = Audit::with_parts(dir.to_path_buf(), MAX_BYTES, Arc::new(|| T0));
        a.action(&AdminIdentity::Local, &HeaderMap::new(), "x");
        assert!(a.recent(10).is_empty());
    }
}
