//! 感知層模擬器的執行檔：讀設定、載入 DTLS 金鑰、等結束訊號。迴圈本身在 `signalforge_simulator::run`。
//!
//! ```text
//! signalforge-simulator [--env-file <路徑>]
//! ```
//!
//! 設定見 [`signalforge_simulator::config`]。沒有 DTLS 金鑰就直接結束，不留明文後備。

use std::path::Path;
use std::process::ExitCode;

use anyhow::{Context, Result, anyhow};
use signalforge_link::dtls::{DtlsConfig, read_env_file};
use signalforge_simulator::config::{SimulatorConfig, env_file_arg};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    match real_main().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("錯誤：{e:#}");
            ExitCode::FAILURE
        }
    }
}

async fn real_main() -> Result<()> {
    let env_file = env_file_arg(
        std::env::args().skip(1),
        std::env::var("SF_ENV_FILE").ok().as_deref(),
    )?;
    let dtls = load_dtls(env_file.as_deref())?;

    // SF_SIM_*：行程環境變數優先，其次是 env 檔裡的值
    let file_vars = match &env_file {
        Some(path) => read_env_file(path).with_context(|| "讀取環境檔失敗")?,
        None => Default::default(),
    };
    let cfg = SimulatorConfig::from_lookup(|name| {
        std::env::var(name)
            .ok()
            .or_else(|| file_vars.get(name).cloned())
    })?;

    signalforge_simulator::run(&cfg, dtls, shutdown_signal()).await;
    Ok(())
}

/// 載入 DTLS 身分與 controller 指紋。失敗訊息只含變數名稱或檔案路徑，不含任何值。
fn load_dtls(env_file: Option<&Path>) -> Result<DtlsConfig> {
    let loaded = match env_file {
        Some(path) => DtlsConfig::from_env_file(path),
        None => DtlsConfig::from_env(),
    };
    loaded.map_err(|e| {
        anyhow!(
            "DTLS 設定載入失敗：{e}\n\
             裝置段一律走 CoAP over DTLS 1.3，沒有金鑰就不啟動。\n\
             請先執行 `cargo run -p signalforge-link --bin sf-keygen` 產生金鑰，\n\
             再用 `--env-file secrets/simulator.env`（或環境變數 SF_ENV_FILE、systemd 的 EnvironmentFile=）啟動模擬器。"
        )
    })
}

/// Ctrl-C；Unix 上另加 SIGTERM（systemd 停服務用）。
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = term.recv() => {}
                }
            }
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
