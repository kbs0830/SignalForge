//! controller 與儀表板之間的 HTTP／SSE 資料格式（JSON，snake_case）。
//!
//! 模型是中正路交流道：兩個路口（W、E）＋連接段。實驗相關型別為了讀得到舊紀錄（單一路口，#1–#4），
//! 新增欄位一律 `#[serde(default)]`，舊欄位保留。

use serde::{Deserialize, Serialize};

use crate::geo::{Arm, ArmSet, Dest, GeometryView, Junction, Layout, Link, PhaseView, RouteClass};
use crate::traffic::{TimingSetting, TrafficSettings};
use crate::types::{Direction, Mode, Scenario, SignalState};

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
    /// 目前在哪個路口的停止線；`None` 表示在連接段上。
    #[serde(default)]
    pub junction: Option<Junction>,
    /// 還有幾秒到停止線：大於 0 ＝ 接近中（車還在路線起點開過來，這時 `junction` 是它正在接近的路口，
    /// 等燈秒數還沒開始算）；0 ＝ 已在停止線排隊或在連接段上。
    #[serde(default)]
    pub approach_s: u32,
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
    /// 首頁「重置車輛」（公開控制）自己的冷卻。
    #[serde(default)]
    pub reset_vehicles_s: u32,
}

/// 一條車道的即時狀態（給儀表板畫車用）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaneState {
    /// 這條車道的排隊台數（含等待中的救護車）。
    pub queue: u32,
    /// 隊首起最多 8 台車的去向（可能比 `queue` 短）。
    pub head: Vec<Dest>,
}

/// 這一 tick 駛離停止線的一台車（在來向內的位置）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArmDeparture {
    pub lane: u8,
    pub dest: Dest,
}

/// 一個來向的即時狀態。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArmState {
    pub arm: Arm,
    /// 這個來向的總排隊。
    pub queue: u32,
    /// 每條車道，索引＝車道編號（0＝最左）。
    pub lanes: Vec<LaneState>,
    /// 最近一筆上報裡「這一秒駛離」的車；`LiveState::report_seq` 相同代表是同一筆，不要重複播放。
    pub departed: Vec<ArmDeparture>,
}

/// 一個路口的即時狀態。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IntersectionState {
    pub junction: Junction,
    /// 目前配置下的時相清單（key、中文標籤、放行的來向）。
    pub phases: Vec<PhaseView>,
    /// 目前綠燈（或黃燈）所屬的時相索引；全紅與行人時相為 `None`。
    pub phase_index: Option<usize>,
    pub signal: SignalState,
    /// 目前這個狀態的總長度（秒），用來畫倒數進度條；剩餘秒數在 `signal` 裡。
    pub total_s: u8,
    /// 依 [`Arm::ALL`] 順序的四個來向。
    pub arms: [ArmState; 4],
    pub arrived: u64,
    pub passed: u64,
    /// 已駛離車輛在這個路口停止線的等待秒數總和；平均等待 ＝ 這個 ÷ `passed`。
    pub total_wait_s: u64,
    pub max_queue: u32,
    /// 目前放行的來向遮罩（bit＝來向編號）。
    pub release: ArmSet,
    /// 行人觸動剩餘秒數（只有 W 會有）。
    pub ped_hold_s: u8,
    /// 下匝道停等區每車道可停台數（依目前車道配置：現況短、改善後加長）。
    /// **容量目前只用來算下面兩個指標，不影響車怎麼走**（車道佇列沒有長度限制）。
    #[serde(default)]
    pub ramp_capacity_per_lane: u32,
    /// 目前的匝道溢出台數：下匝道各車道排隊超過每車道容量的部分加總；大於 0 ＝ 這一秒回堵到國道。
    #[serde(default)]
    pub ramp_overflow: u32,
    /// 累計「回堵到國道」秒數（溢出台數 > 0 的秒數），從啟動或重置起累計；與 `weaving_conflicts` 同一個基準，
    /// 儀表板再依情境切換另算基準。controller 用每筆上報的各車道排隊自己算。
    #[serde(default)]
    pub ramp_overflow_s: u32,
}

