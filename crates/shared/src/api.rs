//! controller 與儀表板之間的 HTTP／SSE 資料格式（JSON）。

use serde::{Deserialize, Serialize};

use crate::traffic::{TimingSetting, TrafficSettings};
use crate::types::{Approach, Direction, Mode, PerDir, Scenario, SignalState, Turn};
use crate::wire::DepartedVehicle;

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
    /// 車流設定、配時設定、模擬感知層斷線、重置各自獨立的全站冷卻。
    #[serde(default)]
    pub traffic_s: u32,
    #[serde(default)]
    pub timing_s: u32,
    #[serde(default)]
    pub outage_s: u32,
    #[serde(default)]
    pub reset_s: u32,
}

/// 一條車道的即時狀態（給儀表板畫車用）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaneView {
    pub approach: Approach,
    /// 車道編號，0 = 最內側（靠分隔島）。
    pub lane: u8,
    /// 這條車道的排隊台數（含等待中的救護車）。
    pub queue: u32,
    /// 隊首起最多 8 台車的轉向（可能比 `queue` 短）。
    pub head: Vec<Turn>,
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
    /// 感知層實際的每來向車道數；還沒收過上報為 0。
    #[serde(default)]
    pub lanes_per_approach: u8,
    /// 每條車道的排隊與前 8 台的轉向，依 北、南、東、西 ×（車道 0…）排列；沒有車道資訊時為空。
    #[serde(default)]
    pub lanes: Vec<LaneView>,
    /// 智慧配時實際吃的「關鍵車道」台數（各軸排最長的那條車道）。
    #[serde(default)]
    pub critical_queues: PerDir<u32>,
    /// 最近一筆上報裡「這一秒駛離」的車；`report_seq` 相同代表是同一筆，不要重複播放。
    #[serde(default)]
    pub departed: Vec<DepartedVehicle>,
    #[serde(default)]
    pub report_seq: u32,
    /// 使用者按下去的車流設定（還沒被感知層套用前，與 `traffic_applied` 可能不同）。
    #[serde(default)]
    pub traffic_desired: TrafficSettings,
    /// 感知層回報的、實際套用中的車流設定；舊版感知層不回報就是 `None`。
    #[serde(default)]
    pub traffic_applied: Option<TrafficSettings>,
    /// 目前生效的配時設定（從下一個時相開始生效）。
    #[serde(default)]
    pub timing: TimingSetting,
    /// 模擬感知層斷線還剩幾秒；0 = 沒有在斷線。
    #[serde(default)]
    pub outage_left_s: u32,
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
    /// 感知層實際使用的車道與轉向設定（來自它的健康回報）；還沒收到為 `None`。
    /// 轉向比例是千分比（200 = 20%）。
    #[serde(default)]
    pub lanes_per_approach: Option<u8>,
    #[serde(default)]
    pub turn_left_pm: Option<u16>,
    #[serde(default)]
    pub turn_right_pm: Option<u16>,
    #[serde(default)]
    pub left_turn_headway_s: Option<u8>,
}

/// 對外部訪客顯示的對端位址（取代真正的區網位址）。
pub const PEER_HIDDEN: &str = "區網裝置";

/// 感知層到 controller 這段連線的實測資訊。全部是實際量到或算到的值，沒有寫死的數字。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransportInfo {
    /// 例如 `CoAP over DTLS 1.3 ＋ CBOR`。
    pub protocol: String,
    /// 握手實際協商出的版本，例如 `DTLS 1.3`。
    pub dtls_version: String,
    /// 對端位址（`ip:port`）。經公開網址（Cloudflare Tunnel）的訪客看到的是 [`PEER_HIDDEN`]，
    /// 不洩漏感知層的區網位址。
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

// ───────────────────────── 對照實驗（階段 3） ─────────────────────────

/// 實驗預設的模擬時長：規格第 9 節「各 10 分鐘模擬時間」。
pub const EXPERIMENT_DEFAULT_DURATION_S: u32 = 600;
/// 實驗預設每隔幾秒排一台救護車（兩模式同一份時刻表，方向南北、東西輪流）。
pub const EXPERIMENT_DEFAULT_AMBULANCE_EVERY_S: u32 = 120;
/// 等待分布直方圖每格的寬度（秒）。
pub const WAIT_HISTOGRAM_BIN_S: u32 = 10;

const fn default_duration_s() -> u32 {
    EXPERIMENT_DEFAULT_DURATION_S
}

const fn default_ambulance_every_s() -> u32 {
    EXPERIMENT_DEFAULT_AMBULANCE_EVERY_S
}

