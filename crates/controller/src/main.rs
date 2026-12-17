//! SignalForge 運算層：號誌狀態機、配時演算法、CoAP over DTLS 1.3 入口、HTTP API、SSE、儀表板靜態檔。
//!
//! ```text
//! signalforge-controller [--env-file <路徑>]
//! ```
//!
//! DTLS 金鑰來自 `--env-file`（或環境變數 `SF_ENV_FILE`）指到的檔案，沒給就讀環境變數 `SF_DTLS_*`。
//! 缺金鑰時直接結束，沒有任何「改走行程內模擬」或明文的後備。
//!
//! 對照實驗：啟動時開實驗資料庫（`[storage] data_dir`），管理 token 來自 `SF_ADMIN_TOKEN`（環境變數或 `--env-file`）；
//! 沒設定或少於 32 字元時 `POST /api/experiments/run` 關閉（403）。
//!
//! 後台（`/admin`、`/api/admin/*`）：Cloudflare Access（Google 登入）簽的 JWT 在這裡再驗一次，
//! 需要 `CF_ACCESS_TEAM`、`CF_ACCESS_AUD`、`ADMIN_EMAIL` 三個值（環境變數，或 `--env-file` 指到的檔案）；
//! 沒設齊時外部一律 404，只有本機直接開（`127.0.0.1`）能進。

mod access;
mod admin;
mod admin_auth;
mod audit;
mod coap;
mod config;
mod coord;
mod engine;
mod experiment;
mod host_metrics;
mod http;
mod lab_log;
mod machine;
mod telemetry;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, anyhow, bail};
use signalforge_link::coap::CoapServer;
use signalforge_link::dtls::{DtlsConfig, fingerprint_hex, read_env_file};
use tokio::net::TcpListener;

use crate::admin_auth::{AdminAuth as AccessAuth, AdminAuthConfig};
use crate::config::Config;
use crate::engine::Engine;
use crate::experiment::ExperimentService;
use crate::experiment::auth::{AdminAuth, AuthStatus, ENV_ADMIN_TOKEN, MIN_TOKEN_LEN};
use crate::host_metrics::HostMetrics;

#[tokio::main]
async fn main() -> ExitCode {
    // 有設 OTEL_EXPORTER_OTLP_ENDPOINT 才匯出 OpenTelemetry，否則與先前的 tracing 輸出相同
    let telemetry = telemetry::init();

    let code = match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("錯誤：{e:#}");
            ExitCode::FAILURE
        }
    };
    telemetry.shutdown().await;
    code
}

async fn run() -> Result<()> {
    let env_file = env_file_arg(
        std::env::args().skip(1),
        std::env::var("SF_ENV_FILE").ok().as_deref(),
    )?;
    // 先載入 DTLS 設定：缺金鑰就在這裡結束，不會先把 HTTP 開起來
    let dtls = load_dtls(env_file.as_deref())?;
    let own_fingerprint = fingerprint_hex(&dtls.local_fingerprint());
    let pinned_fingerprint = fingerprint_hex(&dtls.peer_fingerprint());

    let cfg = Config::load()?;
    let coap_addr: SocketAddr = cfg
        .coap
        .bind
        .parse()
        .with_context(|| format!("[coap] bind 不是合法的 ip:port：{}", cfg.coap.bind))?;
    let coap_server = CoapServer::bind(coap_addr, dtls)
        .await
        .with_context(|| format!("無法綁定 CoAP（UDP）{coap_addr}"))?;
    let listener = TcpListener::bind(&cfg.server.bind)
        .await
        .with_context(|| format!("無法綁定 {}", cfg.server.bind))?;

    let admin = AdminAuth::new(experiment::auth::resolve_token(env_file.as_deref())?.as_deref());
    match admin.status() {
        AuthStatus::Enabled => {
            tracing::info!("管理 token 已設定：實驗端點開放（需帶 Bearer token）")
        }
        AuthStatus::NotSet => tracing::warn!(
            "未設定管理 token（{ENV_ADMIN_TOKEN}），實驗端點關閉；可用 `sf-keygen --admin-token` 產生"
        ),
        AuthStatus::TooShort => {
            tracing::warn!("管理 token（{ENV_ADMIN_TOKEN}）少於 {MIN_TOKEN_LEN} 字元，實驗端點關閉")
        }
    }
    let experiments = ExperimentService::open(
        cfg.storage.data_dir.clone(),
        cfg.machine_timing(),
        cfg.sim.sim_config(),
    )
    .await
    .with_context(|| format!("無法開啟實驗資料夾 {}", cfg.storage.data_dir.display()))?;
    tracing::info!(
        data_dir = %experiments.data_dir().display(),
        "實驗儲存就緒（SQLite WAL）"
    );

    // 模擬斷線用的入口閘門：從 DTLS server 取出，交給引擎開關
    let inbound_gate = coap_server.inbound_gate();
    let (engine, handle) = Engine::new(&cfg, coap::LINK);
    tokio::spawn(engine.with_inbound_gate(inbound_gate).run());
    let (coap_local, _coap_tasks) = coap::start(coap_server, handle.clone());

    // 後台登入：三個值行程環境變數優先，其次是 env 檔（不印值；env 檔讀失敗只記路徑）
    let file_vars = match env_file.as_deref() {
        Some(path) => read_env_file(path).unwrap_or_default(),
        None => Default::default(),
    };
    let access_cfg = AdminAuthConfig::from_lookup(|name| {
        std::env::var(name)
            .ok()
            .or_else(|| file_vars.get(name).cloned())
    });
    if access_cfg.is_some() {
        tracing::info!("後台登入已設定：Cloudflare Access（Google 登入）");
    } else {
        tracing::warn!(
            "未設定 CF_ACCESS_TEAM／CF_ACCESS_AUD／ADMIN_EMAIL：後台對外一律 404，只有本機直接開能進"
        );
    }
    let access = AccessAuth::new(access_cfg);
    // 取樣器的前兩次取樣要睡約 0.25 秒（CPU 使用率要兩次才有意義），放 blocking 池
    let host = tokio::task::spawn_blocking(HostMetrics::start)
        .await
        .context("主機數值取樣器啟動失敗")?;

    let app = http::router(handle, experiments, admin, access, host, &cfg);
    tracing::info!(
        http = %listener.local_addr()?,
        coap = %coap_local,
        mode = ?cfg.sim.mode,
        scenario = ?cfg.sim.scenario,
        own_sha256 = %own_fingerprint,
        pinned_peer_sha256 = %pinned_fingerprint,
        "SignalForge controller 啟動（裝置段：{}）",
        coap::LINK
    );

    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async {
        let _ = tokio::signal::ctrl_c().await;
        tracing::info!("收到結束訊號，關閉中");
    })
    .await
    .context("HTTP 伺服器異常結束")
}

