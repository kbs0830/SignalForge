//! DTLS 1.3 行程內互通測試：兩個端點走 127.0.0.1 的臨時埠。
//!
//! 涵蓋握手與雙向資料、雙向指紋釘選、線上封包證據（版本、unified header、明文不外洩）、
//! 重播防護、換來源埠重新握手、以及降級嘗試被拒絕。

mod common;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{
    Dir, Relay, config_pair, config_pair_with, contains_subslice, fast_timing, forge_client_hello,
    stranger_fingerprint,
};
use signalforge_link::dtls::{
    DtlsClient, DtlsConfig, DtlsServer, Identity, LinkError, MAX_PAYLOAD, MAX_PENDING_HANDSHAKES,
    MAX_UNVERIFIED_HANDSHAKES, MAX_UNVERIFIED_PER_IP, ProtocolVersion, ServerEvent, ServerStats,
    Timing, UNVERIFIED_TTL,
};
use signalforge_link::inspect;
use tokio::net::UdpSocket;
use tokio::sync::broadcast;
use tokio::time::timeout;

const WAIT: Duration = Duration::from_secs(5);

async fn start_server(cfg: DtlsConfig) -> DtlsServer {
    DtlsServer::bind("127.0.0.1:0".parse().unwrap(), cfg)
        .await
        .unwrap()
}

/// 等到符合條件的 server 事件。
async fn wait_event(
    rx: &mut broadcast::Receiver<ServerEvent>,
    pred: impl Fn(&ServerEvent) -> bool,
) -> ServerEvent {
    timeout(WAIT, async {
        loop {
            let ev = rx.recv().await.expect("事件通道不應關閉");
            if pred(&ev) {
                return ev;
            }
        }
    })
    .await
    .expect("等待 server 事件逾時")
}

/// 在 `dur` 內不應收到任何資料。
async fn assert_no_data(server: &mut DtlsServer, dur: Duration) {
    if let Ok(got) = timeout(dur, server.recv()).await {
        panic!("不應收到資料，卻收到：{:?}", got.map(|(a, d)| (a, d.len())));
    }
}

#[tokio::test]
async fn 握手成功並雙向交換資料() {
    let (server_cfg, client_cfg) = config_pair();
    let server_fp = server_cfg.local_fingerprint();
    let client_fp = client_cfg.local_fingerprint();

    let mut server = start_server(server_cfg).await;
    let mut events = server.subscribe();
    let server_addr = server.local_addr();

    let mut client = DtlsClient::connect(server_addr, client_cfg).await.unwrap();

    // 握手結果：client 看到的是 server 的指紋，版本是 DTLS 1.3
    assert_eq!(client.info().peer_fingerprint, server_fp);
    assert_eq!(client.info().version, ProtocolVersion::DTLS1_3);

    // 多筆訊息，含空訊息與上限大小的二進位資料
    let big: Vec<u8> = (0..MAX_PAYLOAD).map(|i| (i % 251) as u8).collect();
    let messages: Vec<Vec<u8>> = vec![
        b"first".to_vec(),
        Vec::new(),
        vec![0u8, 255, 1, 254],
        big.clone(),
    ];
    for m in &messages {
        client.send(m).await.unwrap();
    }
    let mut peer = None;
    for m in &messages {
        let (from, got) = timeout(WAIT, server.recv()).await.unwrap().unwrap();
        assert_eq!(&got, m);
        assert_eq!(from.port(), client.local_addr().port());
        peer = Some(from);
    }
    let peer = peer.unwrap();

    // server 以對端位址回送
    for m in &messages {
        server.send_to(peer, m).await.unwrap();
    }
    for m in &messages {
        let got = timeout(WAIT, client.recv()).await.unwrap().unwrap();
        assert_eq!(&got, m);
    }

    // server 事件：握手完成、對端指紋是 client 的、版本 DTLS 1.3
    let ev = wait_event(&mut events, |e| matches!(e, ServerEvent::Connected { .. })).await;
    let ServerEvent::Connected {
        fingerprint,
        version,
        ..
    } = ev
    else {
        unreachable!()
    };
    assert_eq!(fingerprint, client_fp);
    assert_eq!(version, ProtocolVersion::DTLS1_3);

    // 超過上限直接回錯，不分片
    let err = client.send(&vec![0u8; MAX_PAYLOAD + 1]).await.unwrap_err();
    assert!(matches!(err, LinkError::TooLarge { .. }));
    // 沒連線的位址
    let err = server
        .send_to("127.0.0.1:9".parse().unwrap(), b"x")
        .await
        .unwrap_err();
    assert!(matches!(err, LinkError::NoSession(_)));
}

