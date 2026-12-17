//! 引擎：唯一擁有兩台號誌狀態機（W、E 兩個路口）的 Tokio task。
//!
//! 無鎖設計：HTTP、感知層都只透過 channel 送訊息進來，狀態由 watch／broadcast 推出去。
//! 每秒 tick 一次；控制指令與感知上報在兩次 tick 之間即時處理。
//!
//! 每秒的流程：最新一筆 `QueueReport` ＋ 連接段占用 → [`crate::coord::observe`] 算出兩個路口各自的觀測
//! → 兩台 [`Machine`] 各 tick 一次 → 下一筆上報的回應（`ReportAck`）帶回兩個路口的燈號。
//! 感知離線（超過 5 秒沒上報）時兩台都改用固定秒數，不用觀測。

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use signalforge_link::pacer::Pacer;
use signalforge_shared::api::{
    AmbulanceView, ArmDeparture, ArmState, ControllerHealth, Cooldowns, EventKind, Health,
    HistoryPoint, IntersectionState, LaneState, LinkDirState, LinkState, LiveEvent, LiveState,
    SensorHealth, SensorView, StateSnapshot, TransportInfo,
};
use signalforge_shared::geo::{self, Arm, Junction, Layout, Link, PhaseView};
use signalforge_shared::pi::PiHealth;
use signalforge_shared::traffic::{TimingSetting, TrafficSettings};
use signalforge_shared::types::{LEGACY_MAX_SPEED, MAX_SPEED, SPEEDS, speed_period};
use signalforge_shared::wire::{
    CommandKind, DownCommand, EventReport, HealthReport, PROTO_VER, QueueReport, ReportAck,
    SensorEvent,
};
use signalforge_shared::{Direction, JunctionSignal, Mode, Scenario, SignalState};
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio::time::Instant;

use crate::config::Config;
use crate::coord::{self, CoordParams};
use crate::machine::{AmbulanceDecision, Effect, Machine, Obs, PedestrianDecision, TimingConfig};
use crate::telemetry::instruments;

/// 超過這麼久沒收到上報就判定感知離線（規格第 5 節）。
const SENSOR_OFFLINE_AFTER: Duration = Duration::from_secs(5);
/// 救護車事件最久掛多久；超過代表通過訊號遺失，清掉避免橫幅卡住。
const AMBULANCE_STALE_AFTER: Duration = Duration::from_secs(180);
const HEALTH_EVERY_TICKS: u64 = 5;
/// OpenTelemetry `signalforge.queue.length` 的 `approach` 屬性值，依 [`Junction::index`] 與 [`Arm::ALL`] 的順序。
const QUEUE_APPROACH: [[&str; 4]; 2] = [
    ["w.eb", "w.wb", "w.frontage", "w.off_ramp"],
    ["e.eb", "e.wb", "e.frontage", "e.off_ramp"],
];

/// 引擎的 tick 節拍：每 1000/k 毫秒一步（每一步是模擬的 1 秒）。
/// 用 [`Pacer`]：晚到的步補跑、不丟步。Windows 的計時器解析度約 15 毫秒，tokio 的 `Interval`
/// 不論 `Delay` 還是 `Skip` 都會在 16×／32× 掉步（`Skip` 把晚 5 毫秒以上的 tick 當成錯過）。
fn tick_pacer(speed: u8) -> Pacer {
    Pacer::new(speed_period(speed))
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 來自儀表板的控制指令。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    SetMode(Mode),
    SetScenario(Scenario),
    Ambulance(Direction),
    Pedestrian,
    Reset,
    /// 只清車輛與累計統計（排隊、模擬時間、平均等待、交織衝突、救護車事件），模式、情境、車道配置、
    /// 車流與配時設定、倍速都保留。公開控制，有自己獨立的冷卻。
    ResetVehicles,
    /// 一整組車流設定（下行到感知層；其中的車道配置也會讓 controller 重建兩台號誌狀態機）。
    SetTraffic(TrafficSettings),
    /// 配時設定（只在 controller 的號誌狀態機生效，從下一個時相開始）。
    SetTiming(TimingSetting),
    /// 模擬感知層斷線：一段時間內丟掉感知層送來的所有 datagram。
    SensorOutage,
    /// 鎖定或解鎖公開的控制端點（只有後台身分能送；鎖定時公開端點回 423）。
    SetLocked(bool),
    /// 開放或關閉路口實驗室頁面（只有後台身分能送；預設開放）。
    SetLabOpen(bool),
    /// 倍速（1、2、4、8、16、32）：引擎的 tick 與感知層的節拍都改成每 1000/k 毫秒一步，每一步仍是模擬的 1 秒。
    SetSpeed(u8),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlError {
    /// 全站冷卻中。
    Cooldown { retry_after_s: u32 },
    /// 已有救護車事件進行中。
    AmbulanceBusy,
    /// 參數不合法；訊息直接給人看。
    Invalid(String),
    /// 感知層是舊版（協定版本不符），不認得新的下行指令，所以不送。
    SensorOutdated,
    /// 後台鎖定了公開控制（展示中）。
    Locked,
}

enum Msg {
    /// 第二個欄位 `admin`：來自後台（已驗過身分）。後台操作不受冷卻限制、不受控制鎖影響。
    Control(Control, bool, oneshot::Sender<Result<String, ControlError>>),
    Snapshot(oneshot::Sender<StateSnapshot>),
    /// 第二個欄位是收到上報時的 tracing span（`coap.on_queue`），引擎處理時掛在它底下，trace 才串得起來。
    Report(Box<QueueReport>, tracing::Span, oneshot::Sender<ReportAck>),
    AdminStats(oneshot::Sender<Box<EngineStats>>),
    SensorEvent(EventReport),
    SensorHealth(HealthReport),
    Handshake(Handshake),
    WireSample(WireSample),
    VersionRejected,
}

/// 一次 DTLS 握手完成（雙向驗證都通過）的結果，由 CoAP 層訂閱連線事件後送進來。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Handshake {
    pub peer: SocketAddr,
    /// 對端憑證的 SHA-256 指紋（十六進位）。
    pub peer_sha256: String,
    /// 協商出的版本文字，例如 `DTLS 1.3`。
    pub dtls_version: String,
}

/// 最近一筆排隊上報與其回應在線上的實際位元組數。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WireSample {
    pub report_cbor_bytes: u32,
    /// 同一筆上報若用 JSON 編碼的長度（實算，只拿來比較）。
    pub report_json_bytes: u32,
    pub ack_cbor_bytes: u32,
}

/// controller 自己設定的車道配置與模擬參數（批次實驗與幾何用）；即時模式以感知層回報的為準，不一致時記警告。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ExpectedSim {
    layout: Layout,
    link_travel_s: u32,
    link_storage_per_lane: u32,
    discharge_headway_s: u32,
    right_merge_headway_before_s: u32,
    right_merge_headway_after_s: u32,
    weave_headway_s: u32,
    ped_hold_s: u8,
    ramp_storage_per_lane_before: u32,
    ramp_storage_per_lane_after: u32,
    ambulance_approach_s: u32,
}

impl ExpectedSim {
    fn from_config(cfg: &Config) -> Self {
        Self {
            layout: cfg.sim.layout,
            link_travel_s: cfg.sim.link_travel_s,
            link_storage_per_lane: cfg.sim.link_storage_per_lane,
            discharge_headway_s: cfg.sim.discharge_headway_s,
            right_merge_headway_before_s: cfg.sim.right_merge_headway_before_s,
            right_merge_headway_after_s: cfg.sim.right_merge_headway_after_s,
            weave_headway_s: cfg.sim.weave_headway_s,
            ped_hold_s: cfg.sim.ped_hold_s,
            ramp_storage_per_lane_before: cfg.sim.ramp_storage_per_lane_before,
            ramp_storage_per_lane_after: cfg.sim.ramp_storage_per_lane_after,
            ambulance_approach_s: cfg.sim.ambulance_approach_s,
        }
    }

    fn of_health(h: &HealthReport) -> Self {
        Self {
            layout: h.layout,
            link_travel_s: u32::from(h.link_travel_s),
            link_storage_per_lane: u32::from(h.link_storage_per_lane),
            discharge_headway_s: u32::from(h.discharge_headway_s),
            right_merge_headway_before_s: u32::from(h.right_merge_headway_before_s),
            right_merge_headway_after_s: u32::from(h.right_merge_headway_after_s),
            weave_headway_s: u32::from(h.weave_headway_s),
            ped_hold_s: h.ped_hold_s,
            ramp_storage_per_lane_before: u32::from(h.ramp_storage_per_lane_before),
            ramp_storage_per_lane_after: u32::from(h.ramp_storage_per_lane_after),
            ambulance_approach_s: u32::from(h.ambulance_approach_s),
        }
    }

    /// 一行描述，警告訊息用。
    fn describe(&self) -> String {
        format!(
            "{}、連接段行駛 {} 秒／每車道 {} 台、放行間隔 {}／{}／{} 秒、交織 {} 秒、行人停止 {} 秒、\
             下匝道停等區每車道 {}／{} 台、救護車接近 {} 秒",
            self.layout.label(),
            self.link_travel_s,
            self.link_storage_per_lane,
            self.discharge_headway_s,
            self.right_merge_headway_before_s,
            self.right_merge_headway_after_s,
            self.weave_headway_s,
            self.ped_hold_s,
            self.ramp_storage_per_lane_before,
            self.ramp_storage_per_lane_after,
            self.ambulance_approach_s,
        )
    }

    /// 感知層回報的設定與自己的不同時，回傳要記的警告；一致回 `None`。
    fn mismatch(&self, h: &HealthReport) -> Option<String> {
        let actual = Self::of_health(h);
        (actual != *self).then(|| {
            format!(
                "感知層的設定（{}）與 controller 的 [sim] 設定（{}）不同；\
                 即時模式以感知層為準，對照實驗仍用 controller 的設定",
                actual.describe(),
                self.describe()
            )
        })
    }
}

/// 裝置段連線的實測狀態：只由引擎的單一 task 擁有。
struct TransportState {
    handshake: Handshake,
    handshakes: u32,
    sample: WireSample,
}

/// 給 HTTP 與感知層用的把手，可以任意 clone。
#[derive(Clone)]
pub struct EngineHandle {
    tx: mpsc::Sender<Msg>,
    state: watch::Receiver<Arc<LiveState>>,
    health: watch::Receiver<Arc<Health>>,
    events: broadcast::Sender<Arc<LiveEvent>>,
    sse_clients: Arc<AtomicU32>,
}

impl EngineHandle {
    /// 公開控制端點用：受冷卻與控制鎖限制。
    pub async fn control(&self, c: Control) -> Option<Result<String, ControlError>> {
        self.send_control(c, false).await
    }

    /// 後台用（呼叫端已驗過身分）：不受冷卻與控制鎖限制。
    pub async fn control_admin(&self, c: Control) -> Option<Result<String, ControlError>> {
        self.send_control(c, true).await
    }

    async fn send_control(&self, c: Control, admin: bool) -> Option<Result<String, ControlError>> {
        let (tx, rx) = oneshot::channel();
        self.tx.send(Msg::Control(c, admin, tx)).await.ok()?;
        rx.await.ok()
    }

    /// 後台總覽用的引擎內部數值（Pi 數值、連線統計、控制鎖等）。
    pub async fn admin_stats(&self) -> Option<Box<EngineStats>> {
        let (tx, rx) = oneshot::channel();
        self.tx.send(Msg::AdminStats(tx)).await.ok()?;
        rx.await.ok()
    }

    pub async fn snapshot(&self) -> Option<StateSnapshot> {
        let (tx, rx) = oneshot::channel();
        self.tx.send(Msg::Snapshot(tx)).await.ok()?;
        rx.await.ok()
    }

    /// 感知層上報；回傳要帶回給 Pi 的回應（兩個路口的燈號與指令）。
    pub async fn report(&self, report: QueueReport) -> Option<ReportAck> {
        let (tx, rx) = oneshot::channel();
        // 帶著目前的 span 過去：引擎在另一個 task 處理，不帶的話 trace 會斷在這裡
        self.tx
            .send(Msg::Report(Box::new(report), tracing::Span::current(), tx))
            .await
            .ok()?;
        rx.await.ok()
    }

    pub async fn sensor_event(&self, event: EventReport) {
        let _ = self.tx.send(Msg::SensorEvent(event)).await;
    }

    pub async fn sensor_health(&self, health: HealthReport) {
        let _ = self.tx.send(Msg::SensorHealth(health)).await;
    }

    /// 感知層完成一次 DTLS 握手（首次連上或重連）。
    pub async fn handshake(&self, handshake: Handshake) {
        let _ = self.tx.send(Msg::Handshake(handshake)).await;
    }

    /// 記下最近一筆排隊上報與回應的實際位元組數（顯示在健康狀態的 `transport`）。
    pub async fn wire_sample(&self, sample: WireSample) {
        let _ = self.tx.send(Msg::WireSample(sample)).await;
    }

    /// 收到協定版本不符、已被丟棄的封包：計數，並讓引擎知道感知層是舊版（之後的下行設定回 409）。
    pub async fn version_rejected(&self) {
        let _ = self.tx.send(Msg::VersionRejected).await;
    }

    pub fn watch_state(&self) -> watch::Receiver<Arc<LiveState>> {
        self.state.clone()
    }

    pub fn watch_health(&self) -> watch::Receiver<Arc<Health>> {
        self.health.clone()
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<Arc<LiveEvent>> {
        self.events.subscribe()
    }

    /// SSE 連線計數：回傳的 guard 被丟掉時自動減一（OpenTelemetry 的訂閱數也是成對加減）。
    pub fn sse_guard(&self) -> SseGuard {
        self.sse_clients.fetch_add(1, Ordering::Relaxed);
        instruments().sse_subscribed();
        SseGuard(self.sse_clients.clone())
    }

    /// 目前的 SSE 連線數。
    pub fn sse_clients(&self) -> u32 {
        self.sse_clients.load(Ordering::Relaxed)
    }
}

pub struct SseGuard(Arc<AtomicU32>);

impl Drop for SseGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
        instruments().sse_unsubscribed();
    }
}

/// 後台總覽要的引擎內部數值（只給後台，不出現在公開 API）。
#[derive(Debug, Clone, Serialize)]
pub struct EngineStats {
    /// 公開控制是否被後台鎖定。
    pub controls_locked: bool,
    /// 路口實驗室是否開放（後台可關）。
    pub lab_open: bool,
    pub speed: u8,
    pub mode: Mode,
    pub layout: Layout,
    pub scenario_desired: Scenario,
    pub scenario_applied: Option<Scenario>,
    pub timing: TimingSetting,
    pub traffic_desired: TrafficSettings,
    pub tick: u64,
    pub uptime_s: u64,
    pub sensor_online: bool,
    pub last_report_age_ms: Option<u64>,
    pub reports_received: u64,
    pub reports_stale: u64,
    pub reports_version_rejected: u64,
    /// 下行指令還沒被感知層確認套用的筆數。
    pub pending_commands: usize,
    pub sensor_version: Option<String>,
    pub sensor_uptime_s: Option<u64>,
    /// DTLS 握手累計次數、協商版本與最近一次的 CBOR 位元組數、往返時間。
    pub handshakes: u32,
    pub dtls_version: Option<String>,
    pub report_cbor_bytes: u32,
    pub report_json_bytes: u32,
    pub ack_cbor_bytes: u32,
    pub rtt_us: Option<u32>,
    /// 最近一次收到的 Pi 主機數值，以及它多舊（毫秒，以 controller 收到的時間算）。
    pub pi: Option<PiHealth>,
    pub pi_age_ms: Option<u64>,
    pub cooldown: Cooldowns,
    pub outage_left_s: u32,
    pub ambulance_active: bool,
    /// 匝道回堵：目前設定累計秒數（兩個路口加總）與現在溢出台數；與首頁同一個來源（`LiveState`）。
    pub ramp_overflow_s: u32,
    pub ramp_overflow_now: u32,
}

