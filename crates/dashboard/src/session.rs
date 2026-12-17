//! 登入狀態：首頁的控制按鈕要登入後才能用（只給學校帳號），每次操作後端都會記錄帳號。
//!
//! 判定與顯示規則都寫成不依賴瀏覽器的純函式（[`parse_me`]、[`control_view`]、[`classify_failure`]），
//! 在主機上就能測；真正會碰瀏覽器的只有 [`watch_session`] 與 [`refresh_session`]。
//!
//! 首頁**不顯示帳號**（學校信箱等於學號，會被截圖、錄影拍到），只顯示角色。

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;

use crate::net::fetch_me;
use crate::state::Sig;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// 訪客：沒登入，或查不到登入狀態。
    Anonymous,
    Operator,
    Owner,
}

/// 目前這個分頁的登入狀態。還沒查到之前一律是訪客（按鈕先停用，不先亮再暗）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Session {
    pub role: Role,
    /// 帳號被站長停用操作（只會發生在操作員）。
    pub blocked: bool,
    /// 本機存取（沒經過 Cloudflare）：不顯示登出。
    pub local: bool,
    /// 開頁後登入狀態還沒查回來：控制區顯示中性的「確認登入狀態…」，不先閃「未登入」。
    pub pending: bool,
}

impl Session {
    pub const GUEST: Self = Self {
        role: Role::Anonymous,
        blocked: false,
        local: false,
        pending: false,
    };

    /// 開頁時的初始值：還在查。查回來（登入或訪客）都會被換掉。
    pub const CHECKING: Self = Self {
        pending: true,
        ..Self::GUEST
    };

    pub fn logged_in(self) -> bool {
        self.role != Role::Anonymous
    }
}

#[derive(Deserialize)]
struct MeBody {
    role: String,
    #[serde(default)]
    blocked: bool,
    #[serde(default)]
    local: bool,
}

/// 把 `GET /api/admin/me` 的結果換成身分。只有「200 ＋ JSON 正確 ＋ role 是 owner／operator」才算登入，
/// 其他任何情況（轉址、404、其他狀態碼、解析失敗）都是訪客。
pub fn parse_me(status: u16, body: &str) -> Session {
    if status != 200 {
        return Session::GUEST;
    }
    let Ok(me) = serde_json::from_str::<MeBody>(body) else {
        return Session::GUEST;
    };
    let role = match me.role.as_str() {
        "owner" => Role::Owner,
        "operator" => Role::Operator,
        _ => return Session::GUEST,
    };
    Session {
        role,
        // 停用只對操作員有意義；站長不受影響
        blocked: me.blocked && role == Role::Operator,
        local: me.local,
        pending: false,
    }
}

/// 控制區要顯示什麼、按鈕能不能按。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlView {
    /// 說明文字（訪客時是登入提示）。
    pub caption: &'static str,
    pub show_login: bool,
    pub show_admin: bool,
    pub show_logout: bool,
    /// 所有控制按鈕（含重置車輛與進階設定）能不能按。
    pub enabled: bool,
    pub notice: Notice,
}

/// 控制區上方的紅色提示。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Notice {
    None,
    /// 前台控制被鎖定（現有的「展示中，控制已鎖定」）。
    Locked,
    /// 帳號被站長停用。
    Blocked,
}

pub const BLOCKED_TEXT: &str = "這個帳號已被站長停用操作";
pub const CHECKING_TEXT: &str = "確認登入狀態…";
pub const LOGIN_PROMPT: &str = "登入後才能操作（限高科大帳號）";
pub const EXPIRED_TEXT: &str = "登入已過期，請重新登入";

/// 身分、前台是否鎖定 → 控制區的樣子。站長不受鎖定限制；停用優先於鎖定。
pub fn control_view(s: Session, locked: bool) -> ControlView {
    if s.pending {
        return ControlView {
            caption: CHECKING_TEXT,
            show_login: false,
            show_admin: false,
            show_logout: false,
            enabled: false,
            notice: Notice::None,
        };
    }
    let (caption, enabled, notice) = match s.role {
        Role::Anonymous => (LOGIN_PROMPT, false, Notice::None),
        Role::Operator => {
            let caption = if s.local {
                "本機模式（操作員）"
            } else {
                "已登入（操作員）・你的操作會記錄帳號與時間"
            };
            if s.blocked {
                (caption, false, Notice::Blocked)
            } else if locked {
                (caption, false, Notice::Locked)
            } else {
                (caption, true, Notice::None)
            }
        }
        Role::Owner => {
            let caption = if s.local {
                "本機模式（站長）"
            } else {
                "已登入（站長）"
            };
            (caption, true, Notice::None)
        }
    };
    ControlView {
        caption,
        show_login: s.role == Role::Anonymous,
        show_admin: s.logged_in(),
        show_logout: s.logged_in() && !s.local,
        enabled,
        notice,
    }
}

/// 控制請求失敗後該怎麼處理。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// 登入已過期（401、404、被轉址）：切回訪客。
    LoginExpired,
    /// 403 `blocked`：重新查身分，顯示停用訊息。
    Blocked,
    /// 423：前台被鎖定。
    Locked,
    /// 429：冷卻或太頻繁。
    RateLimited,
    Other,
}

pub fn classify_failure(status: u16, code: &str) -> Failure {
    match (status, code) {
        (401 | 404, _) => Failure::LoginExpired,
        (403, "blocked") => Failure::Blocked,
        (423, _) => Failure::Locked,
        (429, _) => Failure::RateLimited,
        _ => Failure::Other,
    }
}

