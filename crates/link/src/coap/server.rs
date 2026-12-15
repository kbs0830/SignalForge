//! CoAP server：包住 [`DtlsServer`]，把合規的 `POST` 交給 handler，並做重複偵測。

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use coap_lite::{MessageClass, MessageType, Packet, RequestType};
use tokio::sync::{broadcast, mpsc};
use tracing::{debug, trace, warn};

use super::message::{self, ContentFormatCheck, raw_code};
use super::{CoapError, Code};
use crate::dtls::{DtlsConfig, DtlsServer, ServerEvent};

/// 一個通過 server 這一層檢查的請求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoapRequest {
    /// 對端位址（DTLS 已驗證過身分的連線）。
    pub peer: SocketAddr,
    /// 資源路徑，例如 `sensors/queue`（沒有前導斜線；沒有 Uri-Path 時為空字串）。
    pub path: String,
    /// 請求 payload（CBOR 位元組，這一層不解析）。
    pub payload: Vec<u8>,
}

/// handler 對一個請求的處理結果，server 據此決定回應碼。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoapOutcome {
    /// 成功：回 2.04 Changed，payload 為回應內容（空的就不帶 payload 與 Content-Format）。
    Ok(Vec<u8>),
    /// 請求內容不合法（例如 CBOR 解不開）：回 4.00。
    BadRequest,
    /// 不認得這個資源路徑：回 4.04。
    NotFound,
    /// 太頻繁：回 4.29。
    TooManyRequests,
    /// 處理時出錯：回 5.00（handler panic 時 server 也會回這個）。
    InternalError,
}

impl CoapOutcome {
    fn into_parts(self) -> (Code, Vec<u8>) {
        match self {
            CoapOutcome::Ok(payload) => (Code::CHANGED, payload),
            CoapOutcome::BadRequest => (Code::BAD_REQUEST, Vec::new()),
            CoapOutcome::NotFound => (Code::NOT_FOUND, Vec::new()),
            CoapOutcome::TooManyRequests => (Code::TOO_MANY_REQUESTS, Vec::new()),
            CoapOutcome::InternalError => (Code::INTERNAL_SERVER_ERROR, Vec::new()),
        }
    }
}

/// 重複偵測快取的上限與期限。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DedupConfig {
    /// 一筆紀錄保留多久。預設為 RFC 7252 的 `EXCHANGE_LIFETIME`（以預設參數算出約 247 秒）：
    /// 超過這個時間，對端不可能還在重傳同一個 Message ID。
    pub lifetime: Duration,
    /// 最多保留幾筆（滿了就丟最舊的）。
    pub capacity: usize,
}

impl Default for DedupConfig {
    fn default() -> Self {
        Self {
            lifetime: Duration::from_secs(247),
            capacity: 4096,
        }
    }
}

// ---------------------------------------------------------------------------
// 重複偵測快取
// ---------------------------------------------------------------------------

type Key = (SocketAddr, u16);

enum State {
    /// handler 還在處理；重複的請求直接丟棄，等處理完會有回應。
    InProgress,
    /// 已經回應過：重複的 CON 把這份位元組原樣再送一次。
    Done(Vec<u8>),
}

struct Entry {
    serial: u64,
    inserted: Instant,
    confirmable: bool,
    state: State,
}

#[derive(Debug, PartialEq, Eq)]
enum Lookup {
    Miss,
    InProgress,
    Done { bytes: Vec<u8>, confirmable: bool },
}

/// 以（對端位址，Message ID）為鍵的快取。有數量上限與過期時間，所以不會因為對端亂送而無限成長。
struct DedupCache {
    cfg: DedupConfig,
    map: HashMap<Key, Entry>,
    /// 依插入順序（也就是過期順序）排列；清除對端時留下的過時項目在輪到時才丟掉。
    order: VecDeque<(Key, u64, Instant)>,
    next_serial: u64,
}

