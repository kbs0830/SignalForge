//! CoAP over DTLS 1.3 行程內互通測試：兩個端點走 127.0.0.1 的臨時埠，中間可以夾 UDP 轉送器丟包與錄封包。
//!
//! 涵蓋 POST 來回、server 層拒絕（4.04／4.05／4.15）、掉包重傳、回應掉包時的重複偵測、重傳用盡、
//! 單次上報、併發請求、重傳時間表、線上封包證據，以及對端重新握手後快取清除。

mod common;

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use coap_lite::option_value::OptionValueU16;
use coap_lite::{CoapOption, MessageClass, MessageType, Packet, RequestType};
use common::{Dir, Relay, config_pair, contains_subslice};
use signalforge_link::coap::{
    CONTENT_FORMAT_CBOR, CoapClient, CoapError, CoapOutcome, CoapRequest, CoapServer, Code,
    DedupConfig, PATH_EVENT, PATH_HEALTH, PATH_QUEUE, Retransmit,
};
use signalforge_link::dtls::{DtlsClient, DtlsConfig, MAX_PAYLOAD, ProtocolVersion, ServerEvent};
use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use tokio::time::timeout;

const WAIT: Duration = Duration::from_secs(5);

/// handler 收到的請求紀錄。
type Calls = Arc<Mutex<Vec<CoapRequest>>>;

