//! 模擬器主迴圈的整合測試：行程內開 `CoapServer` 當假 controller（走真的 DTLS 1.3、127.0.0.1 臨時埠、
//! 當場產生的金鑰）。把 server 關掉再用同一個埠重開，模擬器要自動重連並繼續上報。
//! 跑真實時間，整個測試約 20 秒。

use std::net::SocketAddr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use signalforge_link::coap::{CoapOutcome, CoapRequest, CoapServer, PATH_EVENT, PATH_QUEUE};
use signalforge_link::dtls::{DtlsConfig, Identity, ServerEvent, Timing};
use signalforge_shared::wire::{
    PROTO_VER, QueueReport, ReportAck, cbor, decode_event, decode_report,
};
use signalforge_shared::{Junction, JunctionSignal, Layout, Scenario, SignalState};
use signalforge_simulator::{SimulatorConfig, run};
use tokio::sync::{broadcast, oneshot};
use tokio::task::JoinHandle;

fn fast_timing() -> Timing {
    Timing {
        flight_start_rto: Duration::from_millis(100),
        flight_retries: 3,
        handshake_timeout: Duration::from_secs(4),
    }
}

/// 一對互相釘選的設定：(controller 用, 模擬器用)。
fn config_pair() -> (DtlsConfig, DtlsConfig) {
    let server = Identity::generate().unwrap();
    let client = Identity::generate().unwrap();
    let (server_fp, client_fp) = (server.fingerprint(), client.fingerprint());
    (
        DtlsConfig::new(server, client_fp).with_timing(fast_timing()),
        DtlsConfig::new(client, server_fp).with_timing(fast_timing()),
    )
}

/// 假 controller：記下收到的排隊上報與事件，兩個路口都回應時相 0（中正一路東西向）綠燈。
struct FakeController {
    reports: Arc<Mutex<Vec<QueueReport>>>,
    events: Arc<AtomicU32>,
    connected: broadcast::Receiver<ServerEvent>,
    task: JoinHandle<()>,
}

impl FakeController {
    fn count(&self) -> usize {
        self.reports.lock().unwrap().len()
    }

