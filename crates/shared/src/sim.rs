//! 路口車流模擬核心。
//!
//! Pi 即時模式與桌機實驗批次模式共用這一份：到達、排隊、放行都在這裡算。
//! 每台車逐台建模（FIFO，記到達與駛離時間），平均等待、等待分布、
//! 救護車通過時間都由逐台時間戳算出，不是由排隊總數推估。
//!
//! # 幾何與車道
//!
//! 四個來向（北、南、東、西），南北軸＝北＋南、東西軸＝東＋西；號誌仍是南北、東西兩個時相。
//! 每個來向有 `lanes_per_approach`（1–3）條車道，編號 0 = 最內側（靠分隔島）。
//! 車道用途（[`allowed_lanes`]）：
//!
//! | 車道數 | 左轉 | 直行 | 右轉 |
//! |---|---|---|---|
//! | 1 | 0 | 0 | 0（左／直／右共用） |
//! | 2 | 0 | 0、1 | 1 |
//! | 3 | 0 | 1、2 | 2 |
//!
//! # 到達與放行
//!
//! - 到達：每軸一個 Poisson。情境的 λ 是**每條車道**的到達率，一軸的實際率 = λ × 該軸車道數
//!   （2 × `lanes_per_approach`）。到達台數的亂數串流與舊模型相同；來向、轉向用另外的串流抽。
//! - 放行：綠燈時**每條車道各自計時**，隊首車依自己的間隔放行；綠燈剛亮第一輛要等一個間隔。
//!   許可式左轉：同軸對向來向還有直行或右轉車在排隊時，左轉車的間隔改用 `left_turn_headway_s`。
//!   同一車道 FIFO，所以共用車道的隊首左轉車會擋住後面的直行車。

use std::collections::VecDeque;
use std::ops::Range;

use serde::{Deserialize, Serialize};

use crate::rng::SimRng;
use crate::traffic::TrafficSettings;
use crate::types::{Approach, Direction, PerDir, Scenario, Turn};

/// 亂數串流編號：每種隨機來源各用一條，號誌怎麼切都不會改變到達序列。
/// 0、1 與舊模型相同（到達台數、隨機事件）；2、3 是車道模型新增的。
const STREAM_ARRIVALS: u64 = 0;
const STREAM_EVENTS: u64 = 1;
/// 來向與轉向（每台到達的車抽兩次）。
const STREAM_TURNS: u64 = 2;
/// 救護車停在哪個來向。獨立一條，免得兩種配時的救護車排進去的時機不同而擾動車輛的轉向序列。
const STREAM_AMBULANCE: u64 = 3;

/// 模擬參數。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SimConfig {
    /// 綠燈時每條車道每幾秒放行一輛（規格：2 秒 1 輛，即每條車道 0.5 輛/秒）。
    pub discharge_headway_s: u32,
    /// 突發壅塞持續秒數。
    pub surge_duration_s: u32,
    /// 突發壅塞期間南北向**每條車道**的到達率（輛/秒）。
    pub surge_lambda: f64,
    /// 每秒隨機觸發行人按鈕的機率，0 表示關閉。
    pub random_pedestrian_per_s: f64,
    /// 每秒隨機出現救護車的機率，0 表示關閉。
    pub random_ambulance_per_s: f64,
    /// 每個來向有幾條車道（1–3）。
    pub lanes_per_approach: u8,
    /// 車流量倍率，乘在情境的到達率上（1.0 = 原本的到達率；儀表板的 50–200%）。
    pub volume: f64,
    /// 左轉車占比（0–1）。
    pub turn_left: f64,
    /// 右轉車占比（0–1）；其餘直行。`turn_left + turn_right` 須小於 1。
    pub turn_right: f64,
    /// 許可式左轉：對向還有直行或右轉車在排隊時，左轉車的放行間隔（秒）。
    pub left_turn_headway_s: u32,
}

impl Default for SimConfig {
    fn default() -> Self {
        Self {
            discharge_headway_s: 2,
            surge_duration_s: 60,
            surge_lambda: 0.8,
            random_pedestrian_per_s: 0.0,
            random_ambulance_per_s: 0.0,
            lanes_per_approach: 2,
            volume: 1.0,
            turn_left: 0.20,
            turn_right: 0.15,
            left_turn_headway_s: 4,
        }
    }
}

impl SimConfig {
    pub const MIN_LANES: u8 = 1;
    pub const MAX_LANES: u8 = 3;

    /// 檢查車道與轉向設定；載入設定時呼叫，錯誤訊息直接給人看。
    pub fn validate(&self) -> Result<(), String> {
        if !(Self::MIN_LANES..=Self::MAX_LANES).contains(&self.lanes_per_approach) {
            return Err(format!(
                "lanes_per_approach 必須在 {}–{} 之間（目前 {}）",
                Self::MIN_LANES,
                Self::MAX_LANES,
                self.lanes_per_approach
            ));
        }
        if !self.volume.is_finite() || self.volume <= 0.0 {
            return Err(format!("volume 必須是正數（目前 {}）", self.volume));
        }
        for (name, v) in [
            ("turn_left", self.turn_left),
            ("turn_right", self.turn_right),
        ] {
            if !v.is_finite() || !(0.0..=1.0).contains(&v) {
                return Err(format!("{name} 必須在 0–1 之間（目前 {v}）"));
            }
        }
        if self.turn_left + self.turn_right >= 1.0 {
            return Err(format!(
                "turn_left + turn_right 必須小於 1，剩下的才是直行（目前 {} + {}）",
                self.turn_left, self.turn_right
            ));
        }
        if self.left_turn_headway_s == 0 || self.discharge_headway_s == 0 {
            return Err("放行間隔必須至少 1 秒".to_owned());
        }
        Ok(())
    }
}

/// 轉向可以走哪些車道（車道編號範圍，0 = 最內側）。
///
/// 1 條：左／直／右共用；2 條：0＝左＋直、1＝直＋右；3 條：0＝左、1＝直、2＝直＋右。
pub const fn allowed_lanes(lanes_per_approach: u8, turn: Turn) -> Range<usize> {
    match (lanes_per_approach, turn) {
        (0 | 1, _) => 0..1,
        (2, Turn::Left) => 0..1,
        (2, Turn::Straight) => 0..2,
        (2, Turn::Right) => 1..2,
        (_, Turn::Left) => 0..1,
        (_, Turn::Straight) => 1..3,
        (_, Turn::Right) => 2..3,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VehicleKind {
    Car,
    Ambulance,
}

/// 排隊中的一台車。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Vehicle {
    pub id: u64,
    pub kind: VehicleKind,
    /// 到達路口的模擬時間（秒）。
    pub arrival_s: u32,
    pub approach: Approach,
    /// 所在車道（0 = 最內側）。
    pub lane: u8,
    pub turn: Turn,
}

/// 一台車駛離路口的紀錄。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Departure {
    pub id: u64,
    /// 所屬的號誌軸。
    pub direction: Direction,
    pub approach: Approach,
    pub lane: u8,
    pub turn: Turn,
    pub kind: VehicleKind,
    pub arrival_s: u32,
    pub departure_s: u32,
}

