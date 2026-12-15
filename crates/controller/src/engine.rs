//! 引擎：唯一擁有號誌狀態機的 Tokio task。
//!
//! 無鎖設計：HTTP、感知層都只透過 channel 送訊息進來，狀態由 watch／broadcast 推出去。
//! 每秒 tick 一次；控制指令與感知上報在兩次 tick 之間即時處理。

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use signalforge_shared::api::{
    AmbulanceView, ControllerHealth, Cooldowns, EventKind, Health, HistoryPoint, LaneView,
    LiveEvent, LiveState, SensorHealth, SensorView, StateSnapshot, TransportInfo,
};
use signalforge_shared::node::per_mille;
use signalforge_shared::wire::{
    CommandKind, DownCommand, EventReport, HealthReport, QueueReport, ReportAck, SensorEvent,
};
use signalforge_shared::{Approach, Direction, Mode, PerDir, Scenario, SignalState, Turn};
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio::time::{Instant, MissedTickBehavior};

use crate::config::Config;
use crate::machine::{AmbulanceDecision, Effect, Machine};

/// 超過這麼久沒收到上報就判定感知離線（規格第 5 節）。
const SENSOR_OFFLINE_AFTER: Duration = Duration::from_secs(5);
/// 救護車事件最久掛多久；超過代表通過訊號遺失，清掉避免橫幅卡住。
const AMBULANCE_STALE_AFTER: Duration = Duration::from_secs(180);
const HEALTH_EVERY_TICKS: u64 = 5;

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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlError {
    /// 全站冷卻中。
    Cooldown { retry_after_s: u32 },
    /// 已有救護車事件進行中。
    AmbulanceBusy,
}

enum Msg {
    Control(Control, oneshot::Sender<Result<String, ControlError>>),
    Snapshot(oneshot::Sender<StateSnapshot>),
    Report(Box<QueueReport>, oneshot::Sender<ReportAck>),
    SensorEvent(EventReport),
    SensorHealth(HealthReport),
    Handshake(Handshake),
    WireSample(WireSample),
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

/// controller 自己設定的車道與轉向（批次實驗用）；即時模式以感知層回報的為準，不一致時記警告。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ExpectedSim {
    lanes: u8,
    turn_left_pm: u16,
    turn_right_pm: u16,
    left_turn_headway_s: u8,
}

impl ExpectedSim {
    fn from_config(cfg: &Config) -> Self {
        Self {
            lanes: cfg.sim.lanes_per_approach,
            turn_left_pm: per_mille(cfg.sim.turn_left),
            turn_right_pm: per_mille(cfg.sim.turn_right),
            left_turn_headway_s: u8::try_from(cfg.sim.left_turn_headway_s).unwrap_or(u8::MAX),
        }
    }

