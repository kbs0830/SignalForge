//! 裝置段入口：CoAP over DTLS 1.3 ＋ CBOR，收感知層（Pi 模擬器）的三種上報。
//!
//! - `sensors/queue`：每秒一筆排隊上報，回應帶燈號與下行指令（`QueueReport` → `ReportAck`）。
//! - `sensors/event`：即時事件（行人按鈕、救護車到達與通過）。
//! - `sensors/health`：每 10 秒一筆感知層健康回報。
//!
//! 這裡只負責解碼、記 log、呼叫 [`EngineHandle`]、把回應編成 CBOR；狀態一律由引擎的單一 task 擁有。
//! 沒有任何明文或 JSON 的後備路徑：CBOR 解不開就回 4.00。

use std::net::SocketAddr;

use signalforge_link::coap::{
    CoapOutcome, CoapRequest, CoapServer, PATH_EVENT, PATH_HEALTH, PATH_QUEUE,
};
use signalforge_link::dtls::{ProtocolVersion, ServerEvent, fingerprint_hex};
use signalforge_shared::geo::Junction;
use signalforge_shared::wire::{
    QueueReport, WireError, cbor, decode_event, decode_health, decode_report,
};
use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use tracing::Instrument;

use crate::engine::{EngineHandle, Handshake, WireSample};
use crate::telemetry;

/// 顯示在 `/api/health` 的連線方式。
pub const LINK: &str = "CoAP over DTLS 1.3 ＋ CBOR";

/// 開始處理 CoAP 請求與連線事件。回傳實際綁定的位址與兩個背景 task（測試與關閉時用）。
///
/// `serve` 會吃掉 server，所以先取位址與事件訂閱再啟動。
pub fn start(server: CoapServer, engine: EngineHandle) -> (SocketAddr, Vec<JoinHandle<()>>) {
    let addr = server.local_addr();
    let events = server.subscribe();

    let watcher = tokio::spawn(watch_connections(events, engine.clone()));
    let serving = tokio::spawn(async move {
        let result = server
            .serve(move |req| {
                let engine = engine.clone();
                async move { handle(&engine, req).await }
            })
            .await;
        if let Err(e) = result {
            tracing::error!(error = %e, "CoAP 伺服器異常結束");
        }
    });
    (addr, vec![watcher, serving])
}

/// 握手完成與斷線事件：記 log，握手結果送進引擎（累計次數與對端資訊）。
async fn watch_connections(mut events: broadcast::Receiver<ServerEvent>, engine: EngineHandle) {
    loop {
        match events.recv().await {
            Ok(ServerEvent::Connected {
                peer,
                fingerprint,
                version,
            }) => {
                let peer_sha256 = fingerprint_hex(&fingerprint);
                let dtls_version = version_label(version);
                tracing::info!(
                    %peer,
                    version = %dtls_version,
                    peer_sha256 = %peer_sha256,
                    "感知層完成 DTLS 握手（雙向憑證驗證通過）"
                );
                engine
                    .handshake(Handshake {
                        peer,
                        peer_sha256,
                        dtls_version,
                    })
                    .await;
            }
            Ok(ServerEvent::Rejected { peer, reason }) => {
                tracing::info!(%peer, %reason, "DTLS 握手被拒絕或連線失敗");
            }
            Ok(ServerEvent::Closed { peer }) => {
                tracing::info!(%peer, "感知層連線已關閉");
            }
            Err(broadcast::error::RecvError::Lagged(n)) => {
                tracing::warn!(skipped = n, "連線事件來不及處理，略過幾筆");
            }
            Err(broadcast::error::RecvError::Closed) => break,
        }
    }
}

fn version_label(version: ProtocolVersion) -> String {
    if version == ProtocolVersion::DTLS1_3 {
        "DTLS 1.3".to_owned()
    } else {
        format!("{version:?}")
    }
}

/// 處理一個通過 CoAP 層檢查的請求。
async fn handle(engine: &EngineHandle, req: CoapRequest) -> CoapOutcome {
    match req.path.as_str() {
        PATH_QUEUE => on_queue(engine, &req).await,
        PATH_EVENT => on_event(engine, &req).await,
        PATH_HEALTH => on_health(engine, &req).await,
        other => {
            tracing::info!(peer = %req.peer, path = other, "不認得的資源路徑");
            CoapOutcome::NotFound
        }
    }
}

/// 解碼失敗：一律回 4.00（不讓 Pi 以為成功）。協定版本不符時另外計數並通知引擎，
/// 之後的下行設定就不會送給這個舊版感知層。
async fn bad_payload(engine: &EngineHandle, req: &CoapRequest, error: &WireError) -> CoapOutcome {
    if matches!(error, WireError::UnsupportedVersion { .. }) {
        tracing::warn!(
            peer = %req.peer,
            path = %req.path,
            bytes = req.payload.len(),
            %error,
            "協定版本不符，封包已丟棄，回 4.00"
        );
        engine.version_rejected().await;
    } else {
        tracing::warn!(
            peer = %req.peer,
            path = %req.path,
            bytes = req.payload.len(),
            %error,
            "CBOR 解不開，回 4.00"
        );
    }
    CoapOutcome::BadRequest
}

