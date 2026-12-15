//! 號誌狀態機（規格 6.1–6.4）。
//!
//! 純邏輯：不碰網路、不碰時鐘，每呼叫一次 [`Machine::tick`] 代表過了一秒。
//! 即時模式由單一 Tokio task 擁有它；實驗批次直接在迴圈裡呼叫，兩邊是同一份決策。

use serde::{Deserialize, Serialize};
use signalforge_shared::{Direction, Mode, PerDir, SignalState};

/// 配時參數。預設值即規格定案值。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TimingConfig {
    pub yellow_s: u8,
    pub all_red_s: u8,
    /// 最小綠燈。提前切換與提早結束都要先滿足它（救護車除外）。
    pub min_green_s: u8,
    pub max_green_s: u8,
    /// 智慧配時：`green = clamp(base + 關鍵車道台數 × per_vehicle, min, max)`。
    /// 關鍵車道 = 該軸排最長的那條車道（見 `signalforge_shared::wire::QueueReport::critical_lane_queues`）。
    pub base_green_s: u8,
    pub per_vehicle_s: u8,
    /// 固定配時每個方向的綠燈秒數。
    pub fixed_green_s: u8,
    /// 對向軸的關鍵車道超過這個台數就提前切換。
    pub early_switch_queue: u32,
    /// 本向清空時，是否要對向有車（或有行人在等）才提早結束。
    /// 兩邊都沒車時留在綠燈，避免空轉切換。
    pub early_end_requires_demand: bool,
    pub pedestrian_s: u8,
    /// 救護車來時行人時相最少要走完的秒數。
    pub pedestrian_min_s: u8,
    /// 救護車優先綠燈的上限；收到通過訊號會提前結束。
    pub ambulance_green_s: u8,
    /// 固定配時是否也做救護車優先。預設不做：固定配時是純對照組。
    pub fixed_mode_ambulance_priority: bool,
}

impl Default for TimingConfig {
    fn default() -> Self {
        Self {
            yellow_s: 3,
            all_red_s: 1,
            min_green_s: 10,
            max_green_s: 60,
            base_green_s: 10,
            per_vehicle_s: 2,
            fixed_green_s: 30,
            early_switch_queue: 15,
            early_end_requires_demand: true,
            pedestrian_s: 15,
            pedestrian_min_s: 5,
            ambulance_green_s: 15,
            fixed_mode_ambulance_priority: false,
        }
    }
}

/// 狀態機對外通知的事。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// 進入新狀態。
    Entered(SignalState),
    /// 對向排隊過長，提前切換。
    EarlySwitch { from: Direction, cross_queue: u32 },
    /// 本向已清空，提早結束綠燈。
    EarlyEnd { direction: Direction },
    /// 救護車優先結束。`passed` 為真代表收到通過訊號，否則是時間到。
    AmbulanceEnded { direction: Direction, passed: bool },
    /// 被救護車中斷的方向拿到補償綠燈。
    Compensated { direction: Direction, green_s: u8 },
}

/// 救護車請求的處理結果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AmbulanceDecision {
    /// 已是該方向綠燈，直接延長成優先時相。
    Extended,
    /// 已開始過渡（黃燈→全紅），之後給該方向綠燈。
    Preempting,
    /// 目前模式不做救護車優先（固定配時對照組）。
    NotPrioritized,
}

#[derive(Debug, Clone)]
pub struct Machine {
    cfg: TimingConfig,
    mode: Mode,
    state: SignalState,
    /// 目前狀態的總長度（秒），給進度條用。
    phase_total_s: u8,
    /// 目前狀態已經過了幾秒。
    elapsed_s: u8,
    /// 過渡結束後，正常週期輪到哪個方向綠燈。
    next_green: Direction,
    pedestrian_pending: bool,
    /// 上一次車輛綠燈之後是否已經給過行人時相（不連續給兩次）。
    pedestrian_served: bool,
    ambulance_pending: Option<Direction>,
    /// 被救護車中斷的方向與當時剩餘的綠燈秒數。
    compensation: Option<(Direction, u8)>,
    /// 最近一次 tick 拿到的各軸關鍵車道台數；感知離線為 `None`。
    queues: Option<PerDir<u32>>,
}