/// 測試用的 server：記錄每個被呼叫的請求，回覆 `reply:` ＋ 請求 payload。
///
/// - 認得 `sensors/queue`、`sensors/event`、`sensors/health`，其餘回 `NotFound`。
/// - payload 以 `slow` 開頭的請求會先延遲 400 毫秒。
/// - payload 為 `panic` 的請求會讓 handler panic。
/// - payload 為 `huge` 的請求回應過長（放不進一個 datagram）。
struct TestServer {
    addr: SocketAddr,
    calls: Calls,
    events: broadcast::Receiver<ServerEvent>,
    task: JoinHandle<()>,
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn start_server(cfg: DtlsConfig) -> TestServer {
    start_server_with(cfg, DedupConfig::default()).await
}

async fn start_server_with(cfg: DtlsConfig, dedup: DedupConfig) -> TestServer {
    let server = CoapServer::bind("127.0.0.1:0".parse().unwrap(), cfg)
        .await
        .unwrap()
        .with_dedup(dedup);
    let addr = server.local_addr();
    let events = server.subscribe();
    let calls: Calls = Arc::default();
    let handler_calls = calls.clone();
    let task = tokio::spawn(async move {
        let _ = server
            .serve(move |req: CoapRequest| {
                let calls = handler_calls.clone();
                async move {
                    calls.lock().unwrap().push(req.clone());
                    if req.payload.starts_with(b"slow") {
                        tokio::time::sleep(Duration::from_millis(400)).await;
                    }
                    if req.payload == b"panic" {
                        panic!("測試用：handler 故意 panic");
                    }
                    if req.payload == b"huge" {
                        return CoapOutcome::Ok(vec![0xAB; MAX_PAYLOAD]);
                    }
                    match req.path.as_str() {
                        PATH_QUEUE | PATH_EVENT | PATH_HEALTH => {
                            let mut reply = b"reply:".to_vec();
                            reply.extend_from_slice(&req.payload);
                            CoapOutcome::Ok(reply)
                        }
                        _ => CoapOutcome::NotFound,
                    }
                }
            })
            .await;
    });
    TestServer {
        addr,
        calls,
        events,
        task,
    }
}

impl TestServer {
    fn call_count(&self) -> usize {
        self.calls.lock().unwrap().len()
    }
}

/// 很短的重傳策略：150 毫秒起跳、每次加倍、最多重傳 3 次（總共 4 次、共等 2.25 秒、沒有隨機成分）。
fn fast_policy() -> Retransmit {
    Retransmit {
        ack_timeout: Duration::from_millis(150),
        ack_random_factor: 1.0,
        max_retransmit: 3,
    }
}

/// 不重傳的長逾時：用在不該發生重傳的測試，避免偶發的慢而誤重傳。
fn patient() -> Retransmit {
    Retransmit::single(Duration::from_secs(5))
}

// ---------------------------------------------------------------------------
// 手工組 CoAP 訊息（直接經 DtlsClient 送）
// ---------------------------------------------------------------------------

fn raw_message(
    kind: MessageType,
    code: MessageClass,
    mid: u16,
    token: &[u8],
    path: &[&str],
    content_format: Option<u16>,
    payload: &[u8],
) -> Vec<u8> {
    let mut p = Packet::new();
    p.header.set_type(kind);
    p.header.code = code;
    p.header.message_id = mid;
    p.set_token(token.to_vec());
    for seg in path {
        p.add_option(CoapOption::UriPath, seg.as_bytes().to_vec());
    }
    if let Some(cf) = content_format {
        p.add_option_as(CoapOption::ContentFormat, OptionValueU16(cf));
    }
    p.payload = payload.to_vec();
    p.to_bytes().unwrap()
}

fn raw_post(mid: u16, token: &[u8], path: &[&str], cf: Option<u16>, payload: &[u8]) -> Vec<u8> {
    raw_message(
        MessageType::Confirmable,
        MessageClass::Request(RequestType::Post),
        mid,
        token,
        path,
        cf,
        payload,
    )
}

/// 送一個 datagram，等一個回應 datagram 並解碼。
async fn raw_exchange(client: &mut DtlsClient, bytes: &[u8]) -> Packet {
    client.send(bytes).await.unwrap();
    let data = timeout(WAIT, client.recv()).await.unwrap().unwrap();
    Packet::from_bytes(&data).expect("server 回的應是合法的 CoAP")
}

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

// ---------------------------------------------------------------------------
// 測試
// ---------------------------------------------------------------------------

#[tokio::test]
async fn post_來回_handler_收到正確的路徑與內容() {
    let (server_cfg, client_cfg) = config_pair();
    let server_fp = server_cfg.local_fingerprint();
    let server = start_server(server_cfg).await;
    let client = CoapClient::connect(server.addr, client_cfg).await.unwrap();
    assert_eq!(client.info().peer_fingerprint, server_fp);
    assert_eq!(client.info().version, ProtocolVersion::DTLS1_3);

    for (path, body) in [
        (PATH_QUEUE, &b"\xA1\x01\x02"[..]),
        (PATH_EVENT, &b"event-body"[..]),
        (PATH_HEALTH, &b""[..]),
    ] {
        let reply = client.post(path, body, patient()).await.unwrap();
        assert_eq!(reply.code, Code::CHANGED, "POST 成功應回 2.04");
        assert_eq!(reply.code.to_string(), "2.04");
        let mut expected = b"reply:".to_vec();
        expected.extend_from_slice(body);
        assert_eq!(reply.payload, expected);
        assert_eq!(reply.transmissions, 1);
        assert!(reply.rtt.is_some_and(|r| r < Duration::from_secs(2)));
    }

    let calls = server.calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[0].path, "sensors/queue");
    assert_eq!(calls[0].payload, b"\xA1\x01\x02");
    assert_eq!(calls[1].path, "sensors/event");
    assert_eq!(calls[2].path, "sensors/health");
    assert!(calls[2].payload.is_empty());
    assert!(
        calls
            .iter()
            .all(|c| c.peer.port() == client.local_addr().port())
    );
}

#[tokio::test]
async fn 不認得的路徑回_404() {
    let (server_cfg, client_cfg) = config_pair();
    let server = start_server(server_cfg).await;
    let client = CoapClient::connect(server.addr, client_cfg).await.unwrap();

    let err = client
        .post("sensors/unknown", b"x", patient())
        .await
        .unwrap_err();
    match err {
        CoapError::Status { code, .. } => {
            assert_eq!(code, Code::NOT_FOUND);
            assert_eq!(code.to_string(), "4.04");
        }
        other => panic!("應回 4.04，實際：{other:?}"),
    }
    // 錯誤不會弄壞連線
    client.post(PATH_QUEUE, b"ok", patient()).await.unwrap();
}

