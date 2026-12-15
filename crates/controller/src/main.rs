//! SignalForge 運算層：號誌狀態機、配時演算法、HTTP API、SSE、儀表板靜態檔。

mod config;
mod engine;
mod http;
mod machine;
mod scaffold;

use std::net::SocketAddr;

use anyhow::{Context, Result};
use tokio::net::TcpListener;
use tracing_subscriber::EnvFilter;

use crate::config::Config;
use crate::engine::Engine;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let cfg = Config::load()?;
    let (engine, handle) = Engine::new(&cfg, scaffold::LINK);
    tokio::spawn(engine.run());
    tokio::spawn(scaffold::run(
        handle.clone(),
        cfg.sim.core.clone(),
        cfg.sim.seed,
        cfg.sim.scenario,
    ));

    let app = http::router(handle, &cfg);
    let listener = TcpListener::bind(&cfg.server.bind)
        .await
        .with_context(|| format!("無法綁定 {}", cfg.server.bind))?;
    tracing::info!(
        addr = %listener.local_addr()?,
        mode = ?cfg.sim.mode,
        seed = cfg.sim.seed,
        "SignalForge controller 啟動"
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