#[tokio::test]
async fn client_釘錯_server_指紋時連線失敗且上層收不到資料() {
    let (server_cfg, client_cfg) = config_pair_with(None, Some(stranger_fingerprint()));
    let mut server = start_server(server_cfg).await;

    let started = Instant::now();
    let err = DtlsClient::connect(server.local_addr(), client_cfg)
        .await
        .unwrap_err();
    assert!(matches!(err, LinkError::PinMismatch), "實際錯誤：{err}");
    // 一收到 server 憑證就失敗，不會拖到握手逾時
    assert!(started.elapsed() < Duration::from_secs(3));

    assert_no_data(&mut server, Duration::from_millis(500)).await;
}

#[tokio::test]
async fn server_釘錯_client_指紋時連線失敗且上層收不到資料() {
    let (server_cfg, client_cfg) = config_pair_with(Some(stranger_fingerprint()), None);
    let mut server = start_server(server_cfg).await;
    let mut events = server.subscribe();

    // DTLS 1.3 的 client 先送出 Finished；connect 要等 server 確認，所以 server 拒絕時 connect 也會失敗。
    let started = Instant::now();
    let err = timeout(WAIT, DtlsClient::connect(server.local_addr(), client_cfg))
        .await
        .expect("connect 不應卡住")
        .unwrap_err();
    println!(
        "server 釘錯時 client.connect 的錯誤：{err}（{:?}）",
        started.elapsed()
    );
    assert!(
        matches!(err, LinkError::HandshakeTimeout),
        "實際錯誤：{err}"
    );

    // server 端：拒絕，原因是指紋不符
    let ev = wait_event(&mut events, |e| matches!(e, ServerEvent::Rejected { .. })).await;
    let ServerEvent::Rejected { reason, .. } = ev else {
        unreachable!()
    };
    assert!(reason.contains("指紋"), "拒絕原因：{reason}");

    // 上層一筆資料都收不到
    assert_no_data(&mut server, Duration::from_millis(700)).await;
}