impl Departure {
    pub const fn wait_s(&self) -> u32 {
        self.departure_s - self.arrival_s
    }
}

/// 模擬核心在一個 tick 內產生的事件。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SimEvent {
    /// 隨機觸發的行人按鈕。
    PedestrianButton,
    /// 隨機出現的救護車（已排進該軸某來向 0 號車道的隊首）。
    AmbulanceApproaching { direction: Direction, id: u64 },
    /// 救護車駛離路口。
    AmbulancePassed {
        direction: Direction,
        id: u64,
        waited_s: u32,
    },
    /// 突發壅塞結束，回到尖峰值。
    SurgeEnded,
}

/// 單一方向（一軸）的累計統計（只算一般車輛，不含救護車）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaneStats {
    pub arrived: u64,
    pub passed: u64,
    /// 已駛離車輛的等待秒數總和。
    pub total_wait_s: u64,
    /// 該軸各車道排隊總和的歷史最大值。
    pub max_queue: u32,
}

/// 一個 tick 的結果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TickOutput {
    /// 這個 tick 代表的模擬時間（秒）。
    pub time_s: u32,
    pub arrivals: PerDir<u32>,
    pub departures: Vec<Departure>,
    pub events: Vec<SimEvent>,
}

#[derive(Debug, Clone, Default)]
struct Lane {
    queue: VecDeque<Vehicle>,
    /// 距離上一次放行過了幾秒（綠燈期間才累計）；到達這台隊首車要的間隔才能放行。
    since_release_s: u32,
}

/// 一個十字路口的車流模擬。
#[derive(Debug, Clone)]
pub struct Intersection {
    cfg: SimConfig,
    /// 實際使用的每來向車道數（已夾在 1–3）。
    lane_count: usize,
    arrivals_rng: SimRng,
    events_rng: SimRng,
    turns_rng: SimRng,
    ambulance_rng: SimRng,
    now_s: u32,
    /// 依 [`Approach::index`] 排列，每個來向 `lane_count` 條車道。
    lanes: [Vec<Lane>; 4],
    was_green: PerDir<bool>,
    stats: PerDir<LaneStats>,
    scenario: Scenario,
    surge_left_s: u32,
    next_id: u64,
    /// 目前在路口等待的救護車（同時最多一台）。
    ambulance: Option<(u64, Approach)>,
    /// 測試用：直接指定每軸到達率，繞過「每車道 × 車道數」的換算。
    #[cfg(test)]
    lambda_override: Option<PerDir<f64>>,
}

impl Intersection {
    pub fn new(cfg: SimConfig, seed: u64, scenario: Scenario) -> Self {
        let lane_count = usize::from(
            cfg.lanes_per_approach
                .clamp(SimConfig::MIN_LANES, SimConfig::MAX_LANES),
        );
        let mut this = Self {
            arrivals_rng: SimRng::new(seed, STREAM_ARRIVALS),
            events_rng: SimRng::new(seed, STREAM_EVENTS),
            turns_rng: SimRng::new(seed, STREAM_TURNS),
            ambulance_rng: SimRng::new(seed, STREAM_AMBULANCE),
            lane_count,
            now_s: 0,
            lanes: std::array::from_fn(|_| vec![Lane::default(); lane_count]),
            was_green: PerDir::new(false, false),
            stats: PerDir::default(),
            scenario,
            surge_left_s: 0,
            next_id: 1,
            ambulance: None,
            #[cfg(test)]
            lambda_override: None,
            cfg,
        };
        this.set_scenario(scenario);
        this
    }

    /// 切換情境。切到突發壅塞會重新計時。
    pub fn set_scenario(&mut self, scenario: Scenario) {
        self.scenario = scenario;
        self.surge_left_s = if scenario == Scenario::Surge {
            self.cfg.surge_duration_s
        } else {
            0
        };
    }

    /// 實際套用中的情境（突發壅塞結束後會自動變成尖峰不對稱）。
    pub const fn scenario(&self) -> Scenario {
        self.scenario
    }

    /// 突發壅塞還剩幾秒；不在壅塞中為 0。
    pub const fn surge_left_s(&self) -> u32 {
        self.surge_left_s
    }

    pub const fn now_s(&self) -> u32 {
        self.now_s
    }

    pub const fn config(&self) -> &SimConfig {
        &self.cfg
    }

    /// 每個來向的車道數。
    pub const fn lanes_per_approach(&self) -> u8 {
        self.lane_count as u8
    }

    /// 目前實際套用中的車流設定（從模擬設定讀出）。
    pub fn traffic_settings(&self) -> TrafficSettings {
        TrafficSettings::from_sim(&self.cfg)
    }

    /// 執行中套用一組車流設定：流量、轉向比例、隨機事件馬上生效；車道數不同時重新分配排隊中的車。
    /// 累計統計與亂數串流都不動。
    pub fn set_traffic(&mut self, t: &TrafficSettings) {
        self.cfg.apply_traffic(t);
        self.set_lanes(t.lanes_per_approach);
    }

    /// 執行中改每來向車道數（夾在 1–3）。
    ///
    /// 每個來向把排隊中的車照原本的順序（到達順序）重新分到新的車道：轉向不變，
    /// 每台依新車道數的用途（[`allowed_lanes`]）挑可走車道裡最短的那條，同長選編號小的；
    /// 等待中的救護車仍排在 0 號車道隊首。每個來向的總排隊台數、累計統計都不變；
    /// 既有車道保留放行計時，新增的車道從 0 開始。
    pub fn set_lanes(&mut self, lanes: u8) {
        let new_count = usize::from(lanes.clamp(SimConfig::MIN_LANES, SimConfig::MAX_LANES));
        self.cfg.lanes_per_approach = new_count as u8;
        if new_count == self.lane_count {
            return;
        }
        self.lane_count = new_count;
        for approach in Approach::ALL {
            let old = std::mem::take(&mut self.lanes[approach.index()]);
            let timers: Vec<u32> = old.iter().map(|l| l.since_release_s).collect();
            let mut vehicles: Vec<Vehicle> = old.into_iter().flat_map(|l| l.queue).collect();
            // 編號依到達順序遞增；救護車（排在 0 號車道隊首）排最前面
            vehicles.sort_by_key(|v| (v.kind != VehicleKind::Ambulance, v.id));
            self.lanes[approach.index()] = (0..new_count)
                .map(|i| Lane {
                    queue: VecDeque::new(),
                    since_release_s: timers.get(i).copied().unwrap_or(0),
                })
                .collect();
            for mut v in vehicles {
                let lane = if v.kind == VehicleKind::Ambulance {
                    0
                } else {
                    self.pick_lane(approach, v.turn)
                };
                v.lane = lane as u8;
                self.lanes[approach.index()][lane].queue.push_back(v);
            }
        }
    }

