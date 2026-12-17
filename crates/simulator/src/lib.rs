//! SignalForge 感知層模擬器：在 Raspberry Pi 上跑中正路交流道（兩個路口＋連接段）車流模擬，每秒把排隊狀況經
//! CoAP over DTLS 1.3 ＋ CBOR 上報給 controller，並套用 controller 回應裡的燈號與下行指令。
//!
//! 連線永遠由這一側發起。主迴圈 [`run`] 的行為：
//!
//! 1. 每秒一次：`SensorNode::tick`（整座交流道：兩個路口＋連接段）→ 填入上一筆的往返時間 → 送 `sensors/queue`
//!    （只送一次、900 毫秒內沒回就算失敗）→ 成功就套用回應。**同一個 tick 內做完**，回應的燈號要先套用才進下一個 tick。
//! 2. tick 產生的事件放進佇列，由另一個 task **依序**送 `sensors/event`（RFC 7252 重傳），不擋主迴圈。
//! 3. 每 10 秒一筆健康回報送 `sensors/health`，同樣由另一個 task 送；Pi 的主機數值（溫度、時脈、負載、Wi-Fi、FR24 雷達）
//!    由背景取樣 task 每 10 秒用 `spawn_blocking` 讀一次，帶在健康回報裡（讀不到的欄位缺值，不影響上報）。
//! 4. 連續 5 秒沒有成功的排隊回應，或送出時回連線層錯誤，就丟掉連線、重新握手
//!    （重試間隔 1 → 2 → 4 秒、上限 5 秒）。斷線期間節點照常 tick；`SensorNode` 自己會在 5 秒後
//!    停止放行（規格要求），連上後以 controller 的回應為準。啟動時 controller 還沒開也走同一套重試。
//!
//! 倍速：controller 的每筆回應都帶目前要的倍速 k（1、2、4、8、16、32）；每一步仍是模擬的 1 秒，只是節拍改成每
//! 1000/k 毫秒一步，排隊上報的期限跟著縮成 `min(900 毫秒, 節拍 × 0.9)`。重連、退避、健康回報、Pi 主機取樣
//! 這些以現實時間計的常數不動；斷線後在收到第一筆回應前回到 1×。

pub mod config;
pub mod pi_metrics;
pub mod telemetry;

use std::future::Future;
use std::net::SocketAddr;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use signalforge_link::coap::{
    CoapClient, CoapError, PATH_EVENT, PATH_HEALTH, PATH_QUEUE, Retransmit,
};
use signalforge_link::dtls::DtlsConfig;
use signalforge_link::pacer::Pacer;
use signalforge_shared::node::SensorNode;
use signalforge_shared::pi::PiHealth;
use signalforge_shared::types::speed_period;
use signalforge_shared::wire::{
    EventReport, PROTO_VER, QueueReport, ReportAck, WireError, cbor, decode_ack,
};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;

pub use config::SimulatorConfig;

/// 1× 時排隊上報只送一次，這麼久沒回就算這一筆失敗（小於 1 秒，不拖到下一個 tick）；倍速下見 [`report_deadline`]。
const REPORT_DEADLINE: Duration = Duration::from_millis(900);
/// 連續這麼久沒有成功的排隊回應就重新握手。
const RECONNECT_AFTER: Duration = Duration::from_secs(5);
/// 健康回報的間隔（現實時間；第 1 個 tick 先送一次）。倍速下不跟著變快。
const HEALTH_EVERY: Duration = Duration::from_secs(10);
/// Pi 主機數值的取樣間隔。
const PI_SAMPLE_EVERY: Duration = Duration::from_secs(10);
const BACKOFF_START: Duration = Duration::from_secs(1);
const BACKOFF_MAX: Duration = Duration::from_secs(5);

/// 倍速 `speed` 下，排隊上報的期限：`min(900 毫秒, 節拍 × 0.9)`，永遠小於一個節拍。
pub fn report_deadline(speed: u8) -> Duration {
    REPORT_DEADLINE.min(speed_period(speed).mul_f64(0.9))
}