    async fn wait_reports(&self, n: usize, limit: Duration) {
        let deadline = tokio::time::Instant::now() + limit;
        while self.count() < n {
            assert!(
                tokio::time::Instant::now() < deadline,
                "{limit:?} 內只收到 {} 筆上報，預期至少 {n}",
                self.count()
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// 停掉並等 socket 釋放。
    async fn kill(self) {
        self.task.abort();
        let _ = self.task.await;
    }
}

async fn start_controller(addr: SocketAddr, cfg: DtlsConfig) -> (FakeController, SocketAddr) {
    // 重開同一個埠時，舊 socket 可能還在釋放，重試幾次
    let mut tries = 0;
    let server = loop {
        match CoapServer::bind(addr, cfg.clone()).await {
            Ok(server) => break server,
            Err(e) if tries < 25 => {
                tries += 1;
                eprintln!("重綁 {addr} 失敗（{e}），稍後再試");
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            Err(e) => panic!("綁不到 {addr}：{e}"),
        }
    };
    let bound = server.local_addr();
    let connected = server.subscribe();
    let reports: Arc<Mutex<Vec<QueueReport>>> = Arc::default();
    let events = Arc::new(AtomicU32::new(0));
    let (handler_reports, handler_events) = (reports.clone(), events.clone());
    let task = tokio::spawn(async move {
        let _ = server
            .serve(move |req: CoapRequest| {
                let (reports, events) = (handler_reports.clone(), handler_events.clone());
                async move {
                    match req.path.as_str() {
                        PATH_QUEUE => {
                            let Ok(report) = decode_report(&req.payload) else {
                                return CoapOutcome::BadRequest;
                            };
                            let ack = ReportAck {
                                controller_boot_id: 1,
                                ack_seq: report.seq,
                                server_ms: 0,
                                signals: Junction::ALL.map(|j| {
                                    JunctionSignal::new(
                                        j,
                                        Layout::After,
                                        SignalState::green(0, 20),
                                        0,
                                    )
                                }),
                                commands: vec![],
                                speed: 1,
                                proto_ver: PROTO_VER,
                            };
                            reports.lock().unwrap().push(report);
                            CoapOutcome::Ok(cbor::to_vec(&ack))
                        }
                        PATH_EVENT => {
                            if decode_event(&req.payload).is_ok() {
                                events.fetch_add(1, Ordering::Relaxed);
                            }
                            CoapOutcome::Ok(Vec::new())
                        }
                        _ => CoapOutcome::Ok(Vec::new()),
                    }
                }
            })
            .await;
    });
    (
        FakeController {
            reports,
            events,
            connected,
            task,
        },
        bound,
    )
}

fn drain_connected(rx: &mut broadcast::Receiver<ServerEvent>) -> usize {
    let mut n = 0;
    while let Ok(ev) = rx.try_recv() {
        if matches!(ev, ServerEvent::Connected { .. }) {
            n += 1;
        }
    }
    n
}

#[tokio::test]
async fn server_關掉再用同一個埠重開_模擬器自動重連並繼續上報() {
    let (server_cfg, client_cfg) = config_pair();
    let (mut first, addr) =
        start_controller("127.0.0.1:0".parse().unwrap(), server_cfg.clone()).await;

    let cfg = SimulatorConfig {
        server: addr,
        seed: 7,
        scenario: Scenario::PeakAsymmetric,
        ..SimulatorConfig::default()
    };
    let (stop_tx, stop_rx) = oneshot::channel::<()>();
    let sim = tokio::spawn(async move {
        run(&cfg, client_cfg, async {
            let _ = stop_rx.await;
        })
        .await;
    });

    // 1. 連上並持續上報；回應的燈號有套用（開始放行），往返時間也有帶上來
    first.wait_reports(4, Duration::from_secs(12)).await;
    assert_eq!(drain_connected(&mut first.connected), 1, "第一次握手");
    {
        let reports = first.reports.lock().unwrap();
        let boot_id = reports[0].boot_id;
        assert!(
            reports.iter().all(|r| r.boot_id == boot_id),
            "同一次啟動 boot_id 不變"
        );
        assert!(
            reports.windows(2).all(|w| w[1].seq == w[0].seq + 1),
            "序號逐筆加一"
        );
        assert!(reports.last().unwrap().discharging, "收到綠燈回應後應放行");
        assert!(
            reports.iter().any(|r| r.last_rtt_us.is_some()),
            "第二筆起應帶上一筆量到的往返時間"
        );
        assert_eq!(reports[0].last_rtt_us, None, "第一筆還沒量到");
    }
    let (boot_id, last_seq_before) = {
        let reports = first.reports.lock().unwrap();
        (reports[0].boot_id, reports.last().unwrap().seq)
    };

    // 2. controller 消失 7 秒（超過 5 秒：節點應自己停止放行），再用同一個埠重開
    first.kill().await;
    tokio::time::sleep(Duration::from_secs(7)).await;
    let (mut second, addr2) = start_controller(addr, server_cfg).await;
    assert_eq!(addr2, addr);

    // 3. 自動重連（重新握手）並繼續上報
    second.wait_reports(3, Duration::from_secs(20)).await;
    assert!(drain_connected(&mut second.connected) >= 1, "重新握手");
    {
        let reports = second.reports.lock().unwrap();
        assert!(
            reports.iter().all(|r| r.boot_id == boot_id),
            "重連不是重啟：boot_id 不變"
        );
        assert!(
            reports[0].seq > last_seq_before + 5,
            "斷線期間節點照常 tick，序號不重算：斷線前 {last_seq_before}，重連後 {}",
            reports[0].seq
        );
        assert!(
            !reports[0].discharging,
            "斷線超過 5 秒，重連後第一筆上報時節點還沒收到新燈號，應停止放行"
        );
        assert!(
            reports.last().unwrap().discharging,
            "連上後以 controller 回應為準，恢復放行"
        );
    }

    // 4. 結束訊號：模擬器迴圈在合理時間內結束
    stop_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(5), sim)
        .await
        .expect("收到結束訊號後應結束")
        .unwrap();
    second.kill().await;
}

#[tokio::test]
async fn 啟動時_controller_還沒開_之後才開也能連上() {
    let (server_cfg, client_cfg) = config_pair();
    // 先借一個空閒埠，立刻放掉：模擬器啟動時那個埠沒有人在聽
    let addr = {
        let probe = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        probe.local_addr().unwrap()
    };
    let cfg = SimulatorConfig {
        server: addr,
        ..SimulatorConfig::default()
    };
    let (stop_tx, stop_rx) = oneshot::channel::<()>();
    let sim = tokio::spawn(async move {
        run(&cfg, client_cfg, async {
            let _ = stop_rx.await;
        })
        .await;
    });

    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(!sim.is_finished(), "controller 沒開時模擬器不可結束");
    let (controller, _) = start_controller(addr, server_cfg).await;
    controller.wait_reports(3, Duration::from_secs(15)).await;

    stop_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(5), sim)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        controller.events.load(Ordering::Relaxed),
        0,
        "沒有事件觸發就不該有事件上報"
    );
    controller.kill().await;
}

#[tokio::test]
async fn 事件由背景_task_送出_不擋每秒上報() {
    let (server_cfg, client_cfg) = config_pair();
    let (controller, addr) = start_controller("127.0.0.1:0".parse().unwrap(), server_cfg).await;
    let mut cfg = SimulatorConfig {
        server: addr,
        ..SimulatorConfig::default()
    };
    // 每秒都按行人按鈕
    cfg.sim.random_pedestrian_per_s = 1.0;
    let (stop_tx, stop_rx) = oneshot::channel::<()>();
    let sim = tokio::spawn(async move {
        run(&cfg, client_cfg, async {
            let _ = stop_rx.await;
        })
        .await;
    });

    controller.wait_reports(5, Duration::from_secs(12)).await;
    let reports = controller.count();
    let events = controller.events.load(Ordering::Relaxed);
    assert!(events >= 3, "{reports} 筆上報期間只收到 {events} 筆事件");
    // 每秒一筆上報不被事件拖慢：序號連續、沒有跳號
    {
        let list = controller.reports.lock().unwrap();
        assert!(list.windows(2).all(|w| w[1].seq == w[0].seq + 1));
    }

    stop_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(5), sim)
        .await
        .unwrap()
        .unwrap();
    controller.kill().await;
}