impl IntersectionState {
    /// 這個路口目前的總排隊。
    pub fn queue_len(&self) -> u32 {
        self.arms.iter().map(|a| a.queue).sum()
    }
}

/// 連接段一個方向的即時狀態。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkDirState {
    pub link: Link,
    /// 行駛中的台數。
    pub in_transit: u32,
    /// 占用＝行駛中的車＋下游被供車來向的排隊。
    pub occupancy: u32,
    pub capacity: u32,
    /// 累計滿載秒數（占用 ≥ 容量）。
    pub full_s: u32,
}

/// 兩條連接段。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkState {
    pub eastbound: LinkDirState,
    pub westbound: LinkDirState,
}

impl LinkState {
    pub const fn get(&self, link: Link) -> &LinkDirState {
        match link {
            Link::Eastbound => &self.eastbound,
            Link::Westbound => &self.westbound,
        }
    }
}

/// 交流道的即時狀態。`/api/state` 與 SSE 的 `state` 事件都是這個。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LiveState {
    /// controller 的 tick 計數，每秒加一。
    pub tick: u64,
    /// controller 送出時的時間（Unix 毫秒），用來量推播延遲。
    pub server_ms: u64,
    pub mode: Mode,
    /// controller 號誌目前使用的車道配置。
    pub layout: Layout,
    /// 按鈕選擇的情境；Pi 實際套用的在 `sensor.scenario_applied`。
    pub scenario_desired: Scenario,
    pub sensor: SensorView,
    /// 依 [`Junction::ALL`] 順序：W、E。
    pub intersections: [IntersectionState; 2],
    pub link: LinkState,
    /// 目前這組設定（車道配置＋車流情境）下的累計交織衝突次數（兩個路口加總）：
    /// controller 以「感知層累計值 − 基準」算出，配置或情境一變、或重置時從 0 重新累計，所有觀眾看到的一樣。
    pub weaving_conflicts: u64,
    pub pedestrian_pending: bool,
    pub ambulance: Option<AmbulanceView>,
    /// 最近一台救護車從到達到通過花了幾秒。
    pub last_ambulance_transit_s: Option<u32>,
    pub cooldown: Cooldowns,
    /// 最近一筆上報的序號；相同代表 `departed` 是同一筆，不要重複播放。
    #[serde(default)]
    pub report_seq: u32,
    /// 使用者按下去的車流設定（還沒被感知層套用前，與 `traffic_applied` 可能不同）。
    #[serde(default)]
    pub traffic_desired: TrafficSettings,
    /// 感知層回報的、實際套用中的車流設定；還沒收過上報為 `None`。
    #[serde(default)]
    pub traffic_applied: Option<TrafficSettings>,
    /// 目前生效的配時設定（從下一個時相開始生效）。
    #[serde(default)]
    pub timing: TimingSetting,
    /// 模擬感知層斷線還剩幾秒；0 ＝ 沒有在斷線。
    #[serde(default)]
    pub outage_left_s: u32,
    /// 後台鎖定了公開控制（展示中）：控制端點回 423，前台顯示「展示中，控制已鎖定」。
    #[serde(default)]
    pub controls_locked: bool,
    /// 路口實驗室是否開放（後台可關）；預設開放，舊版沒有這個欄位也當開放。
    #[serde(default = "default_true")]
    pub lab_open: bool,
    /// 目前的倍速（1、2、4、8、16、32）。每一步仍是模擬的 1 秒，只是現實時間每 1000/k 毫秒走一步；
    /// 燈號秒數、排隊、等待時間都是模擬秒，儀表板的動畫與「每秒」字樣要自己乘上這個倍數。
    #[serde(default = "crate::types::default_speed")]
    pub speed: u8,
}

fn default_true() -> bool {
    true
}