struct ActiveAmbulance {
    direction: Direction,
    prioritized: bool,
    since: Instant,
    waited_s: u32,
    /// 各路口停止線前已累計的等燈秒數（東行路線要過兩個路口，通過時間是兩個路口等燈的合計）。
    waited_at_lights_s: u32,
}

pub struct Engine {
    rx: mpsc::Receiver<Msg>,
    state_tx: watch::Sender<Arc<LiveState>>,
    health_tx: watch::Sender<Arc<Health>>,
    events_tx: broadcast::Sender<Arc<LiveEvent>>,
    sse_clients: Arc<AtomicU32>,

    cooldown: Duration,
    history_len: usize,
    link: String,
    boot_id: u32,
    started: Instant,
    expected_sim: ExpectedSim,
    expected_default: ExpectedSim,

    /// 依 [`Junction::index`]：W、E。
    machines: [Machine; 2],
    /// controller 號誌目前使用的車道配置（切換時重建兩台狀態機）。
    layout: Layout,
    mode: Mode,
    /// 目前生效的配時參數（含儀表板調過的綠燈秒數與相位差）與設定檔的預設。
    machine_cfg: TimingConfig,
    machine_cfg_default: TimingConfig,
    /// 固定配時的相位差或綠燈秒數改了：W 下一次回到時相 0 綠燈起點時，把 E 對齊。
    align_e_pending: bool,
    /// 救護車進連接段後，還要幾秒對 E 發優先請求。
    e_ambulance_in: Option<u32>,
    link_travel_cfg: u32,
    link_storage_cfg: u32,
    /// 下匝道停等區每車道可停台數（現況、改善後）與救護車接近秒數的設定檔值；感知層回報了就以它為準。
    ramp_storage_cfg: [u32; 2],
    ambulance_approach_cfg: u32,
    /// 各路口累計「回堵到國道」秒數（下匝道溢出台數 > 0 的秒數）：由 controller 用上報的各車道排隊自己算，
    /// 每筆新的上報算一秒；感知層重啟、模擬重置（模擬時間倒退）或 controller 重置時歸零，
    /// 與交織衝突（感知層累計值）同一個基準：從啟動或重置起累計，儀表板再依情境切換另算基準。
    ramp_overflow_s: [u32; 2],
    /// 最近一次計入 `ramp_overflow_s` 的模擬時間；`None` ＝ 還沒計過（重置後）。
    ramp_last_sim_s: Option<u32>,
    tick: u64,
    scenario_desired: Scenario,

    // 即時可調的設定
    traffic_desired: TrafficSettings,
    traffic_default: TrafficSettings,
    /// 使用者操作過車流設定（感知層重啟時要補送）；沒操作過就採用感知層自己的設定。
    traffic_touched: bool,
    timing: TimingSetting,
    timing_default: TimingSetting,
    traffic_cooldown: Duration,
    timing_cooldown: Duration,
    outage_cooldown: Duration,
    outage_len: Duration,
    outage_until: Option<Instant>,
    /// DTLS 入口閘門；`None`（單元測試）時只記狀態。
    inbound_gate: Option<Arc<AtomicBool>>,
    /// 後台鎖定公開控制（展示中）。重啟後預設解鎖。
    controls_locked: bool,
    /// 路口實驗室是否開放。重啟後預設開放。
    lab_open: bool,
    /// 交織衝突的基準：對外的數字是「感知層累計值 − 基準」，道路配置或車流情境一變（或重置）就重新起算。
    /// 基準放在 controller，所有觀眾看到的數字一樣。
    conflict_base: u64,
    /// 已發出、還在等感知層套用的「重新起算」指令編號：套用後（上報的 `applied_command_id` 追上）
    /// 才把基準定在新模擬的累計值，否則切換瞬間還在跑舊設定的幾筆上報會被算進新設定。
    conflict_rebase_cmd: Option<u32>,
    /// 倍速（1、2、4、8、16、32）。每一步（引擎 tick、感知層一筆上報）仍是模擬的 1 秒；
    /// 引擎 tick 的間隔是 1000/speed 毫秒，每筆回應都帶它，感知層重連後自然對齊。
    /// 冷卻、離線判定（5 秒）、救護車逾時、模擬斷線這些都以現實時間計，不受它影響。
    speed: u8,
    /// 目前處理的控制指令來自後台：略過冷卻與控制鎖（只在 `on_control` 執行期間為 `true`）。
    admin_call: bool,

    // 感知層
    last_report: Option<(Instant, QueueReport)>,
    sensor_boot: Option<u32>,
    last_seq: u32,
    reports_received: u64,
    reports_stale: u64,
    reports_version_rejected: u64,
    /// 最近一次因協定版本不符丟棄封包的時間；比最近一筆合法上報還新就代表感知層是舊版。
    last_version_reject: Option<Instant>,
    sensor_health: Option<HealthReport>,
    /// 最近一次收到的 Pi 主機數值與收到的時間（只給後台）。
    pi: Option<(Instant, PiHealth)>,
    transport: Option<TransportState>,
    was_online: bool,

    // 下行指令：Pi 確認套用之前，每筆回應都重送
    next_command_id: u32,
    pending: Vec<DownCommand>,

    ambulance: Option<ActiveAmbulance>,
    last_ambulance_transit_s: Option<u32>,
    last_ambulance_at: Option<Instant>,
    last_scenario_at: Option<Instant>,
    last_reset_at: Option<Instant>,
    last_reset_vehicles_at: Option<Instant>,
    last_traffic_at: Option<Instant>,
    last_timing_at: Option<Instant>,
    last_outage_at: Option<Instant>,

    history: VecDeque<HistoryPoint>,
    next_event_id: u64,
}

fn new_machines(layout: Layout, cfg: &TimingConfig, mode: Mode) -> [Machine; 2] {
    Junction::ALL.map(|j| Machine::new(j, layout, cfg.clone(), mode))
}

fn phase_views(junction: Junction, layout: Layout) -> Vec<PhaseView> {
    geo::phases(junction, layout)
        .iter()
        .map(|p| PhaseView {
            key: p.key.to_owned(),
            label: p.label.to_owned(),
            arms: p.arms.arms(),
            moves: geo::MoveView::list(p.moves),
            primary: geo::MoveView::list(p.primary),
        })
        .collect()
}

impl Engine {
    /// `link` 是感知層接進來的方式（例如 `CoAP over DTLS 1.3 ＋ CBOR`），顯示在健康狀態上。
    pub fn new(cfg: &Config, link: impl Into<String>) -> (Self, EngineHandle) {
        let (tx, rx) = mpsc::channel(256);
        let (events_tx, _) = broadcast::channel(64);
        let sse_clients = Arc::new(AtomicU32::new(0));
        let machine_cfg = cfg.machine_timing();
        let layout = cfg.sim.layout;
        let machines = new_machines(layout, &machine_cfg, cfg.sim.mode);
        let traffic_default = TrafficSettings::from_sim(&cfg.sim.sim_config());
        let timing_default = TimingSetting {
            fixed_green_s: cfg.timing.fixed_green_s,
            smart_max_green_s: cfg.timing.smart_max_green_s,
            fixed_offset_s: cfg.timing.fixed_offset_s,
        };
        let cooldown = Duration::from_secs(u64::from(cfg.limits.cooldown_s));

        let mut engine = Self {
            rx,
            // 先放暫時的 channel，下面用真正的初始狀態重建
            state_tx: watch::channel(Arc::new(placeholder_state(layout))).0,
            health_tx: watch::channel(Arc::new(placeholder_health())).0,
            events_tx: events_tx.clone(),
            sse_clients: sse_clients.clone(),
            cooldown,
            history_len: cfg.limits.history_len.max(1),
            link: link.into(),
            boot_id: (now_ms() / 1000) as u32,
            started: Instant::now(),
            expected_sim: ExpectedSim::from_config(cfg),
            expected_default: ExpectedSim::from_config(cfg),
            machines,
            layout,
            mode: cfg.sim.mode,
            machine_cfg: machine_cfg.clone(),
            machine_cfg_default: machine_cfg,
            align_e_pending: false,
            e_ambulance_in: None,
            link_travel_cfg: cfg.sim.link_travel_s,
            link_storage_cfg: cfg.sim.link_storage_per_lane,
            ramp_storage_cfg: [
                cfg.sim.ramp_storage_per_lane_before,
                cfg.sim.ramp_storage_per_lane_after,
            ],
            ambulance_approach_cfg: cfg.sim.ambulance_approach_s,
            ramp_overflow_s: [0; 2],
            ramp_last_sim_s: None,
            tick: 0,
            scenario_desired: cfg.sim.scenario,
            traffic_desired: traffic_default,
            traffic_default,
            traffic_touched: false,
            timing: timing_default,
            timing_default,
            traffic_cooldown: cooldown,
            timing_cooldown: cooldown,
            outage_cooldown: Duration::from_secs(u64::from(cfg.limits.outage_cooldown_s)),
            outage_len: Duration::from_secs(u64::from(cfg.limits.outage_s)),
            outage_until: None,
            inbound_gate: None,
            controls_locked: false,
            lab_open: true,
            conflict_base: 0,
            conflict_rebase_cmd: None,
            speed: 1,
            admin_call: false,
            pi: None,
            last_report: None,
            sensor_boot: None,
            last_seq: 0,
            reports_received: 0,
            reports_stale: 0,
            reports_version_rejected: 0,
            last_version_reject: None,
            sensor_health: None,
            transport: None,
            was_online: false,
            next_command_id: 1,
            pending: Vec::new(),
            ambulance: None,
            last_ambulance_transit_s: None,
            last_ambulance_at: None,
            last_scenario_at: None,
            last_reset_at: None,
            last_reset_vehicles_at: None,
            last_traffic_at: None,
            last_timing_at: None,
            last_outage_at: None,
            history: VecDeque::new(),
            next_event_id: 1,
        };
        let (state_tx, state) = watch::channel(Arc::new(engine.build_state()));
        let (health_tx, health) = watch::channel(Arc::new(engine.build_health()));
        engine.state_tx = state_tx;
        engine.health_tx = health_tx;

        let handle = EngineHandle {
            tx,
            state,
            health,
            events: events_tx,
            sse_clients,
        };
        (engine, handle)
    }

    /// 接上 DTLS server 的入口閘門：模擬斷線期間設成 `true`，datagram 在進 DTLS 之前就被丟掉。
    #[must_use]
    pub fn with_inbound_gate(mut self, gate: Arc<AtomicBool>) -> Self {
        self.inbound_gate = Some(gate);
        self
    }

    pub async fn run(mut self) {
        let mut running_speed = self.speed;
        let mut pacer = tick_pacer(running_speed);
        loop {
            // biased：同一個時刻到期的 tick 一律先於訊息處理，順序固定（測試與可重現性都靠這個）
            tokio::select! {
                biased;
                () = tokio::time::sleep_until(pacer.next_at()) => {
                    for _ in 0..pacer.due(Instant::now()) {
                        let started = std::time::Instant::now();
                        self.on_tick();
                        instruments().record_tick(started.elapsed());
                    }
                }
                msg = self.rx.recv() => match msg {
                    Some(msg) => self.on_msg(msg),
                    None => break,
                },
            }
            // 倍速改了（或 reset 回 1×）：換一個新節拍，從現在起算一個新的間隔
            if self.speed != running_speed {
                running_speed = self.speed;
                pacer = tick_pacer(running_speed);
            }
        }
    }

    /// 重建兩台號誌狀態機（回到初始狀態）；換車道配置、重置時用。
    fn rebuild_machines(&mut self) {
        self.machines = new_machines(self.layout, &self.machine_cfg, self.mode);
        self.align_e_pending = false;
        self.e_ambulance_in = None;
    }

    /// 切換車道配置：時相表不同，兩台狀態機重建。
    fn set_layout(&mut self, layout: Layout) {
        if layout == self.layout {
            return;
        }
        self.layout = layout;
        self.rebuild_machines();
        let text = format!(
            "車道配置切換為{}：號誌改為 {} 個時相，兩個路口回到初始狀態",
            layout.label(),
            geo::phases(Junction::W, layout).len()
        );
        self.emit(EventKind::Layout, &text);
    }

    fn coord_params(&self) -> CoordParams {
        CoordParams {
            layout: self.layout,
            link_capacity: self.link_capacity(),
            priority_ratio: self.machine_cfg.link_priority_ratio,
            ramp_storage_per_lane: self.ramp_storage_per_lane(),
            ramp_priority_ratio: self.machine_cfg.ramp_priority_ratio,
        }
    }

    /// 目前車道配置下，下匝道停等區每車道可停台數：感知層回報的優先，沒有就用設定檔。
    fn ramp_storage_per_lane(&self) -> u32 {
        match (&self.sensor_health, self.layout) {
            (Some(h), Layout::Before) => u32::from(h.ramp_storage_per_lane_before),
            (Some(h), Layout::After) => u32::from(h.ramp_storage_per_lane_after),
            (None, Layout::Before) => self.ramp_storage_cfg[0],
            (None, Layout::After) => self.ramp_storage_cfg[1],
        }
    }

    /// 救護車從路線起點開到停止線的秒數：感知層回報的優先，沒有就用設定檔。
    fn ambulance_approach_s(&self) -> u32 {
        self.sensor_health
            .as_ref()
            .map_or(self.ambulance_approach_cfg, |h| {
                u32::from(h.ambulance_approach_s)
            })
    }

    /// 某路口目前的下匝道溢出台數：最近一筆上報的下匝道各車道排隊，超出每車道停等區容量的部分加總。
    fn ramp_overflow_now(&self, junction: Junction) -> u32 {
        self.last_report.as_ref().map_or(0, |(_, r)| {
            signalforge_shared::sim::overflow_of(
                &r.arm_lane_queues(junction, Arm::OffRamp),
                self.ramp_storage_per_lane(),
            )
        })
    }

    /// 收到一筆新的上報：每個路口溢出台數 > 0 就多算一秒「回堵到國道」。
    /// 模擬時間沒有前進（重送）不重複算；倒退代表模擬重置過，歸零重算。
    fn count_ramp_overflow(&mut self, report: &QueueReport) {
        if self.conflict_rebase_cmd.is_some() {
            // 重新起算的指令還沒被感知層套用：這幾筆還是舊設定下的模擬，不計入新設定的累計
            self.ramp_last_sim_s = None;
            return;
        }
        if self
            .ramp_last_sim_s
            .is_some_and(|last| report.sim_time_s < last)
        {
            self.ramp_overflow_s = [0; 2];
            self.ramp_last_sim_s = None;
        }
        if self
            .ramp_last_sim_s
            .is_some_and(|last| report.sim_time_s == last)
        {
            return;
        }
        self.ramp_last_sim_s = Some(report.sim_time_s);
        let cap = self.ramp_storage_per_lane();
        for j in Junction::ALL {
            let overflow =
                signalforge_shared::sim::overflow_of(&report.arm_lane_queues(j, Arm::OffRamp), cap);
            if overflow > 0 {
                self.ramp_overflow_s[j.index()] += 1;
            }
        }
    }

