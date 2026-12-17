//! 後台權限：站長與操作員兩層，加上站長可以停用的帳號名單，以及前台操作的每帳號限流。
//!
//! - 站長：本機存取，或 Access JWT 的信箱就是 `ADMIN_EMAIL`（[`AdminIdentity::Owner`]）。
//! - 操作員：JWT 驗過、只因為學校網域而通過（[`AdminIdentity::Nkust`]）。
//! - 停用名單存在資料目錄的 `admin-access.json`，重啟後仍有效；
//!   檔案不存在或壞掉時當成「沒有人被停用」（壞掉會記警告），不影響後台開啟。
//!
//! 權限在後端強制（見 `admin.rs` 的 `AdminState::gate`），頁面只是跟著隱藏。

use std::collections::BTreeSet;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use governor::clock::{Clock, DefaultClock};
use governor::{DefaultKeyedRateLimiter, Quota, RateLimiter};
use serde::{Deserialize, Serialize};

use crate::admin_auth::AdminIdentity;
use crate::config::LimitsConfig;

/// 存檔檔名（放在資料目錄）。
pub const FILE_NAME: &str = "admin-access.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Owner,
    Operator,
}

impl Role {
    pub fn of(id: &AdminIdentity) -> Self {
        match id {
            AdminIdentity::Local | AdminIdentity::Owner { .. } => Self::Owner,
            AdminIdentity::Nkust { .. } => Self::Operator,
        }
    }