impl LiveState {
    pub const fn intersection(&self, junction: Junction) -> &IntersectionState {
        &self.intersections[junction.index()]
    }
}

/// 排隊歷史的一個點（每秒一筆），用來畫折線圖：兩個路口各自的總排隊。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryPoint {
    pub tick: u64,
    pub w: u32,
    pub e: u32,
}

/// `GET /api/state` 的回應：目前狀態＋最近一段排隊歷史。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StateSnapshot {
    pub state: LiveState,
    pub history: Vec<HistoryPoint>,
}

/// `GET /api/geometry` 的回應：幾何快照加上 controller 目前的車道配置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GeometryResponse {
    /// 目前的車道配置（時相清單以 `layouts` 裡同一個配置為準）。
    pub layout: Layout,
    #[serde(flatten)]
    pub geometry: GeometryView,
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
    Layout,
}

/// SSE 的 `event` 事件：一筆給人看的事件紀錄。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveEvent {
    pub id: u64,
    pub server_ms: u64,
    pub kind: EventKind,
    pub text: String,
    /// 事件發生在哪個路口；與路口無關為 `None`。
    #[serde(default)]
    pub junction: Option<Junction>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControllerHealth {
    pub version: String,
    pub uptime_s: u64,
    pub tick: u64,
    pub sse_clients: u32,
    /// 目前的倍速（1、2、4、8、16、32）。
    #[serde(default = "crate::types::default_speed")]
    pub speed: u8,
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
    /// 因協定版本不符被拒絕的封包數。
    #[serde(default)]
    pub reports_version_rejected: u64,
    /// 裝置段連線的實測資訊；感知層還沒連上過就是 `None`。
    #[serde(default)]
    pub transport: Option<TransportInfo>,
    /// 感知層實際使用的車道配置與參數（來自它的健康回報）；還沒收到為 `None`。
    #[serde(default)]
    pub layout: Option<Layout>,
    #[serde(default)]
    pub link_travel_s: Option<u32>,
    #[serde(default)]
    pub link_storage_per_lane: Option<u32>,
    #[serde(default)]
    pub discharge_headway_s: Option<u8>,
    #[serde(default)]
    pub right_merge_headway_before_s: Option<u8>,
    #[serde(default)]
    pub right_merge_headway_after_s: Option<u8>,
    #[serde(default)]
    pub weave_headway_s: Option<u8>,
    #[serde(default)]
    pub ped_hold_s: Option<u8>,
    #[serde(default)]
    pub ramp_storage_per_lane_before: Option<u32>,
    #[serde(default)]
    pub ramp_storage_per_lane_after: Option<u32>,
    #[serde(default)]
    pub ambulance_approach_s: Option<u32>,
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

/// `POST /api/control/speed` 的請求：只收 1、2、4、8、16、32，其餘回 400。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeedRequest {
    pub speed: u8,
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

// ───────────────────────── 對照實驗 ─────────────────────────

/// 實驗預設的模擬時長：規格第 9 節「各 10 分鐘模擬時間」。
pub const EXPERIMENT_DEFAULT_DURATION_S: u32 = 600;
/// 實驗預設每隔幾秒排一台救護車（兩模式同一份時刻表，路線輪流）。
pub const EXPERIMENT_DEFAULT_AMBULANCE_EVERY_S: u32 = 120;
/// 等待分布直方圖每格的寬度（秒）。
pub const WAIT_HISTOGRAM_BIN_S: u32 = 10;

/// 舊紀錄（單一路口）的 `model`。
pub const MODEL_INTERSECTION: &str = "intersection";
/// 新紀錄（交流道）的 `model`。
pub const MODEL_INTERCHANGE: &str = "interchange";

const fn default_duration_s() -> u32 {
    EXPERIMENT_DEFAULT_DURATION_S
}

const fn default_ambulance_every_s() -> u32 {
    EXPERIMENT_DEFAULT_AMBULANCE_EVERY_S
}

const fn default_layout() -> Layout {
    Layout::After
}

fn default_model() -> String {
    MODEL_INTERSECTION.to_owned()
}

/// `POST /api/experiments/run` 的請求：同一個種子、同一個情境、同一種車道配置，固定與智慧各跑一次。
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
    /// 車道配置，預設改善後。
    #[serde(default = "default_layout")]
    pub layout: Layout,
}