#[tokio::test]
async fn 線上封包證據_版本為_dtls13_且明文不外洩() {
    let (server_cfg, client_cfg) = config_pair();
    let server = start_server(server_cfg).await;
    let relay = Relay::start(server.local_addr(), false).await;
    let mut server = server;

    let mut client = DtlsClient::connect(relay.addr, client_cfg).await.unwrap();
    // 先確認握手階段抓到的封包數，之後的封包才是應用資料階段
    let handshake_count = relay.captured().len();

    let marker = "SF-PLAINTEXT-MARKER-3c9e1b7a-紅綠燈-do-not-appear-on-wire".as_bytes();
    client.send(marker).await.unwrap();
    let (peer, got) = timeout(WAIT, server.recv()).await.unwrap().unwrap();
    assert_eq!(got, marker);
    server.send_to(peer, marker).await.unwrap();
    assert_eq!(timeout(WAIT, client.recv()).await.unwrap().unwrap(), marker);

    let all = relay.captured();
    assert!(all.len() > handshake_count, "應用資料階段應有封包");

    // 0. client 的第一個封包是 ClientHello，只提供 DTLS 1.3
    let first_ch = all
        .iter()
        .filter(|c| c.dir == Dir::ClientToServer)
        .find_map(|c| inspect::parse_client_hello(&c.data))
        .expect("應抓到 ClientHello");
    assert_eq!(first_ch.legacy_version, inspect::DTLS_1_2);
    assert_eq!(
        first_ch.supported_versions,
        vec![inspect::DTLS_1_3],
        "ClientHello 只能提供 DTLS 1.3"
    );
    assert!(
        first_ch
            .cipher_suites
            .iter()
            .all(|s| (0x1301..=0x1305).contains(s)),
        "只能有 TLS 1.3 的 cipher suite：{:x?}",
        first_ch.cipher_suites
    );

    // 1. server 送出的 ServerHello（含 HelloRetryRequest）supported_versions 選的都是 0xFEFC
    let hellos: Vec<_> = all
        .iter()
        .filter(|c| c.dir == Dir::ServerToClient)
        .filter_map(|c| inspect::parse_server_hello(&c.data))
        .collect();
    assert!(
        hellos.iter().any(|h| !h.is_hello_retry_request),
        "應抓到真正的 ServerHello"
    );
    assert!(
        hellos.iter().any(|h| h.is_hello_retry_request),
        "server 應先以 HelloRetryRequest 要求 cookie"
    );
    for h in &hellos {
        assert_eq!(h.selected_version, Some(inspect::DTLS_1_3), "{h:?}");
        assert_eq!(h.legacy_version, inspect::DTLS_1_2, "{h:?}");
    }

    println!(
        "線上證據：共 {} 個 datagram（握手 {}、應用資料階段 {}）；ClientHello 提供版本 {:04X?}；server 的 hello 訊息：{:?}",
        all.len(),
        handshake_count,
        all.len() - handshake_count,
        first_ch.supported_versions,
        hellos
            .iter()
            .map(|h| (
                h.is_hello_retry_request,
                format!("{:04X}", h.selected_version.unwrap_or(0))
            ))
            .collect::<Vec<_>>(),
    );

    // 2. 握手完成後的應用資料階段，兩個方向的封包都是 unified header（第一個位元組 & 0xE0 == 0x20）
    let app_phase = &all[handshake_count..];
    for dir in [Dir::ClientToServer, Dir::ServerToClient] {
        let pkts: Vec<_> = app_phase.iter().filter(|c| c.dir == dir).collect();
        assert!(!pkts.is_empty(), "{dir:?} 方向應有應用資料封包");
        for c in pkts {
            assert_eq!(
                c.data[0] & 0xE0,
                0x20,
                "{dir:?} 的應用資料紀錄不是 unified header"
            );
        }
    }
    // 整個過程沒有任何明文的 application_data（content type 23）紀錄
    for c in &all {
        assert!(
            inspect::parse_plain_records(&c.data)
                .iter()
                .all(|r| r.content_type != inspect::CONTENT_APPLICATION_DATA)
        );
    }

    println!(
        "應用資料階段各 datagram 的第一個位元組：{:02X?}",
        app_phase.iter().map(|c| c.data[0]).collect::<Vec<_>>()
    );

    // 3. 明文內容（整段與其中間一小段）沒有出現在任何一個 datagram 裡
    let fragment = &marker[10..30];
    for c in &all {
        assert!(!contains_subslice(&c.data, marker), "明文整段外洩");
        assert!(!contains_subslice(&c.data, fragment), "明文片段外洩");
    }
}

#[tokio::test]
async fn 重播的封包不會被重複交付() {
    let (server_cfg, client_cfg) = config_pair();
    let server = start_server(server_cfg).await;
    // 轉送器把每個 datagram（兩個方向、含握手）都送兩次
    let relay = Relay::start(server.local_addr(), true).await;
    let mut server = server;

    let mut client = DtlsClient::connect(relay.addr, client_cfg).await.unwrap();

    let count = 5usize;
    for i in 0..count {
        client.send(format!("msg-{i}").as_bytes()).await.unwrap();
    }
    let mut peer = None;
    for i in 0..count {
        let (from, got) = timeout(WAIT, server.recv()).await.unwrap().unwrap();
        assert_eq!(got, format!("msg-{i}").as_bytes());
        peer = Some(from);
    }
    for i in 0..count {
        server
            .send_to(peer.unwrap(), format!("echo-{i}").as_bytes())
            .await
            .unwrap();
    }
    for i in 0..count {
        let got = timeout(WAIT, client.recv()).await.unwrap().unwrap();
        assert_eq!(got, format!("echo-{i}").as_bytes());
    }

    // 重複的封包不能讓上層再收到一次
    assert_no_data(&mut server, Duration::from_millis(500)).await;
    assert!(
        timeout(Duration::from_millis(500), client.recv())
            .await
            .is_err(),
        "client 不應收到重播的資料"
    );

    // 確認轉送器真的重複送了封包
    let sent = relay
        .captured()
        .iter()
        .filter(|c| c.dir == Dir::ClientToServer)
        .count();
    let unique = {
        let mut set = std::collections::HashSet::new();
        for c in relay
            .captured()
            .iter()
            .filter(|c| c.dir == Dir::ClientToServer)
        {
            set.insert(c.data.clone());
        }
        set.len()
    };
    assert!(
        sent > unique,
        "轉送器應有送出重複的 datagram（總數 {sent}、不重複 {unique}）"
    );
}

