//! 感知層（Pi）與運算層（controller）之間交換的訊息。
//!
//! 連線永遠由 Pi 發起：Pi 上報，controller 在同一筆回應裡帶回燈號與指令。
//! 階段 2 會替這些型別加上 CBOR 編碼，經 CoAP over DTLS 1.3 傳送。

use serde::{Deserialize, Serialize};

use crate::types::{Direction, PerDir, Scenario, SignalState};

/// 等待中的救護車。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AmbulanceWaiting {
    pub direction: Direction,
    pub waited_s: u32,
}

/// 每秒一筆的排隊上報（`/sensors/queue`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueReport {
    /// Pi 這次開機的識別碼；換了就代表模擬器重啟過，序號重新算。
    pub boot_id: u32,
    /// 遞增序號。UDP 不保證順序，controller 丟棄序號較舊的遲到封包。
    pub seq: u32,
    /// Pi 送出時的時間（Unix 毫秒）。
    pub sent_ms: u64,
    pub sim_time_s: u32,
    pub queues: PerDir<u32>,
    pub arrived: PerDir<u64>,
    pub passed: PerDir<u64>,
    pub total_wait_s: PerDir<u64>,
    pub max_queue: PerDir<u32>,
    /// Pi 實際套用中的情境（儀表板顯示這個，不顯示按下去的）。
    pub scenario_applied: Scenario,
    pub surge_left_s: u32,
    /// 已套用到第幾號下行指令，以及這個編號屬於哪一次 controller 開機。
    pub applied_command_id: u32,
    pub controller_boot_id: u32,
    pub ambulance: Option<AmbulanceWaiting>,
    /// Pi 是否還在依燈號放行；與 controller 失聯超過 5 秒會停止。
    pub discharging: bool,
}

/// 下行指令的內容。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandKind {
    /// 重置模擬：清空排隊與統計，亂數從種子重新開始。
    Reset,
    SetScenario(Scenario),
    /// 救護車到達指定方向。
    SpawnAmbulance(Direction),
}

/// 一筆下行指令。編號遞增，Pi 只套用比自己已套用編號更新的。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownCommand {
    pub id: u32,
    pub kind: CommandKind,
}

/// controller 對排隊上報的回應：目前燈號＋尚未被確認的指令。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportAck {
    pub controller_boot_id: u32,
    /// 這筆回應對應的上報序號。
    pub ack_seq: u32,
    pub server_ms: u64,
    pub signal: SignalState,
    pub commands: Vec<DownCommand>,
}

/// 即時事件（`/sensors/event`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SensorEvent {
    PedestrianButton,
    AmbulanceApproaching { direction: Direction },
    AmbulancePassed { direction: Direction, waited_s: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventReport {
    pub boot_id: u32,
    pub sent_ms: u64,
    pub event: SensorEvent,
}

/// 每 10 秒一筆的健康回報（`/sensors/health`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthReport {
    pub boot_id: u32,
    pub sent_ms: u64,
    pub uptime_s: u64,
    pub version: String,
    /// 累計送出的上報數與沒收到回應的次數。
    pub reports_sent: u64,
    pub reports_unanswered: u64,
}