/// 排隊上報：先解碼，再建 `coap.on_queue` span 並接到 Pi 的 `sensor.report` span 底下
/// （上報裡的 `traceparent`），之後引擎的處理也掛在這個 span 下，同一條 trace 跨兩台裝置。
async fn on_queue(engine: &EngineHandle, req: &CoapRequest) -> CoapOutcome {
    let report = match decode_report(&req.payload) {
        Ok(r) => r,
        Err(e) => return bad_payload(engine, req, &e).await,
    };
    let span = tracing::info_span!("coap.on_queue", peer = %req.peer, seq = report.seq);
    if let Some(traceparent) = &report.traceparent {
        // 沒啟用 OpenTelemetry 匯出時回 false、沒有副作用；traceparent 壞掉也只是不接而已
        telemetry::set_remote_parent(&span, traceparent);
    }
    on_queue_decoded(engine, req, report).instrument(span).await
}

async fn on_queue_decoded(
    engine: &EngineHandle,
    req: &CoapRequest,
    report: QueueReport,
) -> CoapOutcome {
    let report_cbor_bytes = req.payload.len();
    // 只為了比較：同一筆資料用 JSON 編會多大（不會上線，也不是第二條資料路徑）
    let report_json_bytes = serde_json::to_vec(&report).map_or(0, |v| v.len());
    tracing::debug!(
        peer = %req.peer,
        seq = report.seq,
        queue_w = report.queue_len(Junction::W),
        queue_e = report.queue_len(Junction::E),
        cbor_bytes = report_cbor_bytes,
        "收到排隊上報"
    );

    let Some(ack) = engine.report(report).await else {
        return CoapOutcome::InternalError;
    };
    let ack_bytes = cbor::to_vec(&ack);
    engine
        .wire_sample(WireSample {
            report_cbor_bytes: to_u32(report_cbor_bytes),
            report_json_bytes: to_u32(report_json_bytes),
            ack_cbor_bytes: to_u32(ack_bytes.len()),
        })
        .await;
    CoapOutcome::Ok(ack_bytes)
}

async fn on_event(engine: &EngineHandle, req: &CoapRequest) -> CoapOutcome {
    let event = match decode_event(&req.payload) {
        Ok(e) => e,
        Err(e) => return bad_payload(engine, req, &e).await,
    };
    tracing::info!(
        peer = %req.peer,
        event = ?event.event,
        bytes = req.payload.len(),
        "收到感知事件"
    );
    engine.sensor_event(event).await;
    CoapOutcome::Ok(Vec::new())
}

async fn on_health(engine: &EngineHandle, req: &CoapRequest) -> CoapOutcome {
    let health = match decode_health(&req.payload) {
        Ok(h) => h,
        Err(e) => return bad_payload(engine, req, &e).await,
    };
    tracing::info!(
        peer = %req.peer,
        version = %health.version,
        uptime_s = health.uptime_s,
        reports_sent = health.reports_sent,
        reports_unanswered = health.reports_unanswered,
        bytes = req.payload.len(),
        "收到感知層健康回報"
    );
    engine.sensor_health(health).await;
    CoapOutcome::Ok(Vec::new())
}