    /// 紀錄與畫面用的中文標籤（本機另外標）。
    pub fn label_of(id: &AdminIdentity) -> &'static str {
        match id {
            AdminIdentity::Local => "本機",
            AdminIdentity::Owner { .. } => "站長",
            AdminIdentity::Nkust { .. } => "操作員",
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Saved {
    #[serde(default)]
    blocked: BTreeSet<String>,
}

#[derive(Default)]
struct Mem {
    saved: Saved,
}

pub struct AccessControl {
    path: PathBuf,
    owner_email: Option<String>,
    mem: Mutex<Mem>,
}

/// 信箱正規化：去空白、轉小寫；格式不對回 `None`。
pub fn normalize_email(raw: &str) -> Option<String> {
    let e = raw.trim().to_lowercase();
    let mut it = e.split('@');
    let (Some(local), Some(domain), None) = (it.next(), it.next(), it.next()) else {
        return None;
    };
    let ok = !local.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && e.len() <= 254
        && !e.chars().any(|c| c.is_whitespace() || c.is_control());
    ok.then_some(e)
}

impl AccessControl {
    /// 讀資料目錄裡的存檔；`owner_email` 是站長信箱（沒設定為 `None`）。
    pub fn open(data_dir: &Path, owner_email: Option<&str>) -> Self {
        let path = data_dir.join(FILE_NAME);
        let saved = match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str::<Saved>(&text).unwrap_or_else(|e| {
                tracing::warn!("後台權限存檔損毀，當成沒有人被停用：{e}");
                Saved::default()
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Saved::default(),
            Err(e) => {
                tracing::warn!("後台權限存檔讀不到，當成沒有人被停用：{e}");
                Saved::default()
            }
        };
        Self {
            path,
            owner_email: owner_email.and_then(normalize_email),
            mem: Mutex::new(Mem { saved }),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Mem> {
        self.mem.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn persist(&self, saved: &Saved) {
        let result = serde_json::to_string_pretty(saved)
            .map_err(std::io::Error::other)
            .and_then(|text| std::fs::write(&self.path, text));
        if let Err(e) = result {
            tracing::warn!("後台權限存檔寫入失敗：{e}");
        }
    }

    pub fn is_blocked(&self, email: &str) -> bool {
        self.lock().saved.blocked.contains(&email.to_lowercase())
    }

    pub fn blocked_list(&self) -> Vec<String> {
        self.lock().saved.blocked.iter().cloned().collect()
    }

    /// 是不是站長的信箱（含站長自己）。
    pub fn is_owner_email(&self, email: &str) -> bool {
        self.owner_email
            .as_deref()
            .is_some_and(|o| o.eq_ignore_ascii_case(email.trim()))
    }

    pub fn set_blocked(&self, email: &str, blocked: bool) {
        let mut m = self.lock();
        let changed = if blocked {
            m.saved.blocked.insert(email.to_lowercase())
        } else {
            m.saved.blocked.remove(&email.to_lowercase())
        };
        if changed {
            self.persist(&m.saved);
        }
    }
}

/// 前台操作的每帳號限流（額度沿用 `[limits]` 的每 IP 設定）。
/// 教室同一個 Wi-Fi 的來源 IP 都一樣，所以登入後的操作改以帳號計。
pub struct AccountLimiter {
    inner: DefaultKeyedRateLimiter<String>,
}

impl AccountLimiter {
    pub fn new(cfg: &LimitsConfig) -> Self {
        let per_minute = NonZeroU32::new(cfg.per_ip_per_minute).unwrap_or(NonZeroU32::MIN);
        let burst = NonZeroU32::new(cfg.per_ip_burst).unwrap_or(NonZeroU32::MIN);
        Self {
            inner: RateLimiter::keyed(Quota::per_minute(per_minute).allow_burst(burst)),
        }
    }

    /// 通過回 `Ok`，否則回還要等幾秒。
    pub fn check(&self, account: &str) -> Result<(), u32> {
        self.inner.check_key(&account.to_lowercase()).map_err(|nu| {
            let wait = nu.wait_time_from(DefaultClock::default().now());
            (wait.as_secs_f64().ceil() as u32).max(1)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::experiment::test_support::temp_dir;

    #[test]
    fn 角色判定() {
        assert_eq!(Role::of(&AdminIdentity::Local), Role::Owner);
        let o = AdminIdentity::Owner {
            email: "owner@example.com".into(),
        };
        assert_eq!(Role::of(&o), Role::Owner);
        let n = AdminIdentity::Nkust {
            email: "a@nkust.edu.tw".into(),
        };
        assert_eq!(Role::of(&n), Role::Operator);
        assert_eq!(Role::label_of(&n), "操作員");
    }

    #[test]
    fn 信箱正規化() {
        assert_eq!(
            normalize_email("  Someone@Example.COM "),
            Some("someone@example.com".into())
        );
        for bad in [
            "",
            "a",
            "a@",
            "@b.com",
            "a@b",
            "a@@b.com",
            "a b@c.com",
            "a@b.com@c.com",
        ] {
            assert_eq!(normalize_email(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn 存檔重啟後還在_壞檔照常啟動() {
        let dir = temp_dir("access");
        let a = AccessControl::open(&dir, Some("Owner@Example.com"));
        assert!(!a.is_blocked("x@example.com"));
        a.set_blocked("X@Example.com", true);
        assert!(a.is_owner_email("owner@example.com"));
        let b = AccessControl::open(&dir, None);
        assert!(b.is_blocked("x@example.com"));
        b.set_blocked("x@example.com", false);
        assert!(!AccessControl::open(&dir, None).is_blocked("x@example.com"));
        // 壞檔
        std::fs::write(dir.join(FILE_NAME), "{ not json").unwrap();
        let c = AccessControl::open(&dir, None);
        assert!(c.blocked_list().is_empty());
    }

    #[test]
    fn 每帳號各自限流() {
        let cfg = LimitsConfig {
            per_ip_per_minute: 6,
            per_ip_burst: 2,
            ..LimitsConfig::default()
        };
        let l = AccountLimiter::new(&cfg);
        assert!(l.check("a@example.com").is_ok());
        assert!(l.check("A@example.com").is_ok());
        assert!(l.check("a@example.com").unwrap_err() >= 1);
        // 另一個帳號不受影響
        assert!(l.check("b@example.com").is_ok());
    }
}