impl Machine {
    pub fn new(cfg: TimingConfig, mode: Mode) -> Self {
        let mut m = Self {
            cfg,
            mode,
            state: SignalState::AllRed { remaining: 1 },
            phase_total_s: 1,
            elapsed_s: 0,
            next_green: Direction::EastWest,
            pedestrian_pending: false,
            pedestrian_served: false,
            ambulance_pending: None,
            compensation: None,
            queues: None,
        };
        m.reset();
        m
    }

    /// 回到初始狀態：南北綠燈，清掉所有排入的請求。模式保留。
    pub fn reset(&mut self) {
        self.queues = None;
        self.compensation = None;
        let green = self.green_len(Direction::NorthSouth).0;
        self.state = SignalState::green(Direction::NorthSouth, green);
        self.phase_total_s = green;
        self.elapsed_s = 0;
        self.next_green = Direction::EastWest;
        self.pedestrian_pending = false;
        self.pedestrian_served = false;
        self.ambulance_pending = None;
        self.compensation = None;
    }

    pub const fn state(&self) -> SignalState {
        self.state
    }

    /// 執行中改配時：固定配時的每向綠燈與智慧配時的最長綠燈。
    /// 綠燈秒數在時相開始時才算（[`Self::green_len`]），所以目前進行中的時相不受影響，從下一個時相開始生效。
    pub fn set_green_limits(&mut self, fixed_green_s: u8, max_green_s: u8) {
        self.cfg.fixed_green_s = fixed_green_s;
        self.cfg.max_green_s = max_green_s;
    }

    pub const fn config(&self) -> &TimingConfig {
        &self.cfg
    }

    pub const fn phase_total_s(&self) -> u8 {
        self.phase_total_s
    }

    pub const fn mode(&self) -> Mode {
        self.mode
    }

    pub const fn pedestrian_pending(&self) -> bool {
        self.pedestrian_pending
    }

    /// 這個模式是否做救護車優先。
    pub const fn prioritizes_ambulance(&self) -> bool {
        matches!(self.mode, Mode::Smart) || self.cfg.fixed_mode_ambulance_priority
    }