    /// 兩條連接段各自的容量（依 `Link::index`）：感知層回報的每車道儲車量優先，沒有就用設定檔；
    /// 再乘上該方向的車道數（東行 3、西行 4）。
    fn link_capacity(&self) -> [u32; 2] {
        let per_lane = self
            .sensor_health
            .as_ref()
            .map_or(self.link_storage_cfg, |h| {
                u32::from(h.link_storage_per_lane)
            });
        Link::ALL.map(|l| l.capacity(per_lane))
    }

    fn link_travel_s(&self) -> u32 {
        self.sensor_health
            .as_ref()
            .map_or(self.link_travel_cfg, |h| u32::from(h.link_travel_s))
    }

    fn on_tick(&mut self) {
        if self.outage_until.is_some_and(|t| Instant::now() >= t) {
            self.end_outage();
        }
        let online = self.sensor_online();
        if online != self.was_online {
            self.was_online = online;
            let text = if online {
                "感知層已連線"
            } else {
                "感知離線：超過 5 秒沒有收到上報，號誌改用固定秒數運轉"
            };
            self.emit(EventKind::Sensor, text);
            // 上線與離線的轉換馬上反映到 /api/health，不必等下一次定期發布
            self.publish_health();
        }

        // 救護車進連接段後，在它到達前讓 E 路口的 P0 轉綠
        if let Some(left) = self.e_ambulance_in {
            if left <= 1 {
                self.e_ambulance_in = None;
                self.request_ambulance_at_e();
            } else {
                self.e_ambulance_in = Some(left - 1);
            }
        }

        // 兩個路口的觀測由同一個函式算（批次實驗也用它）
        let obs: Option<[Obs; 2]> = if online {
            self.last_report
                .as_ref()
                .map(|(_, r)| coord::observe(r, &self.coord_params()))
        } else {
            None
        };
        let mut w_started_main = false;
        for j in Junction::ALL {
            let decided = std::time::Instant::now();
            let fx = self.machines[j.index()].tick(obs.as_ref().map(|o| &o[j.index()]));
            self.trace_decisions(j, &fx, decided.elapsed());
            if j == Junction::W {
                w_started_main = fx
                    .iter()
                    .any(|e| matches!(e, Effect::Entered(SignalState::Green { phase: 0, .. })));
            }
            self.apply_effects(j, &fx);
        }
        if w_started_main && self.align_e_pending && self.mode == Mode::Fixed {
            self.align_e_pending = false;
            if self.machines[Junction::E.index()].align_fixed_offset() {
                let text = format!(
                    "固定配時：東側路口對齊相位差 {} 秒",
                    self.machine_cfg.fixed_offset_s
                );
                self.emit_at(EventKind::Phase, &text, Some(Junction::E));
            }
        }
        self.tick += 1;

        if self
            .ambulance
            .as_ref()
            .is_some_and(|a| a.since.elapsed() > AMBULANCE_STALE_AFTER)
        {
            self.ambulance = None;
            self.e_ambulance_in = None;
            self.emit(EventKind::Ambulance, "救護車事件逾時，已清除");
        }

        if let Some((_, r)) = &self.last_report {
            self.history.push_back(HistoryPoint {
                tick: self.tick,
                w: r.queue_len(Junction::W),
                e: r.queue_len(Junction::E),
            });
            while self.history.len() > self.history_len {
                self.history.pop_front();
            }
        }

        self.publish();
        // 健康狀態每 5 個「現實秒」發布一次：倍速下每個 tick 不到一秒，所以間隔的 tick 數乘上倍速
        if self
            .tick
            .is_multiple_of(HEALTH_EVERY_TICKS * u64::from(self.speed))
        {
            self.publish_health();
        }
    }

    /// 每個時相切換或智慧配時決策（提前切換、提早結束、跳過、連接段優先…）各記一個 `engine.decision` span：
    /// 屬性有路口、決策種類、模式與狀態機這一次 tick 的運算微秒數。沒有決策的 tick 不產生 span。
    fn trace_decisions(&self, junction: Junction, fx: &[Effect], elapsed: Duration) {
        let tick_us = u64::try_from(elapsed.as_micros()).unwrap_or(u64::MAX);
        for effect in fx {
            let kind = match effect {
                Effect::Entered(_) => "phase_entered",
                Effect::EarlySwitch { .. } => "early_switch",
                Effect::EarlyEnd { .. } => "early_end",
                Effect::Skipped { .. } => "skipped",
                Effect::LinkPriority { .. } => "link_priority",
                Effect::RampPriority { .. } => "ramp_priority",
                Effect::RampSwitch { .. } => "ramp_switch",
                Effect::AmbulanceEnded { .. } => "ambulance_ended",
                Effect::Compensated { .. } => "compensated",
            };
            // 決策本身在狀態機裡已經算完，這個 span 標記「決策發生的那一刻」；耗時放在 tick_us 屬性
            let _decision = tracing::info_span!(
                "engine.decision",
                junction = junction.label(),
                kind,
                mode = ?self.mode,
                tick_us
            )
            .entered();
        }
    }

    fn on_msg(&mut self, msg: Msg) {
        match msg {
            Msg::Control(c, admin, reply) => {
                self.admin_call = admin;
                let result = self.on_control(c);
                self.admin_call = false;
                self.publish();
                let _ = reply.send(result);
            }
            Msg::AdminStats(reply) => {
                let _ = reply.send(Box::new(self.engine_stats()));
            }
            Msg::Snapshot(reply) => {
                let _ = reply.send(StateSnapshot {
                    state: self.build_state(),
                    history: self.history.iter().copied().collect(),
                });
            }
            Msg::Report(report, parent, reply) => {
                // 掛在 coap.on_queue（它已接到 Pi 的 sensor.report）底下，同一條 trace
                let span = tracing::info_span!(parent: &parent, "engine.report", seq = report.seq);
                let ack = span.in_scope(|| self.on_report(*report));
                let _ = reply.send(ack);
            }
            Msg::SensorEvent(e) => {
                self.on_sensor_event(e.event);
                self.publish();
            }
            Msg::SensorHealth(h) => self.on_sensor_health(h),
            Msg::Handshake(h) => self.on_handshake(h),
            Msg::WireSample(sample) => self.on_wire_sample(sample),
            Msg::VersionRejected => {
                self.reports_version_rejected += 1;
                self.last_version_reject = Some(Instant::now());
                self.publish_health();
            }
        }
    }

    fn on_sensor_health(&mut self, h: HealthReport) {
        // 同一組不一致的設定只警告一次（健康回報每 10 秒一筆），設定改了才再警告
        if let Some(warning) = self.expected_sim.mismatch(&h) {
            let seen_before = self
                .sensor_health
                .as_ref()
                .is_some_and(|prev| ExpectedSim::of_health(prev) == ExpectedSim::of_health(&h));
            if !seen_before {
                tracing::warn!("{warning}");
            }
        }
        // Pi 數值只留在引擎裡給後台用，不進 Health（公開）
        self.pi = h.pi.clone().map(|p| (Instant::now(), p));
        self.sensor_health = Some(h);
        // 換上了比較舊的感知層（例如退版）：目前的倍速它跟不上，降到它能跑的最高倍速
        let cap = self.sensor_max_speed();
        if self.speed > cap {
            self.speed = cap;
            let text = format!("感知層最高只支援 {cap}×，倍速降為 {cap}×");
            self.emit(EventKind::System, &text);
            self.publish();
        }
        self.publish_health();
    }

    /// 感知層認得的最高倍速：健康回報有 `max_speed` 用它；是舊版（沒有這個欄位）就是 8；
    /// 還沒收到任何健康回報就不設限（不知道，也沒有感知層可以對不上）。
    fn sensor_max_speed(&self) -> u8 {
        self.sensor_health.as_ref().map_or(MAX_SPEED, |h| {
            h.max_speed.unwrap_or(LEGACY_MAX_SPEED).min(MAX_SPEED)
        })
    }

    fn on_handshake(&mut self, handshake: Handshake) {
        let handshakes = self.transport.as_ref().map_or(0, |t| t.handshakes) + 1;
        // 新連線的位元組數要等它的第一筆上報，先沿用上一次的（離線時也保留最後一筆資訊）
        let sample = self
            .transport
            .as_ref()
            .map(|t| t.sample)
            .unwrap_or_default();
        self.transport = Some(TransportState {
            handshake,
            handshakes,
            sample,
        });
        self.publish_health();
    }

    fn on_wire_sample(&mut self, sample: WireSample) {
        let Some(t) = &mut self.transport else {
            return;
        };
        let first = t.sample == WireSample::default();
        t.sample = sample;
        if first {
            self.publish_health();
        }
    }

    fn on_control(&mut self, c: Control) -> Result<String, ControlError> {
        if self.controls_locked && !self.admin_call {
            return Err(ControlError::Locked);
        }
        match c {
            Control::SetLocked(locked) => {
                if !self.admin_call {
                    return Err(ControlError::Invalid("只有後台能鎖定控制".to_owned()));
                }
                self.controls_locked = locked;
                let text = if locked {
                    "展示中：公開的控制已鎖定"
                } else {
                    "公開的控制已解鎖"
                };
                self.emit(EventKind::System, text);
                Ok(text.to_owned())
            }
            Control::SetLabOpen(open) => {
                if !self.admin_call {
                    return Err(ControlError::Invalid("只有後台能開關路口實驗室".to_owned()));
                }
                self.lab_open = open;
                let text = if open {
                    "路口實驗室已開放"
                } else {
                    "路口實驗室已關閉"
                };
                self.emit(EventKind::System, text);
                Ok(text.to_owned())
            }
            Control::SetMode(mode) => {
                let was = self.mode;
                self.mode = mode;
                for m in &mut self.machines {
                    m.set_mode(mode);
                }
                if mode == Mode::Fixed && was != Mode::Fixed {
                    // 從智慧回到固定：E 在 W 下一次回到時相 0 綠燈起點時對齊相位差
                    self.align_e_pending = true;
                }
                let text = format!("切換為{}", mode.label());
                self.emit(EventKind::Mode, &text);
                Ok(text)
            }
            Control::SetScenario(scenario) => {
                self.check_cooldown(self.last_scenario_at)?;
                self.last_scenario_at = Some(Instant::now());
                let changed = scenario != self.scenario_desired;
                self.scenario_desired = scenario;
                self.push_command(CommandKind::SetScenario(scenario));
                if changed {
                    self.rebase_conflicts();
                }
                let text = format!("情境切換為{}（等感知層套用）", scenario.label());
                self.emit(EventKind::Scenario, &text);
                Ok(text)
            }
            Control::Ambulance(direction) => {
                if self.ambulance.is_some() {
                    return Err(ControlError::AmbulanceBusy);
                }
                self.check_cooldown(self.last_ambulance_at)?;
                self.last_ambulance_at = Some(Instant::now());
                // 車由感知層的模擬核心產生：排進起點車道隊首，通過時逐路口回報
                self.push_command(CommandKind::SpawnAmbulance(direction));
                Ok(self.start_ambulance(direction))
            }
            Control::Pedestrian => Ok(self.press_pedestrian("行人按鈕")),
            Control::Reset => {
                // 重置本身也受全站冷卻，且不清掉救護車與情境的冷卻時間戳，
                // 否則公開展示時可以先 reset 再繞過冷卻，或連續 reset 一直清空模擬
                self.check_cooldown(self.last_reset_at)?;
                self.last_reset_at = Some(Instant::now());
                let text = self.reset_sim(false);
                Ok(text)
            }
            Control::ResetVehicles => {
                // 公開控制：自己一組 20 秒（現實秒）冷卻，與其他控制的冷卻互不影響
                self.check_cooldown(self.last_reset_vehicles_at)?;
                self.last_reset_vehicles_at = Some(Instant::now());
                let text = self.reset_sim(true);
                Ok(text)
            }
            Control::SetSpeed(speed) => {
                if !SPEEDS.contains(&speed) {
                    return Err(ControlError::Invalid(format!(
                        "倍速只能是 1、2、4、8、16、32，收到 {speed}"
                    )));
                }
                // 舊版感知層不認得 16×／32×，會悄悄當成 1×，兩邊的模擬時間就對不上：不讓切過去
                let cap = self.sensor_max_speed();
                if speed > cap {
                    return Err(ControlError::Invalid(format!(
                        "感知層版本太舊，最高只支援 {cap}×；請先更新樹莓派上的模擬器"
                    )));
                }
                // 沒有冷卻，與切換智慧／固定配時一樣：只受公開端點的每 IP 限流與後台鎖定；
                // 值要等下一筆上報的回應才會傳到感知層
                let text = format!("倍速切換為 {speed}×");
                if speed != self.speed {
                    self.speed = speed;
                    self.emit(EventKind::System, &text);
                    self.publish();
                    self.publish_health();
                }
                Ok(text)
            }
            Control::SetTraffic(t) => {
                t.validate().map_err(ControlError::Invalid)?;
                if !self.sensor_supports_traffic() {
                    return Err(ControlError::SensorOutdated);
                }
                self.check_cooldown_for(self.last_traffic_at, self.traffic_cooldown)?;
                self.last_traffic_at = Some(Instant::now());
                let layout_changed = t.layout != self.traffic_desired.layout;
                self.traffic_desired = t;
                self.traffic_touched = true;
                // 使用者要的設定就是新的期望值，不要因此誤報「與 controller 設定不同」
                self.expected_sim.layout = t.layout;
                self.set_layout(t.layout);
                self.push_command(CommandKind::SetTraffic(t));
                if layout_changed {
                    self.rebase_conflicts();
                }
                let text = format!("車流設定：{}", t.describe());
                self.emit(EventKind::Scenario, &text);
                Ok(text)
            }
            Control::SetTiming(t) => {
                t.validate(self.machine_cfg.min_green_s)
                    .map_err(ControlError::Invalid)?;
                self.check_cooldown_for(self.last_timing_at, self.timing_cooldown)?;
                self.last_timing_at = Some(Instant::now());
                let schedule_changed = t.fixed_green_s != self.timing.fixed_green_s
                    || t.fixed_offset_s != self.timing.fixed_offset_s;
                self.timing = t;
                self.machine_cfg.fixed_green_s = t.fixed_green_s;
                self.machine_cfg.smart_max_green_s = t.smart_max_green_s;
                self.machine_cfg.fixed_offset_s = t.fixed_offset_s;
                for m in &mut self.machines {
                    m.set_timing(t.fixed_green_s, t.smart_max_green_s, t.fixed_offset_s);
                }
                if schedule_changed {
                    self.align_e_pending = true;
                }
                let text = format!("配時設定：{}（從下一個時相開始）", t.describe());
                self.emit(EventKind::Mode, &text);
                Ok(text)
            }
            Control::SensorOutage => {
                if let Some(left) = self.outage_left_s().filter(|&n| n > 0) {
                    return Err(ControlError::Cooldown {
                        retry_after_s: left,
                    });
                }
                self.check_cooldown_for(self.last_outage_at, self.outage_cooldown)?;
                self.last_outage_at = Some(Instant::now());
                self.outage_until = Some(Instant::now() + self.outage_len);
                if let Some(gate) = &self.inbound_gate {
                    gate.store(true, Ordering::Relaxed);
                }
                let secs = self.outage_len.as_secs();
                let text = format!("模擬斷線開始：{secs} 秒內丟掉感知層的所有封包");
                self.emit(EventKind::Sensor, &text);
                Ok(text)
            }
        }
    }