    /// 某軸的總排隊（該軸所有車道加總）。
    pub fn queue_len(&self, dir: Direction) -> u32 {
        dir.approaches()
            .iter()
            .flat_map(|a| &self.lanes[a.index()])
            .map(|l| l.queue.len() as u32)
            .sum()
    }

    pub fn queues(&self) -> PerDir<u32> {
        PerDir::new(
            self.queue_len(Direction::NorthSouth),
            self.queue_len(Direction::EastWest),
        )
    }

    /// 某軸的「關鍵車道」台數：該軸排最長的那條車道。智慧配時用它取代整軸台數。
    pub fn critical_queue(&self, dir: Direction) -> u32 {
        dir.approaches()
            .iter()
            .flat_map(|a| &self.lanes[a.index()])
            .map(|l| l.queue.len() as u32)
            .max()
            .unwrap_or(0)
    }

    pub fn critical_queues(&self) -> PerDir<u32> {
        PerDir::new(
            self.critical_queue(Direction::NorthSouth),
            self.critical_queue(Direction::EastWest),
        )
    }

    /// 每條車道的排隊台數，依 北、南、東、西 ×（車道 0…）攤平。
    pub fn lane_queues(&self) -> Vec<u32> {
        self.lanes
            .iter()
            .flatten()
            .map(|l| l.queue.len() as u32)
            .collect()
    }

    /// 每條車道前 [`Turn::HEAD_TURNS`] 台車的轉向（[`Turn::pack`] 打包），順序同 [`Self::lane_queues`]。
    pub fn lane_heads(&self) -> Vec<u16> {
        self.lanes
            .iter()
            .flatten()
            .map(|l| Turn::pack(l.queue.iter().map(|v| v.turn)))
            .collect()
    }

    pub fn stats(&self, dir: Direction) -> LaneStats {
        self.stats[dir]
    }

    /// 等待中的救護車：(車輛編號, 方向, 已等待秒數)。
    pub fn ambulance(&self) -> Option<(u64, Direction, u32)> {
        let (id, approach) = self.ambulance?;
        let v = self.lanes[approach.index()]
            .iter()
            .flat_map(|l| l.queue.iter())
            .find(|v| v.id == id)?;
        Some((id, approach.axis(), self.now_s - v.arrival_s))
    }

    /// 目前還在排隊的所有車（含等待中的救護車），依軸、來向、車道、再依隊伍順序（隊首在前）列出。
    ///
    /// 唯讀。實驗結束時用它把「還沒駛離」的車也記進逐台紀錄。
    pub fn queued_vehicles(&self) -> Vec<(Direction, Vehicle)> {
        Direction::ALL
            .into_iter()
            .flat_map(|dir| {
                dir.approaches()
                    .into_iter()
                    .flat_map(move |a| self.lanes[a.index()].iter())
                    .flat_map(move |l| l.queue.iter().map(move |v| (dir, *v)))
            })
            .collect()
    }

    /// 救護車到達：停在該軸某個來向（用獨立亂數串流抽）0 號車道的隊首，轉向一律直行（前車讓道）。
    /// 已有救護車在等時不重複加入。
    pub fn spawn_ambulance(&mut self, direction: Direction) -> Option<u64> {
        if self.ambulance.is_some() {
            return None;
        }
        let [first, second] = direction.approaches();
        let approach = if self.ambulance_rng.next_f64() < 0.5 {
            first
        } else {
            second
        };
        let id = self.take_id();
        self.lanes[approach.index()][0].queue.push_front(Vehicle {
            id,
            kind: VehicleKind::Ambulance,
            arrival_s: self.now_s,
            approach,
            lane: 0,
            turn: Turn::Straight,
        });
        self.ambulance = Some((id, approach));
        Some(id)
    }

    /// 目前各軸**每條車道**的到達率（輛/秒）。
    pub fn lambda_per_lane(&self) -> PerDir<f64> {
        let mut l = self.scenario.base_lambda();
        if self.scenario == Scenario::Surge && self.surge_left_s > 0 {
            l.ns = self.cfg.surge_lambda;
        }
        l
    }

    /// 目前各軸的實際到達率（輛/秒）= 每車道到達率 × 該軸車道數（2 × 每來向車道數）。
    pub fn lambda(&self) -> PerDir<f64> {
        #[cfg(test)]
        if let Some(l) = self.lambda_override {
            return l;
        }
        let axis_lanes = (2 * self.lane_count) as f64;
        self.lambda_per_lane()
            .map(|l| l * axis_lanes * self.cfg.volume)
    }

    /// 推進一秒。`green` 是這一秒可以放行的方向；`None` 表示兩向都不放行
    /// （紅燈、黃燈、全紅、行人時相，或 Pi 與 controller 失聯）。
    pub fn tick(&mut self, green: Option<Direction>) -> TickOutput {
        let t = self.now_s;
        let mut out = TickOutput {
            time_s: t,
            ..TickOutput::default()
        };

        // 1. 到達：兩個軸固定順序各抽一次，序列只跟種子與情境有關；
        //    每台車的來向、轉向用另一條串流抽，不擾動到達台數
        let lambda = self.lambda();
        for dir in Direction::ALL {
            let n = self.arrivals_rng.poisson(lambda[dir]);
            out.arrivals[dir] = n;
            for _ in 0..n {
                let id = self.take_id();
                let (approach, turn) = self.draw_route(dir);
                self.enqueue(id, VehicleKind::Car, approach, turn, t);
                self.stats[dir].arrived += 1;
            }
        }

        // 2. 隨機事件：每個 tick 固定抽三次，不論有沒有啟用，讓序列對齊
        let ped_roll = self.events_rng.next_f64();
        let amb_roll = self.events_rng.next_f64();
        let amb_dir_roll = self.events_rng.next_f64();
        if ped_roll < self.cfg.random_pedestrian_per_s {
            out.events.push(SimEvent::PedestrianButton);
        }
        if amb_roll < self.cfg.random_ambulance_per_s {
            let direction = if amb_dir_roll < 0.5 {
                Direction::NorthSouth
            } else {
                Direction::EastWest
            };
            if let Some(id) = self.spawn_ambulance(direction) {
                out.events
                    .push(SimEvent::AmbulanceApproaching { direction, id });
            }
        }

        // 3. 放行：每條車道各自計時
        let headway = self.cfg.discharge_headway_s.max(1);
        let left_headway = self.cfg.left_turn_headway_s.max(1);
        let cap = headway.max(left_headway);
        for dir in Direction::ALL {
            let is_green = green == Some(dir);
            if is_green && !self.was_green[dir] {
                // 綠燈剛亮：每條車道的第一輛都要等一個間隔才起步
                for a in dir.approaches() {
                    for lane in &mut self.lanes[a.index()] {
                        lane.since_release_s = 0;
                    }
                }
            }
            self.was_green[dir] = is_green;
            if !is_green {
                continue;
            }
            // 對向有沒有直行或右轉車在排隊：這一秒開始放行前先看，不受同秒放行順序影響
            let opposing_through = dir
                .approaches()
                .map(|a| self.has_through_queued(a.opposite()));
            for (ai, approach) in dir.approaches().into_iter().enumerate() {
                for li in 0..self.lane_count {
                    let lane = &mut self.lanes[approach.index()][li];
                    lane.since_release_s = (lane.since_release_s + 1).min(cap);
                    let Some(front) = lane.queue.front().copied() else {
                        continue;
                    };

                    // 救護車在隊首且是綠燈：立刻通過，不受放行間隔限制
                    if front.kind == VehicleKind::Ambulance {
                        lane.queue.pop_front();
                        self.ambulance = None;
                        out.events.push(SimEvent::AmbulancePassed {
                            direction: dir,
                            id: front.id,
                            waited_s: t - front.arrival_s,
                        });
                        out.departures.push(departure(dir, &front, t));
                        continue;
                    }

                    let need = if front.turn == Turn::Left && opposing_through[ai] {
                        left_headway
                    } else {
                        headway
                    };
                    if lane.since_release_s >= need {
                        lane.queue.pop_front();
                        lane.since_release_s = 0;
                        let st = &mut self.stats[dir];
                        st.passed += 1;
                        st.total_wait_s += u64::from(t - front.arrival_s);
                        out.departures.push(departure(dir, &front, t));
                    }
                }
            }
        }

        // 4. 統計與時間推進
        for dir in Direction::ALL {
            let total = self.queue_len(dir);
            let st = &mut self.stats[dir];
            st.max_queue = st.max_queue.max(total);
        }
        if self.surge_left_s > 0 {
            self.surge_left_s -= 1;
            if self.surge_left_s == 0 {
                self.scenario = Scenario::PeakAsymmetric;
                out.events.push(SimEvent::SurgeEnded);
            }
        }
        self.now_s += 1;
        out
    }

