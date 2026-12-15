//! 路口車流模擬核心。
//!
//! Pi 即時模式與桌機實驗批次模式共用這一份：到達、排隊、放行都在這裡算。
//! 每台車逐台建模（FIFO，記到達與駛離時間），平均等待、等待分布、
//! 救護車通過時間都由逐台時間戳算出，不是由排隊總數推估。

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

use crate::rng::SimRng;
use crate::types::{Direction, PerDir, Scenario};

/// 亂數串流編號：到達與隨機事件分開，號誌怎麼切都不會改變到達序列。
const STREAM_ARRIVALS: u64 = 0;
const STREAM_EVENTS: u64 = 1;

/// 模擬參數。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SimConfig {
    /// 綠燈時每幾秒放行一輛（規格：2 秒 1 輛，即 0.5 輛/秒）。
    pub discharge_headway_s: u32,
    /// 突發壅塞持續秒數。
    pub surge_duration_s: u32,
    /// 突發壅塞期間南北向的到達率（輛/秒）。
    pub surge_lambda: f64,
    /// 每秒隨機觸發行人按鈕的機率，0 表示關閉。
    pub random_pedestrian_per_s: f64,
    /// 每秒隨機出現救護車的機率，0 表示關閉。
    pub random_ambulance_per_s: f64,
}

