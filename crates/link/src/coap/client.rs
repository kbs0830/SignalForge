//! CoAP client：包住 [`DtlsClient`]，送 CON 的 `POST` 並等 piggybacked ACK。

use std::collections::HashMap;
use std::fmt;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use coap_lite::{MessageClass, MessageType};
use tokio::sync::{mpsc, oneshot};
use tracing::{debug, trace};

use super::message::{self, raw_code};
use super::{CoapError, Code, Retransmit, random_bytes};
use crate::dtls::{DtlsClient, DtlsConfig, LinkError, SessionInfo};

/// token 長度（位元組）。同時在途的請求只有幾個，4 個隨機位元組足夠且省空間。
const TOKEN_LEN: usize = 4;

/// 成功的回應（2.xx）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoapReply {
    /// 回應碼（2.xx，`POST` 正常為 2.04）。
    pub code: Code,
    /// 回應的 payload（CBOR 位元組；可能為空）。
    pub payload: Vec<u8>,
    /// 從第一次送出到收到回應的時間。
    ///
    /// 有重傳過就是 `None`：收到的回應分不出是對應哪一次傳送，量出來的時間沒有意義。
    pub rtt: Option<Duration>,
    /// 總共送出幾次（含第一次，沒重傳就是 1）。
    pub transmissions: u32,
}

/// 背景讀取 task 轉交給等待者的訊息。
enum Incoming {
    /// piggybacked 回應：回應碼與 payload，以及收到的時刻。
    Response {
        code: Code,
        payload: Vec<u8>,
        at: Instant,
    },
    /// 空 ACK（對端想用 separate response）。
    EmptyAck,
    /// RST。
    Reset,
}

struct Waiter {
    mid: u16,
    tx: oneshot::Sender<Incoming>,
}

/// 等待中的請求，以 token 為鍵。
type PendingMap = Arc<Mutex<HashMap<Vec<u8>, Waiter>>>;

fn lock(map: &PendingMap) -> std::sync::MutexGuard<'_, HashMap<Vec<u8>, Waiter>> {
    // 持鎖期間不會 panic；真的中毒了也只是 HashMap，繼續用。
    map.lock().unwrap_or_else(|e| e.into_inner())
}

/// 離開 `post` 時（成功、失敗或被取消）把等待者移除。
struct PendingGuard {
    map: PendingMap,
    token: Vec<u8>,
    mid: u16,
}

impl Drop for PendingGuard {
    fn drop(&mut self) {
        // 已被背景 task 取走時什麼都不做；token 若已被別的請求重用（Message ID 不同）也不能誤刪。
        let mut map = lock(&self.map);
        if map.get(&self.token).is_some_and(|w| w.mid == self.mid) {
            map.remove(&self.token);
        }
    }
}

enum Cmd {
    Send {
        data: Vec<u8>,
        reply: oneshot::Sender<Result<(), LinkError>>,
    },
}

struct Inner {
    cmd: mpsc::Sender<Cmd>,
    pending: PendingMap,
    next_mid: AtomicU16,
    info: SessionInfo,
    local_addr: SocketAddr,
}

/// CoAP client。可以 `Clone`，複本共用同一條 DTLS 連線；`post` 可以被多個 task 同時呼叫。
///
/// 所有複本都丟棄後，背景工作結束並送出 `close_notify`。
///
/// 回應一律要求 piggybacked ACK（同一個 Message ID 與 token）。本實作不支援 separate response：
/// 收到空 ACK 回 [`CoapError::SeparateResponseUnsupported`]，收到 RST 回 [`CoapError::Reset`]。
#[derive(Clone)]
pub struct CoapClient {
    inner: Arc<Inner>,
}

impl fmt::Debug for CoapClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CoapClient")
            .field("local_addr", &self.inner.local_addr)
            .field("info", &self.inner.info)
            .finish_non_exhaustive()
    }
}

impl CoapClient {
    /// 連到 `server`（DTLS 1.3 握手完成才回傳）。
    pub async fn connect(server: SocketAddr, cfg: DtlsConfig) -> Result<Self, CoapError> {
        let dtls = DtlsClient::connect(server, cfg).await?;
        Ok(Self::from_dtls(dtls))
    }