/// 重新查一次登入狀態（沒變就不動 signal，避免無謂重繪）。
pub fn refresh_session(sig: Sig) {
    spawn_local(async move {
        let s = fetch_me().await;
        if sig.session.get_untracked() != s {
            sig.session.set(s);
        }
    });
}

/// 開頁查一次，之後分頁從背景回到前景再查（別的分頁登入或登出過）。
pub fn watch_session(sig: Sig) {
    refresh_session(sig);
    let _ = window_event_listener(leptos::ev::visibilitychange, move |_| {
        if !document().hidden() {
            refresh_session(sig);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 登入狀態還沒查回來_不顯示未登入也不給登入鈕() {
        let v = control_view(Session::CHECKING, false);
        assert_eq!(v.caption, CHECKING_TEXT);
        assert!(!v.enabled && !v.show_login && !v.show_admin && !v.show_logout);
        // 查回來是訪客才顯示登入提示
        let g = control_view(Session::GUEST, false);
        assert_eq!(g.caption, LOGIN_PROMPT);
        assert!(g.show_login);
    }

    const OP: &str = r#"{"role":"operator","account":"x","blocked":false,"locked":false}"#;

    #[test]
    fn 回應解析_操作員與站長() {
        let s = parse_me(200, OP);
        assert_eq!(s.role, Role::Operator);
        assert!(!s.blocked && !s.local);
        let s = parse_me(
            200,
            r#"{"role":"owner","account":"a","blocked":false,"locked":true,"local":true}"#,
        );
        assert_eq!((s.role, s.local), (Role::Owner, true));
    }

    #[test]
    fn 回應解析_失敗一律當訪客() {
        for (status, body) in [
            (0, ""),
            (302, ""),
            (401, OP),
            (404, ""),
            (500, OP),
            (200, ""),
            (200, "<html>login</html>"),
            (200, r#"{"role":"admin"}"#),
            (200, r#"{"role":"anonymous"}"#),
            (200, r#"{"account":"x"}"#),
        ] {
            assert_eq!(parse_me(status, body), Session::GUEST, "{status} {body}");
        }
    }

    #[test]
    fn 站長不會被標成停用() {
        let s = parse_me(200, r#"{"role":"owner","blocked":true}"#);
        assert!(!s.blocked);
        let s = parse_me(200, r#"{"role":"operator","blocked":true}"#);
        assert!(s.blocked);
    }

    #[test]
    fn 訪客_按鈕全停用並顯示登入() {
        for locked in [false, true] {
            let v = control_view(Session::GUEST, locked);
            assert!(!v.enabled);
            assert!(v.show_login && !v.show_admin && !v.show_logout);
            assert_eq!(v.caption, LOGIN_PROMPT);
            assert_eq!(v.notice, Notice::None);
        }
    }

    #[test]
    fn 操作員_可用且顯示後台與登出() {
        let v = control_view(parse_me(200, OP), false);
        assert!(v.enabled && v.show_admin && v.show_logout && !v.show_login);
        assert_eq!(v.caption, "已登入（操作員）・你的操作會記錄帳號與時間");
        assert_eq!(v.notice, Notice::None);
    }

    #[test]
    fn 操作員被鎖定_停用並顯示鎖定() {
        let v = control_view(parse_me(200, OP), true);
        assert!(!v.enabled);
        assert_eq!(v.notice, Notice::Locked);
        assert!(v.show_logout);
    }

    #[test]
    fn 操作員被停用_停用並顯示停用訊息且優先於鎖定() {
        let s = parse_me(200, r#"{"role":"operator","blocked":true}"#);
        for locked in [false, true] {
            let v = control_view(s, locked);
            assert!(!v.enabled);
            assert_eq!(v.notice, Notice::Blocked);
        }
    }

    #[test]
    fn 站長被鎖定仍可用() {
        let s = parse_me(200, r#"{"role":"owner","blocked":false}"#);
        let v = control_view(s, true);
        assert!(v.enabled);
        assert_eq!(v.notice, Notice::None);
        assert_eq!(v.caption, "已登入（站長）");
        assert!(v.show_admin && v.show_logout);
    }

    #[test]
    fn 本機站長_不顯示登出() {
        let s = parse_me(200, r#"{"role":"owner","local":true}"#);
        let v = control_view(s, false);
        assert!(v.enabled && v.show_admin && !v.show_logout && !v.show_login);
        assert_eq!(v.caption, "本機模式（站長）");
    }

    #[test]
    fn 畫面文字不含帳號() {
        let s = parse_me(
            200,
            r#"{"role":"operator","account":"a1234567@example.test"}"#,
        );
        let v = control_view(s, false);
        assert!(!v.caption.contains('@') && !v.caption.contains("a1234567"));
    }

    #[test]
    fn 失敗分類() {
        assert_eq!(
            classify_failure(401, "login_required"),
            Failure::LoginExpired
        );
        assert_eq!(classify_failure(404, ""), Failure::LoginExpired);
        assert_eq!(classify_failure(403, "blocked"), Failure::Blocked);
        assert_eq!(classify_failure(403, "csrf"), Failure::Other);
        assert_eq!(classify_failure(423, "locked"), Failure::Locked);
        assert_eq!(classify_failure(429, "too_fast"), Failure::RateLimited);
        assert_eq!(classify_failure(500, ""), Failure::Other);
    }
}