#[tokio::test]
async fn content_format_不對回_415_方法不對回_405() {
    let (server_cfg, client_cfg) = config_pair();
    let server = start_server(server_cfg).await;
    let mut raw = DtlsClient::connect(server.addr, client_cfg).await.unwrap();
    let path = ["sensors", "queue"];

    // Content-Format 是 JSON（50）
    let r = raw_exchange(&mut raw, &raw_post(1, &[1], &path, Some(50), b"{}")).await;
    assert_eq!(r.header.get_type(), MessageType::Acknowledgement);
    assert_eq!(r.header.message_id, 1);
    assert_eq!(r.get_token(), [1]);
    assert_eq!(u8::from(r.header.code), Code::UNSUPPORTED_CONTENT_FORMAT.0);
    assert_eq!(r.header.get_code(), "4.15");

    // 有 payload 卻沒標 Content-Format，同樣是 4.15
    let r = raw_exchange(&mut raw, &raw_post(2, &[2], &path, None, b"x")).await;
    assert_eq!(r.header.get_code(), "4.15");

    // GET：4.05
    let get = raw_message(
        MessageType::Confirmable,
        MessageClass::Request(RequestType::Get),
        3,
        &[3],
        &path,
        None,
        b"",
    );
    let r = raw_exchange(&mut raw, &get).await;
    assert_eq!(r.header.message_id, 3);
    assert_eq!(r.header.get_code(), "4.05");

    // PUT 帶正確的 Content-Format 也是 4.05
    let put = raw_message(
        MessageType::Confirmable,
        MessageClass::Request(RequestType::Put),
        4,
        &[4],
        &path,
        Some(CONTENT_FORMAT_CBOR),
        b"x",
    );
    let r = raw_exchange(&mut raw, &put).await;
    assert_eq!(r.header.get_code(), "4.05");

    // 不認得的 critical option（Block1）：4.02
    let mut p = Packet::from_bytes(&raw_post(5, &[5], &path, Some(60), b"x")).unwrap();
    p.add_option(CoapOption::Block1, vec![0x08]);
    let r = raw_exchange(&mut raw, &p.to_bytes().unwrap()).await;
    assert_eq!(r.header.get_code(), "4.02");

    // 這些請求都沒有進到 handler
    assert_eq!(server.call_count(), 0);

    // 正確的請求：2.04，帶 Content-Format 60 與 echo 的 token
    let r = raw_exchange(&mut raw, &raw_post(6, &[6, 6], &path, Some(60), b"hello")).await;
    assert_eq!(r.header.get_type(), MessageType::Acknowledgement);
    assert_eq!(r.header.message_id, 6);
    assert_eq!(r.get_token(), [6, 6]);
    assert_eq!(r.header.get_code(), "2.04");
    assert_eq!(r.payload, b"reply:hello");
    assert_eq!(
        r.get_first_option_as::<OptionValueU16>(CoapOption::ContentFormat)
            .unwrap()
            .unwrap()
            .0,
        CONTENT_FORMAT_CBOR
    );
    assert_eq!(server.call_count(), 1);
}

#[tokio::test]
async fn 掉了請求後用短逾時重傳成功() {
    let (server_cfg, client_cfg) = config_pair();
    let server = start_server(server_cfg).await;
    let relay = Relay::start(server.addr, false).await;
    let client = CoapClient::connect(relay.addr, client_cfg).await.unwrap();

    // 丟掉 client 送出的第一個應用資料 datagram
    relay.drop_next(Dir::ClientToServer, 1);
    let before = relay.count(Dir::ClientToServer);
    let reply = client
        .post(PATH_QUEUE, b"retry-me", fast_policy())
        .await
        .unwrap();

    assert_eq!(reply.transmissions, 2, "第一次被丟、第二次成功");
    assert_eq!(reply.rtt, None, "有重傳過就不報 RTT");
    assert_eq!(reply.payload, b"reply:retry-me");
    assert_eq!(relay.count(Dir::ClientToServer) - before, 2);
    assert_eq!(server.call_count(), 1);
}

#[tokio::test]
async fn 回應掉了時重傳不會讓_handler_重複處理() {
    let (server_cfg, client_cfg) = config_pair();
    let server = start_server(server_cfg).await;
    let relay = Relay::start(server.addr, false).await;
    let client = CoapClient::connect(relay.addr, client_cfg).await.unwrap();

    // 丟掉 server 送回的第一個資料 datagram（也就是第一個回應）
    relay.drop_next(Dir::ServerToClient, 1);
    let reply = client
        .post(PATH_EVENT, b"only-once", fast_policy())
        .await
        .unwrap();

    assert_eq!(reply.transmissions, 2);
    assert_eq!(reply.rtt, None);
    assert_eq!(reply.payload, b"reply:only-once", "重送的是上次的回應");
    assert_eq!(server.call_count(), 1, "重複的請求不可再呼叫 handler");
    let dropped = relay
        .captured()
        .iter()
        .filter(|c| c.dir == Dir::ServerToClient && c.dropped)
        .count();
    assert_eq!(dropped, 1, "轉送器應確實丟了一個回應");
}