    /// 重置模擬。後台的完整重置（`keep_settings = false`）與首頁的「重置車輛」（`true`）共用：
    /// 兩者都清掉車輛與排隊、號誌回初始狀態、模擬從種子重新開始、累計統計與救護車事件歸零；
    /// 差別是完整重置還把車流（含車道配置）、配時設定與倍速恢復預設，「重置車輛」全部保留
    /// （模式、情境、車道配置、車流與配時設定、倍速都不動）。
    fn reset_sim(&mut self, keep_settings: bool) -> String {
        if !keep_settings {
            // 車流（含車道配置）與配時設定也恢復成設定檔的預設值
            // （先改設定再重建狀態機，初始綠燈才用預設秒數與預設的時相表）
            self.timing = self.timing_default;
            self.machine_cfg = self.machine_cfg_default.clone();
            self.layout = self.traffic_default.layout;
        }
        self.rebuild_machines();
        if !keep_settings {
            // 「重置車輛」不清下行佇列：還沒被感知層套用的情境、車流指令要留著，Reset 排在它們後面依序套用
            self.pending.clear();
        }
        self.push_command(CommandKind::Reset);
        if !keep_settings {
            self.traffic_desired = self.traffic_default;
            self.traffic_touched = false;
            self.expected_sim = self.expected_default;
            if self.sensor_supports_traffic() {
                self.push_command(CommandKind::SetTraffic(self.traffic_default));
            }
        }
        self.rebase_conflicts();
        self.ambulance = None;
        self.last_ambulance_transit_s = None;
        self.history.clear();
        if keep_settings {
            let text = "路口已重置：車輛清空，設定不變";
            self.emit(EventKind::System, text);
            return text.to_owned();
        }
        // 倍速也回到 1×（引擎的節拍在 run 迴圈裡跟著換，感知層從下一筆回應對齊）
        if self.speed != 1 {
            self.speed = 1;
            self.publish_health();
        }
        let text = "已重置：號誌回到初始狀態，模擬從種子重新開始，車流、車道配置與配時設定恢復預設";
        self.emit(EventKind::System, text);
        text.to_owned()
    }

    /// 交織衝突重新起算：基準先定在目前的累計值（顯示立刻歸零），等剛發出的指令被感知層套用後
    /// 再定在新模擬的累計值。呼叫前要先把會改變設定的指令 push 進去（取最後一筆的編號）。
    fn rebase_conflicts(&mut self) {
        self.conflict_base = self
            .last_report
            .as_ref()
            .map_or(0, |(_, r)| r.weaving_conflicts);
        self.conflict_rebase_cmd = self.next_command_id.checked_sub(1).filter(|&id| id > 0);
        // 匝道回堵秒數用同一套基準：現在歸零，指令套用前（還在跑舊設定）的上報不計入，見 `count_ramp_overflow`
        self.ramp_overflow_s = [0; 2];
        self.ramp_last_sim_s = None;
    }

    /// 對外的交織衝突次數：感知層累計值減去基準（道路配置、車流情境變更或重置之後的累計）。
    fn weaving_conflicts_shown(&self) -> u64 {
        if self.conflict_rebase_cmd.is_some() {
            // 重新起算的指令還沒被感知層套用：舊設定下的新增次數不算進來，先顯示 0
            return 0;
        }
        self.last_report.as_ref().map_or(0, |(_, r)| {
            r.weaving_conflicts.saturating_sub(self.conflict_base)
        })
    }

    /// 行人按鈕（儀表板或感知層隨機事件）：只有 W 路口處理。
    fn press_pedestrian(&mut self, who: &str) -> String {
        let hold_s = self.machine_cfg.ped_hold_s;
        let text = match self.machines[Junction::W.index()].request_pedestrian() {
            PedestrianDecision::Queued => {
                format!("{who}：已排入，下一次時相切換後插入行人時相（西側路口全紅）")
            }
            PedestrianDecision::HoldStarted => {
                format!("{who}：西側路口的兩條右轉動線立刻停止 {hold_s} 秒，其他動線照常")
            }
            PedestrianDecision::AlreadyActive => {
                format!("{who}：已受理（正在排隊、通行或停止中），不重複")
            }
        };
        self.emit_at(EventKind::Pedestrian, &text, Some(Junction::W));
        text
    }

    /// 模擬斷線還剩幾秒（無條件進位）；沒有在斷線為 `None`。
    fn outage_left_s(&self) -> Option<u32> {
        let until = self.outage_until?;
        let left = until.saturating_duration_since(Instant::now());
        Some(left.as_secs_f64().ceil() as u32)
    }

    fn end_outage(&mut self) {
        self.outage_until = None;
        if let Some(gate) = &self.inbound_gate {
            gate.store(false, Ordering::Relaxed);
        }
        self.emit(EventKind::Sensor, "模擬斷線結束：恢復接收感知層封包");
    }

    /// 感知層是否認得車流設定指令：最近一次丟棄版本不符的封包比最近一筆合法上報還新，就是舊版。
    fn sensor_supports_traffic(&self) -> bool {
        match (self.last_version_reject, &self.last_report) {
            (None, _) => true,
            (Some(_), None) => false,
            (Some(rejected), Some((accepted, _))) => *accepted >= rejected,
        }
    }

    fn check_cooldown(&self, last: Option<Instant>) -> Result<(), ControlError> {
        self.check_cooldown_for(last, self.cooldown)
    }

    fn check_cooldown_for(
        &self,
        last: Option<Instant>,
        cooldown: Duration,
    ) -> Result<(), ControlError> {
        // 後台身分已驗過，不受冷卻限制（後台自己有防連點）
        if self.admin_call {
            return Ok(());
        }
        match Self::cooldown_left_for(last, cooldown) {
            0 => Ok(()),
            retry_after_s => Err(ControlError::Cooldown { retry_after_s }),
        }
    }

    fn cooldown_left(&self, last: Option<Instant>) -> u32 {
        Self::cooldown_left_for(last, self.cooldown)
    }

    fn cooldown_left_for(last: Option<Instant>, cooldown: Duration) -> u32 {
        last.map(|t| cooldown.saturating_sub(t.elapsed()))
            .map(|left| left.as_secs_f64().ceil() as u32)
            .unwrap_or(0)
    }

    /// 救護車路線的起點時相（W 路口）：依救護車實際要走的動線找（南向下匝道直行 ＝ 下匝道所在的時相；中正一路東行直行 ＝ `main`）。
    fn ambulance_phase_w(&self, direction: Direction) -> usize {
        coord::ambulance_phase_w(self.layout, direction)
    }

    /// 救護車出現（儀表板按鈕或感知層隨機事件）：W 路口依模式決定要不要讓路。
    /// 東行路線在車進連接段後，才對 E 路口發請求（見 [`Self::on_sensor_event`]）。
    fn start_ambulance(&mut self, direction: Direction) -> String {
        let phase = self.ambulance_phase_w(direction);
        let (decision, fx) = self.machines[Junction::W.index()].request_ambulance(phase);
        self.apply_effects(Junction::W, &fx);
        let prioritized = decision != AmbulanceDecision::NotPrioritized;
        self.ambulance = Some(ActiveAmbulance {
            direction,
            prioritized,
            since: Instant::now(),
            waited_s: 0,
            waited_at_lights_s: 0,
        });
        let label = self.phase_label(Junction::W, phase);
        // 救護車從路線起點開過來，約 approach 秒後才到西側停止線；優先請求從出現這一刻就發出。
        // 等燈秒數（waited_s）從到達停止線才起算，不含這段接近的時間。
        let approach = self.ambulance_approach_s();
        let coming = if approach > 0 {
            format!("，約 {approach} 秒後到西側停止線")
        } else {
            String::new()
        };
        let text = match decision {
            AmbulanceDecision::Extended => format!(
                "救護車優先（{}）{coming}：西側路口「{label}」已是綠燈，延長放行",
                direction.label()
            ),
            AmbulanceDecision::Preempting => format!(
                "救護車優先（{}）{coming}：西側路口黃燈與全紅過渡後給「{label}」綠燈",
                direction.label()
            ),
            AmbulanceDecision::NotPrioritized => format!(
                "救護車出現（{}）{coming}：固定配時不提供優先，等候綠燈",
                direction.label()
            ),
        };
        self.emit_at(EventKind::Ambulance, &text, Some(Junction::W));
        text
    }

    /// 救護車進連接段後，對 E 路口的直行時相（`main`）發同樣的優先請求，讓它到時已是綠燈。
    fn request_ambulance_at_e(&mut self) {
        let phase = coord::ambulance_phase_e(self.layout);
        let (decision, fx) = self.machines[Junction::E.index()].request_ambulance(phase);
        self.apply_effects(Junction::E, &fx);
        let text = match decision {
            AmbulanceDecision::Extended => "救護車優先：東側路口已是綠燈，延長放行",
            AmbulanceDecision::Preempting => "救護車優先：東側路口黃燈與全紅過渡後給綠燈",
            AmbulanceDecision::NotPrioritized => return,
        };
        self.emit_at(EventKind::Ambulance, text, Some(Junction::E));
    }

    fn on_sensor_event(&mut self, event: SensorEvent) {
        match event {
            SensorEvent::PedestrianButton => {
                self.press_pedestrian("行人按鈕（感知層）");
            }
            SensorEvent::AmbulanceApproaching { direction } => {
                if self.ambulance.is_none() {
                    self.start_ambulance(direction);
                }
            }
            SensorEvent::AmbulancePassed {
                direction,
                junction,
                waited_s,
                is_final,
            } => {
                let fx = self.machines[junction.index()].ambulance_passed();
                self.apply_effects(junction, &fx);
                // 感知層回報的 waited_s 是在這個路口停止線前等的秒數；整趟的等燈時間是各路口加總
                let total = self.ambulance.as_mut().map_or(waited_s, |a| {
                    a.waited_at_lights_s += waited_s;
                    a.waited_at_lights_s
                });
                if is_final {
                    self.e_ambulance_in = None;
                    self.ambulance = None;
                    self.last_ambulance_transit_s = Some(total);
                    self.emit_at(
                        EventKind::Ambulance,
                        &format!(
                            "救護車已通過{}（{}），全程等燈 {total} 秒",
                            junction.label(),
                            direction.label()
                        ),
                        Some(junction),
                    );
                } else {
                    let prioritized = self.ambulance.as_ref().is_some_and(|a| a.prioritized);
                    if prioritized && junction == Junction::W && direction == Direction::EastWest {
                        // 車駛進連接段：提前 4 秒讓下游路口轉綠
                        let delay = coord::ambulance_e_delay_s(self.link_travel_s());
                        if delay == 0 {
                            self.request_ambulance_at_e();
                        } else {
                            self.e_ambulance_in = Some(delay);
                        }
                    }
                    self.emit_at(
                        EventKind::Ambulance,
                        &format!("救護車已通過{}，駛進連接段", junction.label()),
                        Some(junction),
                    );
                }
            }
        }
    }

    fn on_report(&mut self, report: QueueReport) -> ReportAck {
        if self.sensor_boot != Some(report.boot_id) {
            // 感知層（重新）啟動：序號重新算，舊指令作廢，補送目前想要的情境
            self.sensor_boot = Some(report.boot_id);
            self.last_seq = 0;
            self.ramp_overflow_s = [0; 2];
            self.ramp_last_sim_s = None;
            self.pending.clear();
            // 感知層重啟：它的累計從 0 重算
            self.conflict_base = 0;
            self.conflict_rebase_cmd = None;
            if report.scenario_applied != self.scenario_desired {
                self.push_command(CommandKind::SetScenario(self.scenario_desired));
            }
            let applied = report.traffic_applied;
            if self.traffic_touched {
                // 使用者調過的車流設定：感知層重啟後補送
                if applied != self.traffic_desired {
                    self.push_command(CommandKind::SetTraffic(self.traffic_desired));
                }
            } else {
                // 沒調過：以感知層自己的設定為準（車道配置不同就跟著它重建號誌）
                self.traffic_desired = applied;
                self.set_layout(applied.layout);
            }
        }

        if report.seq <= self.last_seq {
            // UDP 不保證順序：遲到的舊封包不能讓排隊數字倒退
            self.reports_stale += 1;
        } else {
            self.last_seq = report.seq;
            self.reports_received += 1;
            if report.controller_boot_id == self.boot_id {
                let applied = report.applied_command_id;
                self.pending.retain(|c| c.id > applied);
                if self.conflict_rebase_cmd.is_some_and(|id| applied >= id) {
                    // 重新起算的指令已套用：基準定在新模擬目前的累計值
                    self.conflict_base = report.weaving_conflicts;
                    self.conflict_rebase_cmd = None;
                }
            }
            if let (Some(active), Some(waiting)) = (&mut self.ambulance, &report.ambulance) {
                active.waited_s = waiting.waited_s;
            }
            for j in Junction::ALL {
                for (i, arm) in Arm::ALL.into_iter().enumerate() {
                    instruments().set_queue_length(
                        QUEUE_APPROACH[j.index()][i],
                        u64::from(report.arm_queue(j, arm)),
                    );
                }
            }
            self.count_ramp_overflow(&report);
            self.last_report = Some((Instant::now(), report.clone()));
        }

        ReportAck {
            controller_boot_id: self.boot_id,
            ack_seq: report.seq,
            server_ms: now_ms(),
            signals: self.signals(),
            commands: self.pending.clone(),
            speed: self.speed,
            proto_ver: PROTO_VER,
        }
    }

    /// 兩個路口目前的燈號（下行給感知層）；`release` 由時相表算好，行人停止秒數只有 W 有。
    fn signals(&self) -> [JunctionSignal; 2] {
        Junction::ALL.map(|j| {
            let m = &self.machines[j.index()];
            JunctionSignal::new(j, self.layout, m.state(), m.ped_hold_left_s())
        })
    }

    fn push_command(&mut self, kind: CommandKind) {
        // 同一種設定類指令只留最新的一筆
        if matches!(kind, CommandKind::SetScenario(_)) {
            self.pending
                .retain(|c| !matches!(c.kind, CommandKind::SetScenario(_)));
        }
        if matches!(kind, CommandKind::SetTraffic(_)) {
            self.pending
                .retain(|c| !matches!(c.kind, CommandKind::SetTraffic(_)));
        }
        self.pending.push(DownCommand {
            id: self.next_command_id,
            kind,
        });
        self.next_command_id += 1;
    }

    fn sensor_online(&self) -> bool {
        self.last_report
            .as_ref()
            .is_some_and(|(at, _)| at.elapsed() <= SENSOR_OFFLINE_AFTER)
    }

