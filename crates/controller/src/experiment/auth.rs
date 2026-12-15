//! 管理 token：保護 `POST /api/experiments/run`。
//!
//! - token 來源：行程環境變數 `SF_ADMIN_TOKEN`（優先），或 `--env-file` 指定檔案裡的同名鍵。
//! - **沒設定、或長度少於 32 字元 → 端點關閉**（不是「任何人都能跑」）。
//! - 比對用常數時間：兩邊先做 SHA-256，再逐位元組 XOR 累加，不因內容或長度提早結束，
//!   所以不洩漏 token 的長度或「錯在第幾個字元」。
//! - token 本身只留雜湊值，不留明文；log 與錯誤訊息都不印它。

use std::path::Path;

use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use signalforge_link::dtls::read_env_file;

/// 環境變數與環境檔裡的鍵名。
pub const ENV_ADMIN_TOKEN: &str = "SF_ADMIN_TOKEN";
/// token 最短長度（字元）。`sf-keygen --admin-token` 產生的是 64 個十六進位字元。
pub const MIN_TOKEN_LEN: usize = 32;

/// 管理 token 的狀態。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthStatus {
    /// 有設定而且夠長：端點開放（仍要帶對的 token）。
    Enabled,
    /// 沒設定：端點關閉。
    NotSet,
    /// 設定了但少於 [`MIN_TOKEN_LEN`] 字元：端點關閉。
    TooShort,
}

#[derive(Clone)]
pub struct AdminAuth {
    status: AuthStatus,
    /// token 的 SHA-256；只有 `Enabled` 時才有意義。
    hash: [u8; 32],
}

