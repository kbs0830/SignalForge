//! 號誌狀態機（規格 6.1–6.4，推廣成多時相）。
//!
//! 純邏輯：不碰網路、不碰時鐘，每呼叫一次 [`Machine::tick`] 代表過了一秒。
//! 即時模式由單一 Tokio task 擁有它；實驗批次直接在迴圈裡呼叫，兩邊是同一份決策。
//!
//! 每個路口一台 [`Machine`]：建構時給路口、車道配置（→ [`signalforge_shared::geo::phases`] 的時相清單）與配時參數。
//! 時相以索引表示（索引 ＝ [`signalforge_shared::geo::phases`] 清單的位置）。時相放行的是**動線**（來向 × 去向）：
//! 現況 4 個時相（frontage｜off_ramp｜main｜left，平面側車道與下匝道分開放行）、
//! 改善後 4 個（main｜left｜frontage｜off_ramp），其中 `left` 是被連接段供車的主線的
//! 左轉專用時相（改善後附帶下匝道與平面側車道的右轉箭頭）。
//!
//! - **固定配時**：每個時相 `fixed_green_s` 輪轉（`left` 用 `fixed_left_green_s`）；E 路口比 W 晚 `fixed_offset_s`（連動），
//!   初始狀態是把固定週期往前快轉「週期 − 相位差」秒；相位差之後被改時，由外面在 W 回到 P0 綠燈起點時
//!   呼叫 [`Machine::align_fixed_offset`] 對齊（跳轉）。
//! - **智慧配時**：依 [`Obs`]（每個時相的有效需求、連接段優先時相）決定綠燈秒數與切換；
//!   需求為 0 的時相跳過（不給綠燈也不給黃燈），全部為 0 時留在目前綠燈；
//!   回堵感知已經反映在有效需求上（見 `coord`）。連接段優先：下一個綠燈優先給該時相、不被提前切換；
//!   綠燈秒數照需求算（不強制給滿），清空了照樣提早結束。
//!   提前切換只在「別的時相擠（> 門檻）而本時相已經不擠（≤ 門檻）」時發生，兩邊都擠就各自把綠燈走完。
//! - **下匝道回堵保護**（只有智慧配時）：下匝道任一車道的排隊達到「每車道停等區容量 × `ramp_priority_ratio`」時，
//!   `off_ramp` 以外的時相滿最短綠燈就可以提前結束，選下一個時相時 `off_ramp` 優先，目的是不讓下匝道的車
//!   排出停等區、回堵到國道。優先序：救護車 ＞ 被跳過的補償 ＞ 匝道回堵保護 ＞ 連接段優先 ＞ 一般輪轉。
//! - **行人**：現況（Before）＝行人時相（全紅 `pedestrian_s`）；改善後（After）＝立刻讓右轉動線停 `ped_hold_s` 秒。
//! - **救護車**：固定配時不優先；被中斷的時相補償綠燈；結束後若正常週期本來就輪到同一時相就直接接綠燈。

use serde::{Deserialize, Serialize};
use signalforge_shared::geo::{self, Junction, Layout};
use signalforge_shared::{Mode, SignalState};

/// 配時參數。預設值即規格定案值。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TimingConfig {
    pub yellow_s: u8,
    pub all_red_s: u8,
    /// 最小綠燈。提前切換與提早結束都要先滿足它（救護車除外）。
    pub min_green_s: u8,
    /// 智慧配時的最長綠燈。
    pub smart_max_green_s: u8,
    /// 智慧配時：`green = clamp(base + 時相需求 × per_vehicle, min, smart_max)`。
    /// 時相需求 = 該時相**主要動線**所在車道（混合車道整條算）裡排最長的車道台數，回堵時通往連接段的車道不算。
    pub base_green_s: u8,
    pub per_vehicle_s: u8,
    /// 固定配時每個時相的綠燈秒數（左轉專用時相 `left` 除外）。
    pub fixed_green_s: u8,
    /// 固定配時左轉專用時相的綠燈秒數。**模型假設**：沒有取得交通局的時制計畫。
    pub fixed_left_green_s: u8,
    /// 固定配時時 E 路口比 W 路口晚幾秒（連動）；預設 10 ≈ 連接段行駛時間。
    pub fixed_offset_s: u8,
    /// 別的時相的需求超過這個台數、而本時相的需求已不超過它，就提前切換（滿最短綠燈後）。
    pub early_switch_queue: u32,
    /// 本時相清空時，是否要別的時相有車（或有行人在等）才提早結束。
    /// 全部都沒車時留在綠燈，避免空轉切換。
    pub early_end_requires_demand: bool,
    /// 連接段優先：被連接段供車的來向排隊 ≥ 連接段容量的這個比例，就優先給它所在的時相（由 `coord` 判斷）。
    pub link_priority_ratio: f64,
    /// 下匝道回堵保護：某路口下匝道任一車道的排隊 ≥ 該配置下的每車道停等區容量 × 這個比例，就讓 `off_ramp` 時相優先
    /// （只有智慧配時；固定配時是對照組）。0.7 的理由：停等區還剩 30% 時就要開始放，
    /// 留一個黃燈加全紅（4 秒）的時間讓匝道綠燈來得及亮，而不是等到塞滿才反應。**設計值，不依實驗結果調整。**
    pub ramp_priority_ratio: f64,
    pub pedestrian_s: u8,
    /// 救護車來時行人時相最少要走完的秒數。
    pub pedestrian_min_s: u8,
    /// 改善後的行人觸動：右轉動線停止的秒數（與感知層的 `ped_hold_s` 同一個值）。
    pub ped_hold_s: u8,
    /// 救護車優先綠燈的上限；收到通過訊號後不是立刻結束（見 `ambulance_clear_s`）。
    pub ambulance_green_s: u8,
    /// 收到「救護車通過停止線」後，優先綠燈再維持幾秒才結束。感知層在救護車從隊首放行那一秒就回報通過，
    /// 但救護車從停止線起步到完全開出路口方框還要幾秒：畫面實測（空車道、`scene_tests` 的
    /// `救護車空車道開出方框的秒數`）從通過回報起約 5.7 秒，加 1.3 秒餘裕取 7 秒。
    /// 不留的話優先時相立刻轉黃燈，別的來向的綠燈會在救護車還在方框裡的時候亮起。0 ＝ 立刻結束（舊行為）。
    pub ambulance_clear_s: u8,
    /// 固定配時是否也做救護車優先。預設不做：固定配時是純對照組。
    pub fixed_mode_ambulance_priority: bool,
}

impl Default for TimingConfig {
    fn default() -> Self {
        Self {
            yellow_s: 3,
            all_red_s: 1,
            min_green_s: 10,
            smart_max_green_s: 60,
            base_green_s: 10,
            per_vehicle_s: 2,
            fixed_green_s: 30,
            fixed_left_green_s: 15,
            fixed_offset_s: 10,
            early_switch_queue: 15,
            early_end_requires_demand: true,
            link_priority_ratio: 0.6,
            ramp_priority_ratio: 0.7,
            pedestrian_s: 15,
            pedestrian_min_s: 5,
            ped_hold_s: 12,
            ambulance_green_s: 15,
            ambulance_clear_s: 7,
            fixed_mode_ambulance_priority: false,
        }
    }
}

impl TimingConfig {
    /// 載入設定時的檢查；錯誤訊息直接給人看。
    pub fn validate(&self) -> Result<(), String> {
        for (name, v) in [
            ("yellow_s", self.yellow_s),
            ("min_green_s", self.min_green_s),
            ("fixed_green_s", self.fixed_green_s),
            ("fixed_left_green_s", self.fixed_left_green_s),
            ("smart_max_green_s", self.smart_max_green_s),
            ("pedestrian_s", self.pedestrian_s),
            ("ped_hold_s", self.ped_hold_s),
            ("ambulance_green_s", self.ambulance_green_s),
        ] {
            if v == 0 {
                return Err(format!("{name} 必須至少 1 秒"));
            }
        }
        if self.smart_max_green_s < self.min_green_s {
            return Err(format!(
                "smart_max_green_s（{}）不可小於 min_green_s（{}）",
                self.smart_max_green_s, self.min_green_s
            ));
        }
        if !self.link_priority_ratio.is_finite() || !(0.0..=1.0).contains(&self.link_priority_ratio)
        {
            return Err(format!(
                "link_priority_ratio 必須在 0–1 之間（目前 {}）",
                self.link_priority_ratio
            ));
        }
        if !self.ramp_priority_ratio.is_finite() || !(0.0..=1.0).contains(&self.ramp_priority_ratio)
        {
            return Err(format!(
                "ramp_priority_ratio 必須在 0–1 之間（目前 {}）",
                self.ramp_priority_ratio
            ));
        }
        for (name, green) in [
            ("fixed_green_s", self.fixed_green_s),
            ("fixed_left_green_s", self.fixed_left_green_s),
        ] {
            if u16::from(green) + u16::from(self.yellow_s) + u16::from(self.all_red_s) > 250 {
                return Err(format!("{name} 加黃燈與全紅不可超過 250 秒"));
            }
        }
        Ok(())
    }
}

