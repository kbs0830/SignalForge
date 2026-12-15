//! 開發鷹架：在 controller 行程內跑感知節點，讓階段 1 沒有 Pi 也能看到車流。
//!
//! **階段 2 接上 CoAP over DTLS 1.3 之後整個檔案刪除**，不留第二條資料路徑。
//! 這裡做的事與 Pi 模擬器完全相同（同一個 `SensorNode`：每秒上報、套用回應），
//! 差別只在訊息是走行程內 channel 而不是網路。

use std::time::Duration;

use signalforge_shared::Scenario;
use signalforge_shared::node::SensorNode;
use signalforge_shared::sim::SimConfig;
use signalforge_shared::wire::EventReport;
use tokio::time::{Instant, MissedTickBehavior};

use crate::engine::{EngineHandle, now_ms};

/// 顯示在儀表板健康狀態上的連線方式，讓人一眼看出現在不是真的 CoAP。
pub const LINK: &str = "行程內模擬（開發鷹架，階段 2 換成 CoAP over DTLS 1.3）";

const HEALTH_EVERY_TICKS: u64 = 10;

pub async fn run(engine: EngineHandle, cfg: SimConfig, seed: u64, scenario: Scenario) {
    let boot_id = (now_ms() / 1000) as u32;
    let mut node = SensorNode::new(cfg, seed, boot_id, scenario);
    let started = Instant::now();
    let mut interval = tokio::time::interval(Duration::from_secs(1));
    interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut ticks = 0u64;

    loop {
        interval.tick().await;
        let out = node.tick(now_ms());
        for event in out.events {
            engine
                .sensor_event(EventReport {
                    boot_id,
                    sent_ms: now_ms(),
                    event,
                })
                .await;
        }
        match engine.report(out.report).await {
            Some(ack) => node.apply_ack(&ack),
            None => break, // 引擎已結束
        }
        ticks += 1;
        if ticks % HEALTH_EVERY_TICKS == 1 {
            let health = node.health(
                now_ms(),
                started.elapsed().as_secs(),
                env!("CARGO_PKG_VERSION"),
            );
            engine.sensor_health(health).await;
        }
    }
}