#[tokio::test]
async fn 同一個對端換新來源埠重新握手() {
    let (server_cfg, client_cfg) = config_pair();
    let mut server = start_server(server_cfg).await;
    let addr = server.local_addr();

    // 第一個連線
    let client1 = DtlsClient::connect(addr, client_cfg.clone()).await.unwrap();
    client1.send(b"from-1").await.unwrap();
    let (peer1, got) = timeout(WAIT, server.recv()).await.unwrap().unwrap();
    assert_eq!(got, b"from-1");

    // 舊連線還在，同一份身分換新來源埠再握手一次：不能被舊連線擋住
    let mut client2 = DtlsClient::connect(addr, client_cfg.clone()).await.unwrap();
    assert_ne!(client1.local_addr().port(), client2.local_addr().port());
    client2.send(b"from-2").await.unwrap();
    let (peer2, got) = timeout(WAIT, server.recv()).await.unwrap().unwrap();
    assert_eq!(got, b"from-2");
    assert_ne!(peer1, peer2);

    server.send_to(peer2, b"to-2").await.unwrap();
    assert_eq!(
        timeout(WAIT, client2.recv()).await.unwrap().unwrap(),
        b"to-2"
    );

    // 舊連線不受影響
    client1.send(b"from-1-again").await.unwrap();
    let (p, got) = timeout(WAIT, server.recv()).await.unwrap().unwrap();
    assert_eq!((p, got.as_slice()), (peer1, &b"from-1-again"[..]));
}

#[tokio::test]
async fn 同一個來源埠在舊連線未關閉時重新握手() {
    // 模擬對端行程被殺掉（沒有送 close_notify）後，用同一個來源埠重新連線。
    let (server_cfg, client_cfg) = config_pair();
    let mut server = start_server(server_cfg).await;
    let mut events = server.subscribe();
    let addr = server.local_addr();

    // 第一個 client 跑在獨立的 runtime 上，之後直接把 runtime 砍掉（socket 關閉、不送 close_notify）。
    let rt1 = tokio::runtime::Runtime::new().unwrap();
    let cfg1 = client_cfg.clone();
    let client1 = rt1
        .spawn(async move { DtlsClient::connect(addr, cfg1).await.unwrap() })
        .await
        .unwrap();
    let port = client1.local_addr().port();
    client1.send(b"first-life").await.unwrap();
    let (peer1, got) = timeout(WAIT, server.recv()).await.unwrap().unwrap();
    assert_eq!(got, b"first-life");
    wait_event(&mut events, |e| matches!(e, ServerEvent::Connected { .. })).await;

    rt1.shutdown_background();
    drop(client1);
    let _ = &mut events;

    // 等來源埠釋放後，用同一個埠重新連線
    let local: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    let mut client2 = None;
    for _ in 0..40 {
        match DtlsClient::connect_from(local, addr, client_cfg.clone()).await {
            Ok(c) => {
                client2 = Some(c);
                break;
            }
            Err(LinkError::Io(_)) => tokio::time::sleep(Duration::from_millis(100)).await,
            Err(e) => panic!("重新握手失敗：{e}"),
        }
    }
    let mut client2 = client2.expect("同一個來源埠應能重新握手");
    assert_eq!(client2.local_addr().port(), port);

    client2.send(b"second-life").await.unwrap();
    let (peer2, got) = timeout(WAIT, server.recv()).await.unwrap().unwrap();
    assert_eq!(got, b"second-life");
    assert_eq!(peer1, peer2, "應是同一個來源位址");

    // 新連線取代舊連線後，server 可以回送給新連線
    server.send_to(peer2, b"welcome-back").await.unwrap();
    assert_eq!(
        timeout(WAIT, client2.recv()).await.unwrap().unwrap(),
        b"welcome-back"
    );
}