#[tokio::test]
async fn 重傳用盡後回逾時且送出次數正確() {
    let (server_cfg, client_cfg) = config_pair();
    let server = start_server(server_cfg).await;
    let relay = Relay::start(server.addr, false).await;
    let client = CoapClient::connect(relay.addr, client_cfg).await.unwrap();

    // server 完全收不到（等同不回應）
    relay.set_blackhole(Dir::ClientToServer, true);
    let policy = fast_policy();
    let before = relay.count(Dir::ClientToServer);
    let started = Instant::now();
    let err = client.post(PATH_QUEUE, b"void", policy).await.unwrap_err();
    let elapsed = started.elapsed();

    match err {
        CoapError::Timeout { transmissions } => {
            assert_eq!(transmissions, 1 + policy.max_retransmit)
        }
        other => panic!("應回逾時，實際：{other:?}"),
    }
    assert_eq!(
        relay.count(Dir::ClientToServer) - before,
        (1 + policy.max_retransmit) as usize,
        "轉送器應看到 1 + max_retransmit 個 datagram"
    );
    // 150 + 300 + 600 + 1200 = 2250 毫秒（沒有隨機成分）
    assert!(
        elapsed >= Duration::from_millis(2200),
        "太早放棄：{elapsed:?}"
    );
    assert!(elapsed < Duration::from_secs(4), "太晚放棄：{elapsed:?}");
    assert_eq!(server.call_count(), 0);
}

#[tokio::test]
async fn single_只送一次且到期就放棄() {
    let (server_cfg, client_cfg) = config_pair();
    let server = start_server(server_cfg).await;
    let relay = Relay::start(server.addr, false).await;
    let client = CoapClient::connect(relay.addr, client_cfg).await.unwrap();

    // 回應一律丟掉：server 有處理，但 client 收不到
    relay.set_blackhole(Dir::ServerToClient, true);
    let before = relay.count(Dir::ClientToServer);
    let deadline = Duration::from_millis(400);
    let started = Instant::now();
    let err = client
        .post(PATH_QUEUE, b"one-shot", Retransmit::single(deadline))
        .await
        .unwrap_err();
    let elapsed = started.elapsed();

    assert!(
        matches!(err, CoapError::Timeout { transmissions: 1 }),
        "實際：{err:?}"
    );
    assert!(elapsed >= deadline, "太早放棄：{elapsed:?}");
    assert!(
        elapsed < deadline + Duration::from_millis(800),
        "太晚放棄：{elapsed:?}"
    );
    // 等一下確認沒有悄悄重傳
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(relay.count(Dir::ClientToServer) - before, 1);
    assert_eq!(server.call_count(), 1);
}

