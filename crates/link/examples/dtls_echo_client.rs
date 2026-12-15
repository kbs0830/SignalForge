//! DTLS 1.3 回聲客戶端：連上 server、送 3 筆訊息，確認每一筆都原樣回來。
//!
//! ```text
//! dtls_echo_client --env-file secrets/simulator.env [--server 127.0.0.1:5684]
//! ```
//!
//! 設定檔用 `sf-keygen` 產生。三筆都回來才以成功結束，否則回傳非 0。

use std::net::SocketAddr;
use std::time::Duration;

use signalforge_link::dtls::{DtlsClient, DtlsConfig, fingerprint_hex};
use tracing::{error, info};

fn parse_args() -> Result<(String, SocketAddr), String> {
    let mut env_file = None;
    let mut server: SocketAddr = "127.0.0.1:5684".parse().expect("固定字串");
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--env-file" => env_file = it.next(),
            "--server" => {
                server = it
                    .next()
                    .ok_or("--server 需要接位址")?
                    .parse()
                    .map_err(|_| "--server 不是有效的 host:port")?;
            }
            other => return Err(format!("不認得的參數：{other}")),
        }
    }
    Ok((env_file.ok_or("缺少 --env-file <路徑>")?, server))
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    let (env_file, server) = match parse_args() {
        Ok(v) => v,
        Err(msg) => {
            eprintln!("{msg}\n用法：dtls_echo_client --env-file <路徑> [--server 127.0.0.1:5684]");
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

    let mut client = match DtlsClient::connect(server, cfg).await {
        Ok(c) => c,
        Err(e) => {
            error!("連線失敗：{e}");
            std::process::exit(1);
        }
    };
    let info = client.info();
    info!(
        local = %client.local_addr(),
        version = ?info.version,
        peer_sha256 = %fingerprint_hex(&info.peer_fingerprint),
        "握手完成"
    );

    for i in 1..=3 {
        let msg = format!("signalforge 訊息 {i}");
        if let Err(e) = client.send(msg.as_bytes()).await {
            error!("送出失敗：{e}");
            std::process::exit(1);
        }
        info!(bytes = msg.len(), "送出：{msg}");
        match tokio::time::timeout(Duration::from_secs(5), client.recv()).await {
            Ok(Ok(echo)) if echo == msg.as_bytes() => {
                info!(
                    bytes = echo.len(),
                    "收到回送：{}",
                    String::from_utf8_lossy(&echo)
                );
            }
            Ok(Ok(other)) => {
                error!(bytes = other.len(), "回送內容與送出的不同");
                std::process::exit(1);
            }
            Ok(Err(e)) => {
                error!("接收失敗：{e}");
                std::process::exit(1);
            }
            Err(_) => {
                error!("等待回送逾時");
                std::process::exit(1);
            }
        }
    }
    info!("三筆訊息都原樣回來了");
}
