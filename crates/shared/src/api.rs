//! controller 與儀表板之間的 HTTP／SSE 資料格式（JSON）。

use serde::{Deserialize, Serialize};

use crate::types::{Direction, Mode, PerDir, Scenario, SignalState};

/// 感知層連線狀態與它實際套用的設定。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SensorView {
    /// 5 秒內有收到上報。離線時排隊數字是最後一筆，儀表板要明確標示。
    pub online: bool,
    /// 距離上一筆上報多久（毫秒）；從沒收過為 `None`。
    pub last_report_age_ms: Option<u64>,
    /// Pi 實際套用中的情境；從沒收過上報為 `None`。
    pub scenario_applied: Option<Scenario>,
    pub surge_left_s: u32,
}

/// 進行中的救護車事件。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AmbulanceView {
    pub direction: Direction,
    /// 號誌是否為它讓路。固定配時（對照組）不做優先，救護車照常等綠燈。
    pub prioritized: bool,
    pub waited_s: u32,
}

/// 控制按鈕的冷卻剩餘秒數，0 表示可以按。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cooldowns {
    pub ambulance_s: u32,
    pub scenario_s: u32,
}

/// 路口的即時狀態。`/api/state` 與 SSE 的 `state` 事件都是這個。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveState {
    /// controller 的 tick 計數，每秒加一。
    pub tick: u64,
    /// controller 送出時的時間（Unix 毫秒），用來量推播延遲。
    pub server_ms: u64,
    pub signal: SignalState,
    /// 目前這個時相的總長度（秒），用來畫倒數進度條。
    pub phase_total_s: u8,
    pub mode: Mode,
    /// 按鈕選擇的情境；Pi 實際套用的在 `sensor.scenario_applied`。
    pub scenario_desired: Scenario,
    pub sensor: SensorView,
    pub queues: PerDir<u32>,
    pub arrived: PerDir<u64>,
    pub passed: PerDir<u64>,
    /// 已駛離車輛的等待秒數總和；平均等待 = 這個 ÷ `passed`。
    pub total_wait_s: PerDir<u64>,
    pub max_queue: PerDir<u32>,
    pub pedestrian_pending: bool,
    pub ambulance: Option<AmbulanceView>,
    /// 最近一台救護車從到達到通過花了幾秒。
    pub last_ambulance_transit_s: Option<u32>,
    pub cooldown: Cooldowns,
}

/// 排隊歷史的一個點（每秒一筆），用來畫折線圖。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryPoint {
    pub tick: u64,
    pub ns: u32,
    pub ew: u32,
}

/// `GET /api/state` 的回應：目前狀態＋最近一段排隊歷史。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateSnapshot {
    pub state: LiveState,
    pub history: Vec<HistoryPoint>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    Phase,
    Ambulance,
    Pedestrian,
    Mode,
    Scenario,
    Sensor,
    System,
}

/// SSE 的 `event` 事件：一筆給人看的事件紀錄。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveEvent {
    pub id: u64,
    pub server_ms: u64,
    pub kind: EventKind,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControllerHealth {
    pub version: String,
    pub uptime_s: u64,
    pub tick: u64,
    pub sse_clients: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SensorHealth {
    pub online: bool,
    pub last_report_age_ms: Option<u64>,
    /// 感知層怎麼接進來的，例如 `coap+dtls1.3`。
    pub link: String,
    pub version: Option<String>,
    pub uptime_s: Option<u64>,
    pub reports_received: u64,
    /// 因序號較舊被丟棄的遲到封包數。
    pub reports_stale: u64,
    /// 裝置段連線的實測資訊；感知層還沒連上過就是 `None`。
    #[serde(default)]
    pub transport: Option<TransportInfo>,
}

/// 感知層到 controller 這段連線的實測資訊。全部是實際量到或算到的值，沒有寫死的數字。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransportInfo {
    /// 例如 `CoAP over DTLS 1.3 ＋ CBOR`。
    pub protocol: String,
    /// 握手實際協商出的版本，例如 `DTLS 1.3`。
    pub dtls_version: String,
    /// 對端位址（`ip:port`）。
    pub peer: String,
    /// 對端憑證的 SHA-256 指紋（十六進位；憑證指紋是公開資訊）。
    pub peer_sha256: String,
    /// controller 啟動以來握手成功的次數。
    pub handshakes: u32,
    /// 最近一筆排隊上報的 CBOR payload 位元組數。
    pub report_cbor_bytes: u32,
    /// 同一筆上報如果用 JSON 編碼會是幾個位元組（只拿來比較，不會上線）。
    pub report_json_bytes: u32,
    /// 最近一筆回應的 CBOR payload 位元組數。
    pub ack_cbor_bytes: u32,
    /// 感知層量到的 CoAP 往返時間（微秒）；還沒量到或該次有重傳就是 `None`。
    pub rtt_us: Option<u32>,
}

/// `GET /api/health` 與 SSE 的 `health` 事件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Health {
    pub server_ms: u64,
    pub controller: ControllerHealth,
    pub sensor: SensorHealth,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModeRequest {
    pub mode: Mode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScenarioRequest {
    pub scenario: Scenario,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AmbulanceRequest {
    pub direction: Direction,
}

/// 控制 API 成功時的回應。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlOk {
    pub ok: bool,
    pub message: String,
}

/// API 錯誤。`retry_after_s` 在冷卻或限流時才有。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiError {
    pub error: String,
    pub message: String,
    pub retry_after_s: Option<u32>,
}