/// 用 dimpl 直接寫一個 DTLS 1.2 client 去連我們的 server，看握手能否完成。
async fn try_dtls12_client(server: SocketAddr, id: &Identity, dur: Duration) -> bool {
    use dimpl::{Config, Dtls, DtlsCertificate, Output};

    let sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    sock.connect(server).await.unwrap();
    let mut dtls = Dtls::new_12(
        Arc::new(Config::default()),
        DtlsCertificate {
            certificate: id.cert_der().to_vec(),
            private_key: id.key_der().to_vec(),
        },
        Instant::now(),
    );
    dtls.set_active(true);

    let deadline = tokio::time::Instant::now() + dur;
    let mut connected = false;
    let (mut sent, mut received) = (0usize, 0usize);
    let mut out_buf = vec![0u8; 2048];
    let mut rbuf = vec![0u8; 4096];
    loop {
        let wake;
        loop {
            match dtls.poll_output(&mut out_buf) {
                Output::Packet(p) => {
                    let _ = sock.send(p).await;
                    sent += 1;
                }
                Output::BufferTooSmall { needed } => out_buf.resize(needed, 0),
                Output::Timeout(t) => {
                    wake = Some(t);
                    break;
                }
                Output::Connected => connected = true,
                _ => {}
            }
        }
        if tokio::time::Instant::now() >= deadline {
            println!(
                "DTLS 1.2 client：送出 {sent} 個、收到 {received} 個 datagram，connected={connected}"
            );
            return connected;
        }
        let wake = wake
            .map(tokio::time::Instant::from_std)
            .unwrap_or(deadline)
            .min(deadline);
        tokio::select! {
            r = sock.recv(&mut rbuf) => {
                let Ok(n) = r else { continue };
                received += 1;
                if dtls.handle_timeout(Instant::now()).is_err() || dtls.handle_packet(&rbuf[..n]).is_err() {
                    return connected;
                }
            }
            _ = tokio::time::sleep_until(wake) => {
                if dtls.handle_timeout(Instant::now()).is_err() {
                    return connected;
                }
            }
        }
    }
}

