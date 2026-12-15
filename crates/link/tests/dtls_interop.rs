//! DTLS 1.3 行程內互通測試：兩個端點走 127.0.0.1 的臨時埠。
//!
//! 涵蓋握手與雙向資料、雙向指紋釘選、線上封包證據（版本、unified header、明文不外洩）、
//! 重播防護、換來源埠重新握手、以及降級嘗試被拒絕。

mod common;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{
    Dir, Relay, config_pair, config_pair_with, contains_subslice, fast_timing, stranger_fingerprint,
};
use signalforge_link::dtls::{
    DtlsClient, DtlsConfig, DtlsServer, Identity, LinkError, MAX_PAYLOAD, ProtocolVersion,
    ServerEvent,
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