    /// 同 [`connect`](Self::connect)，但指定本地綁定位址（要固定來源埠時用）。
    pub async fn connect_from(
        local: SocketAddr,
        server: SocketAddr,
        cfg: DtlsConfig,
    ) -> Result<Self, CoapError> {
        let dtls = DtlsClient::connect_from(local, server, cfg).await?;
        Ok(Self::from_dtls(dtls))
    }

    fn from_dtls(dtls: DtlsClient) -> Self {
        let info = dtls.info();
        let local_addr = dtls.local_addr();
        let (cmd_tx, cmd_rx) = mpsc::channel(64);
        let pending: PendingMap = Arc::default();
        tokio::spawn(io_task(dtls, cmd_rx, pending.clone()));
        Self {
            inner: Arc::new(Inner {
                cmd: cmd_tx,
                pending,
                // Message ID 起始值隨機，之後遞增（RFC 7252 第 4.4 節建議）。
                next_mid: AtomicU16::new(u16::from_le_bytes(random_bytes::<2>())),
                info,
                local_addr,
            }),
        }
    }

    /// 握手結果：對端憑證指紋與協定版本（一定是 DTLS 1.3）。
    pub fn info(&self) -> SessionInfo {
        self.inner.info
    }

    /// 本地 UDP 位址。
    pub fn local_addr(&self) -> SocketAddr {
        self.inner.local_addr
    }

    /// 對資源 `path`（例如 `sensors/queue`）送 CON 的 `POST`，payload 的 Content-Format 固定為 CBOR（60）。
    ///
    /// 依 `policy` 在逾時時以同一個 Message ID 與 token 重傳；收到 2.xx 回傳 [`CoapReply`]，
    /// 其他回應碼回 [`CoapError::Status`]，重傳用盡回 [`CoapError::Timeout`]。
    pub async fn post(
        &self,
        path: &str,
        payload: &[u8],
        policy: Retransmit,
    ) -> Result<CoapReply, CoapError> {
        let segments = message::split_path(path)?;
        let mid = self.inner.next_mid.fetch_add(1, Ordering::Relaxed);

        // 註冊等待者（token 不可與在途的請求重複）。
        let (tx, mut rx) = oneshot::channel();
        let (token, _guard) = {
            let mut map = lock(&self.inner.pending);
            let token = loop {
                let t = random_bytes::<TOKEN_LEN>().to_vec();
                if !map.contains_key(&t) {
                    break t;
                }
            };
            map.insert(token.clone(), Waiter { mid, tx });
            let guard = PendingGuard {
                map: self.inner.pending.clone(),
                token: token.clone(),
                mid,
            };
            (token, guard)
        };

        let bytes = message::encode(&message::build_post(mid, &token, &segments, payload))?;
        let schedule = policy.random_schedule();

        let started = Instant::now();
        let mut transmissions = 0u32;
        for wait in schedule.waits() {
            self.send_datagram(&bytes).await?;
            transmissions += 1;
            if transmissions > 1 {
                debug!(path, mid, transmissions, "CoAP 重傳");
            }
            match tokio::time::timeout(wait, &mut rx).await {
                Ok(Ok(incoming)) => {
                    record_retransmits(transmissions);
                    return finish(incoming, started, transmissions);
                }
                Ok(Err(_)) => {
                    record_retransmits(transmissions);
                    return Err(CoapError::Closed);
                }
                Err(_) => {} // 逾時：進下一輪（重傳或放棄）
            }
        }
        record_retransmits(transmissions);
        debug!(path, mid, transmissions, "CoAP 重傳用盡，放棄");
        Err(CoapError::Timeout { transmissions })
    }

    async fn send_datagram(&self, bytes: &[u8]) -> Result<(), CoapError> {
        let (reply, reply_rx) = oneshot::channel();
        self.inner
            .cmd
            .send(Cmd::Send {
                data: bytes.to_vec(),
                reply,
            })
            .await
            .map_err(|_| CoapError::Closed)?;
        reply_rx.await.map_err(|_| CoapError::Closed)??;
        Ok(())
    }
}