#[tokio::test]
async fn 兩個同時進行的_post_各自拿到自己的回應() {
    let (server_cfg, client_cfg) = config_pair();
    let server = start_server(server_cfg).await;
    let client = CoapClient::connect(server.addr, client_cfg).await.unwrap();
    let client2 = client.clone();

    let started = Instant::now();
    // 慢的先送、快的後送；快的應該先完成，而且兩邊各拿各的
    let slow = tokio::spawn(async move {
        let reply = client2
            .post(PATH_QUEUE, b"slow-A", patient())
            .await
            .unwrap();
        (reply, started.elapsed())
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    let fast = client.post(PATH_EVENT, b"fast-B", patient()).await.unwrap();
    let fast_elapsed = started.elapsed();
    let (slow_reply, slow_elapsed) = slow.await.unwrap();

    assert_eq!(fast.payload, b"reply:fast-B");
    assert_eq!(slow_reply.payload, b"reply:slow-A");
    assert_eq!(fast.transmissions, 1);
    assert_eq!(slow_reply.transmissions, 1);
    assert!(
        fast_elapsed < slow_elapsed,
        "快的應先完成（快 {fast_elapsed:?}、慢 {slow_elapsed:?}）"
    );
    assert!(slow_elapsed >= Duration::from_millis(400));
    assert_eq!(server.call_count(), 2);

    // 再來一輪大量併發：每個都拿到自己的 payload
    let mut tasks = Vec::new();
    for i in 0..20 {
        let c = client.clone();
        tasks.push(tokio::spawn(async move {
            let body = format!("n-{i}");
            let reply = c
                .post(PATH_HEALTH, body.as_bytes(), patient())
                .await
                .unwrap();
            (body, reply)
        }));
    }
    for t in tasks {
        let (body, reply) = t.await.unwrap();
        assert_eq!(reply.payload, format!("reply:{body}").as_bytes());
    }
}

#[test]
fn 重傳時間表是純函式() {
    let policy = Retransmit::rfc7252();
    assert_eq!(policy.ack_timeout, Duration::from_secs(2));
    assert_eq!(policy.ack_random_factor, 1.5);
    assert_eq!(policy.max_retransmit, 4);

    for random in [0.0, 0.1, 0.5, 0.9, 1.0] {
        let s = policy.schedule(random);
        assert_eq!(s.retransmit_after.len() as u32, policy.max_retransmit);
        assert_eq!(s.transmissions(), 5);
        let first = s.retransmit_after[0];
        assert!(
            (Duration::from_secs(2)..=Duration::from_secs(3)).contains(&first),
            "第一次 {first:?} 不在 2–3 秒"
        );
        let waits: Vec<_> = s.waits().collect();
        for pair in waits.windows(2) {
            assert_eq!(pair[1], pair[0] * 2, "之後每次加倍：{waits:?}");
        }
    }
    // 同樣的輸入永遠得到同樣的輸出
    assert_eq!(policy.schedule(0.37), policy.schedule(0.37));
    // 真正抽隨機值的版本也落在範圍內
    for _ in 0..200 {
        let first = policy.random_schedule().retransmit_after[0];
        assert!((Duration::from_secs(2)..=Duration::from_secs(3)).contains(&first));
    }
}

#[tokio::test]
async fn 線上封包找不到明文路徑與內容() {
    let (server_cfg, client_cfg) = config_pair();
    let server = start_server(server_cfg).await;
    let relay = Relay::start(server.addr, false).await;
    let client = CoapClient::connect(relay.addr, client_cfg).await.unwrap();
    let handshake_count = relay.captured().len();

    let marker = b"SF-COAP-PLAINTEXT-MARKER-7d41c2e9-do-not-appear-on-wire";
    for path in [PATH_QUEUE, PATH_EVENT, PATH_HEALTH] {
        let reply = client.post(path, marker, patient()).await.unwrap();
        let mut expected = b"reply:".to_vec();
        expected.extend_from_slice(marker);
        assert_eq!(reply.payload, expected);
    }

    let all = relay.captured();
    let app_phase = &all[handshake_count..];
    assert!(
        app_phase.len() >= 6,
        "三次交易至少六個 datagram，實際 {}",
        app_phase.len()
    );
    let needles: [&[u8]; 8] = [
        b"sensors",
        b"queue",
        b"event",
        b"health",
        marker,
        &marker[10..30],
        b"reply:",
        b"SF-COAP",
    ];
    for c in &all {
        for needle in needles {
            assert!(
                !contains_subslice(&c.data, needle),
                "明文外洩：{}",
                String::from_utf8_lossy(needle)
            );
        }
    }
    // 應用資料階段全是 DTLS 1.3 的密文紀錄（unified header）
    for c in app_phase {
        assert_eq!(c.data[0] & 0xE0, 0x20, "{:?} 不是密文紀錄", c.dir);
    }
    println!(
        "線上證據：共 {} 個 datagram（握手 {}、CoAP 階段 {}），沒有出現 sensors／queue／event／health／payload 標記",
        all.len(),
        handshake_count,
        app_phase.len()
    );
}

#[tokio::test]
async fn 對端重新握手後快取不會把新連線的同號_message_id_當成重傳() {
    let (server_cfg, client_cfg) = config_pair();
    let mut server = start_server(server_cfg).await;
    let addr = server.addr;
    let path = ["sensors", "queue"];
    const MID: u16 = 0x4242;

    // 第一條連線跑在獨立的 runtime 上，之後直接砍掉（不送 close_notify），模擬 Pi 的行程被殺。
    let rt1 = tokio::runtime::Runtime::new().unwrap();
    let cfg1 = client_cfg.clone();
    let mut client1 = rt1
        .spawn(async move { DtlsClient::connect(addr, cfg1).await.unwrap() })
        .await
        .unwrap();
    let port = client1.local_addr().port();

    let first = raw_post(MID, &[1, 1], &path, Some(60), b"first");
    let r1 = raw_exchange(&mut client1, &first).await;
    assert_eq!(r1.payload, b"reply:first");
    assert_eq!(server.call_count(), 1);

    // 對照組：同一條連線、同一個 Message ID 再送一次 = 重傳，只重送上次的回應，handler 不再被呼叫
    let again = raw_exchange(&mut client1, &first).await;
    assert_eq!(again.payload, b"reply:first");
    assert_eq!(again.get_token(), [1, 1]);
    assert_eq!(server.call_count(), 1, "重傳不可再呼叫 handler");

    // 砍掉舊連線，用同一個來源埠重新握手
    rt1.shutdown_background();
    drop(client1);
    let local: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    let mut client2 = None;
    for _ in 0..40 {
        match DtlsClient::connect_from(local, addr, client_cfg.clone()).await {
            Ok(c) => {
                client2 = Some(c);
                break;
            }
            Err(signalforge_link::dtls::LinkError::Io(_)) => {
                tokio::time::sleep(Duration::from_millis(100)).await
            }
            Err(e) => panic!("重新握手失敗：{e}"),
        }
    }
    let mut client2 = client2.expect("同一個來源埠應能重新握手");
    assert_eq!(client2.local_addr().port(), port);
    wait_event(&mut server.events, |e| {
        matches!(e, ServerEvent::Connected { .. })
    })
    .await;

    // 新連線用同一個 Message ID、不同的 token 與內容：必須是全新的請求
    let second = raw_post(MID, &[2, 2], &path, Some(60), b"second");
    let r2 = raw_exchange(&mut client2, &second).await;
    assert_eq!(r2.get_token(), [2, 2], "不可回成舊連線的回應");
    assert_eq!(r2.payload, b"reply:second");
    assert_eq!(server.call_count(), 2, "新連線的請求必須呼叫 handler");
    assert_eq!(server.calls.lock().unwrap()[1].payload, b"second");
}

#[tokio::test]
async fn 空的_con_當成_ping_回_rst_垃圾資料被丟棄() {
    let (server_cfg, client_cfg) = config_pair();
    let server = start_server(server_cfg).await;
    let mut raw = DtlsClient::connect(server.addr, client_cfg).await.unwrap();

    // 垃圾 datagram 不能弄壞 server，也沒有回應
    for junk in [
        &b""[..],
        &b"\x01"[..],
        &b"not coap at all"[..],
        &[0x48u8, 2, 0, 1][..],
    ] {
        raw.send(junk).await.unwrap();
    }
    assert!(
        timeout(Duration::from_millis(300), raw.recv())
            .await
            .is_err(),
        "垃圾資料不應有回應"
    );

    // CoAP ping：空的 CON → RST，Message ID 相同
    let ping = raw_message(
        MessageType::Confirmable,
        MessageClass::Empty,
        0x0777,
        &[],
        &[],
        None,
        b"",
    );
    let r = raw_exchange(&mut raw, &ping).await;
    assert_eq!(r.header.get_type(), MessageType::Reset);
    assert_eq!(r.header.message_id, 0x0777);
    assert_eq!(r.header.code, MessageClass::Empty);

    // 之後仍可正常使用
    let ok = raw_exchange(
        &mut raw,
        &raw_post(9, &[9], &["sensors", "health"], Some(60), b"hb"),
    )
    .await;
    assert_eq!(ok.header.get_code(), "2.04");
    assert_eq!(server.call_count(), 1);
}

#[tokio::test]
async fn non_請求回_non_回應且重複的_non_不會再處理() {
    let (server_cfg, client_cfg) = config_pair();
    let server = start_server(server_cfg).await;
    let mut raw = DtlsClient::connect(server.addr, client_cfg).await.unwrap();

    let non = raw_message(
        MessageType::NonConfirmable,
        MessageClass::Request(RequestType::Post),
        21,
        &[7, 7, 7],
        &["sensors", "event"],
        Some(60),
        b"non-body",
    );
    let r = raw_exchange(&mut raw, &non).await;
    assert_eq!(r.header.get_type(), MessageType::NonConfirmable);
    assert_eq!(r.get_token(), [7, 7, 7]);
    assert_eq!(r.header.get_code(), "2.04");
    assert_eq!(r.payload, b"reply:non-body");

    // 同一個 NON 再送：丟棄，沒有回應也沒有再呼叫 handler
    raw.send(&non).await.unwrap();
    assert!(
        timeout(Duration::from_millis(300), raw.recv())
            .await
            .is_err()
    );
    assert_eq!(server.call_count(), 1);
}

#[tokio::test]
async fn handler_panic_回_500_回應過長回_500_都不會卡住() {
    let (server_cfg, client_cfg) = config_pair();
    let server = start_server(server_cfg).await;
    let client = CoapClient::connect(server.addr, client_cfg).await.unwrap();

    for body in [&b"panic"[..], &b"huge"[..]] {
        let err = client.post(PATH_QUEUE, body, patient()).await.unwrap_err();
        match err {
            CoapError::Status { code, .. } => assert_eq!(code, Code::INTERNAL_SERVER_ERROR),
            other => panic!("應回 5.00，實際：{other:?}"),
        }
    }
    // server 還活著
    client
        .post(PATH_QUEUE, b"still-alive", patient())
        .await
        .unwrap();
    assert_eq!(server.call_count(), 3);
}

#[tokio::test]
async fn client_端的請求過長與路徑不合法會回錯而不是截斷() {
    let (server_cfg, client_cfg) = config_pair();
    let server = start_server(server_cfg).await;
    let relay = Relay::start(server.addr, false).await;
    let client = CoapClient::connect(relay.addr, client_cfg).await.unwrap();
    let before = relay.count(Dir::ClientToServer);

    let err = client
        .post(PATH_QUEUE, &vec![0u8; MAX_PAYLOAD], patient())
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            CoapError::TooLarge {
                max: MAX_PAYLOAD,
                ..
            }
        ),
        "{err:?}"
    );
    for bad in ["", "/", "a//b"] {
        let err = client.post(bad, b"x", patient()).await.unwrap_err();
        assert!(
            matches!(err, CoapError::InvalidPath(_)),
            "{bad:?} → {err:?}"
        );
    }
    assert_eq!(relay.count(Dir::ClientToServer), before, "什麼都不該送出");
    assert_eq!(server.call_count(), 0);
}