    fn phase_label(&self, junction: Junction, phase: usize) -> &'static str {
        geo::phases(junction, self.layout)
            .get(phase)
            .map_or("（未知時相）", |p| p.label)
    }

    fn apply_effects(&mut self, junction: Junction, fx: &[Effect]) {
        let who = junction.label();
        for effect in fx {
            let (kind, text) = match *effect {
                Effect::Entered(state) => match state {
                    SignalState::Green { phase, remaining } => (
                        EventKind::Phase,
                        format!(
                            "{who}：{}綠燈 {remaining} 秒",
                            self.phase_label(junction, usize::from(phase))
                        ),
                    ),
                    SignalState::Pedestrian { remaining } => (
                        EventKind::Pedestrian,
                        format!("{who}：行人時相 {remaining} 秒，整個路口紅燈"),
                    ),
                    SignalState::Ambulance { phase, remaining } => (
                        EventKind::Ambulance,
                        format!(
                            "{who}：救護車優先綠燈（{}），最長 {remaining} 秒",
                            self.phase_label(junction, usize::from(phase))
                        ),
                    ),
                    // 黃燈與全紅每個週期都有，不逐筆記錄
                    SignalState::Yellow { .. } | SignalState::AllRed { .. } => continue,
                },
                Effect::EarlySwitch { from, cross_queue } => (
                    EventKind::Phase,
                    format!(
                        "{who}：別的時相排隊 {cross_queue} 輛，「{}」提前切換",
                        self.phase_label(junction, from)
                    ),
                ),
                Effect::EarlyEnd { phase } => (
                    EventKind::Phase,
                    format!(
                        "{who}：「{}」已清空，提早結束綠燈",
                        self.phase_label(junction, phase)
                    ),
                ),
                Effect::Skipped { phase } => (
                    EventKind::Phase,
                    format!(
                        "{who}：「{}」沒有車，跳過",
                        self.phase_label(junction, phase)
                    ),
                ),
                Effect::LinkPriority { phase } => (
                    EventKind::Phase,
                    format!(
                        "{who}：連接段車多，下一個綠燈優先給「{}」",
                        self.phase_label(junction, phase)
                    ),
                ),
                Effect::RampPriority { phase } => (
                    EventKind::Phase,
                    format!(
                        "{who}：下匝道停等區快滿，下一個綠燈優先給「{}」",
                        self.phase_label(junction, phase)
                    ),
                ),
                Effect::RampSwitch { from, ramp } => (
                    EventKind::Phase,
                    format!(
                        "{who}：下匝道停等區快滿，「{}」提前結束，讓「{}」優先",
                        self.phase_label(junction, from),
                        self.phase_label(junction, ramp)
                    ),
                ),
                Effect::AmbulanceEnded { phase, passed } => (
                    EventKind::Ambulance,
                    format!(
                        "{who}：救護車優先結束（{}，{}）",
                        self.phase_label(junction, phase),
                        if passed { "已通過" } else { "時間到" }
                    ),
                ),
                Effect::Compensated { phase, green_s } => (
                    EventKind::Phase,
                    format!(
                        "{who}：補償被中斷的「{}」：綠燈 {green_s} 秒",
                        self.phase_label(junction, phase)
                    ),
                ),
            };
            self.emit_at(kind, &text, Some(junction));
        }
    }

    fn emit(&mut self, kind: EventKind, text: &str) {
        self.emit_at(kind, text, None);
    }

    fn emit_at(&mut self, kind: EventKind, text: &str, junction: Option<Junction>) {
        tracing::info!(?kind, "{text}");
        let event = LiveEvent {
            id: self.next_event_id,
            server_ms: now_ms(),
            kind,
            text: text.to_owned(),
            junction,
        };
        self.next_event_id += 1;
        let _ = self.events_tx.send(Arc::new(event));
    }

    fn publish(&self) {
        self.state_tx.send_replace(Arc::new(self.build_state()));
    }

    fn publish_health(&self) {
        self.health_tx.send_replace(Arc::new(self.build_health()));
    }

    fn intersection_state(&self, junction: Junction) -> IntersectionState {
        let report = self.last_report.as_ref().map(|(_, r)| r);
        let m = &self.machines[junction.index()];
        let arms = Arm::ALL.map(|arm| arm_state(report, junction, arm));
        let jr = report.map(|r| &r.junctions[junction.index()]);
        IntersectionState {
            junction,
            phases: phase_views(junction, self.layout),
            phase_index: m.state().phase().map(usize::from),
            signal: m.state(),
            total_s: m.phase_total_s(),
            arms,
            arrived: jr.map_or(0, |r| r.arrived),
            passed: jr.map_or(0, |r| r.passed),
            total_wait_s: jr.map_or(0, |r| r.total_wait_s),
            max_queue: jr.map_or(0, |r| r.max_queue),
            release: geo::release_mask(junction, self.layout, &m.state()),
            ped_hold_s: m.ped_hold_left_s(),
            ramp_capacity_per_lane: self.ramp_storage_per_lane(),
            ramp_overflow: self.ramp_overflow_now(junction),
            ramp_overflow_s: self.ramp_overflow_s[junction.index()],
        }
    }

    fn link_state(&self) -> LinkState {
        let report = self.last_report.as_ref().map(|(_, r)| r);
        let capacity = self.link_capacity();
        let dir = |link: Link| {
            let r = report.map(|r| r.link(link));
            LinkDirState {
                link,
                in_transit: r.map_or(0, |l| u32::from(l.in_transit)),
                occupancy: r.map_or(0, |l| u32::from(l.occupancy)),
                capacity: capacity[link.index()],
                full_s: r.map_or(0, |l| l.full_s),
            }
        };
        LinkState {
            eastbound: dir(Link::Eastbound),
            westbound: dir(Link::Westbound),
        }
    }

    /// 後台總覽的引擎數值。
    fn engine_stats(&self) -> EngineStats {
        let report = self.last_report.as_ref().map(|(_, r)| r);
        let sh = self.sensor_health.as_ref();
        let sample = self.transport.as_ref().map(|t| t.sample);
        EngineStats {
            controls_locked: self.controls_locked,
            lab_open: self.lab_open,
            speed: self.speed,
            mode: self.mode,
            layout: self.layout,
            scenario_desired: self.scenario_desired,
            scenario_applied: report.map(|r| r.scenario_applied),
            timing: self.timing,
            traffic_desired: self.traffic_desired,
            tick: self.tick,
            uptime_s: self.started.elapsed().as_secs(),
            sensor_online: self.sensor_online(),
            last_report_age_ms: self
                .last_report
                .as_ref()
                .map(|(at, _)| at.elapsed().as_millis() as u64),
            reports_received: self.reports_received,
            reports_stale: self.reports_stale,
            reports_version_rejected: self.reports_version_rejected,
            pending_commands: self.pending.len(),
            sensor_version: sh.map(|h| h.version.clone()),
            sensor_uptime_s: sh.map(|h| h.uptime_s),
            handshakes: self.transport.as_ref().map_or(0, |t| t.handshakes),
            dtls_version: self
                .transport
                .as_ref()
                .map(|t| t.handshake.dtls_version.clone()),
            report_cbor_bytes: sample.map_or(0, |s| s.report_cbor_bytes),
            report_json_bytes: sample.map_or(0, |s| s.report_json_bytes),
            ack_cbor_bytes: sample.map_or(0, |s| s.ack_cbor_bytes),
            rtt_us: report.and_then(|r| r.last_rtt_us),
            pi: self.pi.as_ref().map(|(_, p)| p.clone()),
            pi_age_ms: self
                .pi
                .as_ref()
                .map(|(at, _)| at.elapsed().as_millis() as u64),
            cooldown: self.cooldowns(),
            outage_left_s: self.outage_left_s().unwrap_or(0),
            ambulance_active: self.ambulance.is_some(),
            ramp_overflow_s: self.ramp_overflow_s.iter().sum(),
            ramp_overflow_now: Junction::ALL
                .iter()
                .map(|&j| self.ramp_overflow_now(j))
                .sum(),
        }
    }

    fn cooldowns(&self) -> Cooldowns {
        Cooldowns {
            ambulance_s: self.cooldown_left(self.last_ambulance_at),
            scenario_s: self.cooldown_left(self.last_scenario_at),
            traffic_s: Self::cooldown_left_for(self.last_traffic_at, self.traffic_cooldown),
            timing_s: Self::cooldown_left_for(self.last_timing_at, self.timing_cooldown),
            outage_s: Self::cooldown_left_for(self.last_outage_at, self.outage_cooldown),
            reset_s: self.cooldown_left(self.last_reset_at),
            reset_vehicles_s: self.cooldown_left(self.last_reset_vehicles_at),
        }
    }

    fn build_state(&self) -> LiveState {
        let report = self.last_report.as_ref().map(|(_, r)| r);
        LiveState {
            tick: self.tick,
            server_ms: now_ms(),
            mode: self.mode,
            layout: self.layout,
            scenario_desired: self.scenario_desired,
            sensor: SensorView {
                online: self.sensor_online(),
                last_report_age_ms: self
                    .last_report
                    .as_ref()
                    .map(|(at, _)| at.elapsed().as_millis() as u64),
                scenario_applied: report.map(|r| r.scenario_applied),
                surge_left_s: report.map_or(0, |r| r.surge_left_s),
            },
            intersections: Junction::ALL.map(|j| self.intersection_state(j)),
            link: self.link_state(),
            weaving_conflicts: self.weaving_conflicts_shown(),
            pedestrian_pending: self.machines[Junction::W.index()].pedestrian_pending(),
            ambulance: self.ambulance.as_ref().map(|a| AmbulanceView {
                direction: a.direction,
                prioritized: a.prioritized,
                waited_s: a.waited_s,
                // 感知層還沒回報這台救護車（指令剛被接受、第一筆回報還沒進來）：它一定是剛從路線起點出發，
                // 兩條路線都先到西側路口，所以是「接近西側路口」，不能落到 `junction = None`（那是「在連接段上」）
                junction: match report.and_then(|r| r.ambulance.as_ref()) {
                    Some(w) => w.junction,
                    None => Some(Junction::W),
                },
                approach_s: match report.and_then(|r| r.ambulance.as_ref()) {
                    Some(w) => w.approach_s,
                    None => self.ambulance_approach_s(),
                },
            }),
            last_ambulance_transit_s: self.last_ambulance_transit_s,
            cooldown: self.cooldowns(),
            report_seq: report.map_or(0, |r| r.seq),
            traffic_desired: self.traffic_desired,
            traffic_applied: report.map(|r| r.traffic_applied),
            timing: self.timing,
            outage_left_s: self.outage_left_s().unwrap_or(0),
            controls_locked: self.controls_locked,
            lab_open: self.lab_open,
            speed: self.speed,
        }
    }

    fn build_health(&self) -> Health {
        let sh = self.sensor_health.as_ref();
        Health {
            server_ms: now_ms(),
            controller: ControllerHealth {
                version: env!("CARGO_PKG_VERSION").to_owned(),
                uptime_s: self.started.elapsed().as_secs(),
                tick: self.tick,
                sse_clients: self.sse_clients.load(Ordering::Relaxed),
                speed: self.speed,
            },
            sensor: SensorHealth {
                online: self.sensor_online(),
                last_report_age_ms: self
                    .last_report
                    .as_ref()
                    .map(|(at, _)| at.elapsed().as_millis() as u64),
                link: self.link.clone(),
                version: sh.map(|h| h.version.clone()),
                uptime_s: sh.map(|h| h.uptime_s),
                reports_received: self.reports_received,
                reports_stale: self.reports_stale,
                reports_version_rejected: self.reports_version_rejected,
                layout: sh.map(|h| h.layout),
                link_travel_s: sh.map(|h| u32::from(h.link_travel_s)),
                link_storage_per_lane: sh.map(|h| u32::from(h.link_storage_per_lane)),
                discharge_headway_s: sh.map(|h| h.discharge_headway_s),
                right_merge_headway_before_s: sh.map(|h| h.right_merge_headway_before_s),
                right_merge_headway_after_s: sh.map(|h| h.right_merge_headway_after_s),
                weave_headway_s: sh.map(|h| h.weave_headway_s),
                ped_hold_s: sh.map(|h| h.ped_hold_s),
                ramp_storage_per_lane_before: sh.map(|h| u32::from(h.ramp_storage_per_lane_before)),
                ramp_storage_per_lane_after: sh.map(|h| u32::from(h.ramp_storage_per_lane_after)),
                ambulance_approach_s: sh.map(|h| u32::from(h.ambulance_approach_s)),
                transport: self.transport.as_ref().map(|t| TransportInfo {
                    protocol: self.link.clone(),
                    dtls_version: t.handshake.dtls_version.clone(),
                    peer: t.handshake.peer.to_string(),
                    peer_sha256: t.handshake.peer_sha256.clone(),
                    handshakes: t.handshakes,
                    report_cbor_bytes: t.sample.report_cbor_bytes,
                    report_json_bytes: t.sample.report_json_bytes,
                    ack_cbor_bytes: t.sample.ack_cbor_bytes,
                    // 感知層量到的上一筆往返時間；離線後保留最後一筆
                    rtt_us: self.last_report.as_ref().and_then(|(_, r)| r.last_rtt_us),
                }),
            },
        }
    }
}

/// 一個來向的即時狀態：有上報就用上報的車道資訊，沒有就是依幾何表的全空車道。
fn arm_state(report: Option<&QueueReport>, junction: Junction, arm: Arm) -> ArmState {
    let n = geo::lane_count(junction, arm);
    let Some(r) = report else {
        return ArmState {
            arm,
            queue: 0,
            lanes: vec![
                LaneState {
                    queue: 0,
                    head: Vec::new()
                };
                n
            ],
            departed: Vec::new(),
        };
    };
    let queues = r.arm_lane_queues(junction, arm);
    let heads = r.arm_lane_heads(junction, arm);
    ArmState {
        arm,
        queue: queues.iter().sum(),
        lanes: queues
            .iter()
            .zip(heads)
            .map(|(&queue, head)| LaneState { queue, head })
            .collect(),
        departed: r.junctions[junction.index()]
            .departed
            .iter()
            .filter(|d| d.arm == arm)
            .map(|d| ArmDeparture {
                lane: d.lane,
                dest: d.dest,
            })
            .collect(),
    }
}

fn placeholder_state(layout: Layout) -> LiveState {
    let inter = |junction: Junction| IntersectionState {
        junction,
        phases: phase_views(junction, layout),
        phase_index: None,
        signal: SignalState::AllRed { remaining: 0 },
        total_s: 0,
        arms: Arm::ALL.map(|arm| arm_state(None, junction, arm)),
        arrived: 0,
        passed: 0,
        total_wait_s: 0,
        max_queue: 0,
        release: geo::ArmSet::EMPTY,
        ped_hold_s: 0,
        ramp_capacity_per_lane: 0,
        ramp_overflow: 0,
        ramp_overflow_s: 0,
    };
    let link = |link: Link| LinkDirState {
        link,
        in_transit: 0,
        occupancy: 0,
        capacity: 0,
        full_s: 0,
    };
    LiveState {
        tick: 0,
        server_ms: 0,
        mode: Mode::Smart,
        layout,
        scenario_desired: Scenario::PeakAsymmetric,
        sensor: SensorView {
            online: false,
            last_report_age_ms: None,
            scenario_applied: None,
            surge_left_s: 0,
        },
        intersections: Junction::ALL.map(inter),
        link: LinkState {
            eastbound: link(Link::Eastbound),
            westbound: link(Link::Westbound),
        },
        weaving_conflicts: 0,
        pedestrian_pending: false,
        ambulance: None,
        last_ambulance_transit_s: None,
        cooldown: Cooldowns::default(),
        report_seq: 0,
        traffic_desired: TrafficSettings::default(),
        traffic_applied: None,
        timing: TimingSetting::default(),
        outage_left_s: 0,
        controls_locked: false,
        lab_open: true,
        speed: 1,
    }
}

fn placeholder_health() -> Health {
    Health {
        server_ms: 0,
        controller: ControllerHealth {
            version: String::new(),
            uptime_s: 0,
            tick: 0,
            sse_clients: 0,
            speed: 1,
        },
        sensor: SensorHealth {
            online: false,
            last_report_age_ms: None,
            link: String::new(),
            version: None,
            uptime_s: None,
            reports_received: 0,
            reports_stale: 0,
            reports_version_rejected: 0,
            transport: None,
            layout: None,
            link_travel_s: None,
            link_storage_per_lane: None,
            discharge_headway_s: None,
            right_merge_headway_before_s: None,
            right_merge_headway_after_s: None,
            weave_headway_s: None,
            ped_hold_s: None,
            ramp_storage_per_lane_before: None,
            ramp_storage_per_lane_after: None,
            ambulance_approach_s: None,
        },
    }
}