impl DedupCache {
    fn new(cfg: DedupConfig) -> Self {
        Self {
            cfg: DedupConfig {
                capacity: cfg.capacity.max(1),
                ..cfg
            },
            map: HashMap::new(),
            order: VecDeque::new(),
            next_serial: 0,
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.map.len()
    }

    fn expired(&self, inserted: Instant, now: Instant) -> bool {
        now.saturating_duration_since(inserted) >= self.cfg.lifetime
    }

    fn lookup(&mut self, key: Key, now: Instant) -> Lookup {
        let Some(entry) = self.map.get(&key) else {
            return Lookup::Miss;
        };
        if self.expired(entry.inserted, now) {
            self.map.remove(&key);
            return Lookup::Miss;
        }
        match &entry.state {
            State::InProgress => Lookup::InProgress,
            State::Done(bytes) => Lookup::Done {
                bytes: bytes.clone(),
                confirmable: entry.confirmable,
            },
        }
    }

    /// 丟掉過期的；`make_room` 時再丟最舊的直到有空位。
    fn purge(&mut self, now: Instant, make_room: bool) {
        while let Some(&(key, serial, at)) = self.order.front() {
            let full = make_room
                && (self.map.len() >= self.cfg.capacity
                    || self.order.len() >= self.cfg.capacity.saturating_mul(2));
            if !(self.expired(at, now) || full) {
                break;
            }
            self.order.pop_front();
            if self.map.get(&key).is_some_and(|e| e.serial == serial) {
                self.map.remove(&key);
            }
        }
    }

    /// 開始處理一個新請求，回傳這一筆的序號（完成時要憑序號回填）。
    fn begin(&mut self, key: Key, confirmable: bool, now: Instant) -> u64 {
        self.purge(now, true);
        let serial = self.next_serial;
        self.next_serial += 1;
        self.map.insert(
            key,
            Entry {
                serial,
                inserted: now,
                confirmable,
                state: State::InProgress,
            },
        );
        self.order.push_back((key, serial, now));
        serial
    }

    /// 回填回應。紀錄已被清掉（對端重新握手）或被擠掉時回 `false`，呼叫端不應再送這份回應。
    fn complete(&mut self, key: Key, serial: u64, bytes: Vec<u8>) -> bool {
        match self.map.get_mut(&key) {
            Some(e) if e.serial == serial => {
                e.state = State::Done(bytes);
                true
            }
            _ => false,
        }
    }

    /// 清掉某個對端位址的所有紀錄（該位址重新握手＝新連線，Message ID 與舊連線無關）。
    fn clear_peer(&mut self, peer: SocketAddr) {
        self.map.retain(|(p, _), _| *p != peer);
    }

    fn clear_all(&mut self) {
        self.map.clear();
        self.order.clear();
    }
}

// ---------------------------------------------------------------------------
// Server
// ---------------------------------------------------------------------------

/// CoAP server。以 [`serve`](Self::serve) 處理請求。
///
/// 只收 `POST` 且 Content-Format 為 `application/cbor` 的請求，其餘由這一層直接回 4.05／4.15；
/// 路徑是否存在由 handler 判斷。回應一律 piggyback 在 ACK 裡（CON 請求），NON 請求回 NON。
pub struct CoapServer {
    dtls: DtlsServer,
    events: broadcast::Receiver<ServerEvent>,
    /// 給外部訂閱者的預訂接收端，在 `bind` 時就建好（見 [`subscribe`](Self::subscribe)）。
    early_subscriber: std::sync::Mutex<Option<broadcast::Receiver<ServerEvent>>>,
    dedup: DedupConfig,
}

impl CoapServer {
    /// 綁定位址並開始接受 DTLS 握手。要臨時埠就傳 `127.0.0.1:0`。
    pub async fn bind(addr: SocketAddr, cfg: DtlsConfig) -> Result<Self, CoapError> {
        let dtls = DtlsServer::bind(addr, cfg).await?;
        let events = dtls.subscribe();
        let early_subscriber = std::sync::Mutex::new(Some(dtls.subscribe()));
        Ok(Self {
            dtls,
            events,
            early_subscriber,
            dedup: DedupConfig::default(),
        })
    }