/// 回報 OpenTelemetry 的重傳計數：第一次送出不算，之後每多送一次算一次重傳。
fn record_retransmits(transmissions: u32) {
    crate::telemetry::instruments()
        .record_coap_retransmits(u64::from(transmissions.saturating_sub(1)));
}

/// 把背景 task 轉來的訊息變成 `post` 的結果。
fn finish(
    incoming: Incoming,
    started: Instant,
    transmissions: u32,
) -> Result<CoapReply, CoapError> {
    match incoming {
        Incoming::Response { code, payload, at } => {
            if code.is_success() {
                Ok(CoapReply {
                    code,
                    payload,
                    rtt: (transmissions == 1).then(|| at.saturating_duration_since(started)),
                    transmissions,
                })
            } else {
                Err(CoapError::Status { code, payload })
            }
        }
        Incoming::EmptyAck => Err(CoapError::SeparateResponseUnsupported),
        Incoming::Reset => Err(CoapError::Reset),
    }
}

/// 背景 task：擁有 `DtlsClient`，一邊讀回應分給等待者，一邊把 `post` 要送的資料送出去。
async fn io_task(mut dtls: DtlsClient, mut cmd_rx: mpsc::Receiver<Cmd>, pending: PendingMap) {
    loop {
        tokio::select! {
            received = dtls.recv() => match received {
                Ok(data) => dispatch(&pending, &data),
                Err(e) => {
                    debug!(error = %e, "CoAP client 的 DTLS 連線結束");
                    break;
                }
            },
            cmd = cmd_rx.recv() => match cmd {
                Some(Cmd::Send { data, reply }) => {
                    let _ = reply.send(dtls.send(&data).await);
                }
                // 所有 CoapClient 複本都丟棄了：結束，丟掉 dtls 會送出 close_notify。
                None => break,
            },
        }
    }
    // 結束前把所有等待者放掉（它們的 oneshot 被丟棄，post 會回 Closed）。
    lock(&pending).clear();
}

/// 把收到的 datagram 交給對應的等待者。解析不了或對不上的一律丟棄並記 debug。
fn dispatch(pending: &PendingMap, data: &[u8]) {
    let Some(packet) = message::decode(data) else {
        debug!(bytes = data.len(), "CoAP client 丟棄無法解析的 datagram");
        return;
    };
    let at = Instant::now();
    let mid = packet.header.message_id;
    let kind = packet.header.get_type();
    let mut map = lock(pending);

    match (kind, packet.header.code) {
        // 空 ACK：只帶 Message ID，沒有 token，用 Message ID 找等待者。
        (MessageType::Acknowledgement, MessageClass::Empty) => {
            let token = map
                .iter()
                .find(|(_, w)| w.mid == mid)
                .map(|(t, _)| t.clone());
            match token.and_then(|t| map.remove(&t)) {
                Some(w) => {
                    let _ = w.tx.send(Incoming::EmptyAck);
                }
                None => trace!(mid, "CoAP client 收到對不上的空 ACK"),
            }
        }
        // RST：同樣以 Message ID 對應。
        (MessageType::Reset, _) => {
            let token = map
                .iter()
                .find(|(_, w)| w.mid == mid)
                .map(|(t, _)| t.clone());
            match token.and_then(|t| map.remove(&t)) {
                Some(w) => {
                    let _ = w.tx.send(Incoming::Reset);
                }
                None => trace!(mid, "CoAP client 收到對不上的 RST"),
            }
        }
        // piggybacked 回應：同一個 Message ID 且同一個 token。
        (MessageType::Acknowledgement, MessageClass::Response(_)) => {
            let token = packet.get_token().to_vec();
            if map.get(&token).is_some_and(|w| w.mid == mid) {
                if let Some(w) = map.remove(&token) {
                    let _ = w.tx.send(Incoming::Response {
                        code: Code(raw_code(&packet)),
                        payload: packet.payload,
                        at,
                    });
                }
            } else {
                // 已經完成或放棄的請求遲到的回應（例如重傳的第二份回應），丟棄。
                trace!(mid, "CoAP client 丟棄對不上任何等待中請求的回應");
            }
        }
        // 其他（server 主動送的 CON／NON、separate response 等）：不支援，丟棄。
        _ => debug!(mid, ?kind, "CoAP client 丟棄不支援的訊息型別"),
    }
}
