//! 產生 controller 與 simulator 各一組 DTLS 身分，寫成環境檔（每行一個 `KEY=VALUE`）。
//!
//! ```text
//! sf-keygen [--out-dir <資料夾>] [--force]
//! sf-keygen --admin-token [--out-dir <資料夾>]
//! ```
//!
//! 預設寫到目前資料夾下的 `secrets/`（已被 gitignore）：
//! - `controller.env`：controller 自己的憑證與私鑰，加上 simulator 的指紋
//! - `simulator.env`：simulator 自己的憑證與私鑰，加上 controller 的指紋
//!
//! 檔案已存在時拒絕覆寫，除非帶 `--force`。標準輸出只印檔案路徑與兩個憑證指紋，不印任何金鑰。
//!
//! `--admin-token`：只處理管理 token（保護 `POST /api/experiments/run`），不動 DTLS 金鑰。
//! `controller.env` 還沒有 `SF_ADMIN_TOKEN` 時，產生 32 位元組亂數、以十六進位（64 字元）追加一行；
//! 已經有就完全不動。標準輸出只印「已寫入」與檔案路徑，**不印 token**。

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use signalforge_link::dtls::{ENV_CERT, ENV_KEY, ENV_PEER_SHA256, Identity, fingerprint_hex};

/// 管理 token 在環境檔裡的鍵名（與 controller 讀的一致）。
const ENV_ADMIN_TOKEN: &str = "SF_ADMIN_TOKEN";
/// 管理 token 的原始位元組數（寫成十六進位後是 64 字元）。
const ADMIN_TOKEN_BYTES: usize = 32;

struct Args {
    out_dir: PathBuf,
    force: bool,
    admin_token: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut out_dir = PathBuf::from("secrets");
    let mut force = false;
    let mut admin_token = false;
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--force" => force = true,
            "--admin-token" => admin_token = true,
            "--out-dir" => {
                out_dir = it
                    .next()
                    .map(PathBuf::from)
                    .ok_or("--out-dir 需要接一個資料夾路徑")?;
            }
            "-h" | "--help" => {
                return Err(
                    "用法：sf-keygen [--out-dir <資料夾>] [--force]\n       sf-keygen --admin-token [--out-dir <資料夾>]"
                        .into(),
                );
            }
            other => return Err(format!("不認得的參數：{other}")),
        }
    }
    if admin_token && force {
        return Err(
            "--admin-token 不能搭配 --force（它只追加、不覆寫；要換 token 請手動刪掉那一行）"
                .into(),
        );
    }
    Ok(Args {
        out_dir,
        force,
        admin_token,
    })
}

/// 組出環境檔內容。
fn render(title: &str, own: &Identity, peer_fingerprint_hex: &str) -> String {
    format!(
        "# {title}（由 sf-keygen 產生；含私鑰，不可入版控、不可貼到對話或 log）\n\
         {ENV_CERT}={}\n\
         {ENV_KEY}={}\n\
         {ENV_PEER_SHA256}={peer_fingerprint_hex}\n",
        BASE64.encode(own.cert_der()),
        BASE64.encode(own.key_der()),
    )
}