/// 以倍速 `speed` 的節拍建立節拍器：第一步在一個完整間隔之後；晚到的步補跑、不丟步
/// （原因見 [`signalforge_link::pacer`]）。
fn step_pacer(speed: u8) -> Pacer {
    Pacer::new(speed_period(speed))
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 每次啟動用亂數產生的識別碼，controller 靠它辨識感知層重啟。
fn random_boot_id() -> u32 {
    let mut buf = [0u8; 4];
    if getrandom::fill(&mut buf).is_err() {
        // 取不到作業系統亂數時退而用時間戳（只要每次啟動不同就夠了）
        return (now_ms() as u32) ^ std::process::id().rotate_left(16);
    }
    u32::from_le_bytes(buf)
}

fn rtt_us(rtt: Option<Duration>) -> Option<u32> {
    rtt.map(|d| u32::try_from(d.as_micros()).unwrap_or(u32::MAX))
}

/// 跑模擬器主迴圈，直到 `shutdown` 完成。
///
/// 為了可測試，`main` 只讀設定與等結束訊號；實際的迴圈都在這裡。
pub async fn run(cfg: &SimulatorConfig, dtls: DtlsConfig, shutdown: impl Future<Output = ()>) {
    let boot_id = random_boot_id();
    tracing::info!(
        server = %cfg.server,
        seed = cfg.seed,
        scenario = ?cfg.scenario,
        boot_id,
        "感知層模擬器啟動"
    );

    let (client_tx, client_rx) = watch::channel::<Option<CoapClient>>(None);
    let (event_tx, event_rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let (health_tx, health_rx) = watch::channel::<Option<Vec<u8>>>(None);
    let (pi_tx, pi_rx) = watch::channel::<Option<PiHealth>>(None);
    let workers = [
        tokio::spawn(event_worker(event_rx, client_rx.clone())),
        tokio::spawn(health_worker(health_rx, client_rx)),
        tokio::spawn(pi_sampler(pi_tx)),
    ];

    let mut uplink = Uplink {
        server: cfg.server,
        dtls,
        node: SensorNode::new(cfg.sim.clone(), cfg.seed, boot_id, cfg.scenario),
        boot_id,
        started: Instant::now(),
        ticks: 0,
        speed: 1,
        last_health: None,
        client: None,
        client_tx,
        event_tx,
        health_tx,
        pi_rx,
        connecting: None,
        backoff: BACKOFF_START,
        retry_at: Instant::now(),
        last_ok: Instant::now(),
        last_rtt_us: None,
    };
    uplink.maybe_start_connect();

    let mut running_speed = uplink.speed;
    let mut pacer = step_pacer(running_speed);
    tokio::pin!(shutdown);

    loop {
        tokio::select! {
            () = &mut shutdown => break,
            joined = async {
                match uplink.connecting.as_mut() {
                    Some(handle) => handle.await,
                    None => std::future::pending().await,
                }
            } => {
                uplink.connecting = None;
                uplink.on_connect_result(joined);
            }
            () = tokio::time::sleep_until(pacer.next_at()) => {
                for _ in 0..pacer.due(tokio::time::Instant::now()) {
                    uplink.on_tick().await;
                }
            }
        }
        // 倍速變了（controller 回應帶來新值，或斷線退回 1×）：換成新節拍
        if uplink.speed != running_speed {
            running_speed = uplink.speed;
            tracing::info!(speed = running_speed, "倍速改為 {running_speed}×");
            pacer = step_pacer(running_speed);
        }
    }

    tracing::info!("收到結束訊號，感知層模擬器關閉");
    if let Some(handle) = uplink.connecting.take() {
        handle.abort();
    }
    for worker in workers {
        worker.abort();
    }
}

/// 主迴圈的狀態：節點、連線，以及重連的計時。
struct Uplink {
    server: SocketAddr,
    dtls: DtlsConfig,
    node: SensorNode,
    boot_id: u32,
    started: Instant,
    ticks: u64,
    /// 目前的倍速（1、2、4、8、16、32）；controller 每筆回應都帶，斷線後在收到第一筆回應前是 1。
    speed: u8,
    /// 上一次送健康回報的時間（現實時間）。
    last_health: Option<Instant>,

    client: Option<CoapClient>,
    /// 通知背景 task 目前的連線（`None` 表示斷線）。
    client_tx: watch::Sender<Option<CoapClient>>,
    event_tx: mpsc::UnboundedSender<Vec<u8>>,
    health_tx: watch::Sender<Option<Vec<u8>>>,
    /// 最新一次的 Pi 主機數值（背景取樣 task 更新）。
    pi_rx: watch::Receiver<Option<PiHealth>>,

    /// 進行中的握手。握手可能要等很久（controller 沒開時），所以放背景跑，不擋每秒的 tick。
    connecting: Option<JoinHandle<Result<CoapClient, CoapError>>>,
    backoff: Duration,
    retry_at: Instant,
    /// 最近一次成功的排隊回應（或剛連上）的時間。
    last_ok: Instant,
    /// 上一筆成功回應量到的往返時間；失敗或有重傳就是 `None`。
    last_rtt_us: Option<u32>,
}

impl Uplink {
    fn maybe_start_connect(&mut self) {
        if self.client.is_some() || self.connecting.is_some() || Instant::now() < self.retry_at {
            return;
        }
        tracing::info!(server = %self.server, "開始連線（DTLS 1.3 握手）");
        let (server, dtls) = (self.server, self.dtls.clone());
        self.connecting = Some(tokio::spawn(async move {
            CoapClient::connect(server, dtls).await
        }));
    }

    fn on_connect_result(
        &mut self,
        joined: Result<Result<CoapClient, CoapError>, tokio::task::JoinError>,
    ) {
        match joined {
            Ok(Ok(client)) => {
                let info = client.info();
                tracing::info!(
                    server = %self.server,
                    local = %client.local_addr(),
                    version = ?info.version,
                    "握手成功，已連上 controller"
                );
                self.client_tx.send_replace(Some(client.clone()));
                self.client = Some(client);
                self.backoff = BACKOFF_START;
                self.last_ok = Instant::now();
                self.last_rtt_us = None;
                // 剛連上就補送一筆健康回報（連線前排到的那一筆沒有人收）
                self.queue_health(now_ms());
            }
            Ok(Err(e)) => self.connect_failed(&e.to_string()),
            Err(e) => self.connect_failed(&format!("連線 task 異常：{e}")),
        }
    }

    fn connect_failed(&mut self, reason: &str) {
        tracing::warn!(
            server = %self.server,
            retry_in_s = self.backoff.as_secs(),
            "連線失敗：{reason}"
        );
        self.retry_at = Instant::now() + self.backoff;
        self.backoff = (self.backoff * 2).min(BACKOFF_MAX);
    }

    fn drop_connection(&mut self, reason: &str) {
        if self.client.take().is_some() {
            tracing::info!("斷線：{reason}；丟掉連線並重新握手（節點照常運轉，5 秒後停止放行）");
        }
        self.client_tx.send_replace(None);
        self.backoff = BACKOFF_START;
        self.retry_at = Instant::now();
        self.last_rtt_us = None;
        // 失聯就不再信任舊的倍速：退回 1×，連上後以第一筆回應為準
        self.speed = 1;
    }

    /// 把一筆最新的健康回報交給背景 task 送出（只留最新一筆）。
    fn queue_health(&mut self, now: u64) {
        let mut health = self.node.health(
            now,
            self.started.elapsed().as_secs(),
            env!("CARGO_PKG_VERSION"),
        );
        self.last_health = Some(Instant::now());
        health.pi = self.pi_rx.borrow().clone();
        self.health_tx.send_replace(Some(cbor::to_vec(&health)));
    }

    async fn on_tick(&mut self) {
        self.ticks += 1;
        let now = now_ms();
        let tick_started = Instant::now();
        let out = self.node.tick(now);
        telemetry::instruments().record_tick(tick_started.elapsed());

        // 事件交給背景 task 依序送；健康回報也是
        for event in out.events {
            let report = EventReport {
                boot_id: self.boot_id,
                sent_ms: now,
                event,
                proto_ver: PROTO_VER,
            };
            let _ = self.event_tx.send(cbor::to_vec(&report));
        }
        if self
            .last_health
            .is_none_or(|at| at.elapsed() >= HEALTH_EVERY)
        {
            self.queue_health(now);
        }

        let mut report = out.report;
        report.last_rtt_us = self.last_rtt_us;
        match self.client.clone() {
            Some(client) => self.send_report(&client, report).await,
            None => {
                tracing::debug!(seq = report.seq, "沒有連線，本筆上報不送出");
                self.maybe_start_connect();
            }
        }
    }

    /// 送一筆排隊上報，成功就在這個 tick 內套用回應。
    #[tracing::instrument(name = "sensor.report", skip_all, fields(seq = report.seq))]
    async fn send_report(&mut self, client: &CoapClient, mut report: QueueReport) {
        let seq = report.seq;
        // 把目前 span 的 traceparent（26 位元組）放進上報，controller 以它為父節點接成同一條 trace；
        // 沒啟用 OpenTelemetry 匯出時是 None，CBOR 不編碼這個欄位
        report.traceparent = telemetry::inject_traceparent().map(|b| b.to_vec());
        let known = (report.controller_boot_id, report.applied_command_id);
        let payload = cbor::to_vec(&report);
        let result = client
            .post(
                PATH_QUEUE,
                &payload,
                Retransmit::single(report_deadline(self.speed)),
            )
            .await;

        let failure = match result {
            Ok(reply) => match decode_ack(&reply.payload) {
                Ok(ack) => {
                    self.last_rtt_us = rtt_us(reply.rtt);
                    self.last_ok = Instant::now();
                    log_commands(&ack, known);
                    self.node.apply_ack(&ack);
                    self.speed = ack.speed;
                    tracing::debug!(
                        seq,
                        rtt_us = ?self.last_rtt_us,
                        report_bytes = payload.len(),
                        ack_bytes = reply.payload.len(),
                        "上報完成"
                    );
                    return;
                }
                Err(e @ WireError::UnsupportedVersion { .. }) => {
                    // 版本不符：丟棄這筆回應（不套用燈號），不會解成錯誤的資料
                    tracing::warn!(seq, error = %e, "controller 的回應協定版本不符，已丟棄");
                    None
                }
                Err(e) => {
                    tracing::warn!(seq, error = %e, "controller 的回應不是合法的 CBOR");
                    None
                }
            },
            Err(e) => {
                tracing::warn!(seq, error = %e, "排隊上報失敗");
                Some(e)
            }
        };
        self.last_rtt_us = None;

        // 連線層錯誤（連線已關、對端回 RST）立刻重連；其餘（逾時、被拒）撐到 5 秒沒成功才重連
        let broken = matches!(
            failure,
            Some(CoapError::Link(_) | CoapError::Closed | CoapError::Reset)
        );
        if broken {
            self.drop_connection("連線層錯誤");
        } else if self.last_ok.elapsed() >= RECONNECT_AFTER {
            self.drop_connection("連續 5 秒沒有成功的排隊回應");
        }
        self.maybe_start_connect();
    }
}

/// 回應裡還沒套用過的下行指令，用 info 記下來（`apply_ack` 本身不記 log）。
fn log_commands(ack: &ReportAck, known: (u32, u32)) {
    let (known_boot, applied) = known;
    for cmd in &ack.commands {
        if ack.controller_boot_id != known_boot || cmd.id > applied {
            tracing::info!(id = cmd.id, kind = ?cmd.kind, "套用 controller 的下行指令");
        }
    }
}

/// 每 10 秒讀一次 Pi 的主機數值，放進 watch（健康回報帶最新的一份）。
///
/// 全是阻塞式 I/O（sysfs、procfs、fr24feed 監看頁），所以放 `spawn_blocking`；讀不到的欄位是 `None`，
/// 在 Windows 上整組都是 `None`，不會出錯。
async fn pi_sampler(tx: watch::Sender<Option<PiHealth>>) {
    let mut interval = tokio::time::interval(PI_SAMPLE_EVERY);
    interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        interval.tick().await;
        let read = tokio::task::spawn_blocking(|| {
            pi_metrics::read_all(
                &pi_metrics::default_root(),
                pi_metrics::RADAR_MONITOR_ADDR.parse().ok(),
            )
        })
        .await;
        match read {
            Ok(metrics) => {
                tx.send_replace(Some(metrics.to_wire()));
            }
            Err(e) => tracing::warn!(error = %e, "讀取 Pi 主機數值的 task 異常，略過這一次"),
        }
    }
}

/// 等到有連線，回傳它（連線被丟掉又重連時會拿到新的）。`None` 表示發送端已關閉。
async fn wait_for_client(rx: &mut watch::Receiver<Option<CoapClient>>) -> Option<CoapClient> {
    loop {
        if let Some(client) = rx.borrow_and_update().clone() {
            return Some(client);
        }
        rx.changed().await.ok()?;
    }
}

/// 依序送事件。連線中斷（或換了新連線）就用新連線重送同一筆；重傳用盡或被 controller 拒絕才放棄。
async fn event_worker(
    mut events: mpsc::UnboundedReceiver<Vec<u8>>,
    mut client_rx: watch::Receiver<Option<CoapClient>>,
) {
    while let Some(payload) = events.recv().await {
        loop {
            let Some(client) = wait_for_client(&mut client_rx).await else {
                return;
            };
            let outcome = tokio::select! {
                result = client.post(PATH_EVENT, &payload, Retransmit::rfc7252()) => Some(result),
                // 連線被主迴圈丟掉或換新了：放掉這個 post（也就放掉舊連線的複本），用新連線重送
                changed = client_rx.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    None
                }
            };
            match outcome {
                None => continue,
                Some(Ok(_)) => {
                    tracing::debug!(bytes = payload.len(), "事件已送達");
                    break;
                }
                Some(Err(e @ (CoapError::Link(_) | CoapError::Closed | CoapError::Reset))) => {
                    tracing::warn!(error = %e, "事件送出時連線中斷，連上後重送");
                    drop(client);
                    if client_rx.changed().await.is_err() {
                        return;
                    }
                }
                Some(Err(e)) => {
                    tracing::warn!(error = %e, "事件送不到 controller，放棄這一筆");
                    break;
                }
            }
        }
    }
}