    /// 感知層回報的設定與自己的不同時，回傳要記的警告；沒回報（舊格式）或一致回 `None`。
    fn mismatch(&self, h: &HealthReport) -> Option<String> {
        let lanes = h.lanes_per_approach?;
        let actual = (
            lanes,
            h.turn_left_pm.unwrap_or(self.turn_left_pm),
            h.turn_right_pm.unwrap_or(self.turn_right_pm),
            h.left_turn_headway_s.unwrap_or(self.left_turn_headway_s),
        );
        let mine = (
            self.lanes,
            self.turn_left_pm,
            self.turn_right_pm,
            self.left_turn_headway_s,
        );
        (actual != mine).then(|| {
            format!(
                "感知層的車道與轉向設定（車道 {}、左轉 {}‰、右轉 {}‰、左轉間隔 {} 秒）與 controller 的 [sim] 設定\
                 （車道 {}、左轉 {}‰、右轉 {}‰、左轉間隔 {} 秒）不同；即時模式以感知層為準，對照實驗仍用 controller 的設定",
                actual.0, actual.1, actual.2, actual.3, mine.0, mine.1, mine.2, mine.3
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
    pub async fn control(&self, c: Control) -> Option<Result<String, ControlError>> {
        let (tx, rx) = oneshot::channel();
        self.tx.send(Msg::Control(c, tx)).await.ok()?;
        rx.await.ok()
    }

    pub async fn snapshot(&self) -> Option<StateSnapshot> {
        let (tx, rx) = oneshot::channel();
        self.tx.send(Msg::Snapshot(tx)).await.ok()?;
        rx.await.ok()
    }

    /// 感知層上報；回傳要帶回給 Pi 的回應（燈號與指令）。
    pub async fn report(&self, report: QueueReport) -> Option<ReportAck> {
        let (tx, rx) = oneshot::channel();
        self.tx.send(Msg::Report(Box::new(report), tx)).await.ok()?;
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

    pub fn watch_state(&self) -> watch::Receiver<Arc<LiveState>> {
        self.state.clone()
    }

    pub fn watch_health(&self) -> watch::Receiver<Arc<Health>> {
        self.health.clone()
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<Arc<LiveEvent>> {
        self.events.subscribe()
    }

    /// SSE 連線計數：回傳的 guard 被丟掉時自動減一。
    pub fn sse_guard(&self) -> SseGuard {
        self.sse_clients.fetch_add(1, Ordering::Relaxed);
        SseGuard(self.sse_clients.clone())
    }
}

pub struct SseGuard(Arc<AtomicU32>);

impl Drop for SseGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

struct ActiveAmbulance {
    direction: Direction,
    prioritized: bool,
    since: Instant,
    waited_s: u32,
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

    machine: Machine,
    tick: u64,
    scenario_desired: Scenario,

    // 感知層
    last_report: Option<(Instant, QueueReport)>,
    sensor_boot: Option<u32>,
    last_seq: u32,
    reports_received: u64,
    reports_stale: u64,
    sensor_health: Option<HealthReport>,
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

    history: VecDeque<HistoryPoint>,
    next_event_id: u64,
}

impl Engine {
    /// `link` 是感知層接進來的方式（例如 `CoAP over DTLS 1.3 ＋ CBOR`），顯示在健康狀態上。
    pub fn new(cfg: &Config, link: impl Into<String>) -> (Self, EngineHandle) {
        let (tx, rx) = mpsc::channel(256);
        let (events_tx, _) = broadcast::channel(64);
        let sse_clients = Arc::new(AtomicU32::new(0));
        let machine = Machine::new(cfg.timing.clone(), cfg.sim.mode);

        let mut engine = Self {
            rx,
            // 先放暫時的 channel，下面用真正的初始狀態重建
            state_tx: watch::channel(Arc::new(placeholder_state())).0,
            health_tx: watch::channel(Arc::new(placeholder_health())).0,
            events_tx: events_tx.clone(),
            sse_clients: sse_clients.clone(),
            cooldown: Duration::from_secs(u64::from(cfg.limits.cooldown_s)),
            history_len: cfg.limits.history_len.max(1),
            link: link.into(),
            boot_id: (now_ms() / 1000) as u32,
            started: Instant::now(),
            expected_sim: ExpectedSim::from_config(cfg),
            machine,
            tick: 0,
            scenario_desired: cfg.sim.scenario,
            last_report: None,
            sensor_boot: None,
            last_seq: 0,
            reports_received: 0,
            reports_stale: 0,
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

    pub async fn run(mut self) {
        let mut interval = tokio::time::interval(Duration::from_secs(1));
        interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
        interval.tick().await; // 第一個 tick 立即完成，跳過
        loop {
            tokio::select! {
                _ = interval.tick() => self.on_tick(),
                msg = self.rx.recv() => match msg {
                    Some(msg) => self.on_msg(msg),
                    None => break,
                },
            }
        }
    }

    fn on_tick(&mut self) {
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

        // 智慧配時吃「關鍵車道」台數（各軸排最長的那條車道），不是整軸總和
        let queues = if online {
            self.last_report
                .as_ref()
                .map(|(_, r)| r.critical_lane_queues())
        } else {
            None
        };
        let fx = self.machine.tick(queues);
        self.apply_effects(&fx);
        self.tick += 1;

        if self
            .ambulance
            .as_ref()
            .is_some_and(|a| a.since.elapsed() > AMBULANCE_STALE_AFTER)
        {
            self.ambulance = None;
            self.emit(EventKind::Ambulance, "救護車事件逾時，已清除");
        }

        if let Some((_, r)) = &self.last_report {
            self.history.push_back(HistoryPoint {
                tick: self.tick,
                ns: r.queues.ns,
                ew: r.queues.ew,
            });
            while self.history.len() > self.history_len {
                self.history.pop_front();
            }
        }

        self.publish();
        if self.tick.is_multiple_of(HEALTH_EVERY_TICKS) {
            self.publish_health();
        }
    }

    fn on_msg(&mut self, msg: Msg) {
        match msg {
            Msg::Control(c, reply) => {
                let result = self.on_control(c);
                self.publish();
                let _ = reply.send(result);
            }
            Msg::Snapshot(reply) => {
                let _ = reply.send(StateSnapshot {
                    state: self.build_state(),
                    history: self.history.iter().copied().collect(),
                });
            }
            Msg::Report(report, reply) => {
                let ack = self.on_report(*report);
                let _ = reply.send(ack);
            }
            Msg::SensorEvent(e) => {
                self.on_sensor_event(e.event);
                self.publish();
            }
            Msg::SensorHealth(h) => self.on_sensor_health(h),
            Msg::Handshake(h) => self.on_handshake(h),
            Msg::WireSample(sample) => self.on_wire_sample(sample),
        }
    }

    fn on_sensor_health(&mut self, h: HealthReport) {
        // 同一組不一致的設定只警告一次（健康回報每 10 秒一筆），設定改了才再警告
        if let Some(warning) = self.expected_sim.mismatch(&h) {
            let seen_before = self.sensor_health.as_ref().is_some_and(|prev| {
                (
                    prev.lanes_per_approach,
                    prev.turn_left_pm,
                    prev.turn_right_pm,
                    prev.left_turn_headway_s,
                ) == (
                    h.lanes_per_approach,
                    h.turn_left_pm,
                    h.turn_right_pm,
                    h.left_turn_headway_s,
                )
            });
            if !seen_before {
                tracing::warn!("{warning}");
            }
        }
        self.sensor_health = Some(h);
        self.publish_health();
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
        match c {
            Control::SetMode(mode) => {
                self.machine.set_mode(mode);
                let text = format!("切換為{}", mode.label());
                self.emit(EventKind::Mode, &text);
                Ok(text)
            }
            Control::SetScenario(scenario) => {
                self.check_cooldown(self.last_scenario_at)?;
                self.last_scenario_at = Some(Instant::now());
                self.scenario_desired = scenario;
                self.push_command(CommandKind::SetScenario(scenario));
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
                // 車由感知層的模擬核心產生：排進該方向隊首，通過時回報
                self.push_command(CommandKind::SpawnAmbulance(direction));
                Ok(self.start_ambulance(direction))
            }
            Control::Pedestrian => {
                let text = if self.machine.request_pedestrian() {
                    "行人按鈕：已排入，下一次時相切換後插入行人時相"
                } else {
                    "行人按鈕：已在排隊或正在通行，不重複排入"
                };
                self.emit(EventKind::Pedestrian, text);
                Ok(text.to_owned())
            }
            Control::Reset => {
                // 重置本身也受全站冷卻，且不清掉救護車與情境的冷卻時間戳，
                // 否則公開展示時可以先 reset 再繞過冷卻，或連續 reset 一直清空模擬
                self.check_cooldown(self.last_reset_at)?;
                self.last_reset_at = Some(Instant::now());
                self.machine.reset();
                self.pending.clear();
                self.push_command(CommandKind::Reset);
                self.ambulance = None;
                self.last_ambulance_transit_s = None;
                self.history.clear();
                let text = "已重置：號誌回到初始狀態，模擬從種子重新開始";
                self.emit(EventKind::System, text);
                Ok(text.to_owned())
            }
        }
    }

    fn check_cooldown(&self, last: Option<Instant>) -> Result<(), ControlError> {
        match self.cooldown_left(last) {
            0 => Ok(()),
            retry_after_s => Err(ControlError::Cooldown { retry_after_s }),
        }
    }

    fn cooldown_left(&self, last: Option<Instant>) -> u32 {
        last.map(|t| self.cooldown.saturating_sub(t.elapsed()))
            .map(|left| left.as_secs_f64().ceil() as u32)
            .unwrap_or(0)
    }

    /// 救護車出現（儀表板按鈕或感知層隨機事件）：依模式決定要不要讓路。
    fn start_ambulance(&mut self, direction: Direction) -> String {
        let (decision, fx) = self.machine.request_ambulance(direction);
        self.apply_effects(&fx);
        let prioritized = decision != AmbulanceDecision::NotPrioritized;
        self.ambulance = Some(ActiveAmbulance {
            direction,
            prioritized,
            since: Instant::now(),
            waited_s: 0,
        });
        let text = match decision {
            AmbulanceDecision::Extended => {
                format!("救護車優先：{}向已是綠燈，延長放行", direction.label())
            }
            AmbulanceDecision::Preempting => format!(
                "救護車優先：{}向，黃燈與全紅過渡後給綠燈",
                direction.label()
            ),
            AmbulanceDecision::NotPrioritized => format!(
                "救護車抵達{}向：固定配時不提供優先，等候綠燈",
                direction.label()
            ),
        };
        self.emit(EventKind::Ambulance, &text);
        text
    }

    fn on_sensor_event(&mut self, event: SensorEvent) {
        match event {
            SensorEvent::PedestrianButton => {
                if self.machine.request_pedestrian() {
                    self.emit(EventKind::Pedestrian, "行人按鈕（感知層）：已排入");
                }
            }
            SensorEvent::AmbulanceApproaching { direction } => {
                if self.ambulance.is_none() {
                    self.start_ambulance(direction);
                }
            }
            SensorEvent::AmbulancePassed {
                direction,
                waited_s,
            } => {
                let fx = self.machine.ambulance_passed();
                self.apply_effects(&fx);
                self.ambulance = None;
                self.last_ambulance_transit_s = Some(waited_s);
                self.emit(
                    EventKind::Ambulance,
                    &format!("救護車已通過{}向，等待 {waited_s} 秒", direction.label()),
                );
            }
        }
    }

    fn on_report(&mut self, report: QueueReport) -> ReportAck {
        if self.sensor_boot != Some(report.boot_id) {
            // 感知層（重新）啟動：序號重新算，舊指令作廢，補送目前想要的情境
            self.sensor_boot = Some(report.boot_id);
            self.last_seq = 0;
            self.pending.clear();
            if report.scenario_applied != self.scenario_desired {
                self.push_command(CommandKind::SetScenario(self.scenario_desired));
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
            }
            if let (Some(active), Some(waiting)) = (&mut self.ambulance, &report.ambulance) {
                active.waited_s = waiting.waited_s;
            }
            self.last_report = Some((Instant::now(), report.clone()));
        }

        ReportAck {
            controller_boot_id: self.boot_id,
            ack_seq: report.seq,
            server_ms: now_ms(),
            signal: self.machine.state(),
            commands: self.pending.clone(),
        }
    }

    fn push_command(&mut self, kind: CommandKind) {
        // 同一種設定類指令只留最新的一筆
        if matches!(kind, CommandKind::SetScenario(_)) {
            self.pending
                .retain(|c| !matches!(c.kind, CommandKind::SetScenario(_)));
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

    fn apply_effects(&mut self, fx: &[Effect]) {
        for effect in fx {
            let (kind, text) = match *effect {
                Effect::Entered(state) => match state {
                    SignalState::NorthSouthGreen { remaining } => {
                        (EventKind::Phase, format!("南北綠燈 {remaining} 秒"))
                    }
                    SignalState::EastWestGreen { remaining } => {
                        (EventKind::Phase, format!("東西綠燈 {remaining} 秒"))
                    }
                    SignalState::PedestrianPhase { remaining } => (
                        EventKind::Pedestrian,
                        format!("行人時相 {remaining} 秒，兩向紅燈"),
                    ),
                    SignalState::AmbulancePriority {
                        direction,
                        remaining,
                    } => (
                        EventKind::Ambulance,
                        format!(
                            "救護車優先綠燈：{}向，最長 {remaining} 秒",
                            direction.label()
                        ),
                    ),
                    // 黃燈與全紅每個週期都有，不逐筆記錄
                    SignalState::NorthSouthYellow { .. }
                    | SignalState::EastWestYellow { .. }
                    | SignalState::AllRed { .. } => continue,
                },
                Effect::EarlySwitch { from, cross_queue } => (
                    EventKind::Phase,
                    format!(
                        "{}向關鍵車道排隊 {cross_queue} 輛，{}向提前切換",
                        from.other().label(),
                        from.label()
                    ),
                ),
                Effect::EarlyEnd { direction } => (
                    EventKind::Phase,
                    format!("{}向已清空，提早結束綠燈", direction.label()),
                ),
                Effect::AmbulanceEnded { direction, passed } => (
                    EventKind::Ambulance,
                    format!(
                        "{}向救護車優先結束（{}）",
                        direction.label(),
                        if passed { "已通過" } else { "時間到" }
                    ),
                ),
                Effect::Compensated { direction, green_s } => (
                    EventKind::Phase,
                    format!("補償被中斷的{}向：綠燈 {green_s} 秒", direction.label()),
                ),
            };
            self.emit(kind, &text);
        }
    }

    fn emit(&mut self, kind: EventKind, text: &str) {
        tracing::info!(?kind, "{text}");
        let event = LiveEvent {
            id: self.next_event_id,
            server_ms: now_ms(),
            kind,
            text: text.to_owned(),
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

    fn build_state(&self) -> LiveState {
        let report = self.last_report.as_ref().map(|(_, r)| r);
        let zero64 = PerDir::new(0u64, 0u64);
        let zero32 = PerDir::new(0u32, 0u32);
        LiveState {
            tick: self.tick,
            server_ms: now_ms(),
            signal: self.machine.state(),
            phase_total_s: self.machine.phase_total_s(),
            mode: self.machine.mode(),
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
            queues: report.map_or(zero32, |r| r.queues),
            arrived: report.map_or(zero64, |r| r.arrived),
            passed: report.map_or(zero64, |r| r.passed),
            total_wait_s: report.map_or(zero64, |r| r.total_wait_s),
            max_queue: report.map_or(zero32, |r| r.max_queue),
            pedestrian_pending: self.machine.pedestrian_pending(),
            ambulance: self.ambulance.as_ref().map(|a| AmbulanceView {
                direction: a.direction,
                prioritized: a.prioritized,
                waited_s: a.waited_s,
            }),
            last_ambulance_transit_s: self.last_ambulance_transit_s,
            cooldown: Cooldowns {
                ambulance_s: self.cooldown_left(self.last_ambulance_at),
                scenario_s: self.cooldown_left(self.last_scenario_at),
            },
            // 車道數以感知層回報的為準；還沒收過上報（或舊格式）時用自己的設定
            lanes_per_approach: report
                .map(|r| r.lanes_per_approach)
                .filter(|&n| n > 0)
                .unwrap_or(self.expected_sim.lanes),
            lanes: report.map_or_else(Vec::new, lane_views),
            critical_queues: report.map_or(zero32, QueueReport::critical_lane_queues),
            departed: report.map_or_else(Vec::new, |r| r.departed.clone()),
            report_seq: report.map_or(0, |r| r.seq),
        }
    }

    fn build_health(&self) -> Health {
        Health {
            server_ms: now_ms(),
            controller: ControllerHealth {
                version: env!("CARGO_PKG_VERSION").to_owned(),
                uptime_s: self.started.elapsed().as_secs(),
                tick: self.tick,
                sse_clients: self.sse_clients.load(Ordering::Relaxed),
            },
            sensor: SensorHealth {
                online: self.sensor_online(),
                last_report_age_ms: self
                    .last_report
                    .as_ref()
                    .map(|(at, _)| at.elapsed().as_millis() as u64),
                link: self.link.clone(),
                version: self.sensor_health.as_ref().map(|h| h.version.clone()),
                uptime_s: self.sensor_health.as_ref().map(|h| h.uptime_s),
                reports_received: self.reports_received,
                reports_stale: self.reports_stale,
                lanes_per_approach: self
                    .sensor_health
                    .as_ref()
                    .and_then(|h| h.lanes_per_approach),
                turn_left_pm: self.sensor_health.as_ref().and_then(|h| h.turn_left_pm),
                turn_right_pm: self.sensor_health.as_ref().and_then(|h| h.turn_right_pm),
                left_turn_headway_s: self
                    .sensor_health
                    .as_ref()
                    .and_then(|h| h.left_turn_headway_s),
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

/// 把上報裡的車道資訊轉成給儀表板的格式；資訊不完整（舊格式、長度對不上）就是空的。
fn lane_views(r: &QueueReport) -> Vec<LaneView> {
    if !r.has_lane_detail() {
        return Vec::new();
    }
    let n = usize::from(r.lanes_per_approach);
    Approach::ALL
        .into_iter()
        .flat_map(|approach| {
            (0..n).map(move |lane| {
                let i = approach.index() * n + lane;
                let queue = u32::from(r.lane_queues[i]);
                LaneView {
                    approach,
                    lane: lane as u8,
                    queue,
                    head: Turn::unpack(r.lane_heads[i], queue as usize),
                }
            })
        })
        .collect()
}

fn placeholder_state() -> LiveState {
    LiveState {
        tick: 0,
        server_ms: 0,
        signal: SignalState::AllRed { remaining: 0 },
        phase_total_s: 0,
        mode: Mode::Smart,
        scenario_desired: Scenario::PeakAsymmetric,
        sensor: SensorView {
            online: false,
            last_report_age_ms: None,
            scenario_applied: None,
            surge_left_s: 0,
        },
        queues: PerDir::new(0, 0),
        arrived: PerDir::new(0, 0),
        passed: PerDir::new(0, 0),
        total_wait_s: PerDir::new(0, 0),
        max_queue: PerDir::new(0, 0),
        pedestrian_pending: false,
        ambulance: None,
        last_ambulance_transit_s: None,
        cooldown: Cooldowns::default(),
        lanes_per_approach: 0,
        lanes: Vec::new(),
        critical_queues: PerDir::new(0, 0),
        departed: Vec::new(),
        report_seq: 0,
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
        },
        sensor: SensorHealth {
            online: false,
            last_report_age_ms: None,
            link: String::new(),
            version: None,
            uptime_s: None,
            reports_received: 0,
            reports_stale: 0,
            lanes_per_approach: None,
            turn_left_pm: None,
            turn_right_pm: None,
            left_turn_headway_s: None,
            transport: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use signalforge_shared::node::SensorNode;
    use signalforge_shared::sim::SimConfig;

    fn start() -> EngineHandle {
        let (engine, handle) = Engine::new(&Config::default(), "test");
        tokio::spawn(engine.run());
        handle
    }

    fn node() -> SensorNode {
        SensorNode::new(SimConfig::default(), 1, 100, Scenario::PeakAsymmetric)
    }

    async fn secs(n: u64) {
        tokio::time::sleep(Duration::from_secs(n)).await;
    }

    /// 感知節點跑 n 秒，每秒上報一次並套用回應（就是階段 2 CoAP 要做的事）。
    async fn drive(h: &EngineHandle, node: &mut SensorNode, n: u64) {
        for _ in 0..n {
            let out = node.tick(now_ms());
            for event in out.events {
                h.sensor_event(EventReport {
                    boot_id: 100,
                    sent_ms: now_ms(),
                    event,
                })
                .await;
            }
            let ack = h.report(out.report).await.unwrap();
            node.apply_ack(&ack);
            secs(1).await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn 五秒沒上報判定感知離線_恢復後回到線上() {
        let h = start();
        let mut n = node();
        assert!(
            !h.snapshot().await.unwrap().state.sensor.online,
            "還沒收過上報"
        );

        drive(&h, &mut n, 3).await;
        let s = h.snapshot().await.unwrap().state;
        assert!(s.sensor.online);
        assert_eq!(s.sensor.scenario_applied, Some(Scenario::PeakAsymmetric));

        secs(4).await; // 距離上一筆約 5 秒，還在線
        assert!(h.snapshot().await.unwrap().state.sensor.online);
        secs(2).await;
        let s = h.snapshot().await.unwrap().state;
        assert!(!s.sensor.online, "超過 5 秒應判定離線");
        assert!(s.sensor.last_report_age_ms.unwrap() > 5000);

        drive(&h, &mut n, 1).await;
        assert!(h.snapshot().await.unwrap().state.sensor.online);
    }

    #[tokio::test(start_paused = true)]
    async fn 遲到的舊封包被丟棄_排隊數字不倒退() {
        let h = start();
        let mut n = node();
        let old = n.tick(now_ms()).report; // seq 1
        for _ in 0..20 {
            n.tick(now_ms());
        }
        let newer = n.tick(now_ms()).report; // seq 22
        assert!(newer.arrived.ns > old.arrived.ns);
        h.report(newer.clone()).await.unwrap();
        let ack = h.report(old).await.unwrap();
        assert_eq!(ack.ack_seq, 1, "舊封包仍會收到回應");
        secs(1).await;
        let s = h.snapshot().await.unwrap().state;
        assert_eq!(s.arrived, newer.arrived);
        let health = h.watch_health();
        secs(5).await;
        assert_eq!(health.borrow().sensor.reports_stale, 1);
    }

    #[tokio::test(start_paused = true)]
    async fn 情境切換經下行指令到感知層_儀表板顯示實際套用的() {
        let h = start();
        let mut n = node();
        drive(&h, &mut n, 2).await;

        h.control(Control::SetScenario(Scenario::OffPeakBalanced))
            .await
            .unwrap()
            .unwrap();
        let s = h.snapshot().await.unwrap().state;
        assert_eq!(s.scenario_desired, Scenario::OffPeakBalanced);
        assert_eq!(
            s.sensor.scenario_applied,
            Some(Scenario::PeakAsymmetric),
            "感知層還沒套用，不能顯示按下去的"
        );

        // 下一筆上報的回應帶指令 → 感知層套用 → 再下一筆上報回報已套用
        drive(&h, &mut n, 2).await;
        let s = h.snapshot().await.unwrap().state;
        assert_eq!(s.sensor.scenario_applied, Some(Scenario::OffPeakBalanced));
    }

    #[tokio::test(start_paused = true)]
    async fn 救護車與情境有二十秒全站冷卻() {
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
        assert_eq!(h.snapshot().await.unwrap().state.cooldown.scenario_s, 20);

        // 冷卻各算各的：情境在冷卻不影響救護車
        h.control(Control::Ambulance(Direction::EastWest))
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
    async fn 救護車完整流程_過渡_優先_通過_紀錄耗時() {
        let h = start();
        let mut n = node();
        drive(&h, &mut n, 3).await;
        assert_eq!(
            h.snapshot().await.unwrap().state.signal.green_direction(),
            Some(Direction::NorthSouth)
        );

        h.control(Control::Ambulance(Direction::EastWest))
            .await
            .unwrap()
            .unwrap();
        let s = h.snapshot().await.unwrap().state;
        assert!(matches!(
            s.signal,
            SignalState::NorthSouthYellow { remaining: 3 }
        ));
        assert_eq!(
            s.ambulance,
            Some(AmbulanceView {
                direction: Direction::EastWest,
                prioritized: true,
                waited_s: 0
            })
        );
        let busy = h
            .control(Control::Ambulance(Direction::NorthSouth))
            .await
            .unwrap();
        assert_eq!(busy, Err(ControlError::AmbulanceBusy));

        // 黃 3 + 全紅 1 之後東西綠燈，救護車通過，優先時相提前結束
        let mut seen_priority = false;
        for _ in 0..12 {
            drive(&h, &mut n, 1).await;
            let s = h.snapshot().await.unwrap().state;
            seen_priority |= matches!(
                s.signal,
                SignalState::AmbulancePriority {
                    direction: Direction::EastWest,
                    ..
                }
            );
        }
        assert!(seen_priority);
        let s = h.snapshot().await.unwrap().state;
        assert_eq!(s.ambulance, None, "通過後事件結束");
        let transit = s.last_ambulance_transit_s.expect("應記錄通過時間");
        assert!((4..=8).contains(&transit), "實際 {transit} 秒");
    }

    #[tokio::test(start_paused = true)]
    async fn 固定配時救護車不優先_仍記錄通過時間() {
        let h = start();
        let mut n = node();
        h.control(Control::SetMode(Mode::Fixed))
            .await
            .unwrap()
            .unwrap();
        drive(&h, &mut n, 3).await;
        h.control(Control::Ambulance(Direction::EastWest))
            .await
            .unwrap()
            .unwrap();
        let s = h.snapshot().await.unwrap().state;
        assert_eq!(s.ambulance.map(|a| a.prioritized), Some(false));
        assert!(
            matches!(s.signal, SignalState::NorthSouthGreen { .. }),
            "號誌不讓路"
        );

        // 南北綠還剩約 27 秒 + 黃 3 + 全紅 1，救護車才等到東西綠燈
        drive(&h, &mut n, 36).await;
        let s = h.snapshot().await.unwrap().state;
        assert_eq!(s.ambulance, None);
        let transit = s.last_ambulance_transit_s.unwrap();
        assert!((28..=34).contains(&transit), "實際 {transit} 秒");
    }

    #[tokio::test(start_paused = true)]
    async fn reset_清空並讓感知層從種子重跑() {
        let h = start();
        let mut n = node();
        drive(&h, &mut n, 30).await;
        let before = h.snapshot().await.unwrap();
        assert!(before.state.arrived.ns > 0);
        assert!(!before.history.is_empty());

        h.control(Control::Reset).await.unwrap().unwrap();
        assert!(h.snapshot().await.unwrap().history.is_empty());
        drive(&h, &mut n, 2).await;
        let after = h.snapshot().await.unwrap().state;
        assert!(after.arrived.ns < before.state.arrived.ns, "累計值歸零重算");
        assert!(matches!(after.signal, SignalState::NorthSouthGreen { .. }));
    }

    #[tokio::test(start_paused = true)]
    async fn reset_不清救護車冷卻_不能用來繞過() {
        let h = start();
        let mut n = node();
        drive(&h, &mut n, 2).await;

        h.control(Control::Ambulance(Direction::EastWest))
            .await
            .unwrap()
            .unwrap();
        h.control(Control::Reset).await.unwrap().unwrap();
        let err = h
            .control(Control::Ambulance(Direction::NorthSouth))
            .await
            .unwrap()
            .unwrap_err();
        assert!(
            matches!(err, ControlError::Cooldown { .. }),
            "reset 後救護車仍在冷卻，實際 {err:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn reset_自己也有全站冷卻() {
        let h = start();
        let mut n = node();
        drive(&h, &mut n, 2).await;

        h.control(Control::Reset).await.unwrap().unwrap();
        let err = h.control(Control::Reset).await.unwrap().unwrap_err();
        assert!(
            matches!(err, ControlError::Cooldown { .. }),
            "連續 reset 第二次應在冷卻，實際 {err:?}"
        );

        drive(&h, &mut n, 21).await;
        h.control(Control::Reset).await.unwrap().unwrap();
    }

    fn start_with(cfg: &Config) -> EngineHandle {
        let (engine, handle) = Engine::new(cfg, "test");
        tokio::spawn(engine.run());
        handle
    }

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
        // controller 是情境的權威：期望離峰，模擬器以預設的尖峰啟動
        let mut cfg = Config::default();
        cfg.sim.scenario = Scenario::OffPeakBalanced;
        let h = start_with(&cfg);
        let mut n = node();
        assert_eq!(n.sim().scenario(), Scenario::PeakAsymmetric);

        let ack = h.report(n.tick(now_ms()).report).await.unwrap();
        assert_eq!(set_scenario_cmds(&ack), [Scenario::OffPeakBalanced]);
        n.apply_ack(&ack);
        assert_eq!(n.sim().scenario(), Scenario::OffPeakBalanced);

        // 下一筆上報確認已套用 → 指令不再重送，儀表板顯示的是感知層實際套用的
        let ack = h.report(n.tick(now_ms()).report).await.unwrap();
        assert!(ack.commands.is_empty(), "{:?}", ack.commands);
        secs(1).await;
        let s = h.snapshot().await.unwrap().state;
        assert_eq!(s.sensor.scenario_applied, Some(Scenario::OffPeakBalanced));
    }

    #[tokio::test(start_paused = true)]
    async fn 感知層重連時情境與期望不同_補送情境指令() {
        let h = start();
        let mut n = node();
        drive(&h, &mut n, 2).await;

        // 使用者切到離峰，但感知層還沒套用就重啟了（新的 boot_id、情境回到尖峰）
        h.control(Control::SetScenario(Scenario::OffPeakBalanced))
            .await
            .unwrap()
            .unwrap();
        let mut restarted = SensorNode::new(SimConfig::default(), 1, 101, Scenario::PeakAsymmetric);
        let ack = h.report(restarted.tick(now_ms()).report).await.unwrap();
        assert_eq!(
            set_scenario_cmds(&ack),
            [Scenario::OffPeakBalanced],
            "重連的感知層要被拉回期望的情境，而且只補一筆"
        );
        restarted.apply_ack(&ack);
        assert_eq!(restarted.sim().scenario(), Scenario::OffPeakBalanced);
    }

    #[tokio::test(start_paused = true)]
    async fn 連線實測資訊進健康狀態_離線後保留最後一筆() {
        let h = start();
        let health = h.watch_health();
        assert!(health.borrow().sensor.transport.is_none(), "還沒連上過");

        let peer: SocketAddr = "127.0.0.1:40000".parse().unwrap();
        h.handshake(Handshake {
            peer,
            peer_sha256: "ab".repeat(32),
            dtls_version: "DTLS 1.3".to_owned(),
        })
        .await;
        secs(1).await;
        let t = health
            .borrow()
            .sensor
            .transport
            .clone()
            .expect("握手後就有");
        assert_eq!(t.handshakes, 1);
        assert_eq!(t.peer, "127.0.0.1:40000");
        assert_eq!(t.dtls_version, "DTLS 1.3");
        assert_eq!(t.report_cbor_bytes, 0, "還沒收到上報");
        assert_eq!(t.rtt_us, None);
        assert_eq!(health.borrow().sensor.link, "test");

        // 一筆上報（帶感知層量到的往返時間）與它的位元組數
        let mut n = node();
        let mut report = n.tick(now_ms()).report;
        report.last_rtt_us = Some(777);
        h.report(report).await.unwrap();
        h.wire_sample(WireSample {
            report_cbor_bytes: 120,
            report_json_bytes: 380,
            ack_cbor_bytes: 40,
        })
        .await;
        secs(1).await;
        let t = health.borrow().sensor.transport.clone().unwrap();
        assert_eq!(
            (t.report_cbor_bytes, t.report_json_bytes, t.ack_cbor_bytes),
            (120, 380, 40)
        );
        assert_eq!(t.rtt_us, Some(777));
        assert!(health.borrow().sensor.online);

        // 重新握手：次數加一，位元組數沿用到下一筆上報
        h.handshake(Handshake {
            peer,
            peer_sha256: "ab".repeat(32),
            dtls_version: "DTLS 1.3".to_owned(),
        })
        .await;
        secs(1).await;
        assert_eq!(
            health
                .borrow()
                .sensor
                .transport
                .as_ref()
                .unwrap()
                .handshakes,
            2
        );

        // 停止上報：5 秒後離線，最後一筆連線資訊還在
        secs(8).await;
        let sensor = health.borrow().sensor.clone();
        assert!(!sensor.online);
        let t = sensor.transport.unwrap();
        assert_eq!(t.report_cbor_bytes, 120);
        assert_eq!(t.rtt_us, Some(777));
    }

    #[tokio::test(start_paused = true)]
    async fn 車道資訊進狀態_智慧配時吃關鍵車道() {
        let h = start();
        let mut n = node();
        // 跑 20 秒，讓兩向都累積一些車
        drive(&h, &mut n, 20).await;
        let s = h.snapshot().await.unwrap().state;
        assert_eq!(s.lanes_per_approach, 2);
        assert_eq!(s.lanes.len(), 8);
        let total: u32 = s.lanes.iter().map(|l| l.queue).sum();
        assert_eq!(total, s.queues.ns + s.queues.ew);
        for lane in &s.lanes {
            assert!(lane.head.len() <= 8 && lane.head.len() <= lane.queue as usize);
        }
        assert_eq!(s.critical_queues, n.sim().critical_queues());
        assert!(
            s.critical_queues.ns < s.queues.ns || s.queues.ns <= 1,
            "關鍵車道（{}）應小於整軸總和（{}）",
            s.critical_queues.ns,
            s.queues.ns
        );
        assert_eq!(s.report_seq, 20);
    }

    #[test]
    fn 關鍵車道決定智慧配時的輸入() {
        // 北 [3, 9]、南 [4, 1]、東 [0, 2]、西 [6, 0]：整軸 17 與 8，關鍵車道 9 與 6
        let mut r = node().tick(0).report;
        r.lanes_per_approach = 2;
        r.lane_queues = vec![3, 9, 4, 1, 0, 2, 6, 0];
        r.lane_heads = vec![0; 8];
        r.queues = PerDir::new(17, 8);
        assert_eq!(r.critical_lane_queues(), PerDir::new(9, 6));

        // 餵給狀態機：南北綠燈 green = clamp(10 + 9 × 2) = 28，不是 clamp(10 + 17 × 2) = 44
        let mut m = Machine::new(Config::default().timing, Mode::Smart);
        let crit = r.critical_lane_queues();
        // 跑到東西綠燈：南北先因對向（東西）關鍵車道 6 ≤ 15 不提前切換，南北在 30 秒固定綠燈結束
        let mut first_ew_green = None;
        for _ in 0..80 {
            m.tick(Some(crit));
            if let SignalState::EastWestGreen { remaining } = m.state() {
                first_ew_green = Some(remaining);
                break;
            }
        }
        // 東西綠燈秒數 = clamp(10 + 東西關鍵車道 6 × 2) = 22
        assert_eq!(first_ew_green, Some(22));
        // 若誤用整軸總和：clamp(10 + 8 × 2) = 26
        assert_ne!(first_ew_green, Some(26));
    }

    #[test]
    fn 感知層與_controller_的車道設定不同時才有警告() {
        let expected = ExpectedSim::from_config(&Config::default());
        let health = node().health(0, 0, "x");
        assert_eq!(expected.mismatch(&health), None, "預設值一致");

        let mut other = health.clone();
        other.lanes_per_approach = Some(3);
        let w = expected.mismatch(&other).expect("車道數不同要警告");
        assert!(w.contains("車道 3") && w.contains("車道 2"), "{w}");
        let mut other = health.clone();
        other.turn_left_pm = Some(300);
        assert!(expected.mismatch(&other).is_some());
        // 舊格式（沒有車道設定）不警告
        let mut old = health;
        old.lanes_per_approach = None;
        old.turn_left_pm = None;
        assert_eq!(expected.mismatch(&old), None);
    }

    #[tokio::test(start_paused = true)]
    async fn 感知層的車道設定進健康狀態() {
        let h = start();
        let mut n = node();
        h.report(n.tick(now_ms()).report).await.unwrap();
        h.sensor_health(n.health(now_ms(), 5, "1.0")).await;
        secs(1).await;
        let health = h.watch_health();
        let sensor = health.borrow().sensor.clone();
        assert_eq!(sensor.lanes_per_approach, Some(2));
        assert_eq!(sensor.turn_left_pm, Some(200));
        assert_eq!(sensor.left_turn_headway_s, Some(4));
    }

    #[tokio::test(start_paused = true)]
    async fn 感知層重啟後序號重新算_不會被當成舊封包() {
        let h = start();
        let mut n = node();
        drive(&h, &mut n, 10).await;
        // 重啟：新的 boot_id，序號從 1 開始
        let mut restarted = SensorNode::new(SimConfig::default(), 1, 101, Scenario::PeakAsymmetric);
        let report = restarted.tick(now_ms()).report;
        assert_eq!(report.seq, 1);
        h.report(report).await.unwrap();
        secs(1).await;
        assert!(h.snapshot().await.unwrap().state.sensor.online);
        // 健康狀態每 5 秒發布一次，等它更新後確認沒有被算成遲到封包
        let health = h.watch_health();
        secs(5).await;
        assert_eq!(health.borrow().sensor.reports_stale, 0);
        assert_eq!(health.borrow().sensor.reports_received, 11);
    }
}