impl Default for SimConfig {
    fn default() -> Self {
        Self {
            discharge_headway_s: 2,
            surge_duration_s: 60,
            surge_lambda: 0.8,
            random_pedestrian_per_s: 0.0,
            random_ambulance_per_s: 0.0,
        }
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
}

/// 一台車駛離路口的紀錄。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Departure {
    pub id: u64,
    pub direction: Direction,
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
    /// 隨機出現的救護車（已排進該方向隊首）。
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

/// 單一方向的累計統計（只算一般車輛，不含救護車）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaneStats {
    pub arrived: u64,
    pub passed: u64,
    /// 已駛離車輛的等待秒數總和。
    pub total_wait_s: u64,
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

#[derive(Debug, Clone)]
struct Lane {
    queue: VecDeque<Vehicle>,
    /// 距離上一次放行過了幾秒；到達 headway 才能再放一輛。
    since_release_s: u32,
    was_green: bool,
    stats: LaneStats,
}

impl Lane {
    fn new(headway: u32) -> Self {
        Self {
            queue: VecDeque::new(),
            since_release_s: headway,
            was_green: false,
            stats: LaneStats::default(),
        }
    }
}

/// 一個十字路口的車流模擬。
#[derive(Debug, Clone)]
pub struct Intersection {
    cfg: SimConfig,
    arrivals_rng: SimRng,
    events_rng: SimRng,
    now_s: u32,
    lanes: PerDir<Lane>,
    scenario: Scenario,
    surge_left_s: u32,
    next_id: u64,
    /// 目前在路口等待的救護車（同時最多一台）。
    ambulance: Option<(u64, Direction)>,
}

impl Intersection {
    pub fn new(cfg: SimConfig, seed: u64, scenario: Scenario) -> Self {
        let headway = cfg.discharge_headway_s.max(1);
        let mut this = Self {
            arrivals_rng: SimRng::new(seed, STREAM_ARRIVALS),
            events_rng: SimRng::new(seed, STREAM_EVENTS),
            now_s: 0,
            lanes: PerDir::new(Lane::new(headway), Lane::new(headway)),
            scenario,
            surge_left_s: 0,
            next_id: 1,
            ambulance: None,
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

    pub fn queue_len(&self, dir: Direction) -> u32 {
        self.lanes[dir].queue.len() as u32
    }

    pub fn queues(&self) -> PerDir<u32> {
        PerDir::new(
            self.queue_len(Direction::NorthSouth),
            self.queue_len(Direction::EastWest),
        )
    }

    pub fn stats(&self, dir: Direction) -> LaneStats {
        self.lanes[dir].stats
    }

    /// 等待中的救護車：(車輛編號, 方向, 已等待秒數)。
    pub fn ambulance(&self) -> Option<(u64, Direction, u32)> {
        let (id, dir) = self.ambulance?;
        let v = self.lanes[dir].queue.iter().find(|v| v.id == id)?;
        Some((id, dir, self.now_s - v.arrival_s))
    }

    /// 目前還在排隊的所有車（含等待中的救護車），依方向、再依隊伍順序（隊首在前）列出。
    ///
    /// 唯讀。實驗結束時用它把「還沒駛離」的車也記進逐台紀錄。
    pub fn queued_vehicles(&self) -> Vec<(Direction, Vehicle)> {
        Direction::ALL
            .into_iter()
            .flat_map(|dir| self.lanes[dir].queue.iter().map(move |v| (dir, *v)))
            .collect()
    }

    /// 救護車到達：排到該方向隊首（前車讓道）。已有救護車在等時不重複加入。
    pub fn spawn_ambulance(&mut self, direction: Direction) -> Option<u64> {
        if self.ambulance.is_some() {
            return None;
        }
        let id = self.take_id();
        self.lanes[direction].queue.push_front(Vehicle {
            id,
            kind: VehicleKind::Ambulance,
            arrival_s: self.now_s,
        });
        self.ambulance = Some((id, direction));
        Some(id)
    }

    /// 目前各方向的到達率（輛/秒）。
    pub fn lambda(&self) -> PerDir<f64> {
        let mut l = self.scenario.base_lambda();
        if self.scenario == Scenario::Surge && self.surge_left_s > 0 {
            l.ns = self.cfg.surge_lambda;
        }
        l
    }

    /// 推進一秒。`green` 是這一秒可以放行的方向；`None` 表示兩向都不放行
    /// （紅燈、黃燈、全紅、行人時相，或 Pi 與 controller 失聯）。
    pub fn tick(&mut self, green: Option<Direction>) -> TickOutput {
        let t = self.now_s;
        let mut out = TickOutput {
            time_s: t,
            ..TickOutput::default()
        };

        // 1. 到達：兩個方向固定順序各抽一次，序列只跟種子與情境有關
        let lambda = self.lambda();
        for dir in Direction::ALL {
            let n = self.arrivals_rng.poisson(lambda[dir]);
            out.arrivals[dir] = n;
            for _ in 0..n {
                let id = self.take_id();
                let lane = &mut self.lanes[dir];
                lane.queue.push_back(Vehicle {
                    id,
                    kind: VehicleKind::Car,
                    arrival_s: t,
                });
                lane.stats.arrived += 1;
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

        // 3. 放行
        let headway = self.cfg.discharge_headway_s.max(1);
        for dir in Direction::ALL {
            let is_green = green == Some(dir);
            let lane = &mut self.lanes[dir];
            if is_green && !lane.was_green {
                // 綠燈剛亮：第一輛車要等一個 headway 才起步
                lane.since_release_s = 0;
            }
            lane.was_green = is_green;
            if !is_green {
                continue;
            }
            lane.since_release_s = (lane.since_release_s + 1).min(headway);

            // 救護車在隊首且是綠燈：立刻通過，不受 headway 限制
            if let Some(front) = lane.queue.front().copied()
                && front.kind == VehicleKind::Ambulance
            {
                lane.queue.pop_front();
                self.ambulance = None;
                out.events.push(SimEvent::AmbulancePassed {
                    direction: dir,
                    id: front.id,
                    waited_s: t - front.arrival_s,
                });
                out.departures.push(Departure {
                    id: front.id,
                    direction: dir,
                    kind: VehicleKind::Ambulance,
                    arrival_s: front.arrival_s,
                    departure_s: t,
                });
                continue;
            }

            if lane.since_release_s >= headway
                && let Some(v) = lane.queue.pop_front()
            {
                lane.since_release_s = 0;
                lane.stats.passed += 1;
                lane.stats.total_wait_s += u64::from(t - v.arrival_s);
                out.departures.push(Departure {
                    id: v.id,
                    direction: dir,
                    kind: v.kind,
                    arrival_s: v.arrival_s,
                    departure_s: t,
                });
            }
        }

        // 4. 統計與時間推進
        for dir in Direction::ALL {
            let lane = &mut self.lanes[dir];
            lane.stats.max_queue = lane.stats.max_queue.max(lane.queue.len() as u32);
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

    fn take_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sim(seed: u64, scenario: Scenario) -> Intersection {
        Intersection::new(SimConfig::default(), seed, scenario)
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
        // 對照實驗的前提：兩種配時看到的是同一批車
        let arrivals = |green: u32| {
            let mut s = sim(99, Scenario::PeakAsymmetric);
            (0..600)
                .map(|t| s.tick(fixed_light(t, green)).arrivals)
                .collect::<Vec<_>>()
        };
        assert_eq!(arrivals(30), arrivals(12));
    }

    #[test]
    fn 綠燈每兩秒放行一輛_起步延遲一個_headway() {
        let mut s = sim(1, Scenario::OffPeakBalanced);
        // 先手動排 3 台車（編號 1–3）。之後到達的車排在它們後面，不影響這 3 台
        for _ in 0..3 {
            let id = s.take_id();
            s.lanes[Direction::NorthSouth].queue.push_back(Vehicle {
                id,
                kind: VehicleKind::Car,
                arrival_s: 0,
            });
        }
        let mut departed = Vec::new();
        for _ in 0..8 {
            let out = s.tick(Some(Direction::NorthSouth));
            departed.extend(
                out.departures
                    .iter()
                    .filter(|d| d.id <= 3)
                    .map(|d| (d.id, d.departure_s)),
            );
        }
        // 綠燈在 t=0 亮：第 1 台 t=1 駛離，之後每 2 秒一台
        assert_eq!(departed, vec![(1, 1), (2, 3), (3, 5)]);
    }

    #[test]
    fn 紅燈不放行_等待時間由逐台時間戳算出() {
        let mut s = sim(5, Scenario::PeakAsymmetric);
        for _ in 0..20 {
            let out = s.tick(None);
            assert!(out.departures.is_empty());
        }
        let queued = s.queue_len(Direction::NorthSouth);
        assert!(queued > 0, "20 秒 λ=0.3 應該有車在排");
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
        let mut s = sim(11, Scenario::PeakAsymmetric);
        for t in 0..600 {
            s.tick(fixed_light(t, 30));
        }
        for dir in Direction::ALL {
            let st = s.stats(dir);
            assert_eq!(st.arrived, st.passed + u64::from(s.queue_len(dir)));
        }
    }

    #[test]
    fn 救護車排到隊首_綠燈立刻通過() {
        let mut s = sim(3, Scenario::PeakAsymmetric);
        for _ in 0..15 {
            s.tick(None);
        }
        assert!(s.queue_len(Direction::NorthSouth) > 1);
        let id = s.spawn_ambulance(Direction::NorthSouth).unwrap();
        assert_eq!(s.spawn_ambulance(Direction::EastWest), None, "同時最多一台");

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
        assert_eq!(s.stats(Direction::NorthSouth).passed, 0);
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
        // 救護車在該方向隊首
        let first_ew = queued
            .iter()
            .find(|(d, _)| *d == Direction::EastWest)
            .unwrap();
        assert_eq!(first_ew.1.id, amb);
        assert_eq!(first_ew.1.kind, VehicleKind::Ambulance);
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
    fn 突發壅塞六十秒後自動回到尖峰() {
        let mut s = sim(8, Scenario::Surge);
        assert_eq!(s.lambda().ns, 0.8);
        let mut ended_at = None;
        for t in 0..70 {
            if s.tick(None).events.contains(&SimEvent::SurgeEnded) {
                ended_at = Some(t);
            }
        }
        assert_eq!(ended_at, Some(59));
        assert_eq!(s.scenario(), Scenario::PeakAsymmetric);
        assert_eq!(s.lambda().ns, 0.30);
    }
}