fn to_u32(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    //! 走真的 DTLS 1.3（127.0.0.1 臨時埠、當場產生的金鑰）：假感知層用 `CoapClient` ＋ `SensorNode`
    //! 連到真的引擎。這些測試跑真實時間（引擎每秒 tick、離線判定 5 秒）。

    use std::time::{Duration, Instant};

    use signalforge_link::coap::{CoapClient, CoapError, Code, Retransmit};
    use signalforge_link::dtls::{DtlsConfig, Identity, Timing};
    use signalforge_shared::api::Health;
    use signalforge_shared::node::SensorNode;
    use signalforge_shared::sim::SimConfig;
    use signalforge_shared::types::speed_period;
    use signalforge_shared::wire::{EventReport, PROTO_VER, ReportAck, SensorEvent, decode_ack};
    use signalforge_shared::{Direction, Scenario};
    use std::sync::Arc;

    use super::*;
    use crate::config::Config;
    use crate::engine::{Control, Engine, now_ms};

    fn fast_timing() -> Timing {
        Timing {
            flight_start_rto: Duration::from_millis(100),
            flight_retries: 3,
            handshake_timeout: Duration::from_secs(4),
        }
    }

    /// 一對互相釘選的設定：(controller 用, 感知層用)。
    fn config_pair() -> (DtlsConfig, DtlsConfig) {
        let server = Identity::generate().unwrap();
        let client = Identity::generate().unwrap();
        let (server_fp, client_fp) = (server.fingerprint(), client.fingerprint());
        (
            DtlsConfig::new(server, client_fp).with_timing(fast_timing()),
            DtlsConfig::new(client, server_fp).with_timing(fast_timing()),
        )
    }

    struct Rig {
        addr: SocketAddr,
        engine: EngineHandle,
        sensor_cfg: DtlsConfig,
        _tasks: Vec<JoinHandle<()>>,
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            for t in &self._tasks {
                t.abort();
            }
        }
    }

    async fn start_controller() -> Rig {
        start_controller_with(&Config::default()).await
    }

    async fn start_controller_with(cfg: &Config) -> Rig {
        let (server_cfg, sensor_cfg) = config_pair();
        let server = CoapServer::bind("127.0.0.1:0".parse().unwrap(), server_cfg)
            .await
            .unwrap();
        let gate = server.inbound_gate();
        let (engine, handle) = Engine::new(cfg, LINK);
        let engine_task = tokio::spawn(engine.with_inbound_gate(gate).run());
        let (addr, mut tasks) = start(server, handle.clone());
        tasks.push(engine_task);
        Rig {
            addr,
            engine: handle,
            sensor_cfg,
            _tasks: tasks,
        }
    }

    /// 假感知層：每次 `step` 就是模擬器主迴圈的一個 tick（上報、套用回應、量往返時間）。
    struct FakeSensor {
        client: CoapClient,
        node: SensorNode,
        last_rtt_us: Option<u32>,
    }

    impl FakeSensor {
        async fn connect(rig: &Rig, boot_id: u32) -> Self {
            let client = CoapClient::connect(rig.addr, rig.sensor_cfg.clone())
                .await
                .unwrap();
            let node = SensorNode::new(SimConfig::default(), 1, boot_id, Scenario::PeakAsymmetric);
            Self {
                client,
                node,
                last_rtt_us: None,
            }
        }

        async fn step(&mut self) -> ReportAck {
            let out = self.node.tick(now_ms());
            let mut report = out.report;
            report.last_rtt_us = self.last_rtt_us;
            let reply = self
                .client
                .post(
                    PATH_QUEUE,
                    &cbor::to_vec(&report),
                    Retransmit::single(Duration::from_secs(2)),
                )
                .await
                .expect("排隊上報應該成功");
            self.last_rtt_us = reply
                .rtt
                .map(|d| u32::try_from(d.as_micros()).unwrap_or(u32::MAX));
            let ack = decode_ack(&reply.payload).expect("回應應是 CBOR 的 ReportAck");
            self.node.apply_ack(&ack);
            ack
        }
    }

    async fn wait_health(
        engine: &EngineHandle,
        limit: Duration,
        what: &str,
        cond: impl Fn(&Health) -> bool,
    ) -> Health {
        let mut rx = engine.watch_health();
        let deadline = tokio::time::Instant::now() + limit;
        loop {
            {
                let current = rx.borrow_and_update();
                if cond(&current) {
                    return (**current).clone();
                }
            }
            if tokio::time::timeout_at(deadline, rx.changed())
                .await
                .is_err()
            {
                panic!("{limit:?} 內等不到：{what}");
            }
        }
    }

    #[tokio::test]
    async fn 連續上報_健康狀態顯示在線且連線資訊都是實測值() {
        let rig = start_controller().await;
        let mut sensor = FakeSensor::connect(&rig, 4242).await;
        let local_port = sensor.client.local_addr().port();
        let own_fp = fingerprint_hex(&rig.sensor_cfg.local_fingerprint());

        // 背景持續上報（約每 100 毫秒一筆），前景等健康狀態出現完整的連線資訊
        let reporter = tokio::spawn(async move {
            loop {
                sensor.step().await;
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        });
        let health = wait_health(
            &rig.engine,
            Duration::from_secs(12),
            "在線、連線資訊與往返時間",
            |h| {
                h.sensor.online
                    && h.sensor
                        .transport
                        .as_ref()
                        .is_some_and(|t| t.report_cbor_bytes > 0 && t.rtt_us.is_some())
            },
        )
        .await;
        reporter.abort();

        let sensor_health = &health.sensor;
        assert_eq!(sensor_health.link, LINK);
        assert!(!sensor_health.link.contains("鷹架") && !sensor_health.link.contains("行程內"));
        let t = sensor_health.transport.as_ref().unwrap();
        assert_eq!(t.protocol, LINK);
        assert_eq!(t.dtls_version, "DTLS 1.3");
        assert_eq!(t.handshakes, 1);
        assert!(
            t.peer.starts_with("127.0.0.1:") && t.peer.ends_with(&format!(":{local_port}")),
            "{}",
            t.peer
        );
        assert_eq!(t.peer_sha256, own_fp, "對端指紋就是感知層憑證的指紋");
        assert!(t.report_cbor_bytes > 0 && t.ack_cbor_bytes > 0);
        assert!(
            t.report_cbor_bytes < t.report_json_bytes,
            "CBOR {} 位元組應小於 JSON {} 位元組",
            t.report_cbor_bytes,
            t.report_json_bytes
        );
        let rtt = t.rtt_us.unwrap();
        assert!(rtt > 0 && rtt < 900_000, "往返時間 {rtt} 微秒");

        // 排隊資料有進來
        let state = rig.engine.snapshot().await.unwrap();
        assert!(state.state.sensor.online);
        assert_eq!(
            state.state.sensor.scenario_applied,
            Some(Scenario::PeakAsymmetric)
        );
        let arrived: u64 = state.state.intersections.iter().map(|i| i.arrived).sum();
        assert!(arrived > 0);
        assert_eq!(state.state.intersections[0].arms.len(), 4);
        assert!(!state.history.is_empty());
    }

    #[tokio::test]
    async fn 感知事件經_coap_送到引擎() {
        let rig = start_controller().await;
        let mut events = rig.engine.subscribe_events();
        let mut sensor = FakeSensor::connect(&rig, 7).await;
        sensor.step().await;

        let report = EventReport {
            boot_id: 7,
            sent_ms: now_ms(),
            proto_ver: PROTO_VER,
            event: SensorEvent::PedestrianButton,
        };
        let reply = sensor
            .client
            .post(
                PATH_EVENT,
                &cbor::to_vec(&report),
                Retransmit::single(Duration::from_secs(2)),
            )
            .await
            .unwrap();
        assert!(reply.code.is_success());
        assert!(reply.payload.is_empty());

        let event = tokio::time::timeout(Duration::from_secs(3), events.recv())
            .await
            .expect("引擎應記下行人按鈕事件")
            .unwrap();
        assert!(event.text.contains("行人按鈕"), "{}", event.text);
        // 改善後：行人按鈕不插行人時相，而是西側路口的兩條右轉動線立刻停止
        assert!(
            rig.engine.snapshot().await.unwrap().state.intersections[0].ped_hold_s > 0,
            "行人按鈕應讓西側路口進入右轉停止"
        );

        // 救護車事件也能解（方向編號走 CBOR 的 index_only）
        let amb = EventReport {
            boot_id: 7,
            sent_ms: now_ms(),
            proto_ver: PROTO_VER,
            event: SensorEvent::AmbulanceApproaching {
                direction: Direction::EastWest,
            },
        };
        sensor
            .client
            .post(
                PATH_EVENT,
                &cbor::to_vec(&amb),
                Retransmit::single(Duration::from_secs(2)),
            )
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        let state = rig.engine.snapshot().await.unwrap().state;
        assert_eq!(
            state.ambulance.map(|a| a.direction),
            Some(Direction::EastWest)
        );
    }

    #[tokio::test]
    async fn 感知層健康回報進引擎() {
        let rig = start_controller().await;
        let mut sensor = FakeSensor::connect(&rig, 9).await;
        sensor.step().await;
        let health = sensor.node.health(now_ms(), 123, "9.9.9");
        sensor
            .client
            .post(
                PATH_HEALTH,
                &cbor::to_vec(&health),
                Retransmit::single(Duration::from_secs(2)),
            )
            .await
            .unwrap();
        let h = wait_health(
            &rig.engine,
            Duration::from_secs(8),
            "感知層版本",
            |h| h.sensor.version.as_deref() == Some("9.9.9"),
        )
        .await;
        assert_eq!(h.sensor.uptime_s, Some(123));
    }

    #[tokio::test]
    async fn 停止上報約五秒後離線_連線資訊保留() {
        let rig = start_controller().await;
        let mut sensor = FakeSensor::connect(&rig, 11).await;
        for _ in 0..3 {
            sensor.step().await;
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        assert!(rig.engine.snapshot().await.unwrap().state.sensor.online);

        let stopped = Instant::now();
        loop {
            if !rig.engine.snapshot().await.unwrap().state.sensor.online {
                break;
            }
            assert!(
                stopped.elapsed() < Duration::from_secs(9),
                "9 秒內應判定離線"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let elapsed = stopped.elapsed();
        assert!(
            elapsed >= Duration::from_millis(4500),
            "不該太早判定離線：{elapsed:?}"
        );

        // 離線轉換馬上反映在 /api/health 用的健康狀態，最後一筆連線資訊還在
        let health = wait_health(
            &rig.engine,
            Duration::from_secs(2),
            "健康狀態離線",
            |h| !h.sensor.online,
        )
        .await;
        let t = health.sensor.transport.expect("離線後保留最後一筆連線資訊");
        assert_eq!(t.handshakes, 1);
        assert!(t.report_cbor_bytes > 0);
    }

    #[tokio::test]
    async fn 垃圾_cbor_回_4_00_controller_不會當掉() {
        let rig = start_controller().await;
        let mut sensor = FakeSensor::connect(&rig, 13).await;
        sensor.step().await;

        let garbage: [&[u8]; 4] = [
            b"\xff\xff\xff not cbor",
            &[0xa0],             // 空 map：合法 CBOR，但缺必要欄位
            &[0x9f, 0x01, 0xff], // 陣列：型別不對
            &[],
        ];
        for path in [PATH_QUEUE, PATH_EVENT, PATH_HEALTH] {
            for bytes in garbage {
                let err = sensor
                    .client
                    .post(path, bytes, Retransmit::single(Duration::from_secs(2)))
                    .await
                    .unwrap_err();
                assert!(
                    matches!(err, CoapError::Status { code, .. } if code == Code::BAD_REQUEST),
                    "{path} 收到 {bytes:?} 應回 4.00，實際 {err:?}"
                );
            }
        }
        // 不認得的路徑
        let err = sensor
            .client
            .post(
                "sensors/nope",
                &[0xa0],
                Retransmit::single(Duration::from_secs(2)),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, CoapError::Status { code, .. } if code == Code::NOT_FOUND));

        // 垃圾沒有影響引擎：同一條連線繼續正常上報，狀態也沒被污染
        let before = rig.engine.snapshot().await.unwrap().state;
        let ack = sensor.step().await;
        assert_eq!(ack.ack_seq, 2);
        let after = rig.engine.snapshot().await.unwrap().state;
        assert!(after.sensor.online);
        assert!(after.intersections[0].arrived >= before.intersections[0].arrived);
    }

    /// 把一筆上報的協定版本改成別的值再編碼（模擬舊版或更新版的感知層）。
    fn report_with_version(sensor: &mut FakeSensor, ver: u8) -> Vec<u8> {
        let mut report = sensor.node.tick(now_ms()).report;
        report.proto_ver = ver;
        cbor::to_vec(&report)
    }

    #[tokio::test]
    async fn 協定版本不符的封包被丟棄_回_4_00_並累計次數() {
        let rig = start_controller().await;
        let mut sensor = FakeSensor::connect(&rig, 31).await;
        sensor.step().await;
        let received = rig.engine.watch_health().borrow().sensor.reports_received;

        // 新格式但版本號不對：丟棄，回 4.00，計數加一
        for ver in [2u8, 4] {
            let bytes = report_with_version(&mut sensor, ver);
            let err = sensor
                .client
                .post(
                    PATH_QUEUE,
                    &bytes,
                    Retransmit::single(Duration::from_secs(2)),
                )
                .await
                .unwrap_err();
            assert!(
                matches!(err, CoapError::Status { code, .. } if code == Code::BAD_REQUEST),
                "版本 {ver} 應回 4.00：{err:?}"
            );
        }
        // 舊格式（單一路口、沒有 proto_ver）的 CBOR：同樣丟棄並計數
        let old_format: &[u8] = &[0xa2, 0x00, 0x01, 0x01, 0x02];
        let err = sensor
            .client
            .post(
                PATH_QUEUE,
                old_format,
                Retransmit::single(Duration::from_secs(2)),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, CoapError::Status { code, .. } if code == Code::BAD_REQUEST));

        let h = wait_health(
            &rig.engine,
            Duration::from_secs(3),
            "版本拒收計數",
            |h| h.sensor.reports_version_rejected == 3,
        )
        .await;
        assert_eq!(h.sensor.reports_received, received, "被丟棄的不算收到");

        // 最近一次被丟棄的封包比最近一筆合法上報新：下行車流設定回 409（感知層是舊版）
        let traffic = signalforge_shared::traffic::TrafficSettings::default();
        let r = rig
            .engine
            .control(crate::engine::Control::SetTraffic(traffic))
            .await
            .unwrap();
        assert_eq!(r, Err(crate::engine::ControlError::SensorOutdated));
        // 之後又有合法上報，就恢復正常
        sensor.step().await;
        wait_health(
            &rig.engine,
            Duration::from_secs(3),
            "合法上報照常處理",
            |h| h.sensor.reports_received > received,
        )
        .await;
        let r = rig
            .engine
            .control(crate::engine::Control::SetTraffic(traffic))
            .await
            .unwrap();
        assert!(r.is_ok(), "{r:?}");
    }

    /// 回歸測試（2026-12-15 正式站）：controller 重開時，socket 在 `CoapServer::bind` 就開始接受握手，
    /// 但 `coap::start` 要等實驗儲存等初始化完才呼叫。感知層若在這段空檔就握手完成，
    /// `ServerEvent::Connected` 必須仍能送到 watcher，不然 `sensor.transport` 會一直是 None。
    #[tokio::test]
    async fn 啟動前就完成的握手_仍會通知引擎() {
        let (server_cfg, sensor_cfg) = config_pair();
        let server = CoapServer::bind("127.0.0.1:0".parse().unwrap(), server_cfg)
            .await
            .unwrap();
        let addr = server.local_addr();
        // 還沒呼叫 start：感知層先連上並握手完成
        let client = CoapClient::connect(addr, sensor_cfg).await.unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;

        let (engine, handle) = Engine::new(&Config::default(), LINK);
        let engine_task = tokio::spawn(engine.run());
        let (_, mut tasks) = start(server, handle.clone());
        tasks.push(engine_task);
        let rig = Rig {
            addr,
            engine: handle,
            sensor_cfg: config_pair().1,
            _tasks: tasks,
        };
        let h = wait_health(
            &rig.engine,
            Duration::from_secs(3),
            "啟動前的握手",
            |h| {
                h.sensor
                    .transport
                    .as_ref()
                    .is_some_and(|t| t.handshakes == 1)
            },
        )
        .await;
        assert_eq!(h.sensor.transport.unwrap().dtls_version, "DTLS 1.3");
        drop(client);
    }

    #[tokio::test]
    async fn 感知層重新連線_握手次數累加() {
        let rig = start_controller().await;
        let mut first = FakeSensor::connect(&rig, 21).await;
        first.step().await;
        wait_health(
            &rig.engine,
            Duration::from_secs(3),
            "第一次握手",
            |h| {
                h.sensor
                    .transport
                    .as_ref()
                    .is_some_and(|t| t.handshakes == 1)
            },
        )
        .await;
        drop(first);

        // 模擬器重啟：新的連線與新的 boot_id
        let mut second = FakeSensor::connect(&rig, 22).await;
        second.step().await;
        let h = wait_health(
            &rig.engine,
            Duration::from_secs(3),
            "第二次握手",
            |h| {
                h.sensor
                    .transport
                    .as_ref()
                    .is_some_and(|t| t.handshakes == 2)
            },
        )
        .await;
        assert_eq!(h.sensor.transport.unwrap().dtls_version, "DTLS 1.3");
    }

    #[tokio::test]
    async fn 模擬斷線_期間丟掉所有封包_結束後恢復_重新握手次數加一() {
        use crate::engine::Control;

        let mut cfg = Config::default();
        cfg.limits.outage_s = 4;
        let rig = start_controller_with(&cfg).await;
        let mut sensor = FakeSensor::connect(&rig, 77).await;
        for _ in 0..3 {
            sensor.step().await;
        }
        let h = wait_health(&rig.engine, Duration::from_secs(5), "握手一次", |h| {
            h.sensor
                .transport
                .as_ref()
                .is_some_and(|t| t.handshakes == 1)
                && h.sensor.online
        })
        .await;
        let received_before = h.sensor.reports_received;

        rig.engine
            .control(Control::SensorOutage)
            .await
            .unwrap()
            .unwrap();

        // 斷線期間：上報送出去沒有回應（datagram 在 DTLS 之前就被丟掉），controller 收不到
        let out = sensor.node.tick(now_ms());
        let err = sensor
            .client
            .post(
                PATH_QUEUE,
                &cbor::to_vec(&out.report),
                Retransmit::single(Duration::from_millis(700)),
            )
            .await;
        assert!(err.is_err(), "斷線期間不應該有回應：{err:?}");
        let health = rig.engine.watch_health().borrow().clone();
        assert_eq!(health.sensor.reports_received, received_before);

        // 超過 5 秒沒上報 → 離線；丟掉舊連線重新握手也被丟掉，直到斷線結束
        wait_health(&rig.engine, Duration::from_secs(8), "離線", |h| {
            !h.sensor.online
        })
        .await;
        let reconnect = Instant::now();
        let fresh = loop {
            match CoapClient::connect(rig.addr, rig.sensor_cfg.clone()).await {
                Ok(client) => break client,
                Err(_) if reconnect.elapsed() < Duration::from_secs(15) => {}
                Err(e) => panic!("斷線結束後應能重新握手：{e}"),
            }
        };
        let mut again = FakeSensor {
            client: fresh,
            node: sensor.node.clone(),
            last_rtt_us: None,
        };
        again.step().await;
        let h = wait_health(
            &rig.engine,
            Duration::from_secs(5),
            "恢復並握手兩次",
            |h| {
                h.sensor.online
                    && h.sensor
                        .transport
                        .as_ref()
                        .is_some_and(|t| t.handshakes == 2)
            },
        )
        .await;
        assert!(h.sensor.reports_received > received_before);
        assert_eq!(rig.engine.snapshot().await.unwrap().state.outage_left_s, 0);
    }

    // ---------- 倍速 ----------

    /// 模擬器那一側的上報期限：`min(900 毫秒, 節拍 × 0.9)`（與 `signalforge_simulator::report_deadline` 同一個算法）。
    fn deadline_of(speed: u8) -> Duration {
        Duration::from_millis(900).min(speed_period(speed).mul_f64(0.9))
    }

    /// 假感知層跑出來的統計。
    #[derive(Default)]
    struct PacedStats {
        /// 已完成的步數（每步是模擬的 1 秒）。
        steps: u64,
        /// 最近一筆回應帶的倍速。
        speed: u8,
        /// 超過當時上報期限才回來的步數。
        late: u64,
        /// 每一步從送出到收到回應的耗時（微秒）。
        step_us: Vec<u32>,
        /// 感知層量到的 CoAP 往返時間（微秒）。
        rtt_us: Vec<u32>,
    }

    /// 照模擬器的方式跑假感知層：每步之後依回應帶的倍速換節拍（`Delay`），期限跟著縮。
    fn spawn_paced_sensor(
        mut sensor: FakeSensor,
    ) -> (Arc<std::sync::Mutex<PacedStats>>, JoinHandle<()>) {
        let stats = Arc::new(std::sync::Mutex::new(PacedStats {
            speed: 1,
            ..PacedStats::default()
        }));
        let shared = stats.clone();
        let task = tokio::spawn(async move {
            let mut speed = 1u8;
            let mut pacer = signalforge_link::pacer::Pacer::new(speed_period(speed));
            let mut owed = 0u32;
            loop {
                if owed == 0 {
                    tokio::time::sleep_until(pacer.next_at()).await;
                    owed = pacer.due(tokio::time::Instant::now());
                    continue;
                }
                owed -= 1;
                let started = Instant::now();
                let out = sensor.node.tick(now_ms());
                let mut report = out.report;
                report.last_rtt_us = sensor.last_rtt_us;
                let deadline = deadline_of(speed);
                let reply = sensor
                    .client
                    .post(
                        PATH_QUEUE,
                        &cbor::to_vec(&report),
                        Retransmit::single(deadline),
                    )
                    .await;
                let took = started.elapsed();
                let mut st = shared.lock().unwrap();
                st.steps += 1;
                st.step_us
                    .push(u32::try_from(took.as_micros()).unwrap_or(u32::MAX));
                let Ok(reply) = reply else {
                    st.late += 1;
                    continue;
                };
                if took > deadline {
                    st.late += 1;
                }
                sensor.last_rtt_us = reply
                    .rtt
                    .map(|d| u32::try_from(d.as_micros()).unwrap_or(u32::MAX));
                if let Some(r) = sensor.last_rtt_us {
                    st.rtt_us.push(r);
                }
                let ack = decode_ack(&reply.payload).expect("回應應是 CBOR 的 ReportAck");
                sensor.node.apply_ack(&ack);
                st.speed = ack.speed;
                drop(st);
                if ack.speed != speed {
                    speed = ack.speed;
                    pacer = signalforge_link::pacer::Pacer::new(speed_period(speed));
                    owed = 0;
                }
            }
        });
        (stats, task)
    }

    /// 等到感知層已經收到某個倍速（回應帶回來了）。
    async fn wait_sensor_speed(stats: &Arc<std::sync::Mutex<PacedStats>>, want: u8) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while stats.lock().unwrap().speed != want {
            assert!(Instant::now() < deadline, "5 秒內感知層沒收到 {want}×");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// 量一段現實時間內：(感知層走的步數, 引擎的 tick 數)。
    async fn measure_steps(
        rig: &Rig,
        stats: &Arc<std::sync::Mutex<PacedStats>>,
        window: Duration,
    ) -> (u64, u64) {
        let steps0 = stats.lock().unwrap().steps;
        let tick0 = rig.engine.snapshot().await.unwrap().state.tick;
        tokio::time::sleep(window).await;
        let steps1 = stats.lock().unwrap().steps;
        let tick1 = rig.engine.snapshot().await.unwrap().state.tick;
        (steps1 - steps0, tick1 - tick0)
    }

    #[tokio::test]
    async fn 倍速_四倍時每秒約走四步_切回一倍回到每秒一步_重置回一倍() {
        let rig = start_controller().await;
        let sensor = FakeSensor::connect(&rig, 5151).await;
        let (stats, task) = spawn_paced_sensor(sensor);
        let window = Duration::from_secs(3);

        let (steps, ticks) = measure_steps(&rig, &stats, window).await;
        assert!((2..=4).contains(&steps), "1× 3 秒的步數：{steps}");
        assert!((2..=4).contains(&ticks), "1× 3 秒的引擎 tick：{ticks}");

        rig.engine
            .control(Control::SetSpeed(4))
            .await
            .unwrap()
            .unwrap();
        wait_sensor_speed(&stats, 4).await;
        let (steps, ticks) = measure_steps(&rig, &stats, window).await;
        println!("4× 3 秒：感知層 {steps} 步、引擎 {ticks} tick");
        assert!((10..=14).contains(&steps), "4× 3 秒的步數：{steps}");
        assert!((10..=14).contains(&ticks), "4× 3 秒的引擎 tick：{ticks}");
        let state = rig.engine.snapshot().await.unwrap().state;
        assert_eq!(state.speed, 4);
        assert!(state.sensor.online);

        rig.engine
            .control(Control::SetSpeed(1))
            .await
            .unwrap()
            .unwrap();
        wait_sensor_speed(&stats, 1).await;
        // 剛切回來時節拍可能還在換，先讓它穩定一秒再量
        tokio::time::sleep(Duration::from_secs(1)).await;
        let (steps, ticks) = measure_steps(&rig, &stats, window).await;
        assert!((2..=4).contains(&steps), "切回 1× 後 3 秒的步數：{steps}");
        assert!(
            (2..=4).contains(&ticks),
            "切回 1× 後 3 秒的引擎 tick：{ticks}"
        );

        // 重置：倍速回到 1×，感知層從下一筆回應對齊
        rig.engine
            .control(Control::SetSpeed(8))
            .await
            .unwrap()
            .unwrap();
        wait_sensor_speed(&stats, 8).await;
        rig.engine.control(Control::Reset).await.unwrap().unwrap();
        wait_sensor_speed(&stats, 1).await;
        assert_eq!(rig.engine.snapshot().await.unwrap().state.speed, 1);
        let health = wait_health(
            &rig.engine,
            Duration::from_secs(3),
            "健康狀態倍速回 1",
            |h| h.controller.speed == 1,
        )
        .await;
        assert!(health.sensor.online);
        task.abort();
    }

    /// 在倍速 `k` 下量 8 現實秒：感知層與引擎都要走到理想步數的 97% 以上（不丟步、不積壓），
    /// 上報幾乎不逾期。數字印出來，報告用。
    async fn 量倍速(k: u8, port: u32) {
        let rig = start_controller().await;
        let sensor = FakeSensor::connect(&rig, port).await;
        let (stats, task) = spawn_paced_sensor(sensor);
        rig.engine
            .control(Control::SetSpeed(k))
            .await
            .unwrap()
            .unwrap();
        wait_sensor_speed(&stats, k).await;
        // 暖機一秒再量
        tokio::time::sleep(Duration::from_secs(1)).await;
        let (before, late_before) = {
            let st = stats.lock().unwrap();
            (st.step_us.len(), st.late)
        };
        let window = Duration::from_secs(8);
        let (steps, ticks) = measure_steps(&rig, &stats, window).await;
        let (us, rtt, late) = {
            let st = stats.lock().unwrap();
            let mut us: Vec<u32> = st.step_us[before..].to_vec();
            us.sort_unstable();
            let mut rtt: Vec<u32> = st.rtt_us.clone();
            rtt.sort_unstable();
            (us, rtt, st.late - late_before)
        };
        let ideal = window.as_secs() * u64::from(k);
        let pct = |v: &[u32], p: f64| v[((v.len() - 1) as f64 * p) as usize];
        println!(
            "{k}× {} 秒：感知層 {steps} 步（理想 {ideal}）、引擎 {ticks} tick、逾期 {late} 步（期限 {:?}）；\
             每步耗時 中位 {} µs、p95 {} µs、最大 {} µs；CoAP 往返 中位 {} µs、p95 {} µs",
            window.as_secs(),
            deadline_of(k),
            pct(&us, 0.5),
            pct(&us, 0.95),
            us.last().unwrap(),
            pct(&rtt, 0.5),
            pct(&rtt, 0.95),
        );
        let floor = ideal * 97 / 100;
        assert!(steps >= floor, "{k}× 8 秒只走了 {steps} 步（理想 {ideal}）");
        assert!(
            ticks >= floor,
            "引擎 8 秒只走了 {ticks} tick（理想 {ideal}）"
        );
        assert!(
            late <= ideal / 100,
            "{k}× 下有 {late} 筆上報逾期（理想 {ideal} 步）"
        );
        assert!(rig.engine.snapshot().await.unwrap().state.sensor.online);
        task.abort();
    }

    #[tokio::test]
    async fn 倍速_八倍時上報不逾期_量每步耗時() {
        量倍速(8, 5152).await;
    }

    #[tokio::test]
    async fn 倍速_十六倍時不丟步() {
        量倍速(16, 5153).await;
    }

    #[tokio::test]
    async fn 倍速_三十二倍時不丟步() {
        量倍速(32, 5154).await;
    }
}