#[cfg(test)]
mod tests {
    //! 引擎測試：全部用暫停的虛擬時間（`start_paused`），一秒一秒推進，結果可重現。
    //! 假感知層就是真的 `SensorNode`，每秒上報一次並套用回應（跟模擬器主迴圈做的事一樣）。

    use super::*;
    use signalforge_shared::api::EventKind;
    use signalforge_shared::node::SensorNode;
    use signalforge_shared::sim::SimConfig;

    fn start() -> EngineHandle {
        start_with(&Config::default())
    }

    fn start_with(cfg: &Config) -> EngineHandle {
        let (engine, handle) = Engine::new(cfg, "test");
        tokio::spawn(engine.run());
        handle
    }

    fn node() -> SensorNode {
        node_with(SimConfig::default(), 100)
    }

    fn node_with(cfg: SimConfig, boot_id: u32) -> SensorNode {
        SensorNode::new(cfg, 1, boot_id, Scenario::PeakAsymmetric)
    }

    async fn secs(n: u64) {
        tokio::time::sleep(Duration::from_secs(n)).await;
    }

    fn event_report(node: &SensorNode, event: SensorEvent) -> EventReport {
        let _ = node;
        EventReport {
            boot_id: 100,
            sent_ms: now_ms(),
            proto_ver: PROTO_VER,
            event,
        }
    }

    /// 感知節點跑 n 秒，每秒上報一次並套用回應。
    async fn drive(h: &EngineHandle, node: &mut SensorNode, n: u64) {
        for _ in 0..n {
            drive_one(h, node).await;
        }
    }

    async fn drive_one(h: &EngineHandle, node: &mut SensorNode) -> ReportAck {
        let out = node.tick(now_ms());
        for event in out.events {
            h.sensor_event(event_report(node, event)).await;
        }
        let ack = h.report(out.report).await.unwrap();
        node.apply_ack(&ack);
        secs(1).await;
        ack
    }

    async fn state(h: &EngineHandle) -> LiveState {
        h.snapshot().await.unwrap().state
    }

    /// 收集目前為止廣播的事件。
    fn drain(rx: &mut broadcast::Receiver<Arc<LiveEvent>>) -> Vec<Arc<LiveEvent>> {
        let mut v = Vec::new();
        while let Ok(e) = rx.try_recv() {
            v.push(e);
        }
        v
    }

    fn is_green(signal: SignalState, phase: u8) -> bool {
        matches!(signal, SignalState::Green { phase: p, .. } if p == phase)
    }

    fn traffic_150() -> TrafficSettings {
        TrafficSettings {
            volume_pct: 150,
            offramp_right_pct: 40,
            frontage_onramp_pct: 90,
            layout: Layout::After,
            random_pedestrians: false,
            random_ambulances: false,
        }
    }

    fn fixed_cfg() -> Config {
        let mut cfg = Config::default();
        cfg.sim.mode = Mode::Fixed;
        cfg
    }

    // ───────────── 連線與上報 ─────────────

    #[tokio::test(start_paused = true)]
    async fn 五秒沒上報判定感知離線_恢復後回到線上() {
        let h = start();
        let mut n = node();
        assert!(!state(&h).await.sensor.online, "還沒收過上報");

        drive(&h, &mut n, 3).await;
        let s = state(&h).await;
        assert!(s.sensor.online);
        assert_eq!(s.sensor.scenario_applied, Some(Scenario::PeakAsymmetric));

        secs(4).await; // 距離上一筆約 5 秒，還在線
        assert!(state(&h).await.sensor.online);
        secs(2).await;
        let s = state(&h).await;
        assert!(!s.sensor.online, "超過 5 秒應判定離線");
        assert!(s.sensor.last_report_age_ms.unwrap() > 5000);

        drive(&h, &mut n, 1).await;
        assert!(state(&h).await.sensor.online);
    }

    #[tokio::test(start_paused = true)]
    async fn 遲到的舊封包被丟棄_排隊數字不倒退() {
        let h = start();
        let mut n = node();
        let old = n.tick(now_ms()).report; // seq 1
        for _ in 0..30 {
            n.tick(now_ms());
        }
        let newer = n.tick(now_ms()).report;
        let arrived = |r: &QueueReport| r.junctions.iter().map(|j| j.arrived).sum::<u64>();
        assert!(arrived(&newer) > arrived(&old));
        h.report(newer.clone()).await.unwrap();
        let ack = h.report(old).await.unwrap();
        assert_eq!(ack.ack_seq, 1, "舊封包仍會收到回應");
        secs(1).await;
        let s = state(&h).await;
        assert_eq!(
            s.intersections.iter().map(|i| i.arrived).sum::<u64>(),
            arrived(&newer)
        );
        let health = h.watch_health();
        secs(5).await;
        assert_eq!(health.borrow().sensor.reports_stale, 1);
    }

    #[tokio::test(start_paused = true)]
    async fn 感知層重啟後序號重新算_不會被當成舊封包() {
        let h = start();
        let mut n = node();
        drive(&h, &mut n, 10).await;
        let mut restarted = node_with(SimConfig::default(), 101);
        let report = restarted.tick(now_ms()).report;
        assert_eq!(report.seq, 1);
        h.report(report).await.unwrap();
        secs(1).await;
        assert!(state(&h).await.sensor.online);
        let health = h.watch_health();
        secs(5).await;
        assert_eq!(health.borrow().sensor.reports_stale, 0);
        assert_eq!(health.borrow().sensor.reports_received, 11);
    }

    // ───────────── 兩個路口的每秒迴圈 ─────────────

    #[tokio::test(start_paused = true)]
    async fn 智慧模式_兩個路口每秒推進_回應帶兩個路口的燈號與放行集合() {
        let h = start();
        let mut n = node();
        let mut cycles_seen = [false; 2];
        let mut greens: [Vec<u8>; 2] = [Vec::new(), Vec::new()];
        for _ in 0..150 {
            let ack = drive_one(&h, &mut n).await;
            // 回應的兩個路口依 W、E 排列；放行集合與幾何表一致
            for j in Junction::ALL {
                let sig = &ack.signals[j.index()];
                assert_eq!(
                    sig.release,
                    geo::release_moves(j, Layout::After, &sig.state)
                );
            }
            assert_eq!(ack.proto_ver, PROTO_VER);
            let s = state(&h).await;
            for j in Junction::ALL {
                let i = &s.intersections[j.index()];
                assert_eq!(i.junction, j);
                assert_eq!(i.phases.len(), 4, "改善後四個時相");
                assert_eq!(
                    i.release,
                    geo::release_mask(j, Layout::After, &i.signal),
                    "{j:?} 的放行集合要由時相表算出"
                );
                if let SignalState::Green { phase, .. } = i.signal {
                    cycles_seen[j.index()] = true;
                    if greens[j.index()].last() != Some(&phase) {
                        greens[j.index()].push(phase);
                    }
                }
            }
        }
        assert!(cycles_seen[0] && cycles_seen[1]);
        // 兩個路口都輪過多個時相
        for g in &greens {
            assert!(g.len() >= 3, "{g:?}");
        }
        let s = state(&h).await;
        assert!(s.intersections.iter().all(|i| i.arrived > 0));
        assert!(!s.intersections[0].arms[0].lanes.is_empty());
        assert!(s.tick >= 150);
    }

    #[tokio::test(start_paused = true)]
    async fn 固定模式_東側路口比西側晚相位差秒() {
        let h = start_with(&fixed_cfg());
        let mut n = node();
        let mut entered: [Vec<u32>; 2] = [Vec::new(), Vec::new()];
        let mut prev = [false; 2];
        for t in 0..270u32 {
            drive_one(&h, &mut n).await;
            let s = state(&h).await;
            for j in Junction::ALL {
                let now = is_green(s.intersections[j.index()].signal, 0);
                if now && !prev[j.index()] {
                    entered[j.index()].push(t);
                }
                prev[j.index()] = now;
            }
        }
        assert!(entered[0].len() >= 2, "{entered:?}");
        // 週期 = (30 + 3 + 1) + (15 + 3 + 1) + 2 × (30 + 3 + 1) = 121 秒（左轉專用時相綠燈 15 秒）；東側每次都比西側晚 10 秒進主線綠燈
        for (i, w) in entered[0].iter().enumerate().skip(1) {
            let e = entered[1].iter().find(|&&e| e >= *w).copied();
            assert_eq!(e, Some(w + 10), "第 {i} 次：W {w}，E {e:?}（{entered:?}）");
        }
        assert_eq!(entered[0][2] - entered[0][1], 121);
    }