/// 寫檔：預設不覆寫既有檔案；Unix 上權限設為 0600。
fn write_secret(path: &Path, content: &str, force: bool) -> std::io::Result<()> {
    let mut opts = OpenOptions::new();
    opts.write(true);
    if force {
        opts.create(true).truncate(true);
    } else {
        opts.create_new(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(path)?;
    file.write_all(content.as_bytes())
}

/// 位元組轉小寫十六進位。
fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// 環境檔內容裡是否已經有這個鍵（不論值是什麼；支援 `export ` 前綴與 BOM）。
fn has_key(text: &str, key: &str) -> bool {
    text.lines().any(|raw| {
        let line = raw.trim_start_matches('\u{feff}').trim();
        let line = line.strip_prefix("export ").map_or(line, str::trim_start);
        !line.starts_with('#') && line.split_once('=').is_some_and(|(k, _)| k.trim() == key)
    })
}

/// 追加到環境檔的內容：原檔沒有結尾換行時先補一個。
fn render_admin_token(existing: &str, token_hex: &str) -> String {
    let lead = if existing.is_empty() || existing.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    format!(
        "{lead}# 管理 token：保護 POST /api/experiments/run（由 sf-keygen --admin-token 產生；不可入版控、不可貼到對話或 log）\n\
         {ENV_ADMIN_TOKEN}={token_hex}\n"
    )
}

/// `--admin-token`：`controller.env` 沒有 `SF_ADMIN_TOKEN` 才產生並追加，已有就不動。
/// 回傳說明文字（不含 token）。
fn run_admin_token(out_dir: &Path) -> Result<String, String> {
    let path = out_dir.join("controller.env");
    let existing = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!(
                "{} 不存在：請先不帶 --admin-token 執行 sf-keygen 產生 DTLS 金鑰",
                path.display()
            ));
        }
        Err(e) => return Err(format!("無法讀取 {}：{}", path.display(), e.kind())),
    };
    if has_key(&existing, ENV_ADMIN_TOKEN) {
        return Ok(format!(
            "{} 已經有 {ENV_ADMIN_TOKEN}，沒有改動（要換 token 請手動刪掉那一行再執行）",
            path.display()
        ));
    }
    let mut raw = [0u8; ADMIN_TOKEN_BYTES];
    getrandom::fill(&mut raw).map_err(|_| "取得作業系統亂數失敗".to_owned())?;
    let token_hex = to_hex(&raw);
    let mut file = OpenOptions::new()
        .append(true)
        .open(&path)
        .map_err(|e| format!("無法開啟 {}：{}", path.display(), e.kind()))?;
    file.write_all(render_admin_token(&existing, &token_hex).as_bytes())
        .map_err(|e| format!("無法寫入 {}：{}", path.display(), e.kind()))?;
    Ok(format!(
        "已寫入 {ENV_ADMIN_TOKEN}（{} 字元）到 {}",
        token_hex.len(),
        path.display()
    ))
}

