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
//!
//! 分類（`category`，後台紀錄區的四個分頁）：
//! - `login` 登入：登入、登出、被拒（存取被拒也算身分這一類）。
//! - `live` 即時路況操作：內容以「前台：」開頭（號誌、速度、車流、道路、救護車、行人、重置車輛）。
//! - `admin` 後台操作：其餘的 `action`（鎖定前台、開關實驗室、配時、模擬斷線、重置展示、執行實驗、停用／啟用帳號）。
//! - `lab` 實驗室操作：內容以「實驗室：」開頭；已登入的人寫進主紀錄檔，訪客寫進另一個檔
//!   （`admin-audit-visitor.jsonl`，只留最近 [`VISITOR_KEEP`] 筆），訪客再多也擠不掉登入帳號的紀錄。
//!
//! 舊紀錄沒有 `category` 欄位：讀進來時照 `kind` 與內容歸類（[`classify`]），不改檔案、不遺失。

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

/// 訪客實驗室紀錄的檔名與保留筆數（超過就丟最舊的）。
pub const VISITOR_FILE: &str = "admin-audit-visitor.jsonl";
pub const VISITOR_KEEP: usize = 2000;
/// 訪客檔多到這個筆數才整理一次（一次丟到只剩 [`VISITOR_KEEP`]），不用每筆都重寫檔。
const VISITOR_TRIM_AT: usize = VISITOR_KEEP + 200;
/// 訪客的帳號與角色欄都寫這個。
pub const VISITOR: &str = "訪客";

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

/// 紀錄分類（後台紀錄區的分頁）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    Login,
    Live,
    Admin,
    Lab,
}

impl Category {
    /// 查詢參數的值（`all` 或不帶＝不篩選，回 `None`）；不認得的值回 `Err`。
    pub fn parse(s: &str) -> Result<Option<Self>, ()> {
        match s {
            "" | "all" => Ok(None),
            "login" => Ok(Some(Self::Login)),
            "live" => Ok(Some(Self::Live)),
            "admin" => Ok(Some(Self::Admin)),
            "lab" => Ok(Some(Self::Lab)),
            _ => Err(()),
        }
    }
}

/// 依類型與內容歸類（舊紀錄沒有分類欄位時用；新紀錄寫入時也用同一個規則）。
pub fn classify(kind: Kind, detail: &str) -> Category {
    match kind {
        Kind::Login | Kind::Logout | Kind::Denied => Category::Login,
        Kind::Action if detail.starts_with("實驗室：") => Category::Lab,
        Kind::Action if detail.starts_with("前台：") => Category::Live,
        Kind::Action => Category::Admin,
    }
}

/// 各分類的筆數。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Counts {
    pub all: usize,
    pub login: usize,
    pub live: usize,
    pub admin: usize,
    pub lab: usize,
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
    /// 分類；舊紀錄沒有這個欄位，讀進來時由 [`Record::normalized`] 補上。
    #[serde(default)]
    pub category: Option<Category>,
}