    #[tokio::test(start_paused = true)]
    async fn 感知離線時兩個路口都改用固定秒數() {
        let h = start();
        let mut n = node();
        drive(&h, &mut n, 5).await;
        assert!(state(&h).await.sensor.online);
        // 之後都不上報：6 秒後判定離線，號誌照樣走，而且每個綠燈都是固定的 30 秒
        secs(8).await;
        assert!(!state(&h).await.sensor.online);
        let t0 = state(&h).await.tick;
        let mut totals = Vec::new();
        for _ in 0..140 {
            secs(1).await;
            let s = state(&h).await;
            for i in &s.intersections {
                if matches!(i.signal, SignalState::Green { .. }) {
                    totals.push(i.total_s);
                }
            }
        }
        assert!(state(&h).await.tick >= t0 + 140, "離線時號誌仍每秒推進");
        assert!(totals.len() > 100);
        // 剛離線時正在跑的那一個時相可能是智慧長度，之後的時相一定是固定秒數
        let tail = &totals[totals.len() / 2..];
        assert!(tail.iter().all(|&t| t == 30), "{tail:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn 相同種子的兩次即時模擬結果完全相同() {
        async fn run_once() -> String {
            let h = start();
            let mut n = node();
            drive(&h, &mut n, 90).await;
            let s = state(&h).await;
            assert!(s.intersections.iter().all(|i| i.arrived > 0));
            serde_json::to_string(&(s.intersections, s.link, s.weaving_conflicts)).unwrap()
        }
        let a = run_once().await;
        let b = run_once().await;
        assert_eq!(a, b);
    }

    // ───────────── 行人 ─────────────

    #[tokio::test(start_paused = true)]
    async fn 行人_改善後西側右轉動線立刻停止_重複按視為受理() {
        let h = start();
        let mut n = node();
        drive(&h, &mut n, 3).await;
        let msg = h.control(Control::Pedestrian).await.unwrap().unwrap();
        assert!(msg.contains("立刻停止 12 秒"), "{msg}");
        let s = state(&h).await;
        assert_eq!(s.intersections[0].ped_hold_s, 12);
        assert_eq!(s.intersections[1].ped_hold_s, 0, "只有西側路口有行人");
        assert!(!s.pedestrian_pending);
        let msg = h.control(Control::Pedestrian).await.unwrap().unwrap();
        assert!(msg.contains("不重複"), "{msg}");
        // 回應給 Pi 的 release 在停止期間少了兩條右轉動線
        let ack = drive_one(&h, &mut n).await;
        assert!(ack.signals[0].ped_hold_s > 0);
    }

    #[tokio::test(start_paused = true)]
    async fn 行人_現況排進行人時相_全路口紅燈() {
        let mut cfg = Config::default();
        cfg.sim.layout = Layout::Before;
        let h = start_with(&cfg);
        let mut n = node_with(
            SimConfig {
                layout: Layout::Before,
                ..SimConfig::default()
            },
            100,
        );
        drive(&h, &mut n, 3).await;
        let msg = h.control(Control::Pedestrian).await.unwrap().unwrap();
        assert!(msg.contains("已排入"), "{msg}");
        assert!(state(&h).await.pedestrian_pending);
        let mut seen = false;
        for _ in 0..90 {
            drive_one(&h, &mut n).await;
            let s = state(&h).await;
            if let SignalState::Pedestrian { .. } = s.intersections[0].signal {
                seen = true;
                assert!(s.intersections[0].release.is_empty(), "行人時相全紅");
                assert!(!s.pedestrian_pending);
                break;
            }
        }
        assert!(seen, "90 秒內應輪到行人時相");
    }

    // ───────────── 救護車（兩條路線） ─────────────

    #[tokio::test(start_paused = true)]
    async fn 救護車剛派出_感知層還沒回報時就是接近西側路口_不是連接段() {
        let h = start();
        let mut n = node();
        drive(&h, &mut n, 3).await;
        for dir in [Direction::NorthSouth, Direction::EastWest] {
            // 指令剛被接受、感知層第一筆回報還沒進來
            h.control(Control::Ambulance(dir)).await.unwrap().unwrap();
            let a = state(&h).await.ambulance.unwrap();
            assert_eq!(a.junction, Some(Junction::W), "{dir:?}");
            assert_eq!(a.approach_s, SimConfig::default().ambulance_approach_s);
            // 感知層回報之後以回報為準：接近秒數倒數、仍在西側路口前，直到通過
            drive_one(&h, &mut n).await;
            drive_one(&h, &mut n).await;
            let a = state(&h).await.ambulance.unwrap();
            assert_eq!(a.junction, Some(Junction::W));
            for _ in 0..80 {
                drive_one(&h, &mut n).await;
                if state(&h).await.ambulance.is_none() {
                    break;
                }
            }
            secs(21).await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn 救護車南向下匝道_只讓西側路口讓路_並記錄通過時間() {
        let h = start();
        let mut events = h.subscribe_events();
        let mut n = node();
        drive(&h, &mut n, 3).await;
        let msg = h
            .control(Control::Ambulance(Direction::NorthSouth))
            .await
            .unwrap()
            .unwrap();
        assert!(msg.contains("西側路口"), "{msg}");
        let s = state(&h).await;
        let a = s.ambulance.unwrap();
        assert_eq!((a.direction, a.prioritized), (Direction::NorthSouth, true));
        assert_eq!(
            h.control(Control::Ambulance(Direction::EastWest))
                .await
                .unwrap(),
            Err(ControlError::AmbulanceBusy)
        );
        let mut saw_priority = false;
        for _ in 0..40 {
            drive_one(&h, &mut n).await;
            let s = state(&h).await;
            saw_priority |= matches!(s.intersections[0].signal, SignalState::Ambulance { .. });
            if s.ambulance.is_none() {
                break;
            }
        }
        let s = state(&h).await;
        assert!(s.ambulance.is_none(), "通過後事件結束");
        assert!(saw_priority, "西側路口應給救護車優先綠燈");
        assert!(s.last_ambulance_transit_s.is_some());
        let evs = drain(&mut events);
        assert!(
            evs.iter()
                .all(|e| !(e.kind == EventKind::Ambulance && e.junction == Some(Junction::E))),
            "南向下匝道不經過東側路口"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn 救護車中正一路東行_東側路口在進連接段後延遲_行駛時間減四秒_才請求() {
        let h = start();
        let mut events = h.subscribe_events();
        let mut n = node();
        drive(&h, &mut n, 3).await;
        let _ = drain(&mut events);
        h.control(Control::Ambulance(Direction::EastWest))
            .await
            .unwrap()
            .unwrap();

        let mut t_w_passed = None;
        let mut t_e_request = None;
        let mut e_amb_state = false;
        for t in 0..80u32 {
            drive_one(&h, &mut n).await;
            for e in drain(&mut events) {
                if e.kind == EventKind::Ambulance {
                    if e.junction == Some(Junction::W) && e.text.contains("駛進連接段") {
                        t_w_passed = Some(t);
                    }
                    if e.junction == Some(Junction::E)
                        && t_e_request.is_none()
                        && !e.text.contains("已通過")
                    {
                        t_e_request = Some(t);
                    }
                }
            }
            let s = state(&h).await;
            e_amb_state |= matches!(s.intersections[1].signal, SignalState::Ambulance { .. });
            if s.ambulance.is_none() {
                break;
            }
        }
        let (w, e) = (
            t_w_passed.expect("W 通過"),
            t_e_request.expect("E 收到請求"),
        );
        let link_travel = Config::default().sim.link_travel_s;
        let delay = e - w;
        // 引擎在連接段行駛時間減四秒後發請求；事件以每秒取樣，容許一秒誤差
        assert!(
            (link_travel - 4..=link_travel - 3).contains(&delay),
            "W 通過後 {delay} 秒 E 才請求（行駛 {link_travel} 秒）"
        );
        assert!(e_amb_state || t_e_request.is_some());
        let s = state(&h).await;
        assert!(s.ambulance.is_none());
        assert!(s.last_ambulance_transit_s.is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn 固定配時救護車不優先_仍記錄通過時間() {
        let h = start_with(&fixed_cfg());
        let mut n = node();
        drive(&h, &mut n, 3).await;
        let msg = h
            .control(Control::Ambulance(Direction::EastWest))
            .await
            .unwrap()
            .unwrap();
        assert!(msg.contains("固定配時不提供優先"), "{msg}");
        assert_eq!(
            state(&h).await.ambulance.map(|a| a.prioritized),
            Some(false)
        );
        let mut saw_amb_state = false;
        for _ in 0..160 {
            drive_one(&h, &mut n).await;
            let s = state(&h).await;
            saw_amb_state |= s
                .intersections
                .iter()
                .any(|i| matches!(i.signal, SignalState::Ambulance { .. }));
            if s.ambulance.is_none() {
                break;
            }
        }
        let s = state(&h).await;
        assert!(!saw_amb_state, "固定配時不會出現救護車優先時相");
        assert!(s.ambulance.is_none(), "最後仍會通過");
        assert!(s.last_ambulance_transit_s.is_some());
    }

    // ───────────── 車道配置切換 ─────────────

    #[tokio::test(start_paused = true)]
    async fn 切換車道配置_兩台狀態機依新時相表重建() {
        let h = start();
        let mut n = node();
        drive(&h, &mut n, 40).await;
        let mut events = h.subscribe_events();
        let before = state(&h).await;
        assert_eq!(before.layout, Layout::After);
        assert_eq!(before.intersections[0].phases.len(), 4);

        let t = TrafficSettings {
            layout: Layout::Before,
            ..traffic_150()
        };
        h.control(Control::SetTraffic(t)).await.unwrap().unwrap();
        let s = state(&h).await;
        assert_eq!(s.layout, Layout::Before);
        assert_eq!(s.traffic_desired, t);
        for i in &s.intersections {
            assert_eq!(i.phases.len(), 4, "現況四個時相");
            assert!(is_green(i.signal, 0) || matches!(i.signal, SignalState::Green { .. }));
        }
        assert!(
            is_green(s.intersections[0].signal, 0),
            "重建後從第一個時相（現況是平面側車道）的綠燈開始"
        );
        let evs = drain(&mut events);
        assert!(evs.iter().any(|e| e.kind == EventKind::Layout), "{evs:?}");

        // 感知層下一筆上報之後套用新配置，回報的 traffic_applied 跟著變
        drive(&h, &mut n, 3).await;
        let s = state(&h).await;
        assert_eq!(s.traffic_applied, Some(t));
        // 之後的燈號與放行集合都用現況的時相表
        for i in &s.intersections {
            assert_eq!(
                i.release,
                geo::release_mask(i.junction, Layout::Before, &i.signal)
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn 感知層重啟時沒調過設定就採用感知層的車道配置() {
        let h = start();
        let mut n = node();
        drive(&h, &mut n, 2).await;
        assert_eq!(state(&h).await.layout, Layout::After);
        // 使用者沒調過任何車流設定；新的感知層以現況啟動
        let mut restarted = node_with(
            SimConfig {
                layout: Layout::Before,
                ..SimConfig::default()
            },
            101,
        );
        let ack = h.report(restarted.tick(now_ms()).report).await.unwrap();
        assert!(
            ack.commands
                .iter()
                .all(|c| !matches!(c.kind, CommandKind::SetTraffic(_))),
            "沒調過就不補送車流設定：{:?}",
            ack.commands
        );
        secs(1).await;
        let s = state(&h).await;
        assert_eq!(s.layout, Layout::Before, "跟著感知層");
        assert_eq!(s.intersections[0].phases.len(), 4);
    }

    #[tokio::test(start_paused = true)]
    async fn 感知層重啟後補送使用者調過的車流設定() {
        let h = start();
        let mut n = node();
        drive(&h, &mut n, 2).await;
        h.control(Control::SetTraffic(traffic_150()))
            .await
            .unwrap()
            .unwrap();
        drive(&h, &mut n, 3).await;
        assert_eq!(n.sim().traffic_settings(), traffic_150());

        let mut restarted = node_with(SimConfig::default(), 102);
        let ack = h.report(restarted.tick(now_ms()).report).await.unwrap();
        let sent: Vec<_> = ack
            .commands
            .iter()
            .filter_map(|c| match c.kind {
                CommandKind::SetTraffic(t) => Some(t),
                _ => None,
            })
            .collect();
        assert_eq!(sent, [traffic_150()]);
    }

    // ───────────── 情境、冷卻、重置 ─────────────

    fn set_scenario_cmds(ack: &ReportAck) -> Vec<Scenario> {
        ack.commands
            .iter()
            .filter_map(|c| match c.kind {
                CommandKind::SetScenario(s) => Some(s),
                _ => None,
            })
            .collect()
    }

    #[tokio::test(start_paused = true)]
    async fn 感知層連上時情境與期望不同_經下行指令改過來() {
        let mut cfg = Config::default();
        cfg.sim.scenario = Scenario::OffPeakBalanced;
        let h = start_with(&cfg);
        let mut n = node();
        assert_eq!(n.sim().scenario(), Scenario::PeakAsymmetric);
        let ack = h.report(n.tick(now_ms()).report).await.unwrap();
        assert_eq!(set_scenario_cmds(&ack), [Scenario::OffPeakBalanced]);
        n.apply_ack(&ack);
        assert_eq!(n.sim().scenario(), Scenario::OffPeakBalanced);
        let ack = h.report(n.tick(now_ms()).report).await.unwrap();
        assert!(ack.commands.is_empty(), "{:?}", ack.commands);
        secs(1).await;
        assert_eq!(
            state(&h).await.sensor.scenario_applied,
            Some(Scenario::OffPeakBalanced)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn 救護車與情境有二十秒全站冷卻_各算各的() {
        let h = start();
        let mut n = node();
        drive(&h, &mut n, 2).await;
        h.control(Control::SetScenario(Scenario::Surge))
            .await
            .unwrap()
            .unwrap();
        let err = h
            .control(Control::SetScenario(Scenario::PeakAsymmetric))
            .await
            .unwrap()
            .unwrap_err();
        assert_eq!(err, ControlError::Cooldown { retry_after_s: 20 });
        assert_eq!(state(&h).await.cooldown.scenario_s, 20);
        h.control(Control::Ambulance(Direction::NorthSouth))
            .await
            .unwrap()
            .unwrap();
        drive(&h, &mut n, 21).await;
        h.control(Control::SetScenario(Scenario::PeakAsymmetric))
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn 倍速_引擎的_tick_每秒走_k_步() {
        let h = start();
        for k in [32u8, 16, 4, 8, 2, 1] {
            h.control(Control::SetSpeed(k)).await.unwrap().unwrap();
            assert_eq!(state(&h).await.speed, k);
            let before = state(&h).await.tick;
            secs(4).await;
            let steps = state(&h).await.tick - before;
            let want = 4 * u64::from(k);
            assert!(
                steps.abs_diff(want) <= 1,
                "{k}×：4 秒應走約 {want} 步，實際 {steps}"
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn 倍速_舊版感知層不認得_16_和_32_不讓切過去() {
        let h = start();
        let mut n = node();
        drive(&h, &mut n, 1).await;
        // 舊版感知層的健康回報沒有 max_speed
        let mut old = n.health(now_ms(), 5, "old");
        old.max_speed = None;
        h.sensor_health(old).await;
        h.control(Control::SetSpeed(8)).await.unwrap().unwrap();
        for k in [16u8, 32] {
            let err = h.control(Control::SetSpeed(k)).await.unwrap().unwrap_err();
            assert!(matches!(err, ControlError::Invalid(_)), "{k}");
        }
        assert_eq!(state(&h).await.speed, 8);
        // 新版回報了 max_speed = 32：可以切
        h.sensor_health(n.health(now_ms(), 15, "new")).await;
        h.control(Control::SetSpeed(32)).await.unwrap().unwrap();
        assert_eq!(state(&h).await.speed, 32);
        // 換回舊版：自動降到 8×
        let mut old = n.health(now_ms(), 25, "old");
        old.max_speed = None;
        h.sensor_health(old).await;
        secs(1).await;
        assert_eq!(state(&h).await.speed, 8);
    }

    #[tokio::test(start_paused = true)]
    async fn 倍速_每筆回應都帶倍速_非法值被拒_重置回一倍() {
        let h = start();
        let mut n = node();
        assert_eq!(drive_one(&h, &mut n).await.speed, 1);
        h.control(Control::SetSpeed(4)).await.unwrap().unwrap();
        assert_eq!(drive_one(&h, &mut n).await.speed, 4);
        assert_eq!(
            drive_one(&h, &mut n).await.speed,
            4,
            "每筆都帶，不是只帶一次"
        );
        // 非法值被拒，不改目前的倍速；也不占任何冷卻
        for bad in [0u8, 3, 5, 12, 64, 255] {
            let err = h
                .control(Control::SetSpeed(bad))
                .await
                .unwrap()
                .unwrap_err();
            assert!(matches!(err, ControlError::Invalid(_)), "{bad}");
        }
        assert_eq!(state(&h).await.speed, 4);
        // 沒有冷卻：連續切換都成功
        h.control(Control::SetSpeed(8)).await.unwrap().unwrap();
        h.control(Control::SetSpeed(2)).await.unwrap().unwrap();
        h.control(Control::SetSpeed(4)).await.unwrap().unwrap();
        // 重置：倍速回到 1×，下一筆回應就帶 1
        h.control(Control::Reset).await.unwrap().unwrap();
        assert_eq!(state(&h).await.speed, 1);
        assert_eq!(drive_one(&h, &mut n).await.speed, 1);
    }

    #[tokio::test(start_paused = true)]
    async fn 倍速_離線判定與冷卻仍以現實時間計() {
        let h = start();
        let mut n = node();
        drive_one(&h, &mut n).await;
        h.control(Control::SetSpeed(8)).await.unwrap().unwrap();
        // 8× 下現實 3 秒（模擬 24 秒）：距離上一筆上報還沒超過 5 個現實秒，仍判定在線
        secs(3).await;
        assert!(state(&h).await.sensor.online);
        // 再 3 秒（共 6 個現實秒沒上報）才離線
        secs(3).await;
        assert!(!state(&h).await.sensor.online);
        // 冷卻是現實秒：8× 下一樣要等 20 個現實秒
        h.control(Control::SetScenario(Scenario::Surge))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(state(&h).await.cooldown.scenario_s, 20);
        secs(5).await;
        assert!(state(&h).await.cooldown.scenario_s >= 14);
    }

    #[tokio::test(start_paused = true)]
    async fn reset_恢復預設_不清救護車冷卻_自己也有冷卻() {
        let h = start();
        let mut n = node();
        drive(&h, &mut n, 30).await;
        h.control(Control::SetTraffic(TrafficSettings {
            layout: Layout::Before,
            ..traffic_150()
        }))
        .await
        .unwrap()
        .unwrap();
        h.control(Control::SetTiming(TimingSetting {
            fixed_green_s: 45,
            smart_max_green_s: 80,
            fixed_offset_s: 20,
        }))
        .await
        .unwrap()
        .unwrap();
        h.control(Control::Ambulance(Direction::NorthSouth))
            .await
            .unwrap()
            .unwrap();
        drive(&h, &mut n, 3).await;
        assert_eq!(state(&h).await.layout, Layout::Before);

        // 先過 reset 自己的冷卻（沒按過，所以直接可以按）
        h.control(Control::Reset).await.unwrap().unwrap();
        let s = state(&h).await;
        assert_eq!(s.traffic_desired, TrafficSettings::default());
        assert_eq!(s.timing, TimingSetting::default());
        assert_eq!(s.layout, Layout::After, "車道配置也恢復預設");
        assert_eq!(s.intersections[0].phases.len(), 4);
        assert!(s.ambulance.is_none());
        assert_eq!(s.cooldown.reset_s, 20);
        assert!(s.cooldown.ambulance_s > 0, "reset 不清救護車冷卻");
        assert!(s.cooldown.traffic_s > 0 && s.cooldown.timing_s > 0);
        assert!(h.snapshot().await.unwrap().history.is_empty());
        let err = h.control(Control::Reset).await.unwrap().unwrap_err();
        assert!(matches!(err, ControlError::Cooldown { .. }), "{err:?}");
        let err = h
            .control(Control::Ambulance(Direction::EastWest))
            .await
            .unwrap()
            .unwrap_err();
        assert!(matches!(err, ControlError::Cooldown { .. }), "{err:?}");

        // 感知層收到 Reset 與預設車流設定，下一筆起累計值從頭算
        drive(&h, &mut n, 3).await;
        assert_eq!(n.sim().traffic_settings(), TrafficSettings::default());
        assert_eq!(
            state(&h).await.traffic_applied,
            Some(TrafficSettings::default())
        );
    }

    #[tokio::test(start_paused = true)]
    async fn 重置車輛_清車與統計_設定全部保留_自己一組冷卻() {
        let h = start_with(&fixed_cfg());
        let mut n = node();
        drive(&h, &mut n, 40).await;
        let t = TrafficSettings {
            layout: Layout::Before,
            ..traffic_150()
        };
        h.control(Control::SetTraffic(t)).await.unwrap().unwrap();
        h.control(Control::SetScenario(Scenario::OffPeakBalanced))
            .await
            .unwrap()
            .unwrap();
        let timing = TimingSetting {
            fixed_green_s: 45,
            smart_max_green_s: 80,
            fixed_offset_s: 20,
        };
        h.control(Control::SetTiming(timing))
            .await
            .unwrap()
            .unwrap();
        h.control(Control::SetSpeed(2)).await.unwrap().unwrap();
        h.control(Control::Ambulance(Direction::NorthSouth))
            .await
            .unwrap()
            .unwrap();
        drive(&h, &mut n, 60).await;
        let before = state(&h).await;
        assert!(
            before
                .intersections
                .iter()
                .map(|i| i.queue_len())
                .sum::<u32>()
                > 0,
            "要先有排隊才看得出清空"
        );
        let mut events = h.subscribe_events();

        h.control(Control::ResetVehicles).await.unwrap().unwrap();
        let s = state(&h).await;
        // 設定全保留
        assert_eq!(s.mode, Mode::Fixed);
        assert_eq!(s.layout, Layout::Before);
        assert_eq!(s.scenario_desired, Scenario::OffPeakBalanced);
        assert_eq!(s.traffic_desired, t);
        assert_eq!(s.timing, timing);
        assert_eq!(s.speed, 2);
        // 救護車事件歸零、排隊走勢清掉、自己有冷卻、別的冷卻不受影響
        assert!(s.ambulance.is_none());
        assert!(h.snapshot().await.unwrap().history.is_empty());
        assert_eq!(s.cooldown.reset_vehicles_s, 20);
        assert_eq!(s.cooldown.reset_s, 0, "後台完整重置的冷卻不被占用");
        assert_eq!(
            s.cooldown.scenario_s, 0,
            "情境冷卻是現實 20 秒，早已過了；不受重置影響"
        );
        let texts: Vec<_> = drain(&mut events).iter().map(|e| e.text.clone()).collect();
        assert!(
            texts.iter().any(|t| t == "路口已重置：車輛清空，設定不變"),
            "{texts:?}"
        );
        let err = h
            .control(Control::ResetVehicles)
            .await
            .unwrap()
            .unwrap_err();
        assert!(matches!(err, ControlError::Cooldown { .. }), "{err:?}");

        // 感知層套用後：新模擬的累計從頭算（模擬時間、通過數都歸零），車流設定與情境沿用
        drive(&h, &mut n, 3).await;
        let arrived: u64 = Junction::ALL
            .iter()
            .map(|&j| n.sim().stats(j).arrived)
            .sum();
        assert!(arrived < 40, "感知層的模擬從頭開始：{arrived}");
        assert_eq!(n.sim().traffic_settings(), t);
        assert_eq!(n.sim().scenario(), Scenario::OffPeakBalanced);
        let s = state(&h).await;
        assert!(s.intersections.iter().all(|i| i.passed < 10), "累計歸零");
        assert_eq!(s.weaving_conflicts, 0);

        // 冷卻是現實秒（2× 下也一樣）；過了就能再按
        secs(21).await;
        h.control(Control::ResetVehicles).await.unwrap().unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn 後台鎖定時重置車輛被擋_後台自己不受冷卻() {
        let h = start();
        let mut n = node();
        drive(&h, &mut n, 3).await;
        h.control_admin(Control::SetLocked(true))
            .await
            .unwrap()
            .unwrap();
        let err = h
            .control(Control::ResetVehicles)
            .await
            .unwrap()
            .unwrap_err();
        assert_eq!(err, ControlError::Locked);
        assert_eq!(state(&h).await.cooldown.reset_vehicles_s, 0, "被擋不占冷卻");
    }

    #[tokio::test(start_paused = true)]
    async fn 路口實驗室預設開放_只有後台能開關() {
        let h = start();
        assert!(state(&h).await.lab_open, "預設開放");
        let err = h
            .control(Control::SetLabOpen(false))
            .await
            .unwrap()
            .unwrap_err();
        assert!(matches!(err, ControlError::Invalid(_)), "{err:?}");
        assert!(state(&h).await.lab_open);

        let mut events = h.subscribe_events();
        h.control_admin(Control::SetLabOpen(false))
            .await
            .unwrap()
            .unwrap();
        assert!(!state(&h).await.lab_open);
        // 與鎖定不同的旗標，互不影響
        assert!(!h.admin_stats().await.unwrap().controls_locked);
        assert!(!h.admin_stats().await.unwrap().lab_open);
        h.control_admin(Control::SetLabOpen(true))
            .await
            .unwrap()
            .unwrap();
        assert!(state(&h).await.lab_open);
        let texts: Vec<_> = drain(&mut events).iter().map(|e| e.text.clone()).collect();
        assert_eq!(texts, vec!["路口實驗室已關閉", "路口實驗室已開放"]);

        // 鎖定公開控制時，後台仍能開關
        h.control_admin(Control::SetLocked(true))
            .await
            .unwrap()
            .unwrap();
        h.control_admin(Control::SetLabOpen(false))
            .await
            .unwrap()
            .unwrap();
        assert!(!state(&h).await.lab_open);
    }

    #[tokio::test(start_paused = true)]
    async fn 匝道回堵秒數_配置或情境一變就從零累計_數字取自感知層實數() {
        // 與交織衝突同一套基準（rebase_conflicts）：道路配置或情境一變就歸零，套用前的舊設定上報不計入
        let ramp_shown =
            |s: &LiveState| -> u32 { s.intersections.iter().map(|i| i.ramp_overflow_s).sum() };
        let sim_ramp = |n: &SensorNode| -> u32 {
            Junction::ALL
                .iter()
                .map(|&j| n.sim().ramp_overflow_seconds(j))
                .sum()
        };
        let mut cfg = Config::default();
        cfg.sim.mode = Mode::Fixed;
        let h = start_with(&cfg);
        let mut n = node();
        h.control(Control::SetTraffic(TrafficSettings {
            layout: Layout::Before,
            ..traffic_150()
        }))
        .await
        .unwrap()
        .unwrap();
        drive(&h, &mut n, 600).await;
        let raw = sim_ramp(&n);
        assert!(
            raw > 0,
            "現況 150% 車流、固定配時下匝道要回堵，否則這個測試沒有意義"
        );
        // 一開始就是現況：顯示的就是感知層實際數出的秒數（控制端逐秒累計，容許差幾秒的上報時序）
        let shown0 = ramp_shown(&state(&h).await);
        assert!(shown0 <= raw && raw - shown0 <= 3, "{shown0} / {raw}");

        // 切換情境：立刻歸零（新設定的指令還沒被套用時也不顯示舊設定的新增秒數）
        h.control(Control::SetScenario(Scenario::OffPeakBalanced))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(ramp_shown(&state(&h).await), 0);
        drive(&h, &mut n, 200).await;
        let raw2 = sim_ramp(&n);
        let shown = ramp_shown(&state(&h).await);
        assert!(
            shown <= raw2 - raw,
            "只含新情境期間的實數：{shown} / {raw2} / {raw}"
        );

        // 切到改善後：歸零，之後是實際數出來的
        secs(20).await;
        h.control(Control::SetTraffic(TrafficSettings {
            layout: Layout::After,
            ..TrafficSettings::default()
        }))
        .await
        .unwrap()
        .unwrap();
        assert_eq!(ramp_shown(&state(&h).await), 0);
        drive(&h, &mut n, 3).await;
        let raw3 = sim_ramp(&n);
        drive(&h, &mut n, 200).await;
        let shown3 = ramp_shown(&state(&h).await);
        assert!(shown3 <= sim_ramp(&n) - raw3 + 3, "{shown3}");
    }

    #[tokio::test(start_paused = true)]
    async fn 重置車輛_匝道回堵秒數從零重新累計() {
        let ramp_shown =
            |s: &LiveState| -> u32 { s.intersections.iter().map(|i| i.ramp_overflow_s).sum() };
        let mut cfg = Config::default();
        cfg.sim.mode = Mode::Fixed;
        let h = start_with(&cfg);
        let mut n = node();
        h.control(Control::SetTraffic(TrafficSettings {
            layout: Layout::Before,
            ..traffic_150()
        }))
        .await
        .unwrap()
        .unwrap();
        drive(&h, &mut n, 600).await;
        let before = ramp_shown(&state(&h).await);
        assert!(before > 30, "要先有回堵才看得出歸零：{before}");

        h.control(Control::ResetVehicles).await.unwrap().unwrap();
        assert_eq!(ramp_shown(&state(&h).await), 0, "按下的當下就歸零");
        // 感知層套用重置後，新模擬從 0 秒重新累計：幾秒內不可能接近舊值
        drive(&h, &mut n, 5).await;
        let after = ramp_shown(&state(&h).await);
        assert!(
            after <= 5,
            "重置後應從 0 重新累計，實際 {after}（重置前 {before}）"
        );
        drive(&h, &mut n, 100).await;
        let later = ramp_shown(&state(&h).await);
        let raw: u32 = Junction::ALL
            .iter()
            .map(|&j| n.sim().ramp_overflow_seconds(j))
            .sum();
        assert!(later <= raw + 3, "{later} / {raw}");
    }

    // ───────────── 車流、配時、斷線 ─────────────

    #[tokio::test(start_paused = true)]
    async fn 車流設定不合法回錯誤_不吃冷卻_冷卻中回_retry_after() {
        let h = start();
        let mut n = node();
        drive(&h, &mut n, 2).await;
        let bad = TrafficSettings {
            volume_pct: 130,
            ..traffic_150()
        };
        let err = h
            .control(Control::SetTraffic(bad))
            .await
            .unwrap()
            .unwrap_err();
        assert!(matches!(err, ControlError::Invalid(m) if m.contains("25%")));
        assert_eq!(state(&h).await.cooldown.traffic_s, 0, "不合法不吃冷卻");

        h.control(Control::SetTraffic(traffic_150()))
            .await
            .unwrap()
            .unwrap();
        let err = h
            .control(Control::SetTraffic(traffic_150()))
            .await
            .unwrap()
            .unwrap_err();
        assert_eq!(err, ControlError::Cooldown { retry_after_s: 20 });
        drive(&h, &mut n, 21).await;
        h.control(Control::SetTraffic(traffic_150()))
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn 舊版感知層不認得車流設定_回_sensor_outdated_之後有合法上報就恢復() {
        let h = start();
        let mut n = node();
        drive(&h, &mut n, 2).await;
        h.version_rejected().await;
        let err = h
            .control(Control::SetTraffic(traffic_150()))
            .await
            .unwrap()
            .unwrap_err();
        assert_eq!(err, ControlError::SensorOutdated);
        assert_eq!(state(&h).await.cooldown.traffic_s, 0);
        assert_eq!(state(&h).await.layout, Layout::After, "擋下時不重建號誌");
        drive(&h, &mut n, 1).await;
        h.control(Control::SetTraffic(traffic_150()))
            .await
            .unwrap()
            .unwrap();
        secs(5).await;
        assert_eq!(h.watch_health().borrow().sensor.reports_version_rejected, 1);
    }

    #[tokio::test(start_paused = true)]
    async fn 一開始就只有舊版封包_沒有合法上報_也是_sensor_outdated() {
        let h = start();
        h.version_rejected().await;
        let err = h
            .control(Control::SetTraffic(traffic_150()))
            .await
            .unwrap()
            .unwrap_err();
        assert_eq!(err, ControlError::SensorOutdated);
    }

    #[tokio::test(start_paused = true)]
    async fn 配時設定從下一個時相開始生效_不合法被擋() {
        let h = start_with(&fixed_cfg());
        let mut n = node();
        drive(&h, &mut n, 2).await;
        let s = state(&h).await;
        assert_eq!(s.intersections[0].total_s, 30);

        let bad = TimingSetting {
            fixed_green_s: 30,
            smart_max_green_s: 60,
            fixed_offset_s: 7,
        };
        let err = h
            .control(Control::SetTiming(bad))
            .await
            .unwrap()
            .unwrap_err();
        assert!(matches!(err, ControlError::Invalid(m) if m.contains("相位差")));
        assert_eq!(state(&h).await.cooldown.timing_s, 0);

        h.control(Control::SetTiming(TimingSetting {
            fixed_green_s: 45,
            smart_max_green_s: 80,
            fixed_offset_s: 20,
        }))
        .await
        .unwrap()
        .unwrap();
        let s = state(&h).await;
        assert_eq!(s.timing.fixed_green_s, 45);
        assert_eq!(s.intersections[0].total_s, 30, "目前這個時相不變");
        assert!(is_green(s.intersections[0].signal, 0));
        // 輪到下一個時相之後才是 45 秒
        let mut totals = Vec::new();
        for _ in 0..120 {
            drive_one(&h, &mut n).await;
            let s = state(&h).await;
            if let SignalState::Green { phase, .. } = s.intersections[0].signal
                && phase > 0
            {
                totals.push(s.intersections[0].total_s);
            }
        }
        assert!(totals.contains(&45), "{totals:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn 模擬斷線_十秒後結束_六十秒冷卻_事件紀錄() {
        let (engine, h) = Engine::new(&Config::default(), "test");
        let gate = Arc::new(AtomicBool::new(false));
        tokio::spawn(engine.with_inbound_gate(gate.clone()).run());
        let mut events = h.subscribe_events();
        let mut n = node();
        drive(&h, &mut n, 2).await;
        let _ = drain(&mut events);

        h.control(Control::SensorOutage).await.unwrap().unwrap();
        assert!(gate.load(Ordering::Relaxed), "閘門關起來，datagram 被丟掉");
        let s = state(&h).await;
        assert_eq!(s.outage_left_s, 10);
        assert_eq!(s.cooldown.outage_s, 60);
        assert!(
            drain(&mut events)
                .iter()
                .any(|e| e.text.contains("模擬斷線開始"))
        );
        secs(6).await;
        let s = state(&h).await;
        assert!(!s.sensor.online);
        assert!((1..=5).contains(&s.outage_left_s), "{}", s.outage_left_s);
        let err = h.control(Control::SensorOutage).await.unwrap().unwrap_err();
        assert!(matches!(err, ControlError::Cooldown { .. }), "{err:?}");
        secs(5).await;
        assert!(!gate.load(Ordering::Relaxed), "結束後恢復接收");
        assert!(
            drain(&mut events)
                .iter()
                .any(|e| e.text.contains("模擬斷線結束"))
        );
        drive(&h, &mut n, 1).await;
        assert!(state(&h).await.sensor.online);
        secs(50).await;
        h.control(Control::SensorOutage).await.unwrap().unwrap();
    }

    // ───────────── 健康狀態 ─────────────

    #[tokio::test(start_paused = true)]
    async fn 感知層的設定進健康狀態_不一致才有警告() {
        let h = start();
        let mut n = node();
        drive(&h, &mut n, 2).await;
        h.sensor_health(n.health(now_ms(), 5, "9.9.9")).await;
        secs(1).await;
        let health = h.watch_health().borrow().clone();
        assert_eq!(health.sensor.layout, Some(Layout::After));
        assert_eq!(
            health.sensor.link_travel_s,
            Some(Config::default().sim.link_travel_s)
        );
        assert_eq!(health.sensor.version.as_deref(), Some("9.9.9"));

        let cfg = Config::default();
        let expected = ExpectedSim::from_config(&cfg);
        assert!(expected.mismatch(&n.health(now_ms(), 5, "x")).is_none());
        let other = node_with(
            SimConfig {
                link_travel_s: 12,
                ..SimConfig::default()
            },
            100,
        );
        let msg = expected.mismatch(&other.health(now_ms(), 5, "x")).unwrap();
        assert!(
            msg.contains("連接段行駛 12 秒") && msg.contains("連接段行駛 8 秒"),
            "{msg}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn 連線實測資訊進健康狀態_離線後保留最後一筆() {
        let h = start();
        let mut n = node();
        h.handshake(Handshake {
            peer: "127.0.0.1:5000".parse().unwrap(),
            peer_sha256: "ab".repeat(32),
            dtls_version: "DTLS 1.3".to_owned(),
        })
        .await;
        drive(&h, &mut n, 2).await;
        h.wire_sample(WireSample {
            report_cbor_bytes: 900,
            report_json_bytes: 3000,
            ack_cbor_bytes: 120,
        })
        .await;
        secs(6).await;
        let t = h.watch_health().borrow().sensor.transport.clone().unwrap();
        assert_eq!((t.report_cbor_bytes, t.ack_cbor_bytes), (900, 120));
        assert_eq!(t.handshakes, 1);
        secs(10).await;
        let health = h.watch_health().borrow().clone();
        assert!(!health.sensor.online);
        assert!(health.sensor.transport.is_some(), "離線後仍保留");
    }
}