fn run() -> Result<(), String> {
    let args = parse_args()?;
    if args.admin_token {
        println!("{}", run_admin_token(&args.out_dir)?);
        return Ok(());
    }
    let controller_path = args.out_dir.join("controller.env");
    let simulator_path = args.out_dir.join("simulator.env");

    if !args.force {
        for p in [&controller_path, &simulator_path] {
            if p.exists() {
                return Err(format!(
                    "{} 已存在，拒絕覆寫（要重新產生請加 --force）",
                    p.display()
                ));
            }
        }
    }

    let controller = Identity::generate().map_err(|e| e.to_string())?;
    let simulator = Identity::generate().map_err(|e| e.to_string())?;
    let controller_fp = fingerprint_hex(&controller.fingerprint());
    let simulator_fp = fingerprint_hex(&simulator.fingerprint());

    fs::create_dir_all(&args.out_dir)
        .map_err(|e| format!("無法建立 {}：{}", args.out_dir.display(), e.kind()))?;
    write_secret(
        &controller_path,
        &render(
            "SignalForge controller 的 DTLS 設定",
            &controller,
            &simulator_fp,
        ),
        args.force,
    )
    .map_err(|e| format!("無法寫入 {}：{}", controller_path.display(), e.kind()))?;
    write_secret(
        &simulator_path,
        &render(
            "SignalForge simulator 的 DTLS 設定",
            &simulator,
            &controller_fp,
        ),
        args.force,
    )
    .map_err(|e| format!("無法寫入 {}：{}", simulator_path.display(), e.kind()))?;

    println!("controller 設定：{}", controller_path.display());
    println!("simulator 設定：{}", simulator_path.display());
    println!("controller 憑證 SHA-256：{controller_fp}");
    println!("simulator 憑證 SHA-256：{simulator_fp}");
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("{msg}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sf-keygen-{tag}-{}", std::process::id()));
        fs::remove_dir_all(&dir).ok();
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn 十六進位編碼() {
        assert_eq!(to_hex(&[0x00, 0x0f, 0xa0, 0xff]), "000fa0ff");
        assert_eq!(to_hex(&[]), "");
    }

    #[test]
    fn 判斷鍵是否已存在() {
        assert!(has_key("A=1\nSF_ADMIN_TOKEN=abc\n", ENV_ADMIN_TOKEN));
        assert!(has_key("export SF_ADMIN_TOKEN = abc", ENV_ADMIN_TOKEN));
        assert!(
            has_key("\u{feff}SF_ADMIN_TOKEN=", ENV_ADMIN_TOKEN),
            "空值也算已存在"
        );
        assert!(
            !has_key("# SF_ADMIN_TOKEN=abc\n", ENV_ADMIN_TOKEN),
            "註解不算"
        );
        assert!(!has_key("SF_ADMIN_TOKEN_OTHER=abc\n", ENV_ADMIN_TOKEN));
        assert!(!has_key("X=SF_ADMIN_TOKEN=abc\n", ENV_ADMIN_TOKEN));
        assert!(!has_key("", ENV_ADMIN_TOKEN));
    }

    #[test]
    fn 追加內容_原檔沒有結尾換行時先補() {
        assert!(render_admin_token("A=1\n", "ab").starts_with("# 管理 token"));
        assert!(render_admin_token("A=1", "ab").starts_with("\n# 管理 token"));
        assert!(render_admin_token("", "ab").starts_with("# 管理 token"));
        assert!(render_admin_token("A=1\n", "ab").ends_with("SF_ADMIN_TOKEN=ab\n"));
    }

    #[test]
    fn 沒有環境檔時要求先產生金鑰() {
        let dir = temp_dir("missing");
        let err = run_admin_token(&dir).unwrap_err();
        assert!(err.contains("不存在") && err.contains("sf-keygen"), "{err}");
        assert!(
            !dir.join("controller.env").exists(),
            "不可憑空建立只有 token 的檔案"
        );
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn 追加一次_第二次不動_既有內容不變_輸出不含_token() {
        let dir = temp_dir("append");
        let path = dir.join("controller.env");
        let original = "# controller\nSF_DTLS_CERT_B64=AAAA\nSF_DTLS_KEY_B64=BBBB";
        fs::write(&path, original).unwrap();

        let msg = run_admin_token(&dir).unwrap();
        let after = fs::read_to_string(&path).unwrap();
        assert!(after.starts_with(original), "既有內容原封不動");
        let line = after
            .lines()
            .find(|l| l.starts_with("SF_ADMIN_TOKEN="))
            .expect("有寫入 token 那一行");
        let token = line.strip_prefix("SF_ADMIN_TOKEN=").unwrap();
        assert_eq!(token.len(), 64);
        assert!(
            token
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
        assert!(
            msg.contains("已寫入") && msg.contains("controller.env"),
            "{msg}"
        );
        assert!(!msg.contains(token), "訊息不可含 token");
        assert!(msg.contains("64"));

        // 第二次：不動
        let msg2 = run_admin_token(&dir).unwrap();
        assert!(msg2.contains("沒有改動"), "{msg2}");
        assert!(!msg2.contains(token));
        assert_eq!(fs::read_to_string(&path).unwrap(), after);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn 兩次產生的_token_不同() {
        let (a, b) = (temp_dir("rand-a"), temp_dir("rand-b"));
        for d in [&a, &b] {
            fs::write(d.join("controller.env"), "X=1\n").unwrap();
            run_admin_token(d).unwrap();
        }
        let read = |d: &Path| fs::read_to_string(d.join("controller.env")).unwrap();
        assert_ne!(read(&a), read(&b));
        fs::remove_dir_all(&a).ok();
        fs::remove_dir_all(&b).ok();
    }
}