impl Record {
    /// 沒有分類的舊紀錄照內容歸類。
    fn normalized(mut self) -> Self {
        if self.category.is_none() {
            self.category = Some(classify(self.kind, &self.detail));
        }
        self
    }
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
    /// 訪客檔目前的筆數（第一次用到才數）。
    visitor_lines: Option<usize>,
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
        let detail = detail.into();
        self.append(Kind::Action, &account, role, &source, detail);
    }

    /// 訪客在實驗室的操作：寫進另一個檔（只留最近 [`VISITOR_KEEP`] 筆），帳號與角色都寫「訪客」。
    /// `source` 要是已經遮蔽過的位址前段。
    pub fn visitor_lab(&self, source: &str, detail: &str) {
        self.flush_denied_summary();
        let rec = Record {
            ts: rfc3339(self.now_ms()),
            kind: Kind::Action,
            account: VISITOR.to_owned(),
            role: VISITOR.to_owned(),
            source: source.to_owned(),
            detail: detail.to_owned(),
            category: Some(Category::Lab),
        };
        if let Err(e) = self.write_visitor(&rec) {
            tracing::warn!("訪客實驗室紀錄寫入失敗：{e}");
        }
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
            category: Some(classify(kind, &detail)),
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

    fn write_visitor(&self, rec: &Record) -> std::io::Result<()> {
        let mut line = serde_json::to_string(rec).map_err(std::io::Error::other)?;
        line.push('\n');
        let _guard = lock(&self.io);
        let path = self.visitor_path();
        let mut n = lock(&self.mem)
            .visitor_lines
            .unwrap_or_else(|| std::fs::read_to_string(&path).map_or(0, |t| t.lines().count()));
        let mut f = OpenOptions::new().create(true).append(true).open(&path)?;
        f.write_all(line.as_bytes())?;
        drop(f);
        n += 1;
        if n > VISITOR_TRIM_AT {
            // 只留最近 VISITOR_KEEP 筆（整檔重寫；不碰主紀錄檔）
            let text = std::fs::read_to_string(&path)?;
            let all: Vec<&str> = text.lines().collect();
            let keep = &all[all.len().saturating_sub(VISITOR_KEEP)..];
            let mut out = keep.join("\n");
            out.push('\n');
            std::fs::write(&path, out)?;
            n = keep.len();
        }
        lock(&self.mem).visitor_lines = Some(n);
        Ok(())
    }

    fn visitor_path(&self) -> PathBuf {
        self.path.with_file_name(VISITOR_FILE)
    }

    // ---------- 讀取 ----------

    /// 最新的 `limit` 筆（新的在前，含訪客的實驗室紀錄）。`limit` 夾在 1..=200。壞掉的行略過。
    #[cfg(test)]
    pub fn recent(&self, limit: usize) -> Vec<Record> {
        self.query(None, limit).0
    }

    /// 後台紀錄區用：某個分類（`None`＝全部）的最新 `limit` 筆，加上各分類的總筆數。
    pub fn query(&self, category: Option<Category>, limit: usize) -> (Vec<Record>, Counts) {
        let limit = limit.clamp(1, LIMIT_MAX);
        let mut all = self.read_all(true);
        all.sort_by(|a, b| b.ts.cmp(&a.ts)); // 穩定排序：同一秒維持「新的在前」
        let mut counts = Counts {
            all: all.len(),
            ..Counts::default()
        };
        for r in &all {
            match r.category {
                Some(Category::Login) => counts.login += 1,
                Some(Category::Live) => counts.live += 1,
                Some(Category::Admin) => counts.admin += 1,
                _ => counts.lab += 1,
            }
        }
        let out = all
            .into_iter()
            .filter(|r| category.is_none_or(|c| r.category == Some(c)))
            .take(limit)
            .collect();
        (out, counts)
    }

    /// 兩個主紀錄檔裡所有的紀錄（新的在前），給整理帳號清單用（不含訪客）。
    pub fn scan(&self) -> Vec<Record> {
        self.read_all(false)
    }

    /// 讀全部（新的在前；先新檔後舊檔，檔內由後往前）。
    fn read_all(&self, with_visitors: bool) -> Vec<Record> {
        self.flush_denied_summary();
        let _guard = lock(&self.io);
        let mut out = Vec::new();
        let mut paths = vec![self.path.clone(), rotated_path(&self.path)];
        if with_visitors {
            paths.push(self.visitor_path());
        }
        for path in paths {
            let Ok(f) = std::fs::File::open(&path) else {
                continue;
            };
            let mut recs: Vec<Record> = BufReader::new(f)
                .lines()
                .map_while(Result::ok)
                .filter_map(|l| serde_json::from_str::<Record>(&l).ok())
                .map(Record::normalized)
                .collect();
            recs.reverse();
            out.extend(recs);
        }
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

    #[test]
    fn 新紀錄帶分類_舊紀錄照內容歸類() {
        let (_d, a, _) = make(MAX_BYTES);
        // 舊檔：沒有 category 欄位（四種內容各一筆）
        let old = [
            r#"{"ts":"2026-12-10T00:00:00Z","kind":"login","account":"a@example.com","source":"x","detail":"登入後台"}"#,
            r#"{"ts":"2026-12-10T00:00:01Z","kind":"action","account":"a@example.com","source":"x","detail":"前台：速度 4×"}"#,
            r#"{"ts":"2026-12-10T00:00:02Z","kind":"action","account":"a@example.com","source":"x","detail":"鎖定前台控制"}"#,
            r#"{"ts":"2026-12-10T00:00:03Z","kind":"denied","account":"b@example.com","source":"x","detail":"帳號不在允許名單"}"#,
        ];
        std::fs::write(&a.path, old.join("\n") + "\n").unwrap();
        a.action(&owner(), &ext_headers(), "前台：號誌改智慧配時");
        a.action(&owner(), &ext_headers(), "實驗室：速度 32×");
        a.action(&owner(), &ext_headers(), "執行實驗：情境 尖峰不對稱");
        a.logout(&owner(), &ext_headers());
        let (all, c) = a.query(None, 50);
        assert_eq!(all.len(), 8);
        assert_eq!(
            c,
            Counts {
                all: 8,
                login: 3,
                live: 2,
                admin: 2,
                lab: 1
            }
        );
        // 每筆都有分類，篩選只回該類
        assert!(all.iter().all(|r| r.category.is_some()));
        for (cat, n) in [
            (Category::Login, 3),
            (Category::Live, 2),
            (Category::Admin, 2),
            (Category::Lab, 1),
        ] {
            let (r, _) = a.query(Some(cat), 50);
            assert_eq!(r.len(), n, "{cat:?}");
            assert!(r.iter().all(|x| x.category == Some(cat)));
        }
        // 舊檔本身沒被改寫
        let raw = std::fs::read_to_string(&a.path).unwrap();
        assert!(raw.starts_with(old[0]));
        // 帳號清單（scan）仍讀得到舊紀錄
        assert_eq!(a.scan().len(), 8);
    }

    #[test]
    fn 篩選的筆數上限套在篩選之後() {
        let (_d, a, now) = make(MAX_BYTES);
        a.action(&AdminIdentity::Local, &HeaderMap::new(), "鎖定前台控制");
        for i in 0..5 {
            now.fetch_add(1000, Ordering::SeqCst);
            a.action(
                &AdminIdentity::Local,
                &HeaderMap::new(),
                format!("前台：速度 {i}×"),
            );
        }
        let (r, c) = a.query(Some(Category::Admin), 2);
        assert_eq!(r.len(), 1, "後台操作只有一筆，不會被較新的前台操作擠掉");
        assert_eq!((c.all, c.admin, c.live), (6, 1, 5));
    }

    #[test]
    fn 訪客的實驗室紀錄另存一個檔_只留最近兩千筆_不擠掉登入帳號的紀錄() {
        let (_d, a, now) = make(600); // 主紀錄檔很小：一直輪替
        a.action(&owner(), &ext_headers(), "實驗室：選題目 路邊臨停");
        for i in 0..(VISITOR_TRIM_AT + 50) {
            now.fetch_add(10, Ordering::SeqCst);
            a.visitor_lab("203.0.x.x", &format!("實驗室：速度 {i}×"));
        }
        let vpath = a.visitor_path();
        let lines = std::fs::read_to_string(&vpath).unwrap().lines().count();
        assert!((VISITOR_KEEP..=VISITOR_TRIM_AT).contains(&lines), "{lines}");
        // 最舊的訪客紀錄被丟掉、最新的還在
        let (lab, c) = a.query(Some(Category::Lab), 200);
        assert_eq!(
            lab[0].detail,
            format!("實驗室：速度 {}×", VISITOR_TRIM_AT + 49)
        );
        assert_eq!(lab[0].account, VISITOR);
        assert_eq!(lab[0].role, VISITOR);
        assert!(c.lab >= VISITOR_KEEP);
        let raw = std::fs::read_to_string(&vpath).unwrap();
        assert!(!raw.contains("速度 0×"), "最舊的訪客紀錄要被丟掉");
        // 登入帳號的紀錄在主紀錄檔裡，沒被訪客擠掉（用大檔重做一次，確認訪客檔不碰主檔）
        let main = std::fs::read_to_string(&a.path).unwrap_or_default()
            + &std::fs::read_to_string(rotated_path(&a.path)).unwrap_or_default();
        assert!(!main.contains(VISITOR), "訪客紀錄不寫進主紀錄檔");
        assert!(
            a.scan().iter().all(|r| r.account != VISITOR),
            "帳號清單不含訪客"
        );
    }

    #[test]
    fn 訪客紀錄不擠掉登入者紀錄_重啟後筆數接續() {
        let dir = temp_dir("audit-visitor");
        let mk = || Audit::with_parts(dir.join(FILE_NAME), MAX_BYTES, Arc::new(|| T0));
        let a = mk();
        a.action(&owner(), &ext_headers(), "實驗室：重來");
        for i in 0..30 {
            a.visitor_lab("203.0.x.x", &format!("實驗室：車流量 {}%", 30 + i));
        }
        drop(a);
        let b = mk();
        b.visitor_lab("203.0.x.x", "實驗室：暫停");
        let (r, c) = b.query(Some(Category::Lab), 200);
        assert_eq!(c.lab, 32);
        assert!(
            r.iter().any(|x| x.account == "someone@example.com"),
            "登入者的紀錄還在"
        );
        assert_eq!(r.iter().filter(|x| x.account == VISITOR).count(), 31);
    }
}