fn sha256(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

/// 常數時間比較兩個等長的雜湊。
fn ct_eq(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

impl AdminAuth {
    pub fn new(token: Option<&str>) -> Self {
        match token.map(str::trim).filter(|t| !t.is_empty()) {
            None => Self {
                status: AuthStatus::NotSet,
                hash: [0; 32],
            },
            Some(t) if t.chars().count() < MIN_TOKEN_LEN => Self {
                status: AuthStatus::TooShort,
                hash: [0; 32],
            },
            Some(t) => Self {
                status: AuthStatus::Enabled,
                hash: sha256(t.as_bytes()),
            },
        }
    }

    pub const fn status(&self) -> AuthStatus {
        self.status
    }

    /// 端點是否開放。
    pub fn enabled(&self) -> bool {
        self.status == AuthStatus::Enabled
    }

    /// 驗證 `Authorization` 標頭的值（`Bearer <token>`）。端點沒開放時一律 `false`。
    ///
    /// 不論標頭缺少、格式錯誤或 token 不對，都做同樣的雜湊與比對，呼叫端一律回 401。
    pub fn verify(&self, authorization: Option<&str>) -> bool {
        let presented = authorization
            .and_then(|v| v.split_once(' '))
            .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
            .map_or("", |(_, token)| token.trim());
        let matches = ct_eq(&sha256(presented.as_bytes()), &self.hash);
        self.enabled() && matches
    }
}

/// 找出管理 token：行程環境變數優先，其次 `--env-file` 指定檔案裡的 `SF_ADMIN_TOKEN`。
/// 都沒有回 `None`。錯誤訊息只含檔案路徑，不含內容。
pub fn resolve_token(env_file: Option<&Path>) -> Result<Option<String>> {
    resolve_token_from(std::env::var(ENV_ADMIN_TOKEN).ok(), env_file)
}

fn resolve_token_from(
    env_value: Option<String>,
    env_file: Option<&Path>,
) -> Result<Option<String>> {
    if let Some(v) = env_value.filter(|v| !v.trim().is_empty()) {
        return Ok(Some(v));
    }
    let Some(path) = env_file else {
        return Ok(None);
    };
    let mut map = read_env_file(path).with_context(|| format!("讀取環境檔 {}", path.display()))?;
    Ok(map.remove(ENV_ADMIN_TOKEN).filter(|v| !v.trim().is_empty()))
}

#[cfg(test)]
mod tests {
    use super::super::test_support::temp_dir;
    use super::*;

    /// 測試用 token：在測試內自己組出來，不讀任何 secrets。
    fn token() -> String {
        "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90".to_owned()
    }

    #[test]
    fn 沒設定或太短就關閉() {
        assert_eq!(AdminAuth::new(None).status(), AuthStatus::NotSet);
        assert_eq!(AdminAuth::new(Some("")).status(), AuthStatus::NotSet);
        assert_eq!(AdminAuth::new(Some("   ")).status(), AuthStatus::NotSet);
        let short = "x".repeat(MIN_TOKEN_LEN - 1);
        assert_eq!(AdminAuth::new(Some(&short)).status(), AuthStatus::TooShort);
        let ok = "x".repeat(MIN_TOKEN_LEN);
        assert_eq!(AdminAuth::new(Some(&ok)).status(), AuthStatus::Enabled);
    }

    #[test]
    fn 關閉時連對的字串也驗證不過() {
        let short = "x".repeat(MIN_TOKEN_LEN - 1);
        let auth = AdminAuth::new(Some(&short));
        assert!(!auth.verify(Some(&format!("Bearer {short}"))));
        assert!(!AdminAuth::new(None).verify(Some("Bearer ")));
        assert!(!AdminAuth::new(None).verify(None));
    }

    #[test]
    fn 對的_token_通過_其餘都不過() {
        let t = token();
        let auth = AdminAuth::new(Some(&t));
        assert!(auth.enabled());
        assert!(auth.verify(Some(&format!("Bearer {t}"))));
        assert!(
            auth.verify(Some(&format!("bearer {t}"))),
            "scheme 不分大小寫"
        );
        assert!(auth.verify(Some(&format!("Bearer  {t} "))), "前後空白容忍");

        assert!(!auth.verify(None));
        assert!(!auth.verify(Some("")));
        assert!(!auth.verify(Some("Bearer")));
        assert!(!auth.verify(Some("Bearer ")));
        assert!(!auth.verify(Some(&t)), "沒有 Bearer 前綴");
        assert!(!auth.verify(Some(&format!("Basic {t}"))));
        assert!(!auth.verify(Some(&format!("Bearer {}x", t))), "多一個字元");
        assert!(
            !auth.verify(Some(&format!("Bearer {}", &t[1..]))),
            "少一個字元"
        );
        let mut wrong = t.clone();
        wrong.replace_range(0..1, "b");
        assert!(!auth.verify(Some(&format!("Bearer {wrong}"))), "錯一個字元");
    }

    #[test]
    fn 比對是常數時間的雜湊比較() {
        let a = sha256(b"abc");
        assert!(ct_eq(&a, &sha256(b"abc")));
        let mut b = a;
        b[31] ^= 1;
        assert!(!ct_eq(&a, &b));
        b = a;
        b[0] ^= 0x80;
        assert!(!ct_eq(&a, &b));
    }

    #[test]
    fn token_來源_環境變數優先_其次環境檔() {
        let dir = temp_dir("auth");
        let file = dir.join("c.env");
        std::fs::write(
            &file,
            format!("# 註解\nOTHER=1\n{ENV_ADMIN_TOKEN}=from-file-{}\n", token()),
        )
        .unwrap();

        // 環境變數優先
        let got = resolve_token_from(Some("from-env".to_owned()), Some(&file)).unwrap();
        assert_eq!(got.as_deref(), Some("from-env"));
        // 沒有環境變數：讀環境檔
        let got = resolve_token_from(None, Some(&file)).unwrap();
        assert_eq!(got, Some(format!("from-file-{}", token())));
        // 空的環境變數視為沒設
        let got = resolve_token_from(Some("  ".to_owned()), Some(&file)).unwrap();
        assert!(got.is_some());
        // 都沒有
        assert_eq!(resolve_token_from(None, None).unwrap(), None);
        let empty = dir.join("e.env");
        std::fs::write(&empty, "OTHER=1\n").unwrap();
        assert_eq!(resolve_token_from(None, Some(&empty)).unwrap(), None);
        // 環境檔不存在：錯誤只含路徑
        let err = resolve_token_from(None, Some(&dir.join("沒有.env"))).unwrap_err();
        assert!(format!("{err:#}").contains("沒有.env"));
    }
}