/// 等待分布的一格：等待秒數落在 `[from_s, to_s)` 的一般車輛數。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistogramBin {
    pub from_s: u32,
    pub to_s: u32,
    pub count: u64,
}

/// 舊模型（單一路口）每個方向各一份的資料；只用來讀舊紀錄。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LegacyPerDir<T> {
    pub ns: T,
    pub ew: T,
}

/// 每個路口各一份的資料。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PerJunction<T> {
    pub w: T,
    pub e: T,
}

impl<T: Copy> PerJunction<T> {
    pub const fn get(&self, junction: Junction) -> T {
        match junction {
            Junction::W => self.w,
            Junction::E => self.e,
        }
    }
}

/// 每條連接段各一份的資料。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PerLink<T> {
    pub eastbound: T,
    pub westbound: T,
}

impl<T: Copy> PerLink<T> {
    pub const fn get(&self, link: Link) -> T {
        match link {
            Link::Eastbound => self.eastbound,
            Link::Westbound => self.westbound,
        }
    }
}

/// 依轉向分的平均等待；只用來讀舊紀錄（單一路口模型）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct TurnWaits {
    pub left: Option<f64>,
    pub straight: Option<f64>,
    pub right: Option<f64>,
}

/// 依路線類別分的平均等待（只算已駛離的一般車輛；等待是各停止線排隊秒數的總和）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RouteWait {
    pub class: RouteClass,
    /// 中文標籤。
    #[serde(default)]
    pub label: String,
    /// 這個類別已駛離的車輛數。
    pub n: u64,
    /// 沒有車駛離為 `None`。
    pub avg_wait_s: Option<f64>,
}

impl RouteWait {
    pub fn new(class: RouteClass, n: u64, avg_wait_s: Option<f64>) -> Self {
        Self {
            class,
            label: class.label().to_owned(),
            n,
            avg_wait_s,
        }
    }
}