#[tokio::test]
async fn dtls12_client_無法與_server_完成握手() {
    // 兩邊身分與指紋都正確配對；唯一的差別是 client 只會講 DTLS 1.2。
    let server_id = Identity::generate().unwrap();
    let client_id = Identity::generate().unwrap();
    let server_cfg = DtlsConfig::new(server_id, client_id.fingerprint()).with_timing(fast_timing());
    let mut server = start_server(server_cfg).await;
    let mut events = server.subscribe();

    let connected =
        try_dtls12_client(server.local_addr(), &client_id, Duration::from_secs(2)).await;
    assert!(!connected, "DTLS 1.2 client 不應握手成功");

    assert_no_data(&mut server, Duration::from_millis(300)).await;
    while let Ok(ev) = events.try_recv() {
        println!("DTLS 1.2 client 嘗試期間的 server 事件：{ev:?}");
        assert!(
            !matches!(ev, ServerEvent::Connected { .. }),
            "server 不應有任何連線完成：{ev:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// 偽造來源的 ClientHello 洪水、新舊會話並存時的封包分派
// ---------------------------------------------------------------------------

/// 輪詢 server 的統計，直到符合條件；逾時就 panic 並印出最後一次的數字。
async fn wait_stats(
    server: &DtlsServer,
    dur: Duration,
    what: &str,
    pred: impl Fn(&ServerStats) -> bool,
) -> ServerStats {
    let deadline = tokio::time::Instant::now() + dur;
    loop {
        let stats = server.stats().await.unwrap();
        if pred(&stats) {
            return stats;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "等待「{what}」逾時，最後的統計：{stats:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// client 送一筆、server 收到並確認內容，回傳 server 眼中的對端位址。
async fn client_to_server(client: &DtlsClient, server: &mut DtlsServer, msg: &[u8]) -> SocketAddr {
    client.send(msg).await.unwrap();
    let (from, got) = timeout(WAIT, server.recv())
        .await
        .expect("server 等不到 client 的資料")
        .unwrap();
    assert_eq!(got, msg);
    from
}

/// server 送一筆、client 收到並確認內容。
async fn server_to_client(
    server: &DtlsServer,
    client: &mut DtlsClient,
    peer: SocketAddr,
    msg: &[u8],
) {
    server.send_to(peer, msg).await.unwrap();
    let got = timeout(WAIT, client.recv())
        .await
        .expect("client 等不到 server 的資料")
        .unwrap();
    assert_eq!(got, msg);
}

/// 兩個池子上限的總和：洪水的數量要超過它，才證明「滿了」真的發生過。
const POOL_LIMITS_TOTAL: usize = MAX_PENDING_HANDSHAKES + MAX_UNVERIFIED_HANDSHAKES;

#[tokio::test]
async fn 偽造來源的_clienthello_洪水不會擋住合法握手也不影響既有連線() {
    let (server_cfg, client_cfg) = config_pair();
    // server 用預設計時：洪水期間垃圾會話靠短逾時清掉，而不是靠重傳用盡
    let mut server = start_server(server_cfg.with_timing(Timing::default())).await;
    let addr = server.local_addr();

    // 洪水之前就建立的連線
    let mut early = DtlsClient::connect(addr, client_cfg.clone()).await.unwrap();
    early.send(b"early-before-flood").await.unwrap();
    let (early_peer, got) = timeout(WAIT, server.recv()).await.unwrap().unwrap();
    assert_eq!(got, b"early-before-flood");

    // 洪水：300 個不同的來源（散在 127.0.0.2 起的 50 個 IP，每個 IP 6 個，低於每 IP 上限），
    // 各送一個合法格式、沒有 cookie 的 ClientHello 之後就不再回應
    let flood_count = 300usize;
    assert!(flood_count > POOL_LIMITS_TOTAL);
    let id = Identity::generate().unwrap();
    let mut flood = Vec::with_capacity(flood_count);
    for i in 0..flood_count {
        let ip = format!("127.0.0.{}", 2 + i / 6);
        let sock = UdpSocket::bind((ip.as_str(), 0)).await.unwrap();
        sock.send_to(&forge_client_hello(&id), addr).await.unwrap();
        flood.push(sock);
        if i % 20 == 19 {
            // 讓 server 有機會消化，避免接收緩衝區被填滿而掉封包
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    }

    // 尚未通過 cookie 的池子被填到上限、沒有超過；已通過 cookie 的池子完全沒被占用
    let stats = wait_stats(
        &server,
        WAIT,
        "洪水填滿尚未通過 cookie 的池子",
        |s| s.pending_unverified >= MAX_UNVERIFIED_HANDSHAKES,
    )
    .await;
    println!("洪水後（{flood_count} 個來源）：{stats:?}");
    assert_eq!(stats.pending_unverified, MAX_UNVERIFIED_HANDSHAKES);
    assert_eq!(stats.pending_verified, 0);
    assert_eq!(stats.active, 1);

    // 洪水還在池子裡的時候，合法的新握手照樣在正常時間內完成
    let started = Instant::now();
    let mut late = timeout(WAIT, DtlsClient::connect(addr, client_cfg.clone()))
        .await
        .expect("洪水期間合法握手卡住")
        .unwrap();
    let took = started.elapsed();
    println!("洪水期間合法握手耗時 {took:?}");
    assert!(took < Duration::from_secs(3), "合法握手太慢：{took:?}");

    let late_peer = client_to_server(&late, &mut server, b"late-after-flood").await;
    assert_eq!(late_peer.port(), late.local_addr().port());
    server_to_client(&server, &mut late, late_peer, b"late-reply").await;
    // 洪水之前就建立的連線兩個方向都還正常
    assert_eq!(
        client_to_server(&early, &mut server, b"early-after-flood").await,
        early_peer
    );
    server_to_client(&server, &mut early, early_peer, b"early-reply").await;

    let stats = server.stats().await.unwrap();
    println!("合法握手完成後：{stats:?}");
    assert_eq!(stats.active, 2);
    assert!(stats.pending_unverified <= MAX_UNVERIFIED_HANDSHAKES);
    assert_eq!(stats.pending_verified, 0);
    drop(flood);
}

#[tokio::test]
async fn 同一個來源_ip_的洪水只能擠掉自己的會話() {
    let (server_cfg, client_cfg) = config_pair();
    let mut server = start_server(server_cfg.with_timing(Timing::default())).await;
    let addr = server.local_addr();

    // 同一個 IP（127.0.0.1）換 300 個來源埠，各送一個沒有 cookie 的 ClientHello
    let id = Identity::generate().unwrap();
    let mut flood = Vec::new();
    for i in 0..300usize {
        let sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        sock.send_to(&forge_client_hello(&id), addr).await.unwrap();
        flood.push(sock);
        if i % 20 == 19 {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    }
    let stats = wait_stats(
        &server,
        WAIT,
        "單一 IP 的未通過 cookie 會話停在每 IP 上限",
        |s| s.pending_unverified >= MAX_UNVERIFIED_PER_IP,
    )
    .await;
    println!("單一 IP 洪水後：{stats:?}");
    assert_eq!(stats.pending_unverified, MAX_UNVERIFIED_PER_IP);

    // 同一個 IP 的合法 client 照樣握手成功（擠掉的是洪水裡最舊的）
    let mut client = timeout(WAIT, DtlsClient::connect(addr, client_cfg))
        .await
        .expect("單一 IP 洪水期間合法握手卡住")
        .unwrap();
    let peer = client_to_server(&client, &mut server, b"hello").await;
    server_to_client(&server, &mut client, peer, b"world").await;
    let stats = server.stats().await.unwrap();
    assert_eq!(stats.active, 1);
    assert!(stats.pending_unverified <= MAX_UNVERIFIED_PER_IP);
    drop(flood);
}

#[tokio::test]
async fn 未通過_cookie_的會話在短逾時後被清掉() {
    let (server_cfg, _) = config_pair();
    // 預設計時：server 的重傳間隔從 1 秒起，不會在 5 秒內因重傳用盡而先消失，清掉靠的是 UNVERIFIED_TTL
    let server = start_server(server_cfg.with_timing(Timing::default())).await;
    let addr = server.local_addr();

    let id = Identity::generate().unwrap();
    let sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let started = Instant::now();
    sock.send_to(&forge_client_hello(&id), addr).await.unwrap();

    // server 回的是 HelloRetryRequest（要求 cookie），不是真正的 ServerHello
    let mut buf = vec![0u8; 2048];
    let n = timeout(WAIT, sock.recv(&mut buf)).await.unwrap().unwrap();
    let hello = inspect::parse_server_hello(&buf[..n]).expect("應回 ServerHello 類訊息");
    assert!(hello.is_hello_retry_request);

    wait_stats(
        &server,
        WAIT,
        "會話出現在未通過 cookie 的池子",
        |s| s.pending_unverified == 1,
    )
    .await;
    // 接近到期之前還在（重傳不會讓它提早消失）
    tokio::time::sleep(
        UNVERIFIED_TTL - Duration::from_secs(2) - started.elapsed().min(Duration::from_secs(1)),
    )
    .await;
    assert_eq!(server.stats().await.unwrap().pending_unverified, 1);

    wait_stats(
        &server,
        UNVERIFIED_TTL + Duration::from_secs(3),
        "未通過 cookie 的會話被清掉",
        |s| s.pending_unverified == 0,
    )
    .await;
    let lived = started.elapsed();
    println!("未通過 cookie 的會話存活了 {lived:?}（上限 {UNVERIFIED_TTL:?}）");
    assert!(
        lived >= UNVERIFIED_TTL - Duration::from_millis(300),
        "存活 {lived:?}，比逾時短太多"
    );
    assert!(
        lived < UNVERIFIED_TTL + Duration::from_secs(2),
        "存活 {lived:?}，比逾時長太多"
    );
    assert_eq!(server.stats().await.unwrap(), ServerStats::default());
}

#[tokio::test]
async fn 金鑰更新後的連線在同位址出現偽造握手時資料照常收送() {
    let (server_cfg, client_cfg) = config_pair();
    // 把 AEAD 次數上限調低，連線很快就會自動 KeyUpdate，資料紀錄的 epoch 依序走到 4、5、6
    // （epoch 6 的低兩位元和握手 epoch 2 相同）。server 用預設計時，偽造的 pending 才不會因重傳用盡先消失。
    let server_cfg = server_cfg
        .with_timing(Timing::default())
        .with_aead_encryption_limit(16);
    let client_cfg = client_cfg.with_aead_encryption_limit(16);
    let mut server = start_server(server_cfg).await;
    let mut events = server.subscribe();
    let relay = Relay::start(server.local_addr(), false).await;

    let mut client = DtlsClient::connect(relay.addr, client_cfg).await.unwrap();
    let client_addr = client.local_addr();
    let peer = relay.server_side_addr(client_addr);

    // client 一直送資料，從轉送器抓到的 client 到 server 的密文紀錄觀察 epoch 位元：3 → 0 → 1 → 2 表示走到了 epoch 6
    let mut cursor = relay.captured().len();
    let mut bits: Vec<u8> = Vec::new();
    let mut sent = 0usize;
    while !bits.windows(4).any(|w| w == [3, 0, 1, 2]) {
        assert!(
            sent < 600,
            "送了 {sent} 筆資料仍沒走到 epoch 6，觀察到的 epoch 位元：{bits:?}"
        );
        assert_eq!(
            client_to_server(&client, &mut server, format!("pre-{sent}").as_bytes()).await,
            peer
        );
        server_to_client(
            &server,
            &mut client,
            peer,
            format!("pre-echo-{sent}").as_bytes(),
        )
        .await;
        sent += 1;
        let all = relay.captured();
        for c in &all[cursor..] {
            if c.dir == Dir::ClientToServer && inspect::is_unified_header(c.data[0]) {
                let b = inspect::unified_epoch_bits(c.data[0]);
                if bits.last() != Some(&b) {
                    bits.push(b);
                }
            }
        }
        cursor = all.len();
    }
    println!("送了 {sent} 筆資料後 client 的資料紀錄走到 epoch 6，epoch 位元序列：{bits:?}");

    // 從「同一個位址」注入偽造的無 cookie ClientHello，讓該位址同時有 active 與 pending
    let id = Identity::generate().unwrap();
    let inject_mark = relay.captured().len();
    relay
        .inject_to_server(client_addr, &forge_client_hello(&id))
        .await;
    let stats = wait_stats(&server, WAIT, "偽造的握手出現", |s| {
        s.pending_unverified == 1
    })
    .await;
    assert_eq!(stats.active, 1);

    // pending 存在期間：epoch 位元為 2 的資料紀錄兩條會話都收到，使用中的連線照樣雙向收送
    for i in 0..6 {
        assert_eq!(
            client_to_server(&client, &mut server, format!("during-{i}").as_bytes()).await,
            peer
        );
        server_to_client(
            &server,
            &mut client,
            peer,
            format!("during-echo-{i}").as_bytes(),
        )
        .await;
    }
    let during_epoch2_bits = relay.captured()[inject_mark..]
        .iter()
        .filter(|c| c.dir == Dir::ClientToServer && inspect::is_unified_header(c.data[0]))
        .filter(|c| inspect::unified_epoch_bits(c.data[0]) == 2)
        .count();
    assert!(
        during_epoch2_bits > 0,
        "pending 存在期間沒有 epoch 位元為 2 的資料紀錄，這個測試沒有涵蓋到要驗的情況"
    );
    println!("pending 存在期間，epoch 位元為 2 的資料紀錄有 {during_epoch2_bits} 個，全部正常送達");
    assert_eq!(server.stats().await.unwrap().pending_unverified, 1);

    // pending 逾時被清掉之後也正常
    wait_stats(
        &server,
        UNVERIFIED_TTL + Duration::from_secs(3),
        "偽造的握手逾時被清掉",
        |s| s.pending_unverified == 0,
    )
    .await;
    for i in 0..4 {
        assert_eq!(
            client_to_server(&client, &mut server, format!("after-{i}").as_bytes()).await,
            peer
        );
        server_to_client(
            &server,
            &mut client,
            peer,
            format!("after-echo-{i}").as_bytes(),
        )
        .await;
    }
    assert_eq!(server.stats().await.unwrap().active, 1);

    // 整個過程中使用中的連線沒有被拒絕或關閉
    while let Ok(ev) = events.try_recv() {
        assert!(
            matches!(ev, ServerEvent::Connected { .. }),
            "不應有 Connected 以外的事件：{ev:?}"
        );
    }
}
