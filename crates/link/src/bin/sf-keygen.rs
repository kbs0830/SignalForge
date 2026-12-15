//! 產生 controller 與 simulator 各一組 DTLS 身分，寫成環境檔（每行一個 `KEY=VALUE`）。
//!
//! ```text
//! sf-keygen [--out-dir <資料夾>] [--force]
//! ```
//!
//! 預設寫到目前資料夾下的 `secrets/`（已被 gitignore）：
//! - `controller.env`：controller 自己的憑證與私鑰，加上 simulator 的指紋
//! - `simulator.env`：simulator 自己的憑證與私鑰，加上 controller 的指紋
//!
//! 檔案已存在時拒絕覆寫，除非帶 `--force`。標準輸出只印檔案路徑與兩個憑證指紋，不印任何金鑰。

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use signalforge_link::dtls::{ENV_CERT, ENV_KEY, ENV_PEER_SHA256, Identity, fingerprint_hex};

struct Args {
    out_dir: PathBuf,
    force: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut out_dir = PathBuf::from("secrets");
    let mut force = false;
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--force" => force = true,
            "--out-dir" => {
                out_dir = it
                    .next()
                    .map(PathBuf::from)
                    .ok_or("--out-dir 需要接一個資料夾路徑")?;
            }
            "-h" | "--help" => {
                return Err("用法：sf-keygen [--out-dir <資料夾>] [--force]".into());
            }
            other => return Err(format!("不認得的參數：{other}")),
        }
    }
    Ok(Args { out_dir, force })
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

fn run() -> Result<(), String> {
    let args = parse_args()?;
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