    /// 這個來向的任何車道裡，是否還有直行或右轉的車在排隊。
    fn has_through_queued(&self, approach: Approach) -> bool {
        self.lanes[approach.index()]
            .iter()
            .any(|l| l.queue.iter().any(|v| v.turn != Turn::Left))
    }

    /// 為一台新到達的車抽來向（同軸兩個來向各 50%）與轉向。每台固定抽兩次。
    fn draw_route(&mut self, dir: Direction) -> (Approach, Turn) {
        let [first, second] = dir.approaches();
        let approach = if self.turns_rng.next_f64() < 0.5 {
            first
        } else {
            second
        };
        let roll = self.turns_rng.next_f64();
        let turn = if roll < self.cfg.turn_left {
            Turn::Left
        } else if roll < self.cfg.turn_left + self.cfg.turn_right {
            Turn::Right
        } else {
            Turn::Straight
        };
        (approach, turn)
    }

    /// 轉向對應的車道：可走的車道裡選隊伍最短的，同長選編號小的。
    fn pick_lane(&self, approach: Approach, turn: Turn) -> usize {
        allowed_lanes(self.lanes_per_approach(), turn)
            .min_by_key(|&i| (self.lanes[approach.index()][i].queue.len(), i))
            .unwrap_or(0)
    }

    fn enqueue(&mut self, id: u64, kind: VehicleKind, approach: Approach, turn: Turn, t: u32) {
        let lane = self.pick_lane(approach, turn);
        self.lanes[approach.index()][lane].queue.push_back(Vehicle {
            id,
            kind,
            arrival_s: t,
            approach,
            lane: lane as u8,
            turn,
        });
    }

    fn take_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// 測試用：直接把一台車排進指定來向（依轉向挑車道，與正常到達相同），回傳車輛編號。
    #[cfg(test)]
    fn place(&mut self, approach: Approach, turn: Turn) -> u64 {
        let id = self.take_id();
        let t = self.now_s;
        self.enqueue(id, VehicleKind::Car, approach, turn, t);
        self.stats[approach.axis()].arrived += 1;
        id
    }
}