    /// 取代重複偵測快取的上限與期限。
    pub fn with_dedup(mut self, dedup: DedupConfig) -> Self {
        self.dedup = dedup;
        self
    }

    /// 實際綁定的位址。
    pub fn local_addr(&self) -> SocketAddr {
        self.dtls.local_addr()
    }

    /// 底下 DTLS server 的入口閘門（見 [`DtlsServer::inbound_gate`]）：設成 `true` 就丟掉所有收到的 datagram。
    pub fn inbound_gate(&self) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
        self.dtls.inbound_gate()
    }

    /// 訂閱 DTLS 連線事件（握手完成、拒絕、關閉），原樣轉出。
    ///
    /// 第一次呼叫拿到的是 `bind` 時就預訂好的接收端：socket 一綁定就開始接受握手，
    /// 呼叫端從 `bind` 到訂閱之間若有初始化（開資料庫等），這段期間完成的握手事件也不會漏掉
    /// （broadcast 的新接收端只看得到訂閱之後的事件，這是 2026-12-15 正式站 `sensor.transport` 一直是 None 的原因）。
    /// 之後再呼叫就只收得到訂閱後的事件。
    pub fn subscribe(&self) -> broadcast::Receiver<ServerEvent> {
        let early = self
            .early_subscriber
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        early.unwrap_or_else(|| self.dtls.subscribe())
    }

    /// 開始處理請求，直到底下的 DTLS server 結束才回傳；丟棄這個 future 就停止（並關閉 socket）。
    ///
    /// 每個請求在自己的 task 裡呼叫 `handler`，所以處理得慢的請求不會擋住其他請求；
    /// handler panic 時該請求回 5.00。同一個對端、同一個 Message ID 的重傳 CON **不會**再呼叫 handler：
    /// 還在處理中就丟棄（處理完自然會有回應），已經回應過就把上次的回應原樣再送一次。
    pub async fn serve<H, Fut>(mut self, handler: H) -> Result<(), CoapError>
    where
        H: Fn(CoapRequest) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = CoapOutcome> + Send + 'static,
    {
        let (done_tx, mut done_rx) = mpsc::unbounded_channel::<Finished>();
        let mut core = Core {
            handler: Arc::new(handler),
            cache: DedupCache::new(self.dedup),
            done_tx,
            next_mid: u16::from_le_bytes(super::random_bytes::<2>()),
        };
        let mut events_open = true;

        loop {
            let (peer, bytes) = tokio::select! {
                // 事件優先：新連線的 Connected 事件一定要在它的第一個請求之前處理（清掉舊快取）。
                biased;
                ev = self.events.recv(), if events_open => {
                    match ev {
                        Ok(ServerEvent::Connected { peer, .. }) => {
                            debug!(peer = %peer, "對端重新握手，清掉它的重複偵測快取");
                            core.cache.clear_peer(peer);
                        }
                        Ok(_) => {}
                        Err(broadcast::error::RecvError::Lagged(n)) => {
                            warn!(skipped = n, "連線事件來不及處理，清空整個重複偵測快取");
                            core.cache.clear_all();
                        }
                        Err(broadcast::error::RecvError::Closed) => events_open = false,
                    }
                    continue;
                }
                Some(fin) = done_rx.recv() => match core.finish(fin) {
                    Some(out) => out,
                    None => continue,
                },
                received = self.dtls.recv() => match received {
                    Ok((peer, data)) => {
                        // 這一輪之前累積的連線事件先處理完，避免順序顛倒。
                        while let Ok(ev) = self.events.try_recv() {
                            if let ServerEvent::Connected { peer, .. } = ev {
                                core.cache.clear_peer(peer);
                            }
                        }
                        match core.handle(peer, &data, Instant::now()) {
                            Some(bytes) => (peer, bytes),
                            None => continue,
                        }
                    }
                    Err(_) => return Ok(()),
                },
            };
            if let Err(e) = self.dtls.send_to(peer, &bytes).await {
                debug!(peer = %peer, error = %e, "CoAP 回應送不出去");
            }
        }
    }
}