    /// 切換模式。綠燈長度在下一個時相開始時才重算；提前切換規則立即依新模式判斷。
    pub fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
    }

    /// 行人按鈕。回傳是否排入；已排入或正在行人時相時不重複排入。
    pub fn request_pedestrian(&mut self) -> bool {
        if self.pedestrian_pending || self.state.pedestrian_walk() {
            return false;
        }
        self.pedestrian_pending = true;
        true
    }

    /// 救護車請求（規格 6.3）。
    pub fn request_ambulance(&mut self, dir: Direction) -> (AmbulanceDecision, Vec<Effect>) {
        let mut fx = Vec::new();
        if !self.prioritizes_ambulance() {
            return (AmbulanceDecision::NotPrioritized, fx);
        }
        let decision = match self.state {
            SignalState::NorthSouthGreen { remaining }
            | SignalState::EastWestGreen { remaining } => {
                let current = self.state.green_direction().unwrap_or(dir);
                if current == dir {
                    // 已是綠燈：直接延長至優先秒數，結束後輪到對向
                    self.next_green = dir.other();
                    self.enter(
                        SignalState::AmbulancePriority {
                            direction: dir,
                            remaining: self.cfg.ambulance_green_s,
                        },
                        &mut fx,
                    );
                    AmbulanceDecision::Extended
                } else {
                    // 中斷對向綠燈：不等最小綠燈，立刻黃燈；之後回來補償
                    self.compensation = Some((current, remaining));
                    self.next_green = current;
                    self.ambulance_pending = Some(dir);
                    self.enter(SignalState::yellow(current, self.cfg.yellow_s), &mut fx);
                    AmbulanceDecision::Preempting
                }
            }
            SignalState::NorthSouthYellow { .. }
            | SignalState::EastWestYellow { .. }
            | SignalState::AllRed { .. } => {
                // 過渡中：等過渡完成後直接給救護車方向綠燈
                self.ambulance_pending = Some(dir);
                AmbulanceDecision::Preempting
            }
            SignalState::PedestrianPhase { remaining } => {
                // 行人時相縮短到至少走完最小秒數
                self.ambulance_pending = Some(dir);
                let must_stay = self.cfg.pedestrian_min_s.saturating_sub(self.elapsed_s);
                let shortened = remaining.min(must_stay);
                if shortened == 0 {
                    self.enter(self.all_red(), &mut fx);
                } else {
                    self.state = SignalState::PedestrianPhase {
                        remaining: shortened,
                    };
                }
                AmbulanceDecision::Preempting
            }
            SignalState::AmbulancePriority { direction, .. } => {
                if direction == dir {
                    self.state = SignalState::AmbulancePriority {
                        direction,
                        remaining: self.cfg.ambulance_green_s,
                    };
                    self.phase_total_s = self.cfg.ambulance_green_s;
                    self.elapsed_s = 0;
                    AmbulanceDecision::Extended
                } else {
                    self.ambulance_pending = Some(dir);
                    AmbulanceDecision::Preempting
                }
            }
        };
        (decision, fx)
    }

    /// 救護車已通過路口：結束優先時相；若還沒輪到就取消排入的優先。
    pub fn ambulance_passed(&mut self) -> Vec<Effect> {
        let mut fx = Vec::new();
        if let SignalState::AmbulancePriority { direction, .. } = self.state {
            self.end_ambulance(direction, true, &mut fx);
        } else {
            self.ambulance_pending = None;
        }
        fx
    }

    /// 推進一秒。`queues` 是感知層最新的**各軸關鍵車道台數**（該軸排最長的那條車道，不是整軸總和）；
    /// 感知離線時傳 `None`，這時智慧配時改用固定秒數、不做提前切換。
    pub fn tick(&mut self, queues: Option<PerDir<u32>>) -> Vec<Effect> {
        let mut fx = Vec::new();
        self.queues = queues;
        self.elapsed_s = self.elapsed_s.saturating_add(1);
        let remaining = self.state.remaining().saturating_sub(1);

        match self.state {
            SignalState::NorthSouthGreen { .. } | SignalState::EastWestGreen { .. } => {
                let dir = self
                    .state
                    .green_direction()
                    .unwrap_or(Direction::NorthSouth);
                self.state = SignalState::green(dir, remaining);
                let mut end = remaining == 0;
                if !end
                    && self.mode == Mode::Smart
                    && self.elapsed_s >= self.cfg.min_green_s
                    && let Some(q) = queues
                {
                    let cross = q[dir.other()];
                    if cross > self.cfg.early_switch_queue {
                        fx.push(Effect::EarlySwitch {
                            from: dir,
                            cross_queue: cross,
                        });
                        end = true;
                    } else if q[dir] == 0
                        && (!self.cfg.early_end_requires_demand
                            || cross > 0
                            || self.pedestrian_pending)
                    {
                        fx.push(Effect::EarlyEnd { direction: dir });
                        end = true;
                    }
                }
                if end {
                    self.next_green = dir.other();
                    self.enter(SignalState::yellow(dir, self.cfg.yellow_s), &mut fx);
                }
            }
            SignalState::NorthSouthYellow { .. } => {
                self.state = SignalState::NorthSouthYellow { remaining };
                if remaining == 0 {
                    self.enter(self.all_red(), &mut fx);
                }
            }
            SignalState::EastWestYellow { .. } => {
                self.state = SignalState::EastWestYellow { remaining };
                if remaining == 0 {
                    self.enter(self.all_red(), &mut fx);
                }
            }
            SignalState::AllRed { .. } => {
                self.state = SignalState::AllRed { remaining };
                if remaining == 0 {
                    self.after_clearance(&mut fx);
                }
            }
            SignalState::PedestrianPhase { .. } => {
                self.state = SignalState::PedestrianPhase { remaining };
                if remaining == 0 {
                    self.enter(self.all_red(), &mut fx);
                }
            }
            SignalState::AmbulancePriority { direction, .. } => {
                self.state = SignalState::AmbulancePriority {
                    direction,
                    remaining,
                };
                if remaining == 0 {
                    self.end_ambulance(direction, false, &mut fx);
                }
            }
        }
        fx
    }

    const fn all_red(&self) -> SignalState {
        SignalState::AllRed {
            remaining: self.cfg.all_red_s,
        }
    }

    fn enter(&mut self, state: SignalState, fx: &mut Vec<Effect>) {
        self.state = state;
        self.phase_total_s = state.remaining();
        self.elapsed_s = 0;
        if matches!(
            state,
            SignalState::NorthSouthGreen { .. } | SignalState::EastWestGreen { .. }
        ) {
            self.pedestrian_served = false;
        }
        fx.push(Effect::Entered(state));
    }

    /// 全紅結束後接什麼。優先序：救護車 > 已排入的行人時相 > 正常週期。
    fn after_clearance(&mut self, fx: &mut Vec<Effect>) {
        if let Some(direction) = self.ambulance_pending.take() {
            self.enter(
                SignalState::AmbulancePriority {
                    direction,
                    remaining: self.cfg.ambulance_green_s,
                },
                fx,
            );
        } else if self.pedestrian_pending && !self.pedestrian_served {
            self.pedestrian_pending = false;
            self.pedestrian_served = true;
            self.enter(
                SignalState::PedestrianPhase {
                    remaining: self.cfg.pedestrian_s,
                },
                fx,
            );
        } else {
            self.enter_green(self.next_green, fx);
        }
    }

    fn enter_green(&mut self, dir: Direction, fx: &mut Vec<Effect>) {
        let (green_s, compensated) = self.green_len(dir);
        if compensated {
            self.compensation = None;
            fx.push(Effect::Compensated {
                direction: dir,
                green_s,
            });
        }
        self.enter(SignalState::green(dir, green_s), fx);
    }

    fn end_ambulance(&mut self, direction: Direction, passed: bool, fx: &mut Vec<Effect>) {
        fx.push(Effect::AmbulanceEnded { direction, passed });
        let continues = self.next_green == direction
            && self.ambulance_pending.is_none()
            && !(self.pedestrian_pending && !self.pedestrian_served);
        if continues {
            // 正常週期本來就輪到這個方向：同一股車流繼續走，不需要黃燈與全紅
            self.enter_green(direction, fx);
        } else {
            self.enter(SignalState::yellow(direction, self.cfg.yellow_s), fx);
        }
    }

    /// 綠燈秒數，在時相開始時算一次，時相中不因排隊變化延長。
    /// 回傳 (秒數, 是否套用了補償)。
    fn green_len(&self, dir: Direction) -> (u8, bool) {
        let c = &self.cfg;
        let base = match (self.mode, self.queues) {
            (Mode::Smart, Some(q)) => {
                let wanted = u32::from(c.base_green_s) + q[dir] * u32::from(c.per_vehicle_s);
                wanted.clamp(u32::from(c.min_green_s), u32::from(c.max_green_s)) as u8
            }
            _ => c.fixed_green_s,
        };
        match self.compensation {
            Some((d, left)) if d == dir => (base.max(left).min(c.max_green_s), true),
            _ => (base, false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Direction::{EastWest as EW, NorthSouth as NS};
    use signalforge_shared::Lamp;
    use signalforge_shared::rng::SimRng;

    fn fixed() -> Machine {
        Machine::new(TimingConfig::default(), Mode::Fixed)
    }

    fn smart() -> Machine {
        Machine::new(TimingConfig::default(), Mode::Smart)
    }

    fn q(ns: u32, ew: u32) -> Option<PerDir<u32>> {
        Some(PerDir::new(ns, ew))
    }

    /// 跑 n 秒，回傳每秒結束時的狀態。
    fn run(m: &mut Machine, n: usize, queues: Option<PerDir<u32>>) -> Vec<SignalState> {
        (0..n)
            .map(|_| {
                m.tick(queues);
                m.state()
            })
            .collect()
    }

    /// 把每秒狀態壓成「(狀態種類, 持續秒數)」方便比對。
    fn phases(states: &[SignalState]) -> Vec<(&'static str, usize)> {
        let name = |s: &SignalState| match s {
            SignalState::NorthSouthGreen { .. } => "南北綠",
            SignalState::NorthSouthYellow { .. } => "南北黃",
            SignalState::EastWestGreen { .. } => "東西綠",
            SignalState::EastWestYellow { .. } => "東西黃",
            SignalState::PedestrianPhase { .. } => "行人",
            SignalState::AmbulancePriority { direction: NS, .. } => "救護南北",
            SignalState::AmbulancePriority { direction: EW, .. } => "救護東西",
            SignalState::AllRed { .. } => "全紅",
        };
        let mut out: Vec<(&'static str, usize)> = Vec::new();
        for s in states {
            let n = name(s);
            match out.last_mut() {
                Some((last, count)) if *last == n => *count += 1,
                _ => out.push((n, 1)),
            }
        }
        out
    }

    #[test]
    fn 固定配時_各三十秒_黃燈三秒_全紅一秒() {
        let mut m = fixed();
        assert_eq!(m.state(), SignalState::NorthSouthGreen { remaining: 30 });
        let states = run(&mut m, 68, q(3, 3));
        // 第 30 秒結束時已轉黃，所以綠燈在紀錄中佔 29 格（初始那一格不在紀錄內）
        assert_eq!(
            phases(&states),
            vec![
                ("南北綠", 29),
                ("南北黃", 3),
                ("全紅", 1),
                ("東西綠", 30),
                ("東西黃", 3),
                ("全紅", 1),
                ("南北綠", 1),
            ]
        );
        assert_eq!(m.state(), SignalState::NorthSouthGreen { remaining: 30 });
    }

    #[test]
    fn 智慧配時_綠燈秒數公式與上下限() {
        // green = clamp(10 + queue × 2, 10, 60)，在時相開始時依當下排隊算一次
        for (queue, expect) in [(0, 10), (1, 12), (5, 20), (25, 60), (40, 60)] {
            let mut m = smart();
            // 跑到東西綠燈開始：南北先清空提早結束（東西有車才會切）
            let states = run(&mut m, 14, q(0, queue.max(1)));
            let ew = states.last().copied().unwrap();
            let want = if queue == 0 { 12 } else { expect };
            assert_eq!(
                ew,
                SignalState::EastWestGreen { remaining: want },
                "queue={queue}"
            );
        }
    }

    #[test]
    fn 綠燈秒數在時相中不因排隊增加而延長() {
        let mut m = smart();
        run(&mut m, 14, q(0, 5)); // 東西綠 20 秒開始
        assert_eq!(m.state(), SignalState::EastWestGreen { remaining: 20 });
        let states = run(&mut m, 20, q(3, 30));
        assert_eq!(phases(&states)[0], ("東西綠", 19));
        assert_eq!(states[19], SignalState::EastWestYellow { remaining: 3 });
    }

    #[test]
    fn 對向排隊超過十五輛提前切換_但要滿足最小綠燈() {
        let mut m = smart();
        // 初始南北綠（感知資料還沒到，用固定 30 秒），對向 16 輛
        let states = run(&mut m, 12, q(8, 16));
        assert_eq!(phases(&states), vec![("南北綠", 9), ("南北黃", 3)]);

        // 剛好 15 輛不觸發
        let mut m = smart();
        let states = run(&mut m, 29, q(8, 15));
        assert_eq!(phases(&states), vec![("南北綠", 29)]);
    }

    #[test]
    fn 本向清空且達最小綠燈提早結束() {
        let mut m = smart();
        let states = run(&mut m, 12, q(0, 4));
        assert_eq!(phases(&states), vec![("南北綠", 9), ("南北黃", 3)]);
    }

    #[test]
    fn 兩向都沒車時留在綠燈不空轉() {
        let mut m = smart();
        let states = run(&mut m, 29, q(0, 0));
        assert_eq!(phases(&states), vec![("南北綠", 29)]);

        // 關掉這個設定就照規格字面：本向清空即結束
        let cfg = TimingConfig {
            early_end_requires_demand: false,
            ..TimingConfig::default()
        };
        let mut m = Machine::new(cfg, Mode::Smart);
        let states = run(&mut m, 12, q(0, 0));
        assert_eq!(phases(&states), vec![("南北綠", 9), ("南北黃", 3)]);
    }

    #[test]
    fn 固定配時不做提前切換() {
        let mut m = fixed();
        let states = run(&mut m, 29, q(0, 40));
        assert_eq!(phases(&states), vec![("南北綠", 29)]);
    }

    #[test]
    fn 感知離線時智慧配時改用固定秒數() {
        let mut m = smart();
        let states = run(&mut m, 68, None);
        assert_eq!(
            phases(&states),
            vec![
                ("南北綠", 29),
                ("南北黃", 3),
                ("全紅", 1),
                ("東西綠", 30),
                ("東西黃", 3),
                ("全紅", 1),
                ("南北綠", 1),
            ]
        );
    }

    #[test]
    fn 行人時相在下一次全紅後插入_兩向紅燈十五秒() {
        let mut m = fixed();
        run(&mut m, 5, q(3, 3));
        assert!(m.request_pedestrian());
        assert!(!m.request_pedestrian(), "連續按壓不重複排入");
        assert!(m.pedestrian_pending());

        let states = run(&mut m, 25 + 3 + 1 + 15 + 1 + 1, q(3, 3));
        assert_eq!(
            phases(&states),
            vec![
                ("南北綠", 24),
                ("南北黃", 3),
                ("全紅", 1),
                ("行人", 15),
                ("全紅", 1),
                ("東西綠", 2),
            ]
        );
        for s in states.iter().filter(|s| s.pedestrian_walk()) {
            assert_eq!(s.lamp(NS), Lamp::Red);
            assert_eq!(s.lamp(EW), Lamp::Red);
        }
        assert!(!m.pedestrian_pending());
    }

    #[test]
    fn 行人時相中再按不排入_也不連續給兩次() {
        let mut m = fixed();
        m.request_pedestrian();
        run(&mut m, 30 + 3 + 1 + 2, q(1, 1));
        assert!(m.state().pedestrian_walk());
        assert!(!m.request_pedestrian(), "行人時相進行中不排入");

        // 行人時相結束後的全紅期間再按：要等下一次車輛綠燈之後才給
        run(&mut m, 13, q(1, 1));
        assert_eq!(m.state(), SignalState::AllRed { remaining: 1 });
        assert!(m.request_pedestrian());
        m.tick(q(1, 1));
        assert_eq!(m.state(), SignalState::EastWestGreen { remaining: 30 });
        assert!(m.pedestrian_pending());
    }

    #[test]
    fn 救護車_對向綠燈時_黃燈全紅過渡後優先_結束後補償被中斷方向() {
        let mut m = smart();
        run(&mut m, 2, q(6, 6)); // 南北綠才 2 秒，還沒到最小綠燈
        let left = m.state().remaining();
        assert_eq!(left, 28);

        let (d, _) = m.request_ambulance(EW);
        assert_eq!(d, AmbulanceDecision::Preempting);
        assert_eq!(m.state(), SignalState::NorthSouthYellow { remaining: 3 });

        let states = run(&mut m, 3 + 1 + 15 + 3 + 1, q(6, 6));
        assert_eq!(
            phases(&states),
            vec![
                ("南北黃", 2),
                ("全紅", 1),
                ("救護東西", 15),
                ("東西黃", 3),
                ("全紅", 1),
                ("南北綠", 1),
            ]
        );
        // 補償：max(正常算出的 10 + 6×2 = 22, 被中斷時剩 28) = 28
        assert_eq!(m.state(), SignalState::NorthSouthGreen { remaining: 28 });
    }

    #[test]
    fn 救護車_方向已是綠燈_直接延長至十五秒() {
        let mut m = smart();
        run(&mut m, 4, q(6, 6));
        let (d, fx) = m.request_ambulance(NS);
        assert_eq!(d, AmbulanceDecision::Extended);
        let want = SignalState::AmbulancePriority {
            direction: NS,
            remaining: 15,
        };
        assert_eq!(m.state(), want);
        assert_eq!(fx, vec![Effect::Entered(want)]);

        // 沒有黃燈中斷；結束後輪到東西
        let states = run(&mut m, 15 + 3 + 1, q(6, 6));
        assert_eq!(
            phases(&states),
            vec![("救護南北", 14), ("南北黃", 3), ("全紅", 1), ("東西綠", 1)]
        );
    }

    #[test]
    fn 救護車_黃燈或全紅期間觸發_過渡完成後直接給綠燈() {
        // 黃燈期間
        let mut m = fixed_with_priority();
        run(&mut m, 31, q(2, 2));
        assert_eq!(m.state(), SignalState::NorthSouthYellow { remaining: 2 });
        m.request_ambulance(NS);
        let states = run(&mut m, 2 + 1 + 1, q(2, 2));
        assert_eq!(
            phases(&states),
            vec![("南北黃", 1), ("全紅", 1), ("救護南北", 2)]
        );

        // 全紅期間
        let mut m = fixed_with_priority();
        run(&mut m, 33, q(2, 2));
        assert_eq!(m.state(), SignalState::AllRed { remaining: 1 });
        m.request_ambulance(EW);
        m.tick(q(2, 2));
        assert_eq!(
            m.state(),
            SignalState::AmbulancePriority {
                direction: EW,
                remaining: 15
            }
        );
        // 正常週期本來就輪到東西：救護車結束後直接接東西綠，不多一次黃燈
        let states = run(&mut m, 16, q(2, 2));
        assert_eq!(phases(&states), vec![("救護東西", 14), ("東西綠", 2)]);
    }

    fn fixed_with_priority() -> Machine {
        Machine::new(
            TimingConfig {
                fixed_mode_ambulance_priority: true,
                ..TimingConfig::default()
            },
            Mode::Fixed,
        )
    }

    #[test]
    fn 救護車_行人時相期間觸發_縮短至最少五秒() {
        let mut m = smart();
        m.request_pedestrian();
        // 南北綠 30（初始）→ 黃 3 → 全紅 1 → 行人
        run(&mut m, 30 + 3 + 1, None);
        assert_eq!(m.state(), SignalState::PedestrianPhase { remaining: 15 });
        run(&mut m, 2, None);
        m.request_ambulance(NS);
        assert_eq!(m.state(), SignalState::PedestrianPhase { remaining: 3 });
        let states = run(&mut m, 3 + 1 + 1, None);
        assert_eq!(
            phases(&states),
            vec![("行人", 2), ("全紅", 1), ("救護南北", 2)]
        );

        // 已經走超過 5 秒：立刻結束行人時相
        let mut m = smart();
        m.request_pedestrian();
        run(&mut m, 34 + 8, None);
        assert_eq!(m.state(), SignalState::PedestrianPhase { remaining: 7 });
        m.request_ambulance(EW);
        assert_eq!(m.state(), SignalState::AllRed { remaining: 1 });
    }

    #[test]
    fn 救護車通過訊號提前結束優先時相() {
        let mut m = smart();
        run(&mut m, 2, q(6, 6));
        m.request_ambulance(EW);
        run(&mut m, 4 + 2, q(6, 6));
        assert_eq!(
            m.state(),
            SignalState::AmbulancePriority {
                direction: EW,
                remaining: 13
            }
        );
        let fx = m.ambulance_passed();
        assert_eq!(
            fx[0],
            Effect::AmbulanceEnded {
                direction: EW,
                passed: true
            }
        );
        assert_eq!(m.state(), SignalState::EastWestYellow { remaining: 3 });
    }

    #[test]
    fn 優先序_救護車大於行人大於提前切換() {
        let mut m = smart();
        m.request_pedestrian();
        run(&mut m, 2, q(6, 6));
        m.request_ambulance(EW);
        // 黃 3 → 全紅 1 → 救護車（不是行人）
        let states = run(&mut m, 5, q(6, 20));
        assert_eq!(
            phases(&states),
            vec![("南北黃", 2), ("全紅", 1), ("救護東西", 2)]
        );
        assert!(m.pedestrian_pending(), "行人還在排");
        // 救護車結束 → 黃 → 全紅 → 行人（排在回到南北綠之前）
        let states = run(&mut m, 13 + 3 + 1 + 1, q(6, 20));
        assert_eq!(
            states.last().unwrap(),
            &SignalState::PedestrianPhase { remaining: 15 }
        );
    }

    #[test]
    fn 固定配時是對照組_不做救護車優先() {
        let mut m = fixed();
        run(&mut m, 5, q(3, 3));
        let before = m.state();
        let (d, fx) = m.request_ambulance(EW);
        assert_eq!(d, AmbulanceDecision::NotPrioritized);
        assert!(fx.is_empty());
        assert_eq!(m.state(), before);
        assert!(!m.prioritizes_ambulance());
    }

    #[test]
    fn 尚未輪到就通過的救護車取消排入的優先() {
        let mut m = fixed_with_priority();
        run(&mut m, 31, q(2, 2));
        m.request_ambulance(EW);
        m.ambulance_passed();
        let states = run(&mut m, 3, q(2, 2));
        assert_eq!(
            states.last().unwrap(),
            &SignalState::EastWestGreen { remaining: 30 }
        );
    }

    #[test]
    fn reset_回到初始狀態並清掉請求() {
        let mut m = smart();
        m.request_pedestrian();
        run(&mut m, 2, q(6, 6));
        m.request_ambulance(EW);
        m.reset();
        assert_eq!(m.state(), SignalState::NorthSouthGreen { remaining: 30 });
        assert!(!m.pedestrian_pending());
        assert_eq!(m.mode(), Mode::Smart);
    }

    /// 安全性：不管怎麼亂按，都不會出現衝突的綠燈，也不會沒有黃燈與全紅就換方向。
    #[test]
    fn 安全不變量_隨機操作一萬秒() {
        for seed in 0..20u64 {
            let mut rng = SimRng::new(seed, 9);
            let mut m = smart();
            let mut prev = m.state();
            for t in 0..10_000 {
                let queues = if rng.next_f64() < 0.1 {
                    None
                } else {
                    q(
                        (rng.next_f64() * 25.0) as u32,
                        (rng.next_f64() * 25.0) as u32,
                    )
                };
                let roll = rng.next_f64();
                if roll < 0.02 {
                    m.request_pedestrian();
                } else if roll < 0.04 {
                    let dir = if rng.next_f64() < 0.5 { NS } else { EW };
                    m.request_ambulance(dir);
                } else if roll < 0.05 {
                    m.ambulance_passed();
                } else if roll < 0.055 {
                    m.set_mode(if rng.next_f64() < 0.5 {
                        Mode::Fixed
                    } else {
                        Mode::Smart
                    });
                }
                // 指令可能立刻改變狀態，指令後與 tick 後各檢查一次
                for step in 0..2 {
                    if step == 1 {
                        m.tick(queues);
                    }
                    let cur = m.state();
                    let ctx = format!("seed={seed} t={t} {prev:?} -> {cur:?}");

                    // 1. 兩個方向不會同時不是紅燈
                    assert!(
                        cur.lamp(NS) == Lamp::Red || cur.lamp(EW) == Lamp::Red,
                        "{ctx}"
                    );
                    // 2. 行人通行時兩向都是紅燈
                    if cur.pedestrian_walk() {
                        assert!(
                            cur.lamp(NS) == Lamp::Red && cur.lamp(EW) == Lamp::Red,
                            "{ctx}"
                        );
                    }
                    for dir in [NS, EW] {
                        // 3. 綠燈不會直接變紅燈，中間一定有黃燈
                        assert!(
                            !(prev.lamp(dir) == Lamp::Green && cur.lamp(dir) == Lamp::Red),
                            "{ctx}"
                        );
                        // 4. 黃燈之後一定是紅燈（全紅），不會回綠燈
                        assert!(
                            !(prev.lamp(dir) == Lamp::Yellow && cur.lamp(dir) == Lamp::Green),
                            "{ctx}"
                        );
                        // 5. 由紅轉綠之前，上一秒必須是全紅淨空（且沒有行人在走）
                        if prev.lamp(dir) == Lamp::Red && cur.lamp(dir) == Lamp::Green {
                            assert!(matches!(prev, SignalState::AllRed { .. }), "{ctx}");
                        }
                    }
                    // 6. 剩餘秒數永遠在合理範圍
                    assert!(cur.remaining() <= 60, "{ctx}");
                    prev = cur;
                }
            }
        }
    }
}