/// 一個路口這一秒的觀測（由 `coord` 從兩個路口與連接段算出）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Obs {
    /// 每個時相的有效需求（主要動線所在車道的最長排隊台數；通往已滿連接段的車道不算）。索引 ＝ 時相索引。
    pub demand: Vec<u32>,
    /// 連接段優先：這個路口被連接段供車的來向排隊太長時，要優先服務的時相
    /// （該來向的直行時相與左轉時相裡，關鍵車道較長的那一個）。
    pub priority_phase: Option<usize>,
    /// 下匝道回堵保護：這個路口下匝道有車道的排隊已達停等區容量的 `ramp_priority_ratio` 時，是 `off_ramp` 時相的索引。
    pub ramp_priority: Option<usize>,
}

impl Obs {
    #[cfg_attr(not(test), allow(dead_code))] // 只有測試用
    pub fn new(demand: Vec<u32>) -> Self {
        Self {
            demand,
            priority_phase: None,
            ramp_priority: None,
        }
    }

    /// 下匝道回堵保護啟動，`phase` 是 `off_ramp` 時相。
    #[must_use]
    #[cfg_attr(not(test), allow(dead_code))] // 只有測試用
    pub fn with_ramp(mut self, phase: usize) -> Self {
        self.ramp_priority = Some(phase);
        self
    }

    #[must_use]
    #[cfg_attr(not(test), allow(dead_code))] // 只有測試用
    pub fn with_priority(mut self, phase: usize) -> Self {
        self.priority_phase = Some(phase);
        self
    }

    fn demand_of(&self, phase: usize) -> u32 {
        self.demand.get(phase).copied().unwrap_or(0)
    }
}

/// 狀態機對外通知的事。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// 進入新狀態。
    Entered(SignalState),
    /// 別的時相排隊過長，提前切換。`from` 是被切掉的時相，`cross_queue` 是別的時相的最大需求。
    EarlySwitch { from: usize, cross_queue: u32 },
    /// 本時相已清空，提早結束綠燈。
    EarlyEnd { phase: usize },
    /// 智慧配時跳過沒有需求的時相（不給綠燈也不給黃燈）。
    Skipped { phase: usize },
    /// 連接段優先：下一個綠燈優先給這個時相。
    LinkPriority { phase: usize },
    /// 下匝道回堵保護：下一個綠燈優先給 `off_ramp` 時相。
    RampPriority { phase: usize },
    /// 下匝道回堵保護：`from` 時相滿最短綠燈就提前結束，讓 `off_ramp` 優先。
    RampSwitch { from: usize, ramp: usize },
    /// 救護車優先結束。`passed` 為真代表收到通過訊號，否則是時間到。
    AmbulanceEnded { phase: usize, passed: bool },
    /// 被救護車中斷的時相拿到補償綠燈。
    Compensated { phase: usize, green_s: u8 },
}

/// 救護車請求的處理結果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AmbulanceDecision {
    /// 已是該時相綠燈，直接延長成優先時相。
    Extended,
    /// 已開始過渡（黃燈→全紅），之後給該時相綠燈。
    Preempting,
    /// 目前模式不做救護車優先（固定配時對照組）。
    NotPrioritized,
}

/// 行人按鈕的處理結果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PedestrianDecision {
    /// 現況：排入行人時相，下一次全紅後插入。
    Queued,
    /// 改善後：右轉動線立刻開始停止。
    HoldStarted,
    /// 已排入、行人時相進行中或已在停止中：視為受理，不重複。
    AlreadyActive,
}

#[derive(Debug, Clone)]
pub struct Machine {
    junction: Junction,
    layout: Layout,
    n_phases: usize,
    /// 左轉專用時相的索引（固定配時用它自己的綠燈秒數）。
    left_phase: Option<usize>,
    cfg: TimingConfig,
    mode: Mode,
    state: SignalState,
    /// 目前狀態的總長度（秒），給進度條用。
    phase_total_s: u8,
    /// 目前狀態已經過了幾秒。
    elapsed_s: u8,
    /// 過渡結束後，正常週期輪到哪個時相綠燈。
    next_green: usize,
    pedestrian_pending: bool,
    /// 上一次車輛綠燈之後是否已經給過行人時相（不連續給兩次）。
    pedestrian_served: bool,
    /// 改善後的行人停止剩餘秒數。
    ped_hold_left_s: u8,
    ambulance_pending: Option<usize>,
    /// 已收到救護車通過訊號、優先綠燈正在做最後的清空（`ambulance_clear_s`）。
    ambulance_clearing: bool,
    /// 被救護車中斷的時相與當時剩餘的綠燈秒數。
    compensation: Option<(usize, u8)>,
    /// 最近一次 tick 拿到的觀測；感知離線為 `None`。
    obs: Option<Obs>,
    /// 被連接段優先跳過、之後要補上的時相（避免被連續跳過而餓死）。
    owed: Vec<bool>,
}

impl Machine {
    /// 建構並回到初始狀態（時相 0 綠燈）。E 路口在固定配時下，初始狀態是固定週期快轉「週期 − 相位差」秒。
    pub fn new(junction: Junction, layout: Layout, cfg: TimingConfig, mode: Mode) -> Self {
        let phase_defs = geo::phases(junction, layout);
        let n_phases = phase_defs.len().max(1);
        let mut m = Self {
            junction,
            layout,
            n_phases,
            left_phase: phase_defs.iter().position(|p| p.key == geo::LEFT_PHASE_KEY),
            cfg,
            mode,
            state: SignalState::AllRed { remaining: 1 },
            phase_total_s: 1,
            elapsed_s: 0,
            next_green: 0,
            pedestrian_pending: false,
            pedestrian_served: false,
            ped_hold_left_s: 0,
            ambulance_pending: None,
            ambulance_clearing: false,
            compensation: None,
            obs: None,
            owed: vec![false; n_phases],
        };
        m.reset();
        m
    }

    /// 回到初始狀態：時相 0 綠燈，清掉所有排入的請求。模式保留。
    pub fn reset(&mut self) {
        self.obs = None;
        self.compensation = None;
        let green = self.green_len(0).0;
        self.state = SignalState::green(0, green);
        self.phase_total_s = green;
        self.elapsed_s = 0;
        self.next_green = self.rotation_next(0);
        self.pedestrian_pending = false;
        self.pedestrian_served = false;
        self.ped_hold_left_s = 0;
        self.ambulance_pending = None;
        self.ambulance_clearing = false;
        self.owed = vec![false; self.n_phases];
        if self.junction == Junction::E && self.mode == Mode::Fixed {
            self.align_fixed_offset();
        }
    }

    pub const fn state(&self) -> SignalState {
        self.state
    }

    #[cfg_attr(not(test), allow(dead_code))] // 只有測試用
    pub const fn layout(&self) -> Layout {
        self.layout
    }

    #[cfg_attr(not(test), allow(dead_code))] // 只有測試用
    pub const fn n_phases(&self) -> usize {
        self.n_phases
    }

    /// 執行中改配時。綠燈秒數在時相開始時才算（[`Self::green_len`]），所以目前進行中的時相不受影響，
    /// 從下一個時相開始生效；相位差的對齊由外面在 W 回到 P0 綠燈起點時呼叫 [`Self::align_fixed_offset`]。
    pub fn set_timing(&mut self, fixed_green_s: u8, smart_max_green_s: u8, fixed_offset_s: u8) {
        self.cfg.fixed_green_s = fixed_green_s;
        self.cfg.smart_max_green_s = smart_max_green_s;
        self.cfg.fixed_offset_s = fixed_offset_s;
    }

    pub const fn phase_total_s(&self) -> u8 {
        self.phase_total_s
    }

    #[cfg_attr(not(test), allow(dead_code))] // 只有測試用
    pub const fn mode(&self) -> Mode {
        self.mode
    }

    pub const fn pedestrian_pending(&self) -> bool {
        self.pedestrian_pending
    }

    /// 改善後的行人停止剩餘秒數（發給感知層的 `ped_hold_s`）。
    pub const fn ped_hold_left_s(&self) -> u8 {
        self.ped_hold_left_s
    }

    /// 這個模式是否做救護車優先。
    pub const fn prioritizes_ambulance(&self) -> bool {
        matches!(self.mode, Mode::Smart) || self.cfg.fixed_mode_ambulance_priority
    }

    /// 固定配時時，某時相的綠燈秒數。
    fn fixed_green_of(&self, phase: usize) -> u8 {
        if self.left_phase == Some(phase) {
            self.cfg.fixed_left_green_s
        } else {
            self.cfg.fixed_green_s
        }
    }

    /// 固定週期長度（秒）：每個時相的綠燈＋黃燈＋全紅。
    pub fn fixed_cycle_s(&self) -> u32 {
        (0..self.n_phases)
            .map(|p| {
                u32::from(self.fixed_green_of(p))
                    + u32::from(self.cfg.yellow_s)
                    + u32::from(self.cfg.all_red_s)
            })
            .sum()
    }