/// handler 處理完一個請求。
struct Finished {
    peer: SocketAddr,
    mid: u16,
    serial: u64,
    confirmable: bool,
    token: Vec<u8>,
    outcome: CoapOutcome,
}

struct Core<H> {
    handler: Arc<H>,
    cache: DedupCache,
    done_tx: mpsc::UnboundedSender<Finished>,
    /// server 主動編的 Message ID（只有回應 NON 請求時用得到）。
    next_mid: u16,
}

impl<H, Fut> Core<H>
where
    H: Fn(CoapRequest) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = CoapOutcome> + Send + 'static,
{
    fn take_mid(&mut self) -> u16 {
        let mid = self.next_mid;
        self.next_mid = self.next_mid.wrapping_add(1);
        mid
    }

    /// 處理一個收到的 datagram；回傳要立刻送回去的位元組（沒有就 `None`）。
    fn handle(&mut self, peer: SocketAddr, data: &[u8], now: Instant) -> Option<Vec<u8>> {
        let Some(packet) = message::decode(data) else {
            debug!(peer = %peer, bytes = data.len(), "丟棄無法解析的 CoAP datagram");
            return None;
        };
        let mid = packet.header.message_id;
        let kind = packet.header.get_type();
        let confirmable = match kind {
            MessageType::Confirmable => true,
            MessageType::NonConfirmable => false,
            // server 不送 CON，所以不會有人 ACK／RST 我們；收到就丟。
            MessageType::Acknowledgement | MessageType::Reset => {
                trace!(peer = %peer, mid, ?kind, "忽略 ACK／RST");
                return None;
            }
        };

        let raw = raw_code(&packet);
        if raw >> 5 != 0 {
            // 回應碼或保留類別卻放在請求方向：CON 回 RST，NON 忽略。
            debug!(peer = %peer, mid, code = %Code(raw), "收到不該出現的回應類訊息");
            return confirmable.then(|| self.reset(mid));
        }
        if raw == 0 {
            // 空訊息：CON 是 CoAP ping，回 RST（RFC 7252 第 4.3 節）；NON 是格式錯誤，忽略。
            return confirmable.then(|| self.reset(mid));
        }
        self.handle_request(peer, &packet, confirmable, now)
    }

    fn reset(&self, mid: u16) -> Vec<u8> {
        message::encode(&message::build_empty(MessageType::Reset, mid))
            .expect("空訊息一定放得進一個 datagram")
    }

    fn handle_request(
        &mut self,
        peer: SocketAddr,
        packet: &Packet,
        confirmable: bool,
        now: Instant,
    ) -> Option<Vec<u8>> {
        let mid = packet.header.message_id;
        let key = (peer, mid);

        // 重複偵測（RFC 7252 第 4.5 節）。
        match self.cache.lookup(key, now) {
            Lookup::Miss => {}
            Lookup::InProgress => {
                debug!(peer = %peer, mid, "重複的請求，handler 還在處理，丟棄");
                return None;
            }
            Lookup::Done {
                bytes,
                confirmable: was_confirmable,
            } => {
                return if was_confirmable {
                    debug!(peer = %peer, mid, "重複的 CON 請求，重送上次的回應（不再呼叫 handler）");
                    Some(bytes)
                } else {
                    debug!(peer = %peer, mid, "重複的 NON 請求，丟棄");
                    None
                };
            }
        }

        let token = packet.get_token().to_vec();

        // 這一層自己擋的：方法、critical option、Content-Format、路徑編碼。
        let rejection = if packet.header.code != MessageClass::Request(RequestType::Post) {
            Some(Code::METHOD_NOT_ALLOWED)
        } else if message::has_unrecognized_critical_option(packet) {
            Some(Code::BAD_OPTION)
        } else {
            match message::check_content_format(packet) {
                ContentFormatCheck::Unsupported => Some(Code::UNSUPPORTED_CONTENT_FORMAT),
                ContentFormatCheck::Malformed => Some(Code::BAD_REQUEST),
                ContentFormatCheck::Ok => None,
            }
        };
        let path = message::request_path(packet);
        let rejection = rejection.or_else(|| path.is_none().then_some(Code::BAD_REQUEST));

        let serial = self.cache.begin(key, confirmable, now);
        if let Some(code) = rejection {
            debug!(peer = %peer, mid, %code, "請求被 server 層拒絕");
            let bytes = self.encode_response(confirmable, mid, &token, code, &[]);
            self.cache.complete(key, serial, bytes.clone());
            return Some(bytes);
        }

        let request = CoapRequest {
            peer,
            path: path.unwrap_or_default(),
            payload: packet.payload.clone(),
        };
        trace!(peer = %peer, mid, path = %request.path, bytes = request.payload.len(), "請求交給 handler");
        let handler = self.handler.clone();
        let done_tx = self.done_tx.clone();
        tokio::spawn(async move {
            // 再包一層 task：handler panic 時這裡還能回 5.00，不會讓請求卡在「處理中」。
            let outcome = match tokio::spawn(async move { handler(request).await }).await {
                Ok(outcome) => outcome,
                Err(e) => {
                    warn!(peer = %peer, mid, error = %e, "CoAP handler 異常結束，回 5.00");
                    CoapOutcome::InternalError
                }
            };
            let _ = done_tx.send(Finished {
                peer,
                mid,
                serial,
                confirmable,
                token,
                outcome,
            });
        });
        None
    }

    /// handler 完成：編出回應並回填快取；快取紀錄已被清掉時不送。
    fn finish(&mut self, fin: Finished) -> Option<(SocketAddr, Vec<u8>)> {
        let Finished {
            peer,
            mid,
            serial,
            confirmable,
            token,
            outcome,
        } = fin;
        let (code, payload) = outcome.into_parts();
        // NON 請求的回應用新的 Message ID；快取鍵仍是請求的 Message ID。
        let bytes = self.encode_response(confirmable, mid, &token, code, &payload);
        if self.cache.complete((peer, mid), serial, bytes.clone()) {
            Some((peer, bytes))
        } else {
            debug!(peer = %peer, mid, "對端已重新握手或紀錄被擠掉，丟棄這份回應");
            None
        }
    }

    /// 編回應。放不進一個 datagram 就改回 5.00（不截斷，也不讓對端乾等重傳）。
    fn encode_response(
        &mut self,
        confirmable: bool,
        request_mid: u16,
        token: &[u8],
        code: Code,
        payload: &[u8],
    ) -> Vec<u8> {
        let (kind, mid) = if confirmable {
            (MessageType::Acknowledgement, request_mid)
        } else {
            (MessageType::NonConfirmable, self.take_mid())
        };
        match message::encode(&message::build_response(kind, mid, token, code, payload)) {
            Ok(bytes) => bytes,
            Err(e) => {
                warn!(error = %e, %code, "回應編不出來（過長？），改回 5.00");
                message::encode(&message::build_response(
                    kind,
                    mid,
                    token,
                    Code::INTERNAL_SERVER_ERROR,
                    &[],
                ))
                .expect("沒有 payload 的回應一定放得進一個 datagram")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peer(port: u16) -> SocketAddr {
        SocketAddr::from(([127, 0, 0, 1], port))
    }

    fn cache(lifetime_ms: u64, capacity: usize) -> DedupCache {
        DedupCache::new(DedupConfig {
            lifetime: Duration::from_millis(lifetime_ms),
            capacity,
        })
    }

    #[test]
    fn 處理中與已回應的重複請求() {
        let t0 = Instant::now();
        let mut c = cache(1000, 16);
        let key = (peer(1), 7);
        assert_eq!(c.lookup(key, t0), Lookup::Miss);
        let serial = c.begin(key, true, t0);
        assert_eq!(c.lookup(key, t0), Lookup::InProgress);
        assert!(c.complete(key, serial, vec![1, 2, 3]));
        assert_eq!(
            c.lookup(key, t0),
            Lookup::Done {
                bytes: vec![1, 2, 3],
                confirmable: true
            }
        );
    }

    #[test]
    fn 不同對端的同號_message_id_互不影響() {
        let t0 = Instant::now();
        let mut c = cache(1000, 16);
        let s = c.begin((peer(1), 7), true, t0);
        c.complete((peer(1), 7), s, vec![9]);
        assert_eq!(c.lookup((peer(2), 7), t0), Lookup::Miss);
        assert_eq!(c.lookup((peer(1), 8), t0), Lookup::Miss);
    }

    #[test]
    fn 過期後視為沒看過() {
        let t0 = Instant::now();
        let mut c = cache(1000, 16);
        let key = (peer(1), 7);
        let s = c.begin(key, true, t0);
        c.complete(key, s, vec![1]);
        assert!(matches!(
            c.lookup(key, t0 + Duration::from_millis(999)),
            Lookup::Done { .. }
        ));
        assert_eq!(
            c.lookup(key, t0 + Duration::from_millis(1000)),
            Lookup::Miss
        );
        assert_eq!(c.len(), 0);
    }

    #[test]
    fn 新增時順便清掉過期的紀錄() {
        let t0 = Instant::now();
        let mut c = cache(1000, 16);
        for mid in 0..5 {
            c.begin((peer(1), mid), true, t0);
        }
        assert_eq!(c.len(), 5);
        c.begin((peer(1), 100), true, t0 + Duration::from_secs(5));
        assert_eq!(c.len(), 1);
    }

    #[test]
    fn 超過上限時丟最舊的() {
        let t0 = Instant::now();
        let mut c = cache(60_000, 3);
        for mid in 0..10u16 {
            c.begin((peer(1), mid), true, t0);
            assert!(c.len() <= 3, "快取不可超過上限：{}", c.len());
        }
        assert_eq!(c.len(), 3);
        assert_eq!(c.lookup((peer(1), 0), t0), Lookup::Miss);
        assert_eq!(c.lookup((peer(1), 6), t0), Lookup::Miss);
        assert_eq!(c.lookup((peer(1), 9), t0), Lookup::InProgress);
        assert_eq!(c.lookup((peer(1), 7), t0), Lookup::InProgress);
    }

    #[test]
    fn 清除對端後它的紀錄消失且舊的回填被拒絕() {
        let t0 = Instant::now();
        let mut c = cache(60_000, 16);
        let key = (peer(1), 7);
        let other = (peer(2), 7);
        let s1 = c.begin(key, true, t0);
        let s2 = c.begin(other, true, t0);
        c.clear_peer(peer(1));
        assert_eq!(c.lookup(key, t0), Lookup::Miss);
        // 舊連線的 handler 之後才完成：不能把回應塞進（也不能影響）新連線
        assert!(!c.complete(key, s1, vec![1]));
        assert_eq!(c.lookup(key, t0), Lookup::Miss);
        // 其他對端不受影響
        assert!(c.complete(other, s2, vec![2]));
        // 新連線用同一個 Message ID：是全新的請求
        let s3 = c.begin(key, true, t0);
        assert_ne!(s1, s3);
        assert_eq!(c.lookup(key, t0), Lookup::InProgress);
    }

    #[test]
    fn 不斷清除再新增時內部佇列不會無限變大() {
        let t0 = Instant::now();
        let mut c = cache(60_000, 8);
        for round in 0..1000u16 {
            c.begin((peer(1), round), true, t0);
            c.clear_peer(peer(1));
        }
        assert!(c.order.len() <= 16, "佇列長度 {}", c.order.len());
    }
}