#[tokio::test]
async fn 重複偵測快取有上限且會過期() {
    let (server_cfg, client_cfg) = config_pair();
    let dedup = DedupConfig {
        lifetime: Duration::from_millis(300),
        capacity: 4,
    };
    let server = start_server_with(server_cfg, dedup).await;
    let mut raw = DtlsClient::connect(server.addr, client_cfg).await.unwrap();
    let path = ["sensors", "queue"];

    let msg = raw_post(100, &[1], &path, Some(60), b"a");
    raw_exchange(&mut raw, &msg).await;
    assert_eq!(server.call_count(), 1);

    // 期限內重送：重複
    raw_exchange(&mut raw, &msg).await;
    assert_eq!(server.call_count(), 1);

    // 過期後：視為新請求（對端不可能還在重傳了）
    tokio::time::sleep(Duration::from_millis(400)).await;
    raw_exchange(&mut raw, &msg).await;
    assert_eq!(server.call_count(), 2);

    // 超過容量：最舊的被擠掉，重送會再被處理；最新的仍受保護
    for mid in 200..206u16 {
        raw_exchange(&mut raw, &raw_post(mid, &[2], &path, Some(60), b"b")).await;
    }
    let after_fill = server.call_count();
    raw_exchange(&mut raw, &raw_post(205, &[2], &path, Some(60), b"b")).await;
    assert_eq!(server.call_count(), after_fill, "最新的紀錄應還在");
    raw_exchange(&mut raw, &raw_post(200, &[2], &path, Some(60), b"b")).await;
    assert_eq!(server.call_count(), after_fill + 1, "最舊的紀錄應已被擠掉");
}

#[tokio::test]
async fn 連續三十次上報都拿到各自的回應() {
    let (server_cfg, client_cfg) = config_pair();
    let server = start_server(server_cfg).await;
    let client = CoapClient::connect(server.addr, client_cfg).await.unwrap();

    for i in 0..30 {
        let reply = client
            .post(PATH_QUEUE, format!("q{i}").as_bytes(), patient())
            .await
            .unwrap();
        assert_eq!(reply.payload, format!("reply:q{i}").as_bytes());
        assert_eq!(reply.transmissions, 1);
    }
    assert_eq!(server.call_count(), 30);
}