    /// 切換模式。綠燈長度在下一個時相開始時才重算；提前切換規則立即依新模式判斷。
    pub fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
    }

    /// 把固定配時的狀態對齊到「W 的固定週期往前快轉 週期 − 相位差 秒」（也就是 E 比 W 晚相位差秒）。
    /// 只對 E 有意義；W 呼叫時什麼都不做。救護車優先進行中不跳轉，回傳 `false`。
    pub fn align_fixed_offset(&mut self) -> bool {
        if self.junction != Junction::E {
            return false;
        }
        if self.ambulance_pending.is_some() || matches!(self.state, SignalState::Ambulance { .. }) {
            return false;
        }
        let cycle = self.fixed_cycle_s().max(1);
        let lag = u32::from(self.cfg.fixed_offset_s) % cycle;
        if lag == 0 {
            // 沒有相位差：與 W 同步，回到時相 0 綠燈起點
            let green = self.fixed_green_of(0);
            self.state = SignalState::green(0, green);
            self.phase_total_s = green;
            self.elapsed_s = 0;
            self.next_green = self.rotation_next(0);
            self.pedestrian_served = false;
            return true;
        }
        let mut scratch = Machine::new(
            Junction::W,
            self.layout,
            TimingConfig {
                fixed_offset_s: 0,
                ..self.cfg.clone()
            },
            Mode::Fixed,
        );
        for _ in 0..(cycle - lag) {
            scratch.tick(None);
        }
        self.state = scratch.state;
        self.phase_total_s = scratch.phase_total_s;
        self.elapsed_s = scratch.elapsed_s;
        self.next_green = scratch.next_green;
        self.pedestrian_served = false;
        true
    }

    /// 行人按鈕。
    pub fn request_pedestrian(&mut self) -> PedestrianDecision {
        match self.layout {
            Layout::Before => {
                if self.pedestrian_pending || self.state.pedestrian_walk() {
                    PedestrianDecision::AlreadyActive
                } else {
                    self.pedestrian_pending = true;
                    PedestrianDecision::Queued
                }
            }
            Layout::After => {
                if self.ped_hold_left_s > 0 {
                    PedestrianDecision::AlreadyActive
                } else {
                    self.ped_hold_left_s = self.cfg.ped_hold_s;
                    PedestrianDecision::HoldStarted
                }
            }
        }
    }

    /// 救護車請求（規格 6.3）：`phase` 是救護車要通過的時相。
    pub fn request_ambulance(&mut self, phase: usize) -> (AmbulanceDecision, Vec<Effect>) {
        let mut fx = Vec::new();
        if !self.prioritizes_ambulance() {
            return (AmbulanceDecision::NotPrioritized, fx);
        }
        let phase = phase.min(self.n_phases - 1);
        let decision = match self.state {
            SignalState::Green {
                phase: cur,
                remaining,
            } => {
                let current = usize::from(cur);
                if current == phase {
                    // 已是綠燈：直接延長至優先秒數，結束後輪到下一個時相
                    self.next_green = self.rotation_next(phase);
                    self.enter(
                        SignalState::Ambulance {
                            phase: cur,
                            remaining: self.cfg.ambulance_green_s,
                        },
                        &mut fx,
                    );
                    AmbulanceDecision::Extended
                } else {
                    // 中斷別的時相：不等最小綠燈，立刻黃燈；之後回來補償
                    self.compensation = Some((current, remaining));
                    self.next_green = current;
                    self.ambulance_pending = Some(phase);
                    self.enter(SignalState::yellow(cur, self.cfg.yellow_s), &mut fx);
                    AmbulanceDecision::Preempting
                }
            }
            SignalState::Yellow { .. } | SignalState::AllRed { .. } => {
                // 過渡中：等過渡完成後直接給救護車時相綠燈
                self.ambulance_pending = Some(phase);
                AmbulanceDecision::Preempting
            }
            SignalState::Pedestrian { remaining } => {
                // 行人時相縮短到至少走完最小秒數
                self.ambulance_pending = Some(phase);
                let must_stay = self.cfg.pedestrian_min_s.saturating_sub(self.elapsed_s);
                let shortened = remaining.min(must_stay);
                if shortened == 0 {
                    self.enter(self.all_red(), &mut fx);
                } else {
                    self.state = SignalState::Pedestrian {
                        remaining: shortened,
                    };
                }
                AmbulanceDecision::Preempting
            }
            SignalState::Ambulance { phase: cur, .. } => {
                if usize::from(cur) == phase {
                    self.state = SignalState::Ambulance {
                        phase: cur,
                        remaining: self.cfg.ambulance_green_s,
                    };
                    self.phase_total_s = self.cfg.ambulance_green_s;
                    self.elapsed_s = 0;
                    AmbulanceDecision::Extended
                } else {
                    self.ambulance_pending = Some(phase);
                    AmbulanceDecision::Preempting
                }
            }
        };
        (decision, fx)
    }

    /// 救護車已通過這個路口：結束優先時相；若還沒輪到就取消排入的優先。
    pub fn ambulance_passed(&mut self) -> Vec<Effect> {
        let mut fx = Vec::new();
        if let SignalState::Ambulance { phase, remaining } = self.state {
            if self.cfg.ambulance_clear_s == 0 {
                self.end_ambulance(usize::from(phase), true, &mut fx);
            } else if !self.ambulance_clearing {
                // 綠燈再維持 `ambulance_clear_s` 秒（已經剩得更少就照剩的），讓救護車開出方框
                self.ambulance_clearing = true;
                let left = remaining.min(self.cfg.ambulance_clear_s);
                self.state = SignalState::Ambulance {
                    phase,
                    remaining: left,
                };
            }
        } else {
            self.ambulance_pending = None;
        }
        fx
    }

    /// 推進一秒。`obs` 是最新的觀測（各時相有效需求、連接段優先）；
    /// 感知離線時傳 `None`，這時智慧配時改用固定秒數、不做提前切換與跳過。
    pub fn tick(&mut self, obs: Option<&Obs>) -> Vec<Effect> {
        let mut fx = Vec::new();
        self.obs = obs.cloned();
        self.elapsed_s = self.elapsed_s.saturating_add(1);
        self.ped_hold_left_s = self.ped_hold_left_s.saturating_sub(1);
        let remaining = self.state.remaining().saturating_sub(1);

        match self.state {
            SignalState::Green { phase, .. } => {
                let p = usize::from(phase);
                self.state = SignalState::green(phase, remaining);
                self.green_tick(p, remaining, &mut fx);
            }
            SignalState::Yellow { phase, .. } => {
                self.state = SignalState::yellow(phase, remaining);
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
            SignalState::Pedestrian { .. } => {
                self.state = SignalState::Pedestrian { remaining };
                if remaining == 0 {
                    self.enter(self.all_red(), &mut fx);
                }
            }
            SignalState::Ambulance { phase, .. } => {
                self.state = SignalState::Ambulance { phase, remaining };
                if remaining == 0 {
                    let passed = self.ambulance_clearing;
                    self.end_ambulance(usize::from(phase), passed, &mut fx);
                }
            }
        }
        fx
    }

    /// 綠燈中的一秒：決定要不要結束、結束後接哪個時相。
    fn green_tick(&mut self, p: usize, remaining: u8, fx: &mut Vec<Effect>) {
        let smart_obs = if self.mode == Mode::Smart {
            self.obs.clone()
        } else {
            None
        };
        if remaining == 0 {
            // 時間到：固定配時／感知離線照輪轉；智慧配時跳過沒有需求的時相，全部沒有就留在目前綠燈
            let next = match &smart_obs {
                Some(obs) => self.choose_next(p, obs, fx),
                None => Some(self.rotation_next(p)),
            };
            match next {
                Some(next) => self.end_green(p, next, fx),
                None if self.pedestrian_pending && !self.pedestrian_served => {
                    // 沒有別的需求但有行人在等：結束後插入行人時相，再回到同一時相
                    self.end_green(p, p, fx);
                }
                None => {
                    // 留在目前綠燈：重新算一段綠燈（不經黃燈）
                    let green = self.green_len(p).0;
                    self.state = SignalState::green(p as u8, green);
                    self.phase_total_s = green;
                    self.elapsed_s = 0;
                }
            }
            return;
        }
        let Some(obs) = smart_obs else {
            return;
        };
        if self.elapsed_s < self.cfg.min_green_s {
            return;
        }
        // 下匝道回堵保護：下匝道排隊快排出停等區了，別的時相滿最短綠燈就讓出來。
        // 與下面一般的提前切換同一條教訓（PLAN 定案 #56）：本時相自己也擠（超過門檻）時不提前讓出，
        // 否則下匝道長期壓在門檻上（過載）時，其他時相每輪都只拿到最短綠燈，放行量掉到約等於到達量、佇列退不掉。
        // 這時下匝道仍在「選下一個時相」時有優先（見 choose_next），只是不打斷正在放行的擠時相。
        if let Some(ramp) = obs.ramp_priority.filter(|&r| {
            r != p && r < self.n_phases && obs.demand_of(p) <= self.cfg.early_switch_queue
        }) {
            fx.push(Effect::RampSwitch { from: p, ramp });
            let next = self.choose_next(p, &obs, fx).unwrap_or(ramp);
            self.end_green(p, next, fx);
            return;
        }
        let own = obs.demand_of(p);
        // 連接段優先的時相與還在保護中的 off_ramp：不被提前切換
        // （但本時相清空時照樣提早結束，不佔著綠燈）
        let protected = obs.priority_phase == Some(p) || obs.ramp_priority == Some(p);
        let (cross_phase, cross) = (0..self.n_phases)
            .filter(|&q| q != p)
            .map(|q| (q, obs.demand_of(q)))
            .max_by_key(|&(_, d)| d)
            .unwrap_or((p, 0));
        // 提前切換只在「別的時相擠、本時相已經不擠」時發生。
        // 兩邊都擠（都超過門檻）時提前切換只會讓每個時相都只拿到最短綠燈，
        // 每個時相 14 秒裡有 4 秒是黃燈與全紅，放行量約等於到達量，積壓的佇列永遠退不掉。
        if cross > self.cfg.early_switch_queue && own <= self.cfg.early_switch_queue && !protected {
            fx.push(Effect::EarlySwitch {
                from: p,
                cross_queue: cross,
            });
            let next = self.choose_next(p, &obs, fx).unwrap_or(cross_phase);
            self.end_green(p, next, fx);
        } else if own == 0
            && (!self.cfg.early_end_requires_demand
                || cross > 0
                || (self.pedestrian_pending && !self.pedestrian_served))
        {
            fx.push(Effect::EarlyEnd { phase: p });
            let next = self.choose_next(p, &obs, fx).unwrap_or_else(|| {
                if cross > 0 {
                    cross_phase
                } else {
                    self.rotation_next(p)
                }
            });
            self.end_green(p, next, fx);
        }
    }

    fn end_green(&mut self, p: usize, next: usize, fx: &mut Vec<Effect>) {
        self.next_green = next;
        self.enter(SignalState::yellow(p as u8, self.cfg.yellow_s), fx);
    }

    /// 智慧配時：目前時相 `p` 結束後接哪個時相。`None` ＝ 別的時相都沒有需求，留在目前綠燈。
    ///
    /// 順序：先補上被優先規則跳過的時相 → 下匝道回堵保護的 `off_ramp` → 連接段優先時相 → 輪轉順序裡第一個有需求的時相。
    fn choose_next(&mut self, p: usize, obs: &Obs, fx: &mut Vec<Effect>) -> Option<usize> {
        let order: Vec<usize> = (1..self.n_phases)
            .map(|k| (p + k) % self.n_phases)
            .collect();
        // 沿輪轉順序先把沒有需求的時相標成跳過（只記到第一個有需求的為止，之後要看選誰）
        let wanted: Vec<usize> = order
            .iter()
            .copied()
            .filter(|&q| obs.demand_of(q) > 0)
            .collect();
        let chosen = if let Some(&owed) = wanted.iter().find(|&&q| self.owed[q]) {
            owed
        } else if let Some(ramp) = obs
            .ramp_priority
            .filter(|&q| q != p && q < self.n_phases && wanted.contains(&q))
        {
            // 下匝道回堵保護：跳過輪轉順序裡排在前面的時相，記下它們欠一次
            for &q in &wanted {
                if q == ramp {
                    break;
                }
                self.owed[q] = true;
            }
            fx.push(Effect::RampPriority { phase: ramp });
            ramp
        } else if let Some(prio) = obs.priority_phase.filter(|&q| q != p && q < self.n_phases) {
            // 連接段優先：跳過輪轉順序裡排在前面的時相，記下它們欠一次
            for &q in &wanted {
                if q == prio {
                    break;
                }
                self.owed[q] = true;
            }
            fx.push(Effect::LinkPriority { phase: prio });
            prio
        } else {
            *wanted.first()?
        };
        // 輪轉順序裡排在選中者前面、而且沒有需求的時相就是被跳過的
        for &q in &order {
            if q == chosen {
                break;
            }
            if obs.demand_of(q) == 0 {
                fx.push(Effect::Skipped { phase: q });
            }
        }
        Some(chosen)
    }

    /// 輪轉順序的下一個時相（固定配時用）。
    const fn rotation_next(&self, p: usize) -> usize {
        (p + 1) % self.n_phases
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
        if matches!(state, SignalState::Green { .. }) {
            self.pedestrian_served = false;
        }
        fx.push(Effect::Entered(state));
    }

    /// 全紅結束後接什麼。優先序：救護車 > 已排入的行人時相 > 正常週期。
    fn after_clearance(&mut self, fx: &mut Vec<Effect>) {
        if let Some(phase) = self.ambulance_pending.take() {
            self.enter(
                SignalState::Ambulance {
                    phase: phase as u8,
                    remaining: self.cfg.ambulance_green_s,
                },
                fx,
            );
        } else if self.pedestrian_pending && !self.pedestrian_served {
            self.pedestrian_pending = false;
            self.pedestrian_served = true;
            self.enter(
                SignalState::Pedestrian {
                    remaining: self.cfg.pedestrian_s,
                },
                fx,
            );
        } else {
            self.enter_green(self.next_green, fx);
        }
    }

    fn enter_green(&mut self, phase: usize, fx: &mut Vec<Effect>) {
        let (green_s, compensated) = self.green_len(phase);
        if compensated {
            self.compensation = None;
            fx.push(Effect::Compensated { phase, green_s });
        }
        self.owed[phase] = false;
        self.enter(SignalState::green(phase as u8, green_s), fx);
    }

    fn end_ambulance(&mut self, phase: usize, passed: bool, fx: &mut Vec<Effect>) {
        self.ambulance_clearing = false;
        fx.push(Effect::AmbulanceEnded { phase, passed });
        let continues = self.next_green == phase
            && self.ambulance_pending.is_none()
            && !(self.pedestrian_pending && !self.pedestrian_served);
        if continues {
            // 正常週期本來就輪到這個時相：同一股車流繼續走，不需要黃燈與全紅
            self.enter_green(phase, fx);
        } else {
            self.enter(SignalState::yellow(phase as u8, self.cfg.yellow_s), fx);
        }
    }

    /// 綠燈秒數，在時相開始時算一次，時相中不因排隊變化延長。
    /// 回傳 (秒數, 是否套用了補償)。
    fn green_len(&self, phase: usize) -> (u8, bool) {
        let c = &self.cfg;
        let base = match (self.mode, &self.obs) {
            (Mode::Smart, Some(obs)) => {
                let wanted = u32::from(c.base_green_s)
                    + obs
                        .demand_of(phase)
                        .saturating_mul(u32::from(c.per_vehicle_s));
                wanted.clamp(u32::from(c.min_green_s), u32::from(c.smart_max_green_s)) as u8
            }
            _ => self.fixed_green_of(phase),
        };
        match self.compensation {
            Some((p, left)) if p == phase => (
                base.max(left).min(
                    c.smart_max_green_s
                        .max(c.fixed_green_s)
                        .max(c.fixed_left_green_s),
                ),
                true,
            ),
            _ => (base, false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use signalforge_shared::geo::{Arm, Dest};
    use signalforge_shared::rng::SimRng;

    /// After：4 時相（0 main 中正一路直行、1 left 左轉專用＋右轉箭頭、2 frontage 平面側車道、3 off_ramp 下匝道）。
    /// Before：4 時相（0 frontage、1 off_ramp、2 main、3 left）。
    fn mk(junction: Junction, layout: Layout, mode: Mode) -> Machine {
        Machine::new(junction, layout, TimingConfig::default(), mode)
    }

    fn fixed() -> Machine {
        mk(Junction::W, Layout::After, Mode::Fixed)
    }

    fn smart() -> Machine {
        mk(Junction::W, Layout::After, Mode::Smart)
    }

    fn obs(demand: &[u32]) -> Option<Obs> {
        Some(Obs::new(demand.to_vec()))
    }

    /// 跑 n 秒，回傳每秒結束時的狀態。
    fn run(m: &mut Machine, n: usize, o: Option<&Obs>) -> Vec<SignalState> {
        (0..n)
            .map(|_| {
                m.tick(o);
                m.state()
            })
            .collect()
    }

    /// 把每秒狀態壓成「(狀態種類, 持續秒數)」方便比對。
    fn runs(states: &[SignalState]) -> Vec<(String, usize)> {
        let name = |s: &SignalState| match s {
            SignalState::Green { phase, .. } => format!("綠{phase}"),
            SignalState::Yellow { phase, .. } => format!("黃{phase}"),
            SignalState::AllRed { .. } => "全紅".to_owned(),
            SignalState::Pedestrian { .. } => "行人".to_owned(),
            SignalState::Ambulance { phase, .. } => format!("救護{phase}"),
        };
        let mut out: Vec<(String, usize)> = Vec::new();
        for s in states {
            let n = name(s);
            match out.last_mut() {
                Some((last, count)) if *last == n => *count += 1,
                _ => out.push((n, 1)),
            }
        }
        out
    }

    fn r(list: &[(&str, usize)]) -> Vec<(String, usize)> {
        list.iter().map(|(n, c)| ((*n).to_owned(), *c)).collect()
    }

    #[test]
    fn 固定配時_四時相_左轉專用十五秒_其餘三十秒_黃燈三秒_全紅一秒() {
        let mut m = fixed();
        assert_eq!(m.state(), SignalState::green(0, 30));
        // 週期 (30+3+1) + (15+3+1) + 2 × (30+3+1) = 121 秒；第 30 秒結束時已轉黃，所以綠燈在紀錄中佔 29 格
        let states = run(&mut m, 121, None);
        assert_eq!(
            runs(&states),
            r(&[
                ("綠0", 29),
                ("黃0", 3),
                ("全紅", 1),
                ("綠1", 15),
                ("黃1", 3),
                ("全紅", 1),
                ("綠2", 30),
                ("黃2", 3),
                ("全紅", 1),
                ("綠3", 30),
                ("黃3", 3),
                ("全紅", 1),
                ("綠0", 1),
            ])
        );
        assert_eq!(m.state(), SignalState::green(0, 30));
        assert_eq!(m.fixed_cycle_s(), 121);
    }

    // ───────────── 下匝道回堵保護（智慧配時專用）─────────────

    /// 現況的 off_ramp 時相編號（phases_before：frontage、off_ramp、main、left）。
    const BEFORE_RAMP: usize = 1;

    fn green_phases(states: &[SignalState]) -> Vec<u8> {
        let mut out: Vec<u8> = Vec::new();
        for s in states {
            if let SignalState::Green { phase, .. } = s
                && out.last() != Some(phase)
            {
                out.push(*phase);
            }
        }
        out
    }

    #[test]
    fn 下匝道回堵保護_排隊達門檻_目前時相滿最短綠燈就提早切到下匝道() {
        let mut m = mk(Junction::W, Layout::Before, Mode::Smart);
        // 時相 0（平面側車道）有少量需求、別的沒有；下匝道排隊已達停等區容量的七成
        let o = Obs::new(vec![3, 0, 0, 0]).with_ramp(BEFORE_RAMP);
        let mut effects = Vec::new();
        let mut states = Vec::new();
        for _ in 0..16 {
            effects.extend(m.tick(Some(&o)));
            states.push(m.state());
        }
        // 最短綠燈 10 秒內不切換（綠燈第 1 到 9 秒都還是時相 0）
        assert!(
            states[..9]
                .iter()
                .all(|s| matches!(s, SignalState::Green { phase: 0, .. })),
            "{states:?}"
        );
        assert!(
            effects
                .iter()
                .any(|e| matches!(e, Effect::RampSwitch { from: 0, ramp: 1 })),
            "{effects:?}"
        );
        // 黃燈與全紅之後，下一個綠燈就是下匝道（沒有保護時時相 0 要到 30 秒或需求清空才結束）
        assert_eq!(green_phases(&states), vec![0, 1]);
    }

    #[test]
    fn 下匝道回堵保護_排隊沒達門檻就照一般規則_不提早切換() {
        let mut m = mk(Junction::W, Layout::Before, Mode::Smart);
        let o = Obs::new(vec![3, 0, 0, 0]);
        let mut effects = Vec::new();
        for _ in 0..16 {
            effects.extend(m.tick(Some(&o)));
        }
        assert!(
            !effects
                .iter()
                .any(|e| matches!(e, Effect::RampSwitch { .. } | Effect::RampPriority { .. })),
            "{effects:?}"
        );
    }

    #[test]
    fn 下匝道回堵保護_固定配時不受影響() {
        // 固定配時不看感知資料：有沒有回堵保護的 Obs，每秒的燈號都一樣
        let mut with = mk(Junction::W, Layout::Before, Mode::Fixed);
        let mut without = mk(Junction::W, Layout::Before, Mode::Fixed);
        let o = Obs::new(vec![3, 30, 3, 3]).with_ramp(BEFORE_RAMP);
        let a = run(&mut with, 300, Some(&o));
        let b = run(&mut without, 300, None);
        assert_eq!(a, b);
    }

    #[test]
    fn 下匝道回堵保護_持續壓在門檻上_其他時相仍輪得到綠燈() {
        // 下匝道一直在門檻上（最壞情況）、各時相都有少量需求：1200 秒內每個時相都至少拿到綠燈，
        // 不會因為下匝道優先而讓別的時相餓死（欠的時相由 owed 補回）。
        let mut m = mk(Junction::W, Layout::Before, Mode::Smart);
        let o = Obs::new(vec![3, 3, 3, 3]).with_ramp(BEFORE_RAMP);
        let states = run(&mut m, 1200, Some(&o));
        let greens = green_phases(&states);
        for p in 0..4u8 {
            assert!(
                greens.iter().filter(|&&g| g == p).count() >= 3,
                "時相 {p} 在 1200 秒內綠燈次數太少：{greens:?}"
            );
        }
    }

    #[test]
    fn 下匝道回堵保護_本時相自己也擠就不打斷() {
        let mut m = mk(Junction::W, Layout::Before, Mode::Smart);
        // 時相 0 自己也擠（超過 early_switch_queue = 15）：不提早讓出
        let o = Obs::new(vec![30, 3, 0, 0]).with_ramp(BEFORE_RAMP);
        let mut effects = Vec::new();
        let mut states = Vec::new();
        for _ in 0..25 {
            effects.extend(m.tick(Some(&o)));
            states.push(m.state());
        }
        assert!(
            !effects
                .iter()
                .any(|e| matches!(e, Effect::RampSwitch { .. })),
            "{effects:?}"
        );
        assert!(
            states
                .iter()
                .all(|s| matches!(s, SignalState::Green { phase: 0, .. }))
        );
    }

    #[test]
    fn 固定配時_現況四時相_週期一百二十一秒() {
        // 現況：平面側車道 → 下匝道 → 中正路直行 → 左轉專用，各放行一次（不再有「側向合併放行」的 side 時相）
        let mut m = mk(Junction::W, Layout::Before, Mode::Fixed);
        assert_eq!(m.n_phases(), 4);
        let states = run(&mut m, 121, None);
        assert_eq!(
            runs(&states),
            r(&[
                ("綠0", 29),
                ("黃0", 3),
                ("全紅", 1),
                ("綠1", 30),
                ("黃1", 3),
                ("全紅", 1),
                ("綠2", 30),
                ("黃2", 3),
                ("全紅", 1),
                ("綠3", 15),
                ("黃3", 3),
                ("全紅", 1),
                ("綠0", 1),
            ])
        );
        assert_eq!(m.fixed_cycle_s(), 121);
    }

    #[test]
    fn 固定配時_左轉專用秒數可設定_並影響週期與_e_的相位差() {
        let cfg = TimingConfig {
            fixed_left_green_s: 20,
            ..TimingConfig::default()
        };
        let mut w = Machine::new(Junction::W, Layout::After, cfg.clone(), Mode::Fixed);
        assert_eq!(w.fixed_cycle_s(), 126);
        let states = run(&mut w, 60, None);
        assert!(
            runs(&states).iter().any(|(n, c)| n == "綠1" && *c == 20),
            "{:?}",
            runs(&states)
        );
        // E 仍然比 W 晚 fixed_offset_s（週期變成 126 秒也一樣）
        let mut w2 = Machine::new(Junction::W, Layout::After, cfg.clone(), Mode::Fixed);
        let mut e2 = Machine::new(Junction::E, Layout::After, cfg, Mode::Fixed);
        let ws = run(&mut w2, 400, None);
        let es = run(&mut e2, 400, None);
        for t in 0..390 {
            assert_eq!(es[t + 10], ws[t], "t={t}");
        }
    }

    #[test]
    fn 固定配時_e_路口比_w_晚相位差秒() {
        let mut w = fixed();
        let mut e = mk(Junction::E, Layout::After, Mode::Fixed);
        // E 的初始狀態 ＝ 週期往前快轉 121 − 10 = 111 秒：時相 3 從第 87 秒開始，已過 24 秒，還剩 6 秒（共 30）
        assert_eq!(e.state(), SignalState::green(3, 6));
        // W 在 t 秒的狀態，E 在 t + 10 秒會是同一個狀態：用「W 的紀錄延後 10 秒」對照 E
        let ws = run(&mut w, 300, None);
        let es = run(&mut e, 300, None);
        for t in 0..290 {
            assert_eq!(es[t + 10], ws[t], "t={t}");
        }
        // 相位差 0：與 W 同步
        let cfg = TimingConfig {
            fixed_offset_s: 0,
            ..TimingConfig::default()
        };
        let e0 = Machine::new(Junction::E, Layout::After, cfg, Mode::Fixed);
        assert_eq!(e0.state(), SignalState::green(0, 30));
        // 智慧配時不用相位差：與 W 同樣從時相 0 開始
        let es = mk(Junction::E, Layout::After, Mode::Smart);
        assert_eq!(es.state(), SignalState::green(0, 30));
    }

    #[test]
    fn 相位差被改後_由外面對齊_e_跳到對應位置() {
        let mut e = mk(Junction::E, Layout::Before, Mode::Fixed);
        run(&mut e, 7, None);
        e.set_timing(30, 60, 20);
        assert!(e.align_fixed_offset());
        // 四時相週期 121：快轉 121 − 20 = 101 秒 → 時相 2 從第 68 秒開始，已過 33 秒（綠 30＋黃 3），落在全紅
        assert!(
            !matches!(e.state(), SignalState::Green { .. }),
            "{:?}",
            e.state()
        );
        e.set_timing(30, 60, 30);
        assert!(e.align_fixed_offset());
        // 快轉 121 − 30 = 91 秒 → 時相 2 已過 23 秒，還剩 7
        assert_eq!(e.state(), SignalState::green(2, 7));
        // W 呼叫對齊沒有作用
        let mut w = fixed();
        assert!(!w.align_fixed_offset());
        // 救護車優先進行中不跳轉
        let mut a = mk(Junction::E, Layout::After, Mode::Fixed);
        a.set_mode(Mode::Smart);
        a.request_ambulance(0);
        a.set_mode(Mode::Fixed);
        assert!(!a.align_fixed_offset());
    }

    #[test]
    fn 固定配時秒數改了_從下一個時相開始生效() {
        let mut m = fixed();
        run(&mut m, 5, None);
        m.set_timing(45, 60, 10);
        assert_eq!(m.state().remaining(), 25, "進行中的時相不變");
        // 下一個時相是左轉專用：它用 fixed_left_green_s，不受 fixed_green_s 影響
        let states = run(&mut m, 25 + 3 + 1 + 1, None);
        assert_eq!(states.last().unwrap(), &SignalState::green(1, 14));
        // 再下一個時相才吃到新的 45 秒
        run(&mut m, 14 + 3 + 1 + 1, None);
        assert_eq!(m.state(), SignalState::green(2, 44));
    }

    #[test]
    fn 智慧配時_綠燈秒數公式與上下限() {
        // green = clamp(10 + 需求 × 2, 10, 60)，在時相開始時依當下需求算一次
        for (queue, want) in [(1, 12), (5, 20), (25, 60), (40, 60)] {
            let mut m = smart();
            // 時相 0 沒需求、時相 1 有需求：滿最小綠燈就提早結束，換時相 1
            let o = obs(&[0, queue, 0]);
            let states = run(&mut m, 14, o.as_ref());
            assert_eq!(
                states.last().copied().unwrap(),
                SignalState::green(1, want),
                "queue={queue}"
            );
        }
    }

    #[test]
    fn 智慧配時_需求為零的時相跳過_不給綠燈也不給黃燈() {
        let mut m = smart();
        // 時相 1 沒需求、時相 2 有：時相 0 提早結束後直接去時相 2
        let o = obs(&[0, 0, 6]);
        let mut fx = Vec::new();
        let mut states = Vec::new();
        for _ in 0..14 {
            fx.extend(m.tick(o.as_ref()));
            states.push(m.state());
        }
        assert!(fx.contains(&Effect::Skipped { phase: 1 }), "{fx:?}");
        assert_eq!(m.state(), SignalState::green(2, 22));
        // 整段過程沒有出現時相 1 的綠燈或黃燈
        assert!(states.iter().all(|s| s.phase() != Some(1)));
    }

    #[test]
    fn 智慧配時_左轉專用時相沒有左轉車就跳過_有車才給綠燈() {
        // 時相 1 ＝ left。沒有左轉車：時相 0 提早結束後直接去時相 2，不給 left 綠燈也不給黃燈
        let mut m = smart();
        let o = obs(&[0, 0, 6, 0]);
        let mut fx = Vec::new();
        let mut states = Vec::new();
        for _ in 0..14 {
            fx.extend(m.tick(o.as_ref()));
            states.push(m.state());
        }
        assert!(fx.contains(&Effect::Skipped { phase: 1 }), "{fx:?}");
        assert!(states.iter().all(|s| s.phase() != Some(1)));
        assert_eq!(m.state(), SignalState::green(2, 22));
        // 有左轉車（5 台）：輪到 left，綠燈 = 10 + 5 × 2 = 20
        let mut m = smart();
        let o = obs(&[0, 5, 6, 0]);
        let states = run(&mut m, 14, o.as_ref());
        assert_eq!(states.last().copied(), Some(SignalState::green(1, 20)));
    }

    #[test]
    fn 智慧配時_連接段優先可以指定左轉專用時相() {
        let mut m = smart();
        // 時相 0 綠燈中；left 是優先時相，輪轉順序裡排在它前面沒有別的時相
        // 但時相 2、3 也有需求：優先時相先走，不被提前切換
        let o = Some(Obs::new(vec![3, 6, 4, 4]).with_priority(1));
        let mut fx = Vec::new();
        let mut first_green = None;
        for _ in 0..40 {
            for e in m.tick(o.as_ref()) {
                if first_green.is_none()
                    && let Effect::Entered(SignalState::Green { phase, .. }) = e
                {
                    first_green = Some(phase);
                }
                fx.push(e);
            }
        }
        assert_eq!(first_green, Some(1));
        // 優先時相是 2：跳過輪轉裡排在前面的 left（欠一次），下一輪補上
        let mut m = smart();
        let o = Some(Obs::new(vec![3, 6, 4, 4]).with_priority(2));
        let mut greens = Vec::new();
        for _ in 0..400 {
            m.tick(o.as_ref());
            if let Some(p) = m.state().green_phase()
                && greens.last() != Some(&p)
            {
                greens.push(p);
            }
        }
        assert_eq!(
            &greens[..3],
            &[0, 2, 1],
            "left 被跳過一次，之後補上：{greens:?}"
        );
    }

    #[test]
    fn 智慧配時_全部沒需求時留在目前綠燈不空轉() {
        let mut m = smart();
        let o = obs(&[0, 0, 0]);
        // 跑過一整個綠燈長度：不轉黃，只是重新算一段綠燈
        let states = run(&mut m, 120, o.as_ref());
        assert!(
            states
                .iter()
                .all(|s| matches!(s, SignalState::Green { phase: 0, .. })),
            "{:?}",
            runs(&states)
        );

        // 關掉這個設定就照字面：本時相清空即結束（輪轉到下一個）
        let cfg = TimingConfig {
            early_end_requires_demand: false,
            ..TimingConfig::default()
        };
        let mut m = Machine::new(Junction::W, Layout::After, cfg, Mode::Smart);
        let states = run(&mut m, 12, o.as_ref());
        assert_eq!(runs(&states), r(&[("綠0", 9), ("黃0", 3)]));
    }

    #[test]
    fn 智慧配時_回堵時東行無有效需求_提早結束讓給別的時相() {
        // 連接段已滿時，W 時相 0 的關鍵車道隊首要進連接段，有效需求算 0（見 coord）；
        // 別的時相有車：滿最小綠燈（10 秒）就提早結束
        let mut m = smart();
        let o = obs(&[0, 5, 0]);
        let mut fx = Vec::new();
        for _ in 0..12 {
            fx.extend(m.tick(o.as_ref()));
        }
        assert!(fx.contains(&Effect::EarlyEnd { phase: 0 }), "{fx:?}");
        assert!(matches!(m.state(), SignalState::Yellow { phase: 0, .. }));
        // 沒滿最小綠燈前不會結束
        let mut m = smart();
        let states = run(&mut m, 9, o.as_ref());
        assert!(
            states
                .iter()
                .all(|s| matches!(s, SignalState::Green { phase: 0, .. }))
        );
    }

    #[test]
    fn 別的時相超過十五輛提前切換_但要滿足最小綠燈() {
        let mut m = smart();
        let o = obs(&[8, 16, 0]);
        let states = run(&mut m, 12, o.as_ref());
        assert_eq!(runs(&states), r(&[("綠0", 9), ("黃0", 3)]));

        // 剛好 15 輛不觸發
        let mut m = smart();
        let o = obs(&[8, 15, 0]);
        let states = run(&mut m, 29, o.as_ref());
        assert_eq!(runs(&states), r(&[("綠0", 29)]));
    }

    #[test]
    fn 固定配時不做提前切換() {
        let mut m = fixed();
        let o = obs(&[0, 40, 40]);
        let states = run(&mut m, 29, o.as_ref());
        assert_eq!(runs(&states), r(&[("綠0", 29)]));
    }

    #[test]
    fn 連接段優先_下一個綠燈優先給該時相_綠燈照需求算_不被提前切換() {
        let mut m = smart();
        // 時相 0 綠燈中，時相 1、2 都有需求；連接段優先指定時相 2（跳過輪轉順序裡的時相 1）
        let o = Some(Obs::new(vec![3, 4, 4]).with_priority(2));
        let mut fx = Vec::new();
        for _ in 0..40 {
            fx.extend(m.tick(o.as_ref()));
        }
        assert!(fx.contains(&Effect::LinkPriority { phase: 2 }), "{fx:?}");
        let first_green = fx
            .iter()
            .filter_map(|e| match e {
                Effect::Entered(SignalState::Green { phase, remaining }) => {
                    Some((*phase, *remaining))
                }
                _ => None,
            })
            .next();
        // 優先只決定順序，綠燈秒數照需求算（10 + 4×2 = 18），不再一律給滿上限
        assert_eq!(first_green, Some((2, 18)));

        // 優先時相綠燈中，別的時相排隊再長也不提前切換（本時相的需求還在）
        let mut m = smart();
        while m.state().green_phase() != Some(2) {
            m.tick(o.as_ref());
        }
        let strong = Some(Obs::new(vec![30, 30, 6]).with_priority(2));
        let states = run(&mut m, 12, strong.as_ref());
        assert!(
            states
                .iter()
                .all(|s| matches!(s, SignalState::Green { phase: 2, .. })),
            "{:?}",
            runs(&states)
        );
    }

    #[test]
    fn 連接段優先的時相清空了照樣提早結束_不佔著綠燈() {
        // 優先時相沒有需求（佇列已清空）、別的時相有車：滿最小綠燈就結束
        let mut m = smart();
        let o = Some(Obs::new(vec![0, 6, 0]).with_priority(0));
        let states = run(&mut m, 12, o.as_ref());
        assert_eq!(runs(&states), r(&[("綠0", 9), ("黃0", 3)]));
    }

    #[test]
    fn 兩邊都擠時不提前切換_各自把算好的綠燈走完() {
        // 本時相 20 輛、別的時相 40 輛：兩邊都超過門檻，提前切換只會讓每個時相都只拿到最短綠燈，
        // 每個時相 14 秒裡有 4 秒是黃燈與全紅，放行量約等於到達量、佇列退不掉
        let mut m = smart();
        let o = obs(&[20, 40, 0]);
        let states = run(&mut m, 29, o.as_ref());
        assert_eq!(runs(&states), r(&[("綠0", 29)]));
        // 本時相只剩門檻以下（15 輛）、別的時相仍超過門檻，才提前切換
        let mut m = smart();
        let states = run(&mut m, 12, obs(&[15, 40, 0]).as_ref());
        assert_eq!(runs(&states), r(&[("綠0", 9), ("黃0", 3)]));
    }

    #[test]
    fn 連接段優先_被跳過的時相下一輪一定補上_不會餓死() {
        let mut m = smart();
        let o = Some(Obs::new(vec![3, 5, 5]).with_priority(0));
        // 目前在時相 0；優先時相就是 0 → 別的時相照輪轉。把狀態推進，觀察三個時相都有被服務到
        let mut seen = [false; 3];
        for _ in 0..600 {
            m.tick(o.as_ref());
            if let Some(p) = m.state().green_phase() {
                seen[usize::from(p)] = true;
            }
        }
        assert_eq!(seen, [true, true, true]);
    }

    #[test]
    fn 感知離線時智慧配時改用固定秒數() {
        let mut m = smart();
        let states = run(&mut m, 121, None);
        assert_eq!(
            runs(&states),
            r(&[
                ("綠0", 29),
                ("黃0", 3),
                ("全紅", 1),
                ("綠1", 15),
                ("黃1", 3),
                ("全紅", 1),
                ("綠2", 30),
                ("黃2", 3),
                ("全紅", 1),
                ("綠3", 30),
                ("黃3", 3),
                ("全紅", 1),
                ("綠0", 1),
            ])
        );
    }

    #[test]
    fn 綠燈秒數在時相中不因需求增加而延長() {
        let mut m = smart();
        run(&mut m, 14, obs(&[0, 5, 0]).as_ref()); // 時相 1 綠 20 秒開始
        assert_eq!(m.state(), SignalState::green(1, 20));
        let o = obs(&[3, 30, 3]);
        let states = run(&mut m, 20, o.as_ref());
        assert_eq!(runs(&states)[0], ("綠1".to_owned(), 19));
        assert_eq!(states[19], SignalState::yellow(1, 3));
    }

    #[test]
    fn 行人_現況是行人時相_下一次全紅後插入_全紅十五秒() {
        let mut m = mk(Junction::W, Layout::Before, Mode::Fixed);
        run(&mut m, 5, None);
        assert_eq!(m.request_pedestrian(), PedestrianDecision::Queued);
        assert_eq!(
            m.request_pedestrian(),
            PedestrianDecision::AlreadyActive,
            "連續按壓不重複排入"
        );
        assert!(m.pedestrian_pending());

        let states = run(&mut m, 25 + 3 + 1 + 15 + 1 + 1, None);
        assert_eq!(
            runs(&states),
            r(&[
                ("綠0", 24),
                ("黃0", 3),
                ("全紅", 1),
                ("行人", 15),
                ("全紅", 1),
                ("綠1", 2),
            ])
        );
        // 行人時相整個路口全紅：放行遮罩為空
        for s in states.iter().filter(|s| s.pedestrian_walk()) {
            assert!(geo::release_mask(Junction::W, Layout::Before, s).is_empty());
        }
        assert!(!m.pedestrian_pending());
        assert_eq!(m.ped_hold_left_s(), 0, "現況不用停止右轉的計時");
    }

    #[test]
    fn 行人_行人時相中再按不排入_也不連續給兩次() {
        let mut m = mk(Junction::W, Layout::Before, Mode::Fixed);
        m.request_pedestrian();
        run(&mut m, 30 + 3 + 1 + 2, None);
        assert!(m.state().pedestrian_walk());
        assert_eq!(m.request_pedestrian(), PedestrianDecision::AlreadyActive);

        // 行人時相結束後的全紅期間再按：要等下一次車輛綠燈之後才給
        run(&mut m, 13, None);
        assert_eq!(m.state(), SignalState::AllRed { remaining: 1 });
        assert_eq!(m.request_pedestrian(), PedestrianDecision::Queued);
        m.tick(None);
        // 現況第一個時相（平面側車道）之後輪到下匝道（固定 30 秒）
        assert_eq!(m.state(), SignalState::green(1, 30));
        assert!(m.pedestrian_pending());
    }

    #[test]
    fn 行人_改善後立刻停止右轉動線十二秒_不等時相切換_再按視為受理() {
        let mut m = fixed();
        run(&mut m, 5, None);
        let before = m.state();
        assert_eq!(m.request_pedestrian(), PedestrianDecision::HoldStarted);
        assert_eq!(m.ped_hold_left_s(), 12);
        assert_eq!(m.state(), before, "號誌時相完全不受影響");
        assert!(!m.pedestrian_pending());
        // 已在停止中再按：視為受理，不重新計時
        run(&mut m, 4, None);
        assert_eq!(m.ped_hold_left_s(), 8);
        assert_eq!(m.request_pedestrian(), PedestrianDecision::AlreadyActive);
        assert_eq!(m.ped_hold_left_s(), 8);
        // 倒數到 0 之後可以再按
        run(&mut m, 8, None);
        assert_eq!(m.ped_hold_left_s(), 0);
        assert_eq!(m.request_pedestrian(), PedestrianDecision::HoldStarted);
        // 發給感知層的 JunctionSignal 帶剩餘秒數
        let js = signalforge_shared::JunctionSignal::new(
            Junction::W,
            Layout::After,
            m.state(),
            m.ped_hold_left_s(),
        );
        assert_eq!(js.ped_hold_s, 12);
    }

    #[test]
    fn 救護車_別的時相綠燈時_黃燈全紅過渡後優先_結束後補償被中斷時相() {
        let mut m = smart();
        let o = obs(&[6, 6, 6]);
        run(&mut m, 2, o.as_ref()); // 時相 0 綠才 2 秒，還沒到最小綠燈
        assert_eq!(m.state().remaining(), 28);

        let (d, _) = m.request_ambulance(2);
        assert_eq!(d, AmbulanceDecision::Preempting);
        assert_eq!(m.state(), SignalState::yellow(0, 3));

        let states = run(&mut m, 3 + 1 + 15 + 3 + 1, o.as_ref());
        assert_eq!(
            runs(&states),
            r(&[
                ("黃0", 2),
                ("全紅", 1),
                ("救護2", 15),
                ("黃2", 3),
                ("全紅", 1),
                ("綠0", 1),
            ])
        );
        // 補償：max(正常算出的 10 + 6×2 = 22, 被中斷時剩 28) = 28
        assert_eq!(m.state(), SignalState::green(0, 28));
    }

    #[test]
    fn 救護車_時相已是綠燈_直接延長至十五秒() {
        let mut m = smart();
        let o = obs(&[6, 6, 6]);
        run(&mut m, 4, o.as_ref());
        let (d, fx) = m.request_ambulance(0);
        assert_eq!(d, AmbulanceDecision::Extended);
        let want = SignalState::Ambulance {
            phase: 0,
            remaining: 15,
        };
        assert_eq!(m.state(), want);
        assert_eq!(fx, vec![Effect::Entered(want)]);

        // 沒有黃燈中斷；結束後輪到下一個時相
        let states = run(&mut m, 15 + 3 + 1, o.as_ref());
        assert_eq!(
            runs(&states),
            r(&[("救護0", 14), ("黃0", 3), ("全紅", 1), ("綠1", 1)])
        );
    }

    fn fixed_with_priority() -> Machine {
        Machine::new(
            Junction::W,
            Layout::After,
            TimingConfig {
                fixed_mode_ambulance_priority: true,
                ..TimingConfig::default()
            },
            Mode::Fixed,
        )
    }

    #[test]
    fn 救護車_黃燈或全紅期間觸發_過渡完成後直接給綠燈() {
        // 黃燈期間
        let mut m = fixed_with_priority();
        run(&mut m, 31, None);
        assert_eq!(m.state(), SignalState::yellow(0, 2));
        m.request_ambulance(0);
        let states = run(&mut m, 2 + 1 + 1, None);
        assert_eq!(runs(&states), r(&[("黃0", 1), ("全紅", 1), ("救護0", 2)]));

        // 全紅期間：正常週期本來就輪到時相 1
        let mut m = fixed_with_priority();
        run(&mut m, 33, None);
        assert_eq!(m.state(), SignalState::AllRed { remaining: 1 });
        m.request_ambulance(1);
        m.tick(None);
        assert_eq!(
            m.state(),
            SignalState::Ambulance {
                phase: 1,
                remaining: 15
            }
        );
        // 救護車結束後直接接時相 1 綠燈，不多一次黃燈（#20）
        let states = run(&mut m, 16, None);
        assert_eq!(runs(&states), r(&[("救護1", 14), ("綠1", 2)]));
    }

    #[test]
    fn 救護車_行人時相期間觸發_縮短至最少五秒() {
        let mut m = mk(Junction::W, Layout::Before, Mode::Smart);
        m.request_pedestrian();
        // 時相 0 綠 30（初始）→ 黃 3 → 全紅 1 → 行人
        run(&mut m, 30 + 3 + 1, None);
        assert_eq!(m.state(), SignalState::Pedestrian { remaining: 15 });
        run(&mut m, 2, None);
        m.request_ambulance(0);
        assert_eq!(m.state(), SignalState::Pedestrian { remaining: 3 });
        let states = run(&mut m, 3 + 1 + 1, None);
        assert_eq!(runs(&states), r(&[("行人", 2), ("全紅", 1), ("救護0", 2)]));

        // 已經走超過 5 秒：立刻結束行人時相
        let mut m = mk(Junction::W, Layout::Before, Mode::Smart);
        m.request_pedestrian();
        run(&mut m, 34 + 8, None);
        assert_eq!(m.state(), SignalState::Pedestrian { remaining: 7 });
        m.request_ambulance(1);
        assert_eq!(m.state(), SignalState::AllRed { remaining: 1 });
    }

    #[test]
    fn 救護車通過訊號提前結束優先時相() {
        let mut m = smart();
        let o = obs(&[6, 6, 6]);
        run(&mut m, 2, o.as_ref());
        m.request_ambulance(2);
        run(&mut m, 4 + 2, o.as_ref());
        assert_eq!(
            m.state(),
            SignalState::Ambulance {
                phase: 2,
                remaining: 13
            }
        );
        // 通過訊號：綠燈不是立刻結束，再留 `ambulance_clear_s`（7 秒）讓救護車開出方框
        let fx = m.ambulance_passed();
        assert!(fx.is_empty());
        assert_eq!(
            m.state(),
            SignalState::Ambulance {
                phase: 2,
                remaining: 7
            }
        );
        let mut ended = None;
        for k in 1..=7 {
            let fx = m.tick(o.as_ref());
            if let Some(e) = fx
                .iter()
                .find(|e| matches!(e, Effect::AmbulanceEnded { .. }))
            {
                ended = Some((k, *e));
            }
        }
        assert_eq!(
            ended,
            Some((
                7,
                Effect::AmbulanceEnded {
                    phase: 2,
                    passed: true
                }
            ))
        );
        assert_eq!(m.state(), SignalState::yellow(2, 3));
    }

    #[test]
    fn 優先序_救護車大於行人大於提前切換() {
        let mut m = mk(Junction::W, Layout::Before, Mode::Smart);
        m.request_pedestrian();
        let o = obs(&[6, 6]);
        run(&mut m, 2, o.as_ref());
        m.request_ambulance(1);
        // 黃 3 → 全紅 1 → 救護車（不是行人）
        let o2 = obs(&[6, 20]);
        let states = run(&mut m, 5, o2.as_ref());
        assert_eq!(runs(&states), r(&[("黃0", 2), ("全紅", 1), ("救護1", 2)]));
        assert!(m.pedestrian_pending(), "行人還在排");
        // 救護車結束 → 黃 → 全紅 → 行人（排在回到時相 0 綠燈之前）
        let states = run(&mut m, 13 + 3 + 1 + 1, o2.as_ref());
        assert_eq!(
            states.last().unwrap(),
            &SignalState::Pedestrian { remaining: 15 }
        );
    }

    #[test]
    fn 固定配時是對照組_不做救護車優先() {
        let mut m = fixed();
        run(&mut m, 5, None);
        let before = m.state();
        let (d, fx) = m.request_ambulance(1);
        assert_eq!(d, AmbulanceDecision::NotPrioritized);
        assert!(fx.is_empty());
        assert_eq!(m.state(), before);
        assert!(!m.prioritizes_ambulance());
    }

    #[test]
    fn 尚未輪到就通過的救護車取消排入的優先() {
        let mut m = fixed_with_priority();
        run(&mut m, 31, None);
        m.request_ambulance(1);
        m.ambulance_passed();
        let states = run(&mut m, 3, None);
        assert_eq!(states.last().unwrap(), &SignalState::green(1, 15));
    }

    #[test]
    fn reset_回到初始狀態並清掉請求() {
        let mut m = smart();
        m.request_pedestrian();
        let o = obs(&[6, 6, 6]);
        run(&mut m, 2, o.as_ref());
        m.request_ambulance(2);
        m.reset();
        assert_eq!(m.state(), SignalState::green(0, 30));
        assert!(!m.pedestrian_pending());
        assert_eq!(m.ped_hold_left_s(), 0);
        assert_eq!(m.mode(), Mode::Smart);
    }

    #[test]
    fn 時相數跟著配置_現況與改善後都是四個() {
        assert_eq!(mk(Junction::W, Layout::Before, Mode::Fixed).n_phases(), 4);
        assert_eq!(mk(Junction::E, Layout::After, Mode::Fixed).n_phases(), 4);
        // 每個時相放行的動線就是 geo 的時相表
        let m = fixed();
        let mask = geo::release_mask(Junction::W, Layout::After, &SignalState::green(3, 5));
        assert!(mask.contains(Arm::OffRamp) && !mask.contains(Arm::Frontage));
        // 左轉專用時相：被供車的 Wb 只有左轉放行，下匝道、平面側車道只有右轉放行
        let left = geo::release_moves(Junction::W, Layout::After, &SignalState::green(1, 5));
        assert!(left.contains(Arm::Wb, Dest::Surface) && !left.contains(Arm::Wb, Dest::West));
        assert!(
            left.contains(Arm::OffRamp, Dest::West) && !left.contains(Arm::OffRamp, Dest::Surface)
        );
        assert!(
            left.contains(Arm::Frontage, Dest::West) && !left.contains(Arm::Frontage, Dest::OnRamp)
        );
        assert_eq!(m.layout(), Layout::After);
    }

    #[test]
    fn 設定驗證() {
        TimingConfig::default().validate().unwrap();
        for bad in [
            TimingConfig {
                smart_max_green_s: 5,
                ..TimingConfig::default()
            },
            TimingConfig {
                link_priority_ratio: 1.5,
                ..TimingConfig::default()
            },
            TimingConfig {
                ped_hold_s: 0,
                ..TimingConfig::default()
            },
            TimingConfig {
                fixed_left_green_s: 0,
                ..TimingConfig::default()
            },
            TimingConfig {
                fixed_left_green_s: 250,
                ..TimingConfig::default()
            },
        ] {
            assert!(bad.validate().is_err());
        }
    }

    /// 安全性：不管怎麼亂按，都不會出現衝突的綠燈，也不會沒有黃燈與全紅就換時相。
    #[test]
    fn 安全不變量_隨機操作一萬秒() {
        for seed in 0..12u64 {
            for (layout, junction) in Layout::ALL
                .into_iter()
                .flat_map(|l| Junction::ALL.into_iter().map(move |j| (l, j)))
            {
                let mut rng = SimRng::new(seed, 9);
                let mut m = mk(junction, layout, Mode::Smart);
                let n = m.n_phases();
                let mut prev = m.state();
                for t in 0..10_000 {
                    let o = if rng.next_f64() < 0.1 {
                        None
                    } else {
                        let mut ob = Obs::new(
                            (0..n)
                                .map(|_| {
                                    if rng.next_f64() < 0.3 {
                                        0
                                    } else {
                                        (rng.next_f64() * 25.0) as u32
                                    }
                                })
                                .collect(),
                        );
                        if rng.next_f64() < 0.2 {
                            ob.priority_phase = Some((rng.next_f64() * n as f64) as usize % n);
                        }
                        Some(ob)
                    };
                    let roll = rng.next_f64();
                    if roll < 0.02 {
                        m.request_pedestrian();
                    } else if roll < 0.04 {
                        m.request_ambulance((rng.next_f64() * n as f64) as usize % n);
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
                            m.tick(o.as_ref());
                        }
                        let cur = m.state();
                        let ctx = format!(
                            "seed={seed} {junction:?} {layout:?} t={t} {prev:?} -> {cur:?}"
                        );

                        // 1. 行人時相整個路口都不放行
                        if cur.pedestrian_walk() {
                            assert!(geo::release_moves(junction, layout, &cur).is_empty());
                        }
                        // 1b. 任何時刻放行集合裡的動線兩兩不衝突（現況也是平面側車道與下匝道分開放行，沒有例外）
                        let released = geo::release_moves(junction, layout, &cur);
                        assert_eq!(geo::first_conflict(junction, released), None, "{ctx}");
                        // 2. 綠燈不會直接變紅燈，中間一定有同時相的黃燈
                        if let Some(p) = prev.green_phase()
                            && cur.green_phase() != Some(p)
                        {
                            assert_eq!(cur, SignalState::yellow(p, 3), "{ctx}");
                        }
                        // 3. 黃燈之後一定是同時相的黃燈延續或全紅，不會回綠燈
                        if let SignalState::Yellow { phase, .. } = prev {
                            assert!(
                                matches!(cur, SignalState::Yellow { phase: q, .. } if q == phase)
                                    || matches!(cur, SignalState::AllRed { .. }),
                                "{ctx}"
                            );
                        }
                        // 4. 換時相（綠燈 A → 綠燈 B）一定先經全紅
                        if let (Some(a), Some(b)) = (prev.green_phase(), cur.green_phase()) {
                            assert_eq!(a, b, "{ctx}");
                        }
                        // 5. 離開全紅的下一個狀態只能是綠燈、救護車、行人
                        // 6. 剩餘秒數永遠在合理範圍
                        assert!(cur.remaining() <= 60, "{ctx}");
                        // 7. 時相索引不會超出時相表
                        if let Some(p) = cur.phase() {
                            assert!(usize::from(p) < n, "{ctx}");
                        }
                        prev = cur;
                    }
                }
            }
        }
    }
}