/// 從命令列與 `SF_ENV_FILE` 找出環境檔路徑。命令列優先。
fn env_file_arg(
    args: impl IntoIterator<Item = String>,
    env_value: Option<&str>,
) -> Result<Option<PathBuf>> {
    let mut path = None;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == "--env-file" {
            let value = args.next().context("--env-file 後面要接檔案路徑")?;
            path = Some(PathBuf::from(value));
        } else if let Some(value) = arg.strip_prefix("--env-file=") {
            path = Some(PathBuf::from(value));
        } else {
            bail!("不認得的參數：{arg}（用法：signalforge-controller [--env-file <路徑>]）");
        }
    }
    Ok(path.or_else(|| env_value.filter(|v| !v.is_empty()).map(PathBuf::from)))
}

/// 載入 DTLS 身分與對端指紋。失敗訊息只含變數名稱或檔案路徑，不含任何值。
fn load_dtls(env_file: Option<&Path>) -> Result<DtlsConfig> {
    let loaded = match env_file {
        Some(path) => DtlsConfig::from_env_file(path),
        None => DtlsConfig::from_env(),
    };
    loaded.map_err(|e| {
        anyhow!(
            "DTLS 設定載入失敗：{e}\n\
             裝置段一律走 CoAP over DTLS 1.3，沒有金鑰就不啟動（不留明文或行程內模擬的後備）。\n\
             請先執行 `cargo run -p signalforge-link --bin sf-keygen` 產生金鑰，\n\
             再用 `--env-file secrets/controller.env`（或環境變數 SF_ENV_FILE）啟動 controller。"
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn 環境檔參數_命令列優先_其次環境變數() {
        assert_eq!(env_file_arg(args(&[]), None).unwrap(), None);
        assert_eq!(
            env_file_arg(args(&["--env-file", "a.env"]), None).unwrap(),
            Some(PathBuf::from("a.env"))
        );
        assert_eq!(
            env_file_arg(args(&["--env-file=b.env"]), Some("c.env")).unwrap(),
            Some(PathBuf::from("b.env"))
        );
        assert_eq!(
            env_file_arg(args(&[]), Some("c.env")).unwrap(),
            Some(PathBuf::from("c.env"))
        );
        assert_eq!(env_file_arg(args(&[]), Some("")).unwrap(), None);
        assert!(env_file_arg(args(&["--env-file"]), None).is_err());
        assert!(env_file_arg(args(&["--bogus"]), None).is_err());
    }

    #[test]
    fn 缺金鑰的錯誤訊息指出缺哪個變數與怎麼補_且不含任何值() {
        let dir = std::env::temp_dir().join(format!("sf-ctrl-main-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // 檔案存在但缺變數：只有一個無關的值
        let path = dir.join("partial.env");
        std::fs::write(&path, "SF_DTLS_PEER_SHA256=deadbeefdeadbeef\n").unwrap();
        let err = load_dtls(Some(&path)).unwrap_err().to_string();
        assert!(err.contains("SF_DTLS_CERT_B64"), "{err}");
        assert!(err.contains("sf-keygen"), "{err}");
        assert!(err.contains("--env-file secrets/controller.env"), "{err}");
        assert!(!err.contains("deadbeef"), "錯誤訊息不可帶變數的值：{err}");

        // 檔案不存在
        let missing = dir.join("沒有這個檔.env");
        let err = load_dtls(Some(&missing)).unwrap_err().to_string();
        assert!(err.contains("sf-keygen"), "{err}");
        std::fs::remove_dir_all(&dir).ok();
    }
}