/// 一個配時模式在一次實驗裡的指標。等待時間只算一般車輛，救護車另計。
///
/// 新模型（`model = "interchange"`）的「等待」是**每台車在各停止線排隊秒數的總和**
/// （連接段行駛時間不算）；`avg_wait_s`、`p50_wait_s`…、`wait_histogram` 都用這個定義。
/// 舊紀錄（單一路口）的 `max_queue`、`avg_wait_by_turn` 仍保留，新紀錄這兩欄是預設值。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModeMetrics {
    pub mode: Mode,
    /// 實驗期間到達的一般車輛。
    pub arrived: u64,
    /// 實驗期間離開整個系統的一般車輛（總通過）。
    pub passed: u64,
    /// 實驗結束時還在排隊（或在連接段上）的一般車輛；它們沒有離開時間，不算進等待統計，數量照實列出。
    pub unfinished: u64,
    /// 已離開車輛的平均等待（秒）。沒有任何車離開時為 `None`。
    pub avg_wait_s: Option<f64>,
    pub p50_wait_s: Option<f64>,
    pub p90_wait_s: Option<f64>,
    pub p99_wait_s: Option<f64>,
    pub max_wait_s: Option<u32>,
    /// 等待分布，每格 [`WAIT_HISTOGRAM_BIN_S`] 秒，從 0 開始連續到最大等待所在的那一格。
    pub wait_histogram: Vec<HistogramBin>,
    /// 舊模型：兩向各自的最大排隊數。新紀錄為預設值（全 0），請看 `max_queue_by_junction`。
    #[serde(default)]
    pub max_queue: LegacyPerDir<u32>,
    /// 排進來的救護車數與其中已完成的數量。
    pub ambulances: u32,
    pub ambulances_passed: u32,
    /// 救護車從出現到完成的平均與最長秒數（只算已完成的）。
    pub ambulance_avg_s: Option<f64>,
    pub ambulance_max_s: Option<u32>,
    /// 舊模型：依轉向分的平均等待。新紀錄為預設值（全 `None`）。
    #[serde(default)]
    pub avg_wait_by_turn: TurnWaits,
    /// 每個路口各車道排隊總和的最大值。
    #[serde(default)]
    pub max_queue_by_junction: PerJunction<u32>,
    /// 連接段累計滿載秒數。
    #[serde(default)]
    pub link_full_s: PerLink<u32>,
    /// 交織衝突次數（兩個路口加總）。現況改成平面側車道與下匝道分開放行之後恆為 0，欄位與舊紀錄的值保留。
    #[serde(default)]
    pub weaving_conflicts: u64,
    /// 回堵到國道的秒數（下匝道溢出台數 > 0 的秒數），每個路口各一份。
    /// 舊紀錄沒有這個指標，讀出來是 0（不代表沒有回堵，只是當時沒有量）。
    #[serde(default)]
    pub ramp_overflow_s: PerJunction<u32>,
    /// 下匝道溢出台數（各車道排隊超過每車道停等區容量的部分加總）的最大值，每個路口各一份。舊紀錄為 0。
    #[serde(default)]
    pub max_ramp_overflow: PerJunction<u32>,
    /// 依路線類別的平均等待（只列有定義的 12 類，沒有車的類別 `n = 0`）。
    #[serde(default)]
    pub avg_wait_by_route: Vec<RouteWait>,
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
    /// 模型：舊紀錄（單一路口）是 `"intersection"`，新紀錄是 `"interchange"`。
    #[serde(default = "default_model")]
    pub model: String,
    /// 車道配置；舊紀錄沒有就是 `None`。
    #[serde(default)]
    pub layout: Option<Layout>,
    /// 這次實驗用的車流設定（流量、去向比例、配置）；舊紀錄沒有就是 `None`。
    #[serde(default)]
    pub traffic: Option<TrafficSettings>,
    /// 這次實驗用的配時設定；舊紀錄沒有就是 `None`。
    #[serde(default)]
    pub timing: Option<TimingSetting>,
    #[serde(default)]
    pub link_travel_s: Option<u32>,
    #[serde(default)]
    pub link_storage_per_lane: Option<u32>,
    /// 這次實驗採用的下匝道停等區每車道可停台數（依這次的車道配置）；舊紀錄沒有就是 `None`。
    #[serde(default)]
    pub ramp_storage_per_lane: Option<u32>,
    /// 舊紀錄（單隊伍／單路口模型）才有的車道與轉向設定。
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geo::{Link, lane_count, phases};

    fn arm_state(j: Junction, arm: Arm) -> ArmState {
        let n = lane_count(j, arm);
        ArmState {
            arm,
            queue: n as u32,
            lanes: (0..n)
                .map(|_| LaneState {
                    queue: 1,
                    head: vec![Dest::West],
                })
                .collect(),
            departed: vec![ArmDeparture {
                lane: 0,
                dest: Dest::East,
            }],
        }
    }

    fn intersection(j: Junction) -> IntersectionState {
        IntersectionState {
            junction: j,
            phases: phases(j, Layout::After)
                .iter()
                .map(|p| PhaseView {
                    key: p.key.to_owned(),
                    label: p.label.to_owned(),
                    arms: p.arms.arms(),
                    moves: crate::geo::MoveView::list(p.moves),
                    primary: crate::geo::MoveView::list(p.primary),
                })
                .collect(),
            phase_index: Some(1),
            signal: SignalState::green(1, 20),
            total_s: 30,
            arms: Arm::ALL.map(|a| arm_state(j, a)),
            arrived: 10,
            passed: 8,
            total_wait_s: 100,
            max_queue: 12,
            release: ArmSet::of(Arm::Frontage),
            ped_hold_s: 0,
            ramp_capacity_per_lane: 18,
            ramp_overflow: 0,
            ramp_overflow_s: 0,
        }
    }

    fn live() -> LiveState {
        let dir = |l| LinkDirState {
            link: l,
            in_transit: 3,
            occupancy: 7,
            capacity: l.capacity(18),
            full_s: 0,
        };
        LiveState {
            tick: 5,
            server_ms: 1_765_000_000_000,
            mode: Mode::Smart,
            layout: Layout::After,
            scenario_desired: Scenario::PeakAsymmetric,
            sensor: SensorView {
                online: true,
                last_report_age_ms: Some(120),
                scenario_applied: Some(Scenario::PeakAsymmetric),
                surge_left_s: 0,
            },
            intersections: [intersection(Junction::W), intersection(Junction::E)],
            link: LinkState {
                eastbound: dir(Link::Eastbound),
                westbound: dir(Link::Westbound),
            },
            weaving_conflicts: 0,
            pedestrian_pending: false,
            ambulance: Some(AmbulanceView {
                direction: Direction::EastWest,
                prioritized: true,
                waited_s: 3,
                junction: Some(Junction::W),
                approach_s: 5,
            }),
            last_ambulance_transit_s: Some(21),
            cooldown: Cooldowns::default(),
            report_seq: 5,
            traffic_desired: TrafficSettings::default(),
            traffic_applied: Some(TrafficSettings::default()),
            timing: TimingSetting::default(),
            outage_left_s: 0,
            controls_locked: false,
            lab_open: true,
            speed: 1,
        }
    }

    #[test]
    fn 即時狀態_json_往返() {
        let s = live();
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains(r#""junction":"w""#) && json.contains(r#""arm":"off_ramp""#));
        assert_eq!(serde_json::from_str::<LiveState>(&json).unwrap(), s);
        assert_eq!(s.intersection(Junction::E).junction, Junction::E);
        assert_eq!(s.intersection(Junction::W).queue_len(), 15);
        assert_eq!(s.link.get(Link::Westbound).capacity, 72);

        let snap = StateSnapshot {
            state: s,
            history: vec![HistoryPoint {
                tick: 1,
                w: 4,
                e: 2,
            }],
        };
        let json = serde_json::to_string(&snap).unwrap();
        assert_eq!(serde_json::from_str::<StateSnapshot>(&json).unwrap(), snap);
    }

    #[test]
    fn 事件與健康與請求_json_往返() {
        let ev = LiveEvent {
            id: 1,
            server_ms: 2,
            kind: EventKind::Layout,
            text: "x".into(),
            junction: Some(Junction::E),
        };
        let json = serde_json::to_string(&ev).unwrap();
        assert_eq!(serde_json::from_str::<LiveEvent>(&json).unwrap(), ev);
        // 舊事件沒有 junction 欄位
        let old: LiveEvent =
            serde_json::from_str(r#"{"id":1,"server_ms":2,"kind":"phase","text":"t"}"#).unwrap();
        assert_eq!(old.junction, None);

        let req: AmbulanceRequest = serde_json::from_str(r#"{"direction":"north_south"}"#).unwrap();
        assert_eq!(req.direction, Direction::NorthSouth);
        let req: AmbulanceRequest = serde_json::from_str(r#"{"direction":"east_west"}"#).unwrap();
        assert_eq!(req.direction, Direction::EastWest);

        let geo = GeometryResponse {
            layout: Layout::Before,
            geometry: GeometryView::build(8, 18),
        };
        let json = serde_json::to_string(&geo).unwrap();
        assert!(json.contains(r#""layout":"before""#) && json.contains(r#""junctions""#));
        assert_eq!(
            serde_json::from_str::<GeometryResponse>(&json).unwrap(),
            geo
        );

        let h = Health {
            server_ms: 1,
            controller: ControllerHealth {
                version: "x".into(),
                uptime_s: 1,
                tick: 1,
                sse_clients: 0,
                speed: 1,
            },
            sensor: SensorHealth {
                online: true,
                last_report_age_ms: None,
                link: "coap+dtls1.3".into(),
                version: None,
                uptime_s: None,
                reports_received: 1,
                reports_stale: 0,
                reports_version_rejected: 2,
                transport: None,
                layout: Some(Layout::After),
                link_travel_s: Some(8),
                link_storage_per_lane: Some(18),
                discharge_headway_s: Some(2),
                right_merge_headway_before_s: Some(3),
                right_merge_headway_after_s: Some(2),
                weave_headway_s: Some(4),
                ped_hold_s: Some(12),
                ramp_storage_per_lane_before: Some(9),
                ramp_storage_per_lane_after: Some(18),
                ambulance_approach_s: Some(8),
            },
        };
        let json = serde_json::to_string(&h).unwrap();
        assert_eq!(serde_json::from_str::<Health>(&json).unwrap(), h);
    }

    fn metrics(mode: Mode) -> ModeMetrics {
        ModeMetrics {
            mode,
            arrived: 100,
            passed: 90,
            unfinished: 10,
            avg_wait_s: Some(41.5),
            p50_wait_s: Some(30.0),
            p90_wait_s: Some(80.0),
            p99_wait_s: Some(120.0),
            max_wait_s: Some(140),
            wait_histogram: vec![HistogramBin {
                from_s: 0,
                to_s: 10,
                count: 5,
            }],
            max_queue: LegacyPerDir::default(),
            ambulances: 5,
            ambulances_passed: 5,
            ambulance_avg_s: Some(12.0),
            ambulance_max_s: Some(20),
            avg_wait_by_turn: TurnWaits::default(),
            max_queue_by_junction: PerJunction { w: 30, e: 12 },
            link_full_s: PerLink {
                eastbound: 14,
                westbound: 0,
            },
            weaving_conflicts: 3,
            ramp_overflow_s: PerJunction { w: 12, e: 0 },
            max_ramp_overflow: PerJunction { w: 5, e: 0 },
            avg_wait_by_route: RouteClass::ALL
                .into_iter()
                .map(|c| RouteWait::new(c, 4, Some(20.0)))
                .collect(),
        }
    }

    #[test]
    fn 實驗型別_json_往返() {
        let req = ExperimentRequest {
            scenario: Scenario::PeakAsymmetric,
            seed: 7,
            duration_s: 600,
            ambulance_every_s: 120,
            layout: Layout::Before,
        };
        let json = serde_json::to_string(&req).unwrap();
        assert_eq!(
            serde_json::from_str::<ExperimentRequest>(&json).unwrap(),
            req
        );
        // 只給必要欄位：時長、救護車間隔、配置都用預設
        let min: ExperimentRequest =
            serde_json::from_str(r#"{"scenario":"off_peak_balanced","seed":1}"#).unwrap();
        assert_eq!(min.layout, Layout::After);
        assert_eq!(min.duration_s, EXPERIMENT_DEFAULT_DURATION_S);

        let summary = ExperimentSummary {
            id: 5,
            created_ms: 1,
            scenario: Scenario::PeakAsymmetric,
            seed: 7,
            duration_s: 600,
            ambulance_every_s: 120,
            fixed: metrics(Mode::Fixed),
            smart: metrics(Mode::Smart),
            timings: ExperimentTimings {
                simulate_ms: 1.0,
                store_ms: 1.0,
                analyze_ms: 1.0,
                speedup: 100.0,
            },
            tick_rows: 1200,
            vehicle_rows: 500,
            duckdb_version: "v1".into(),
            model: MODEL_INTERCHANGE.into(),
            layout: Some(Layout::Before),
            traffic: Some(TrafficSettings::default()),
            timing: Some(TimingSetting::default()),
            link_travel_s: Some(8),
            link_storage_per_lane: Some(18),
            ramp_storage_per_lane: Some(9),
            lanes_per_approach: None,
            turn_left: None,
            turn_right: None,
            left_turn_headway_s: None,
        };
        let json = serde_json::to_string(&summary).unwrap();
        assert!(json.contains(r#""model":"interchange""#));
        assert!(json.contains(r#""class":"w_off_ramp_right""#));
        assert_eq!(
            serde_json::from_str::<ExperimentSummary>(&json).unwrap(),
            summary
        );
    }

    /// 舊紀錄 #1–#4（單一路口模型）的 JSON：沒有 model、layout、交流道指標，且有 `max_queue: {ns, ew}`。
    #[test]
    fn 舊格式實驗紀錄可讀() {
        let mode = |name: &str| {
            format!(
                r#"{{"mode":"{name}","arrived":370,"passed":360,"unfinished":10,
                "avg_wait_s":12.5,"p50_wait_s":9.0,"p90_wait_s":30.0,"p99_wait_s":44.0,"max_wait_s":51,
                "wait_histogram":[{{"from_s":0,"to_s":10,"count":200}},{{"from_s":10,"to_s":20,"count":90}}],
                "max_queue":{{"ns":17,"ew":9}},
                "ambulances":5,"ambulances_passed":5,"ambulance_avg_s":8.4,"ambulance_max_s":15,
                "avg_wait_by_turn":{{"left":20.0,"straight":11.0,"right":null}}}}"#
            )
        };
        let json = format!(
            r#"{{"id":3,"created_ms":1765000000000,"scenario":"peak_asymmetric","seed":42,
            "duration_s":600,"ambulance_every_s":120,
            "fixed":{},"smart":{},
            "timings":{{"simulate_ms":10.0,"store_ms":5.0,"analyze_ms":20.0,"speedup":120.0}},
            "tick_rows":1200,"vehicle_rows":720,"duckdb_version":"v1.4.0",
            "lanes_per_approach":2,"turn_left":0.2,"turn_right":0.15,"left_turn_headway_s":4}}"#,
            mode("fixed"),
            mode("smart")
        );
        let s: ExperimentSummary = serde_json::from_str(&json).unwrap();
        assert_eq!(s.model, MODEL_INTERSECTION, "舊紀錄預設 intersection");
        assert_eq!(s.layout, None);
        assert_eq!(s.traffic, None);
        assert_eq!(s.lanes_per_approach, Some(2));
        assert_eq!(s.fixed.max_queue, LegacyPerDir { ns: 17, ew: 9 });
        assert_eq!(s.fixed.avg_wait_by_turn.left, Some(20.0));
        assert_eq!(s.smart.avg_wait_s, Some(12.5));
        // 新欄位都是預設值
        assert_eq!(s.fixed.max_queue_by_junction, PerJunction::default());
        assert_eq!(s.fixed.link_full_s, PerLink::default());
        assert_eq!(s.fixed.weaving_conflicts, 0);
        assert!(s.fixed.avg_wait_by_route.is_empty());

        // 更舊的紀錄連 avg_wait_by_turn 與 max_queue 都沒有
        let mut v: serde_json::Value = serde_json::from_str(&mode("fixed")).unwrap();
        v.as_object_mut().unwrap().remove("max_queue");
        v.as_object_mut().unwrap().remove("avg_wait_by_turn");
        let m: ModeMetrics = serde_json::from_value(v).unwrap();
        assert_eq!(m.max_queue, LegacyPerDir::default());
        assert_eq!(m.avg_wait_by_turn, TurnWaits::default());
    }

    #[test]
    fn 歷史點與冷卻預設值() {
        let c: Cooldowns = serde_json::from_str(r#"{"ambulance_s":1,"scenario_s":2}"#).unwrap();
        assert_eq!((c.traffic_s, c.reset_s), (0, 0));
        let p: HistoryPoint = serde_json::from_str(r#"{"tick":1,"w":2,"e":3}"#).unwrap();
        assert_eq!((p.w, p.e), (2, 3));
    }
}
