//! 後台權限：站長與操作員兩層，加上站長可以停用的帳號名單與「暫停所有操作員」旗標。
//!
//! - 站長：本機存取，或 Access JWT 的信箱就是 `ADMIN_EMAIL`（[`AdminIdentity::Owner`]）。
//! - 操作員：JWT 驗過、只因為學校網域而通過（[`AdminIdentity::Nkust`]）。
//! - 停用名單與暫停旗標存在資料目錄的 `admin-access.json`，重啟後仍有效；
//!   檔案不存在或壞掉時當成「沒有人被停用、沒有暫停」（壞掉會記警告），不影響後台開啟。
//!
//! 權限在後端強制（見 `admin.rs` 的 `AdminState::gate`），頁面只是跟著隱藏。

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::admin_auth::AdminIdentity;

/// 存檔檔名（放在資料目錄）。
pub const FILE_NAME: &str = "admin-access.json";
/// 全體操作員合計，重置展示的最短間隔。
pub const OPERATOR_RESET_EVERY: Duration = Duration::from_secs(60);
/// 暫停期間，同一個帳號的被拒紀錄最多每這麼久記一筆。
const PAUSED_LOG_EVERY: Duration = Duration::from_secs(60);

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
    #[serde(default)]
    operators_paused: bool,
}

#[derive(Default)]
struct Mem {
    saved: Saved,
    last_operator_reset: Option<Instant>,
    paused_logged: HashMap<String, Instant>,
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
            mem: Mutex::new(Mem {
                saved,
                ..Mem::default()
            }),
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

    pub fn operators_paused(&self) -> bool {
        self.lock().saved.operators_paused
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

    pub fn set_operators_paused(&self, paused: bool) {
        let mut m = self.lock();
        if m.saved.operators_paused != paused {
            m.saved.operators_paused = paused;
            self.persist(&m.saved);
        }
    }

    /// 全體操作員合計每 60 秒一次重置。通過回 `Ok`（並記下時間），否則回還要等幾秒。
    pub fn operator_reset(&self) -> Result<(), u32> {
        let mut m = self.lock();
        let now = Instant::now();
        if let Some(prev) = m.last_operator_reset {
            let since = now.saturating_duration_since(prev);
            if since < OPERATOR_RESET_EVERY {
                let wait = (OPERATOR_RESET_EVERY - since).as_secs_f64().ceil() as u32;
                return Err(wait.max(1));
            }
        }
        m.last_operator_reset = Some(now);
        Ok(())
    }

    /// 暫停期間的被拒紀錄：同一帳號每分鐘只記一筆。該記回 `true`。
    pub fn should_log_paused(&self, account: &str) -> bool {
        let mut m = self.lock();
        let now = Instant::now();
        if m.paused_logged.len() > 200 {
            m.paused_logged
                .retain(|_, t| now.saturating_duration_since(*t) < PAUSED_LOG_EVERY);
        }
        match m.paused_logged.get(account) {
            Some(t) if now.saturating_duration_since(*t) < PAUSED_LOG_EVERY => false,
            _ => {
                m.paused_logged.insert(account.to_owned(), now);
                true
            }
        }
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
        assert!(!a.is_blocked("x@example.com") && !a.operators_paused());
        a.set_blocked("X@Example.com", true);
        a.set_operators_paused(true);
        assert!(a.is_owner_email("owner@example.com"));
        let b = AccessControl::open(&dir, None);
        assert!(b.is_blocked("x@example.com") && b.operators_paused());
        b.set_blocked("x@example.com", false);
        assert!(!AccessControl::open(&dir, None).is_blocked("x@example.com"));
        // 壞檔
        std::fs::write(dir.join(FILE_NAME), "{ not json").unwrap();
        let c = AccessControl::open(&dir, None);
        assert!(c.blocked_list().is_empty() && !c.operators_paused());
    }

    #[test]
    fn 操作員重置全體合計六十秒一次() {
        let dir = temp_dir("access-reset");
        let a = AccessControl::open(&dir, None);
        assert!(a.operator_reset().is_ok());
        let wait = a.operator_reset().unwrap_err();
        assert!((1..=60).contains(&wait));
    }
}