/// `POST /api/experiments/run` 的請求：同一個種子、同一個情境，固定與智慧各跑一次。
///
/// 只接受穩態情境（尖峰不對稱、離峰均衡）；突發壅塞是暫態展示，不做穩態對照（規格第 5 節）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExperimentRequest {
    pub scenario: Scenario,
    pub seed: u64,
    /// 模擬時長（秒），60–3600。
    #[serde(default = "default_duration_s")]
    pub duration_s: u32,
    /// 每隔幾秒排一台救護車；0 表示這次實驗不放救護車。
    #[serde(default = "default_ambulance_every_s")]
    pub ambulance_every_s: u32,
}

/// 等待分布的一格：等待秒數落在 `[from_s, to_s)` 的一般車輛數。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistogramBin {
    pub from_s: u32,
    pub to_s: u32,
    pub count: u64,
}

/// 依轉向分的平均等待（秒，只算已駛離的一般車輛）。該轉向沒有車駛離為 `None`。
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct TurnWaits {
    pub left: Option<f64>,
    pub straight: Option<f64>,
    pub right: Option<f64>,
}

/// 一個配時模式在一次實驗裡的指標。等待時間只算一般車輛，救護車另計。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModeMetrics {
    pub mode: Mode,
    /// 實驗期間到達的一般車輛。
    pub arrived: u64,
    /// 實驗期間駛離的一般車輛（總通過）。
    pub passed: u64,
    /// 實驗結束時還在排隊的一般車輛；它們沒有駛離時間，不算進等待統計，數量照實列出。
    pub unfinished: u64,
    /// 已駛離一般車輛的平均等待（秒）。沒有任何車駛離時為 `None`。
    pub avg_wait_s: Option<f64>,
    pub p50_wait_s: Option<f64>,
    pub p90_wait_s: Option<f64>,
    pub p99_wait_s: Option<f64>,
    pub max_wait_s: Option<u32>,
    /// 等待分布，每格 [`WAIT_HISTOGRAM_BIN_S`] 秒，從 0 開始連續到最大等待所在的那一格。
    pub wait_histogram: Vec<HistogramBin>,
    /// 實驗期間兩向各自的最大排隊數。
    pub max_queue: PerDir<u32>,
    /// 排進來的救護車數與其中已駛離的數量。
    pub ambulances: u32,
    pub ambulances_passed: u32,
    /// 救護車從出現在路口到駛離的平均與最長秒數（只算已駛離的）。
    pub ambulance_avg_s: Option<f64>,
    pub ambulance_max_s: Option<u32>,
    /// 依轉向分的平均等待（左／直／右）。舊紀錄沒有這欄就是全部 `None`。
    #[serde(default)]
    pub avg_wait_by_turn: TurnWaits,
}

/// 一次實驗各步驟實際花的時間（毫秒，實測）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ExperimentTimings {
    /// 兩個模式的批次模擬（虛擬時鐘、不 sleep）。
    pub simulate_ms: f64,
    /// 寫入 SQLite。
    pub store_ms: f64,
    /// DuckDB 載入、算指標、匯出 Parquet 與 CSV。
    pub analyze_ms: f64,
    /// 模擬秒數總和（兩模式）÷ 模擬實際花的秒數，即實測加速倍率。
    pub speedup: f64,
}

/// 一次實驗的摘要（`GET /api/experiments` 的列表項目，也是 `run` 的回應）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExperimentSummary {
    pub id: u64,
    /// 建立時間（Unix 毫秒）。
    pub created_ms: u64,
    pub scenario: Scenario,
    pub seed: u64,
    pub duration_s: u32,
    pub ambulance_every_s: u32,
    pub fixed: ModeMetrics,
    pub smart: ModeMetrics,
    pub timings: ExperimentTimings,
    /// 寫進 SQLite 的列數：每秒時序與逐台紀錄（兩模式合計）。
    pub tick_rows: u64,
    pub vehicle_rows: u64,
    /// 分析用的 DuckDB 版本（`SELECT version()` 的實際值）。
    pub duckdb_version: String,
    /// 這次實驗用的車道與轉向設定；舊紀錄（單隊伍模型）沒有這些欄位，就是 `None`。
    #[serde(default)]
    pub lanes_per_approach: Option<u8>,
    #[serde(default)]
    pub turn_left: Option<f64>,
    #[serde(default)]
    pub turn_right: Option<f64>,
    #[serde(default)]
    pub left_turn_headway_s: Option<u32>,
}

/// `GET /api/experiments` 的回應。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExperimentList {
    /// `run` 端點是否開放（有設定管理 token）。儀表板據此決定要不要顯示執行說明。
    pub run_enabled: bool,
    /// 新的在前。
    pub experiments: Vec<ExperimentSummary>,
}

/// `GET /api/experiments/{id}/export` 的查詢參數。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportFormat {
    Csv,
    Parquet,
}

/// 匯出哪一張表：逐台紀錄或每秒時序。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportTable {
    #[default]
    Vehicles,
    Ticks,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportQuery {
    pub format: ExportFormat,
    #[serde(default)]
    pub table: ExportTable,
}