fn departure(dir: Direction, v: &Vehicle, t: u32) -> Departure {
    Departure {
        id: v.id,
        direction: dir,
        approach: v.approach,
        lane: v.lane,
        turn: v.turn,
        kind: v.kind,
        arrival_s: v.arrival_s,
        departure_s: t,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sim(seed: u64, scenario: Scenario) -> Intersection {
        Intersection::new(SimConfig::default(), seed, scenario)
    }

    /// 沒有隨機到達的路口，手動排車用。
    fn empty(cfg: SimConfig) -> Intersection {
        let mut s = Intersection::new(cfg, 1, Scenario::OffPeakBalanced);
        s.lambda_override = Some(PerDir::new(0.0, 0.0));
        s
    }

    fn cfg_lanes(lanes: u8) -> SimConfig {
        SimConfig {
            lanes_per_approach: lanes,
            ..SimConfig::default()
        }
    }

    /// 簡單的固定號誌：每個方向輪流綠燈 `green` 秒，中間 4 秒不放行。
    fn fixed_light(t: u32, green: u32) -> Option<Direction> {
        let cycle = (green + 4) * 2;
        let p = t % cycle;
        if p < green {
            Some(Direction::NorthSouth)
        } else if p >= green + 4 && p < green * 2 + 4 {
            Some(Direction::EastWest)
        } else {
            None
        }
    }

    #[test]
    fn 同種子兩次結果逐筆相同() {
        let run = |seed| {
            let mut s = sim(seed, Scenario::PeakAsymmetric);
            (0..600)
                .map(|t| s.tick(fixed_light(t, 30)))
                .collect::<Vec<_>>()
        };
        assert_eq!(run(2026), run(2026));
        assert_ne!(run(2026), run(2027));
    }

    #[test]
    fn 到達序列不受號誌影響() {
        // 對照實驗的前提：兩種配時看到的是同一批車（含來向、轉向）
        let arrivals = |green: u32| {
            let mut s = sim(99, Scenario::PeakAsymmetric);
            (0..600)
                .map(|t| s.tick(fixed_light(t, green)).arrivals)
                .collect::<Vec<_>>()
        };
        assert_eq!(arrivals(30), arrivals(12));

        // 同一台車的來向與轉向也一樣（車道會因隊伍長短而不同，所以不比車道）
        let routes = |green: u32| {
            let mut s = sim(99, Scenario::PeakAsymmetric);
            let mut seen = std::collections::BTreeMap::new();
            for t in 0..600 {
                s.tick(fixed_light(t, green));
                for (_, v) in s.queued_vehicles() {
                    seen.insert(v.id, (v.approach, v.turn));
                }
            }
            seen
        };
        let (a, b) = (routes(30), routes(12));
        assert!(a.len() > 100);
        for (id, route) in &a {
            if let Some(other) = b.get(id) {
                assert_eq!(route, other, "車 {id}");
            }
        }
    }

    /// 改動前（每軸一條隊伍的舊模型）在同種子下每個 tick 的到達台數，十位是南北、個位是東西。
    /// 由舊程式實際執行取得；新模型的到達台數亂數串流不得改變。
    const OLD_PEAK_SEED_2026: &str = "00,00,00,10,00,20,10,10,00,00,11,00,00,00,00,10,00,01,00,01,00,00,20,00,00,00,00,00,00,00,00,00,00,00,00,10,00,00,11,02,00,00,00,00,00,00,00,11,00,00,00,10,00,00,00,00,10,00,00,20";
    const OLD_OFF_PEAK_SEED_7: &str = "00,00,00,00,01,00,00,00,00,00,00,00,00,00,10,00,00,00,00,00,00,00,00,00,00,00,01,00,00,00,00,00,01,00,01,00,00,00,00,10,00,00,00,00,00,00,00,00,00,00,00,00,10,00,00,00,10,00,00,00";

    fn arrivals_string(s: &mut Intersection, ticks: u32) -> String {
        (0..ticks)
            .map(|_| {
                let a = s.tick(None).arrivals;
                format!("{}{}", a.ns, a.ew)
            })
            .collect::<Vec<_>>()
            .join(",")
    }

    #[test]
    fn 到達台數序列與舊模型相同() {
        // 把每軸到達率指定成舊值（0.30／0.10 與 0.12／0.12），台數序列必須逐 tick 一致
        for (seed, scenario, lambda, golden) in [
            (
                2026,
                Scenario::PeakAsymmetric,
                PerDir::new(0.30, 0.10),
                OLD_PEAK_SEED_2026,
            ),
            (
                7,
                Scenario::OffPeakBalanced,
                PerDir::new(0.12, 0.12),
                OLD_OFF_PEAK_SEED_7,
            ),
        ] {
            for lanes in 1..=3 {
                let mut s = Intersection::new(cfg_lanes(lanes), seed, scenario);
                s.lambda_override = Some(lambda);
                assert_eq!(arrivals_string(&mut s, 60), golden, "lanes={lanes}");
            }
        }
    }

    #[test]
    fn 到達率以每車道計_每軸等於每車道乘車道數() {
        for lanes in 1..=3u8 {
            let s = Intersection::new(cfg_lanes(lanes), 1, Scenario::PeakAsymmetric);
            let per_lane = s.lambda_per_lane();
            assert_eq!((per_lane.ns, per_lane.ew), (0.30, 0.10));
            let axis_lanes = f64::from(2 * lanes);
            assert_eq!(s.lambda().ns, 0.30 * axis_lanes);
            assert_eq!(s.lambda().ew, 0.10 * axis_lanes);
        }
        // 預設兩條車道：尖峰南北 1.2 輛/秒
        let s = sim(1, Scenario::PeakAsymmetric);
        assert!((s.lambda().ns - 1.2).abs() < 1e-12);
    }

    #[test]
    fn 車道用途與轉向對應() {
        assert_eq!(allowed_lanes(1, Turn::Left), 0..1);
        assert_eq!(allowed_lanes(1, Turn::Straight), 0..1);
        assert_eq!(allowed_lanes(1, Turn::Right), 0..1);
        assert_eq!(allowed_lanes(2, Turn::Left), 0..1);
        assert_eq!(allowed_lanes(2, Turn::Straight), 0..2);
        assert_eq!(allowed_lanes(2, Turn::Right), 1..2);
        assert_eq!(allowed_lanes(3, Turn::Left), 0..1);
        assert_eq!(allowed_lanes(3, Turn::Straight), 1..3);
        assert_eq!(allowed_lanes(3, Turn::Right), 2..3);

        // 實際到達的車都落在允許的車道裡，而且每種車道數、每種轉向都有出現
        for lanes in 1..=3u8 {
            let mut s = Intersection::new(cfg_lanes(lanes), 5, Scenario::PeakAsymmetric);
            let mut seen = std::collections::BTreeSet::new();
            for _ in 0..1500 {
                s.tick(None);
            }
            for (_, v) in s.queued_vehicles() {
                assert!(
                    allowed_lanes(lanes, v.turn).contains(&usize::from(v.lane)),
                    "lanes={lanes} {v:?}"
                );
                seen.insert((v.turn.code(), v.lane));
            }
            for turn in Turn::ALL {
                for lane in allowed_lanes(lanes, turn) {
                    assert!(
                        seen.contains(&(turn.code(), lane as u8)),
                        "lanes={lanes} {turn:?} {lane}"
                    );
                }
            }
        }
    }

    #[test]
    fn 直行選隊伍較短的車道_同長選編號小的() {
        let lane_of = |s: &Intersection, id: u64| {
            s.queued_vehicles()
                .into_iter()
                .find(|(_, v)| v.id == id)
                .map(|(_, v)| v.lane)
                .unwrap()
        };
        let mut s = empty(cfg_lanes(2));
        let a = s.place(Approach::North, Turn::Straight);
        let b = s.place(Approach::North, Turn::Straight);
        let c = s.place(Approach::North, Turn::Straight);
        assert_eq!(
            (lane_of(&s, a), lane_of(&s, b), lane_of(&s, c)),
            (0, 1, 0),
            "平手選 0，之後各補較短的"
        );
        // 左轉只能 0、右轉只能 1，不管誰比較短
        let l = s.place(Approach::North, Turn::Left);
        let r = s.place(Approach::North, Turn::Right);
        assert_eq!((lane_of(&s, l), lane_of(&s, r)), (0, 1));
        // 3 條車道：直行只用 1、2
        let mut s = empty(cfg_lanes(3));
        let ids: Vec<u64> = (0..4)
            .map(|_| s.place(Approach::East, Turn::Straight))
            .collect();
        let lanes: Vec<u8> = ids.iter().map(|&i| lane_of(&s, i)).collect();
        assert_eq!(lanes, [1, 2, 1, 2]);
    }

    #[test]
    fn 轉向比例接近設定值() {
        let mut s = Intersection::new(cfg_lanes(3), 11, Scenario::OffPeakBalanced);
        let mut counts = [0u32; 3];
        let mut total = 0;
        for _ in 0..4000 {
            s.tick(None);
        }
        for (_, v) in s.queued_vehicles() {
            counts[usize::from(v.turn.code())] += 1;
            total += 1;
        }
        let share = |i: usize| f64::from(counts[i]) / f64::from(total);
        assert!((share(0) - 0.20).abs() < 0.03, "左轉 {}", share(0));
        assert!((share(2) - 0.15).abs() < 0.03, "右轉 {}", share(2));
        assert!((share(1) - 0.65).abs() < 0.03, "直行 {}", share(1));
    }

    #[test]
    fn 同軸兩個來向各約一半() {
        let mut s = sim(3, Scenario::PeakAsymmetric);
        for _ in 0..3000 {
            s.tick(None);
        }
        let q = s.queued_vehicles();
        let n = |a: Approach| q.iter().filter(|(_, v)| v.approach == a).count() as f64;
        let (north, south) = (n(Approach::North), n(Approach::South));
        assert!(
            (north / (north + south) - 0.5).abs() < 0.05,
            "{north} vs {south}"
        );
    }

    #[test]
    fn 每條車道各自放行_兩條車道飽和時一軸每兩秒四台() {
        let cfg = SimConfig {
            turn_left: 0.0,
            ..cfg_lanes(2)
        };
        let mut s = empty(cfg);
        // 南北兩個來向、每個來向兩條車道，各排 24 台直行與右轉
        for a in [Approach::North, Approach::South] {
            for i in 0..24 {
                s.place(
                    a,
                    if i % 4 == 3 {
                        Turn::Right
                    } else {
                        Turn::Straight
                    },
                );
            }
        }
        let per_tick: Vec<usize> = (0..20)
            .map(|_| s.tick(Some(Direction::NorthSouth)).departures.len())
            .collect();
        // 綠燈在 t=0 亮，第一輛等一個間隔：t=1、3、5… 四條車道同時各放一台
        for (t, n) in per_tick.iter().enumerate() {
            assert_eq!(*n, if t % 2 == 1 { 4 } else { 0 }, "t={t} {per_tick:?}");
        }
        assert_eq!(per_tick.iter().sum::<usize>(), 40);
        // 對照：另一軸一直是紅燈，沒有人放行
        assert_eq!(s.stats(Direction::EastWest).passed, 0);
    }

    #[test]
    fn 綠燈每兩秒放行一輛_起步延遲一個_headway() {
        let mut s = empty(cfg_lanes(1));
        let ids: Vec<u64> = (0..3)
            .map(|_| s.place(Approach::North, Turn::Straight))
            .collect();
        let mut departed = Vec::new();
        for _ in 0..8 {
            let out = s.tick(Some(Direction::NorthSouth));
            departed.extend(out.departures.iter().map(|d| (d.id, d.departure_s)));
        }
        // 綠燈在 t=0 亮：第 1 台 t=1 駛離，之後每 2 秒一台
        assert_eq!(departed, vec![(ids[0], 1), (ids[1], 3), (ids[2], 5)]);
    }

    /// 單車道、北向隊首是左轉，南向（對向）排的車由 `opposing` 決定。回傳北向左轉車的駛離秒數。
    fn left_turn_departure(opposing: &[Turn]) -> u32 {
        let mut s = empty(cfg_lanes(1));
        let left = s.place(Approach::North, Turn::Left);
        for &t in opposing {
            s.place(Approach::South, t);
        }
        for _ in 0..20 {
            let out = s.tick(Some(Direction::NorthSouth));
            if let Some(d) = out.departures.iter().find(|d| d.id == left) {
                return d.departure_s;
            }
        }
        panic!("左轉車 20 秒內沒走");
    }

    #[test]
    fn 許可式左轉_對向有直行或右轉就等空檔() {
        // 對向沒車：一般間隔，t=1
        assert_eq!(left_turn_departure(&[]), 1);
        // 對向只有左轉：不算衝突，一般間隔
        assert_eq!(left_turn_departure(&[Turn::Left]), 1);
        // 對向有直行（排很多台，整段都在排隊）：等左轉間隔 4 秒，t=3
        assert_eq!(left_turn_departure(&[Turn::Straight; 10]), 3);
        // 對向只有右轉也要讓
        assert_eq!(left_turn_departure(&[Turn::Right; 10]), 3);
    }

    #[test]
    fn 許可式左轉_對向清空後改用一般間隔() {
        // 對向只有一台直行：它在 t=1 駛離，之後對向沒有直行／右轉車，左轉車 since 已達 2 就放行
        let mut s = empty(cfg_lanes(1));
        let left = s.place(Approach::North, Turn::Left);
        s.place(Approach::South, Turn::Straight);
        let mut when = None;
        for _ in 0..10 {
            let out = s.tick(Some(Direction::NorthSouth));
            if let Some(d) = out.departures.iter().find(|d| d.id == left) {
                when = Some(d.departure_s);
            }
        }
        assert_eq!(when, Some(2), "對向在 t=1 走光，左轉在 t=2 放行");
    }

    #[test]
    fn 共用車道的隊首左轉車擋住後面的直行車() {
        let mut s = empty(cfg_lanes(1));
        let left = s.place(Approach::North, Turn::Left);
        let straight = s.place(Approach::North, Turn::Straight);
        for _ in 0..12 {
            s.place(Approach::South, Turn::Straight);
        }
        let mut dep = std::collections::HashMap::new();
        for _ in 0..12 {
            for d in s.tick(Some(Direction::NorthSouth)).departures {
                dep.insert(d.id, d.departure_s);
            }
        }
        assert_eq!(dep[&left], 3, "左轉等空檔 4 秒");
        assert_eq!(dep[&straight], 5, "後面的直行車只能在左轉走後再等一般間隔");

        // 兩條車道：第一台直行挑到較短的車道 1，不被左轉擋；第二台直行排在左轉後面的車道 0
        let mut s = empty(cfg_lanes(2));
        s.place(Approach::North, Turn::Left); // 車道 0
        let free = s.place(Approach::North, Turn::Straight); // 車道 1（較短）
        let blocked = s.place(Approach::North, Turn::Straight); // 平手選 0，排在左轉後面
        for _ in 0..12 {
            s.place(Approach::South, Turn::Straight);
        }
        let mut dep = std::collections::HashMap::new();
        for _ in 0..8 {
            for d in s.tick(Some(Direction::NorthSouth)).departures {
                dep.insert(d.id, d.departure_s);
            }
        }
        assert_eq!(dep[&free], 1, "車道 1 不受左轉影響");
        assert_eq!(dep[&blocked], 5);
    }

    #[test]
    fn 紅燈不放行_等待時間由逐台時間戳算出() {
        let mut s = sim(5, Scenario::PeakAsymmetric);
        for _ in 0..20 {
            let out = s.tick(None);
            assert!(out.departures.is_empty());
        }
        let queued = s.queue_len(Direction::NorthSouth);
        assert!(queued > 0, "20 秒尖峰應該有車在排");
        assert_eq!(s.stats(Direction::NorthSouth).passed, 0);

        let mut waits = Vec::new();
        for _ in 0..10 {
            for d in s.tick(Some(Direction::NorthSouth)).departures {
                assert_eq!(d.wait_s(), d.departure_s - d.arrival_s);
                waits.push(d.wait_s());
            }
        }
        let st = s.stats(Direction::NorthSouth);
        assert_eq!(st.passed as usize, waits.len());
        assert_eq!(
            st.total_wait_s,
            waits.iter().map(|&w| u64::from(w)).sum::<u64>()
        );
        assert!(st.max_queue >= queued);
    }

    #[test]
    fn 車輛守恆() {
        for lanes in 1..=3 {
            let mut s = Intersection::new(cfg_lanes(lanes), 11, Scenario::PeakAsymmetric);
            for t in 0..600 {
                s.tick(fixed_light(t, 30));
            }
            for dir in Direction::ALL {
                let st = s.stats(dir);
                assert_eq!(st.arrived, st.passed + u64::from(s.queue_len(dir)));
            }
            assert_eq!(s.lane_queues().len(), 4 * usize::from(lanes));
            assert_eq!(
                s.lane_queues().iter().sum::<u32>(),
                s.queues().ns + s.queues().ew
            );
        }
    }

    #[test]
    fn 救護車停在該軸來向的零號車道隊首_綠燈立刻通過() {
        let mut s = sim(3, Scenario::PeakAsymmetric);
        for _ in 0..15 {
            s.tick(None);
        }
        assert!(s.queue_len(Direction::NorthSouth) > 1);
        let id = s.spawn_ambulance(Direction::NorthSouth).unwrap();
        assert_eq!(s.spawn_ambulance(Direction::EastWest), None, "同時最多一台");
        let amb = s
            .queued_vehicles()
            .into_iter()
            .map(|(_, v)| v)
            .find(|v| v.id == id)
            .unwrap();
        assert!(matches!(amb.approach, Approach::North | Approach::South));
        assert_eq!((amb.lane, amb.turn), (0, Turn::Straight));
        let lane0 = &s.lanes[amb.approach.index()][0].queue;
        assert_eq!(lane0.front().map(|v| v.id), Some(id), "隊首");

        // 紅燈時救護車也只能等
        for _ in 0..4 {
            let out = s.tick(None);
            assert!(
                out.events
                    .iter()
                    .all(|e| !matches!(e, SimEvent::AmbulancePassed { .. }))
            );
        }
        assert_eq!(s.ambulance().map(|a| a.2), Some(4));

        let out = s.tick(Some(Direction::NorthSouth));
        assert!(out.events.contains(&SimEvent::AmbulancePassed {
            direction: Direction::NorthSouth,
            id,
            waited_s: 4,
        }));
        assert_eq!(s.ambulance(), None);
        // 救護車不計入一般車輛統計
        let passed_cars = out
            .departures
            .iter()
            .filter(|d| d.kind == VehicleKind::Car)
            .count() as u64;
        assert_eq!(s.stats(Direction::NorthSouth).passed, passed_cars);
    }

    #[test]
    fn 救護車的來向用獨立亂數_不改變車輛的來向與轉向序列() {
        // 有沒有放救護車，到達的一般車輛依序的 (來向, 轉向) 都一樣
        let routes = |with_ambulance: bool| {
            let mut s = sim(8, Scenario::PeakAsymmetric);
            for t in 0..300 {
                if with_ambulance && t % 40 == 20 {
                    s.spawn_ambulance(Direction::NorthSouth);
                    s.spawn_ambulance(Direction::EastWest);
                }
                s.tick(None);
            }
            let mut v: Vec<_> = s
                .queued_vehicles()
                .into_iter()
                .map(|(_, q)| q)
                .filter(|q| q.kind == VehicleKind::Car)
                .map(|q| (q.id, q.approach, q.turn))
                .collect();
            v.sort_by_key(|(id, ..)| *id);
            v.into_iter().map(|(_, a, t)| (a, t)).collect::<Vec<_>>()
        };
        assert_eq!(routes(false), routes(true));
    }

    #[test]
    fn 列出排隊中的車_與排隊數及統計一致() {
        let mut s = sim(21, Scenario::PeakAsymmetric);
        for t in 0..90 {
            s.tick(fixed_light(t, 20));
        }
        let amb = s.spawn_ambulance(Direction::EastWest).unwrap();
        let queued = s.queued_vehicles();
        for dir in Direction::ALL {
            let n = queued.iter().filter(|(d, _)| *d == dir).count();
            assert_eq!(n as u32, s.queue_len(dir));
        }
        // 救護車在東西軸某來向 0 號車道的隊首
        let amb_v = queued.iter().find(|(_, v)| v.id == amb).unwrap();
        assert_eq!(amb_v.0, Direction::EastWest);
        assert_eq!(amb_v.1.kind, VehicleKind::Ambulance);
        assert_eq!(
            s.lanes[amb_v.1.approach.index()][0]
                .queue
                .front()
                .map(|v| v.id),
            Some(amb)
        );
        // 車輛守恆：到達 = 通過 + 還在排的一般車輛
        for dir in Direction::ALL {
            let waiting_cars = queued
                .iter()
                .filter(|(d, v)| *d == dir && v.kind == VehicleKind::Car)
                .count() as u64;
            let st = s.stats(dir);
            assert_eq!(st.arrived, st.passed + waiting_cars);
        }
    }

    #[test]
    fn 關鍵車道是該軸排最長的那條() {
        let mut s = empty(cfg_lanes(2));
        // 南北軸：北 3 台直行（車道 0:2、1:1）、南 5 台右轉（車道 1:5）；東向 1 台左轉
        for _ in 0..3 {
            s.place(Approach::North, Turn::Straight);
        }
        for _ in 0..5 {
            s.place(Approach::South, Turn::Right);
        }
        s.place(Approach::East, Turn::Left);
        assert_eq!(s.queue_len(Direction::NorthSouth), 8);
        assert_eq!(s.critical_queue(Direction::NorthSouth), 5);
        assert_eq!(s.critical_queues(), PerDir::new(5, 1));
        assert_eq!(s.lane_queues(), vec![2, 1, 0, 5, 1, 0, 0, 0]);
        let heads = s.lane_heads();
        assert_eq!(Turn::unpack(heads[3], 5), vec![Turn::Right; 5]);
        assert_eq!(Turn::unpack(heads[4], 1), vec![Turn::Left]);
    }

    #[test]
    fn 突發壅塞六十秒後自動回到尖峰() {
        let mut s = sim(8, Scenario::Surge);
        assert_eq!(s.lambda_per_lane().ns, 0.8);
        assert!((s.lambda().ns - 3.2).abs() < 1e-12, "每車道 0.8 × 4 條");
        let mut ended_at = None;
        for t in 0..70 {
            if s.tick(None).events.contains(&SimEvent::SurgeEnded) {
                ended_at = Some(t);
            }
        }
        assert_eq!(ended_at, Some(59));
        assert_eq!(s.scenario(), Scenario::PeakAsymmetric);
        assert_eq!(s.lambda_per_lane().ns, 0.30);
    }

    #[test]
    fn 設定驗證() {
        assert!(SimConfig::default().validate().is_ok());
        for lanes in [0, 4] {
            assert!(cfg_lanes(lanes).validate().is_err());
        }
        for (l, r) in [
            (-0.1, 0.1),
            (0.1, 1.5),
            (0.6, 0.4),
            (0.5, 0.6),
            (f64::NAN, 0.1),
        ] {
            let cfg = SimConfig {
                turn_left: l,
                turn_right: r,
                ..SimConfig::default()
            };
            assert!(cfg.validate().is_err(), "{l} {r}");
        }
        let cfg = SimConfig {
            turn_left: 0.0,
            turn_right: 0.0,
            ..SimConfig::default()
        };
        assert!(cfg.validate().is_ok());
        let cfg = SimConfig {
            left_turn_headway_s: 0,
            ..SimConfig::default()
        };
        assert!(cfg.validate().is_err());
    }

    /// 某來向每條車道的 (車輛編號, 轉向) 清單，隊首在前。
    fn lane_contents(s: &Intersection, a: Approach) -> Vec<Vec<(u64, Turn)>> {
        s.lanes[a.index()]
            .iter()
            .map(|l| l.queue.iter().map(|v| (v.id, v.turn)).collect())
            .collect()
    }

    #[test]
    fn 執行中改車道數_排隊台數與順序不變_車道用途正確() {
        for (from, to) in [(2, 3), (3, 1), (1, 3), (3, 2), (2, 1), (1, 2), (2, 2)] {
            let mut s = empty(cfg_lanes(from));
            let mut rng = SimRng::new(7, 9);
            for _ in 0..60 {
                let a = Approach::ALL[(rng.next_f64() * 4.0) as usize % 4];
                let t = Turn::ALL[(rng.next_f64() * 3.0) as usize % 3];
                s.place(a, t);
            }
            let stats_before = (s.stats(Direction::NorthSouth), s.stats(Direction::EastWest));
            let ids_before: Vec<Vec<u64>> = Approach::ALL
                .map(|a| {
                    let mut ids: Vec<u64> = lane_contents(&s, a)
                        .into_iter()
                        .flatten()
                        .map(|(id, _)| id)
                        .collect();
                    ids.sort_unstable();
                    ids
                })
                .to_vec();
            let turns_before: std::collections::BTreeMap<u64, Turn> = Approach::ALL
                .iter()
                .flat_map(|&a| lane_contents(&s, a).into_iter().flatten())
                .collect();

            s.set_lanes(to);
            assert_eq!(s.lanes_per_approach(), to);
            assert_eq!(s.config().lanes_per_approach, to);
            assert_eq!(
                (s.stats(Direction::NorthSouth), s.stats(Direction::EastWest)),
                stats_before,
                "累計統計不歸零"
            );
            for (i, a) in Approach::ALL.into_iter().enumerate() {
                let lanes = lane_contents(&s, a);
                assert_eq!(lanes.len(), usize::from(to));
                let mut ids: Vec<u64> = lanes.iter().flatten().map(|(id, _)| *id).collect();
                ids.sort_unstable();
                assert_eq!(ids, ids_before[i], "{a:?}：排隊台數與車輛不變 {from}→{to}");
                for (li, lane) in lanes.iter().enumerate() {
                    assert!(
                        lane.windows(2).all(|w| w[0].0 < w[1].0),
                        "{a:?} 車道 {li}：保持到達順序"
                    );
                    for &(id, turn) in lane {
                        assert_eq!(turns_before[&id], turn, "轉向不變");
                        assert!(
                            allowed_lanes(to, turn).contains(&li),
                            "{to} 車道時 {turn:?} 不能走車道 {li}"
                        );
                    }
                    for v in &s.lanes[a.index()][li].queue {
                        assert_eq!(usize::from(v.lane), li, "車輛記的車道要更新");
                    }
                }
            }
        }
    }

    #[test]
    fn 執行中改車道數_等待中的救護車仍在零號車道隊首() {
        let mut s = empty(cfg_lanes(3));
        for t in [Turn::Straight, Turn::Right, Turn::Left, Turn::Straight] {
            s.place(Approach::North, t);
            s.place(Approach::South, t);
        }
        let id = s.spawn_ambulance(Direction::NorthSouth).unwrap();
        s.set_lanes(2);
        let (amb_id, dir, _) = s.ambulance().expect("救護車還在");
        assert_eq!((amb_id, dir), (id, Direction::NorthSouth));
        let approach = s
            .queued_vehicles()
            .into_iter()
            .find(|(_, v)| v.id == id)
            .map(|(_, v)| v.approach)
            .unwrap();
        let front = s.lanes[approach.index()][0].queue.front().unwrap();
        assert_eq!(front.id, id);
        assert_eq!(front.lane, 0);
        // 改完照樣能在綠燈通過
        let out = s.tick(Some(Direction::NorthSouth));
        assert!(
            out.events
                .iter()
                .any(|e| matches!(e, SimEvent::AmbulancePassed { id: i, .. } if *i == id))
        );
    }

    #[test]
    fn 套用車流設定_流量倍率與隨機事件馬上生效() {
        let mut s = sim(1, Scenario::PeakAsymmetric);
        let base = s.lambda();
        let t = TrafficSettings {
            volume_pct: 150,
            turn_left_pct: 30,
            turn_right_pct: 10,
            lanes_per_approach: 3,
            random_pedestrians: true,
            random_ambulances: true,
        };
        s.set_traffic(&t);
        assert_eq!(s.traffic_settings(), t);
        let now = s.lambda();
        // 車道 2→3 與流量 ×1.5：每軸率 = 每車道率 × 6 × 1.5
        assert!((now.ns - s.lambda_per_lane().ns * 6.0 * 1.5).abs() < 1e-12);
        assert!(now.ns > base.ns * 2.0);
        assert_eq!(s.config().turn_left, 0.30);
        assert!(s.config().random_pedestrian_per_s > 0.0);
    }

    #[test]
    fn 流量倍率讓到達變多() {
        let arrived = |pct| {
            let mut s = sim(3, Scenario::OffPeakBalanced);
            s.set_traffic(&TrafficSettings {
                volume_pct: pct,
                ..TrafficSettings::default()
            });
            (0..600).for_each(|_| {
                s.tick(None);
            });
            s.stats(Direction::NorthSouth).arrived + s.stats(Direction::EastWest).arrived
        };
        let (lo, mid, hi) = (arrived(50), arrived(100), arrived(200));
        assert!(lo < mid && mid < hi, "{lo} {mid} {hi}");
    }

    #[test]
    fn 預設流量倍率不改變既有到達序列() {
        // volume = 1.0 時與沒有這個欄位之前一致：乘 1.0 不改變浮點數
        let l = sim(5, Scenario::PeakAsymmetric).lambda();
        let axis_lanes = 4.0;
        assert_eq!(l.ns, Scenario::PeakAsymmetric.base_lambda().ns * axis_lanes);
    }
}
