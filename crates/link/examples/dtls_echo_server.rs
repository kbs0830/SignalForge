//! DTLS 1.3 回聲伺服器：把收到的每一筆訊息原樣送回去。
//!
//! ```text
//! dtls_echo_server --env-file secrets/controller.env [--bind 127.0.0.1:5684]
//! ```
//!
//! 按 Ctrl-C 結束。設定檔用 `sf-keygen` 產生。

use std::net::SocketAddr;

use signalforge_link::dtls::{DtlsConfig, DtlsServer, ServerEvent, fingerprint_hex};
use tracing::{error, info};

fn parse_args() -> Result<(String, SocketAddr), String> {
    let mut env_file = None;
    let mut bind: SocketAddr = "127.0.0.1:5684".parse().expect("固定字串");
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--env-file" => env_file = it.next(),
            "--bind" => {
                bind = it
                    .next()
                    .ok_or("--bind 需要接位址")?
                    .parse()
                    .map_err(|_| "--bind 不是有效的 host:port")?;
            }
            other => return Err(format!("不認得的參數：{other}")),
        }
    }
    Ok((env_file.ok_or("缺少 --env-file <路徑>")?, bind))
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    let (env_file, bind) = match parse_args() {
        Ok(v) => v,
        Err(msg) => {
            eprintln!("{msg}\n用法：dtls_echo_server --env-file <路徑> [--bind 127.0.0.1:5684]");
            std::process::exit(2);
        }
    };
    let cfg = match DtlsConfig::from_env_file(&env_file) {
        Ok(c) => c,
        Err(e) => {
            error!("讀取設定失敗：{e}");
            std::process::exit(1);
        }
    };
    info!(
        local_sha256 = %fingerprint_hex(&cfg.local_fingerprint()),
        pinned_peer_sha256 = %fingerprint_hex(&cfg.peer_fingerprint()),
        "設定載入完成"
    );

    let mut server = match DtlsServer::bind(bind, cfg).await {
        Ok(s) => s,
        Err(e) => {
            error!("綁定失敗：{e}");
            std::process::exit(1);
        }
    };

    let mut events = server.subscribe();
    tokio::spawn(async move {
        while let Ok(ev) = events.recv().await {
            match ev {
                ServerEvent::Connected {
                    peer,
                    fingerprint,
                    version,
                } => info!(
                    %peer,
                    ?version,
                    peer_sha256 = %fingerprint_hex(&fingerprint),
                    "握手完成"
                ),
                ServerEvent::Rejected { peer, reason } => {
                    error!(%peer, %reason, "連線被拒絕")
                }
                ServerEvent::Closed { peer } => info!(%peer, "對端關閉連線"),
            }
        }
    });

    loop {
        tokio::select! {
            r = server.recv() => match r {
                Ok((peer, data)) => {
                    info!(%peer, bytes = data.len(), "收到");
                    match server.send_to(peer, &data).await {
                        Ok(()) => info!(%peer, bytes = data.len(), "回送"),
                        Err(e) => error!(%peer, "回送失敗：{e}"),
                    }
                }
                Err(e) => {
                    error!("server 結束：{e}");
                    break;
                }
            },
            _ = tokio::signal::ctrl_c() => {
                info!("收到 Ctrl-C，結束");
                break;
            }
        }
    }
}