/// 送健康回報。只送最新的一筆；沒有連線或失敗就算了，10 秒後有下一筆。
async fn health_worker(
    mut health_rx: watch::Receiver<Option<Vec<u8>>>,
    mut client_rx: watch::Receiver<Option<CoapClient>>,
) {
    while health_rx.changed().await.is_ok() {
        let Some(payload) = health_rx.borrow_and_update().clone() else {
            continue;
        };
        let Some(client) = client_rx.borrow_and_update().clone() else {
            continue;
        };
        let result = tokio::select! {
            result = client.post(PATH_HEALTH, &payload, Retransmit::rfc7252()) => Some(result),
            _ = client_rx.changed() => None,
        };
        match result {
            Some(Ok(_)) => tracing::debug!(bytes = payload.len(), "健康回報已送達"),
            Some(Err(e)) => tracing::warn!(error = %e, "健康回報送出失敗"),
            None => tracing::debug!("健康回報送到一半連線換了，略過這一筆"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 上報期限是九百毫秒與節拍九成的較小者() {
        // 1× 節拍 1000 ms：九成是 900 ms，與原本的常數相同
        assert_eq!(report_deadline(1), Duration::from_millis(900));
        assert_eq!(report_deadline(2), Duration::from_millis(450));
        assert_eq!(report_deadline(4), Duration::from_micros(225_000));
        assert_eq!(report_deadline(8), Duration::from_micros(112_500));
        for speed in [1u8, 2, 4, 8, 16, 32] {
            assert!(report_deadline(speed) < speed_period(speed), "{speed}×");
            assert!(report_deadline(speed) <= REPORT_DEADLINE);
        }
    }

    #[test]
    fn 非法倍速當一倍() {
        for bad in [0u8, 3, 5, 12, 64, 255] {
            assert_eq!(report_deadline(bad), report_deadline(1));
            assert_eq!(speed_period(bad), Duration::from_secs(1));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn 節拍間隔跟著倍速_第一個_tick_在一個完整間隔之後() {
        for (speed, ms) in [
            (1u8, 1000u64),
            (2, 500),
            (4, 250),
            (8, 125),
            (16, 62),
            (32, 31),
        ] {
            let mut pacer = step_pacer(speed);
            let t0 = tokio::time::Instant::now();
            tokio::time::sleep_until(pacer.next_at()).await;
            assert_eq!(pacer.due(tokio::time::Instant::now()), 1);
            assert!(
                t0.elapsed() >= Duration::from_millis(ms)
                    && t0.elapsed() <= Duration::from_millis(ms + 1),
                "{speed}×：{:?}",
                t0.elapsed()
            );
            tokio::time::sleep_until(pacer.next_at()).await;
            assert_eq!(pacer.due(tokio::time::Instant::now()), 1);
            assert!(
                t0.elapsed() <= Duration::from_millis(ms * 2 + 2),
                "{speed}×：{:?}",
                t0.elapsed()
            );
        }
    }
}
