//! 批次實驗引擎（純邏輯，不做 IO）。
//!
//! 與即時模式用**同一份** [`Intersection`]（車流）與 [`Machine`]（號誌狀態機），
//! 差別只在時鐘：這裡是虛擬時鐘，迴圈全速跑、不 sleep。
//!
//! # 每個模擬秒的順序（定案）
//!
//! 對 `t = 0, 1, 2, …, duration_s - 1`：
//!
//! 1. 到了救護車時刻（`ambulance_every_s > 0` 且 `t > 0 && t % ambulance_every_s == 0`）：
//!    `sim.spawn_ambulance(dir)`，方向南北、東西輪流（第一台南北，由 `t / ambulance_every_s` 的奇偶決定，
//!    不受前一台有沒有排進去影響）；排進去才照 `engine.rs` 的 `start_ambulance` 一樣呼叫
//!    `machine.request_ambulance(dir)`。固定模式依設定不給優先（規格定案 ★1），
//!    照 `Machine` 的回傳處理，這裡不特判。
//! 2. `out = sim.tick(目前號誌的綠燈方向)`：綠燈方向取 `machine.state().green_direction()`，
//!    也就是一般綠燈或救護車優先時相的方向，其餘（黃燈、全紅、行人）為 `None`。
//! 3. `out.events` 裡的 `AmbulancePassed` → `machine.ambulance_passed()`（同 `engine.rs` 的 `on_sensor_event`）。
//! 4. `machine.tick(Some(sim.critical_queues()))`：用這一秒結束時各軸的**關鍵車道**台數
//!    （該軸排最長的那條車道）推進號誌，與即時模式吃的是同一種數字。
//!
//! 與即時模式的差別只有一個：即時模式裡燈號經網路最多晚 1 秒才到 Pi（規格第 5 節），
//! 批次是同一秒內交接。兩個模式在批次裡吃的是**同一種**交接方式，所以比較仍然公平。
//!
//! # 公平性
//!
//! - 到達只跟「種子＋情境＋車道設定」有關（亂數串流與號誌無關，`shared::sim` 有測試），
//!   所以固定與智慧看到的是同一批車（含每台車的來向與轉向；車道會因隊伍長短而不同）。
//! - 救護車用固定時刻表（不用隨機），兩模式完全相同：`SimConfig` 的隨機行人與隨機救護車固定為 0。
//!   救護車停在該軸哪個來向由模擬核心的獨立亂數串流決定，不影響一般車輛的來向與轉向。
//!
//! # 紀錄
//!
//! 每個模式產出每秒時序（[`TickRow`]）與逐台紀錄（[`VehicleRow`]）。
//! 實驗結束時還在排隊的車也會列出，`departure_s` 為 `None`。
//!
//! # 指標
//!
//! [`compute_metrics`] 是純 Rust 版的 [`ModeMetrics`]，用來與 DuckDB 用 SQL 算出的結果交叉比對（測試）。
//! 百分位數的定義與 DuckDB 的 `quantile_cont` 相同：對排序後的 `x[0..n-1]`，
//! 位置 `p × (n - 1)`，在相鄰兩個值之間線性內插。

use std::fmt;

use signalforge_shared::api::ExperimentRequest;
#[cfg(test)]
use signalforge_shared::api::{HistogramBin, ModeMetrics, TurnWaits, WAIT_HISTOGRAM_BIN_S};
use signalforge_shared::sim::{Intersection, SimConfig, SimEvent, VehicleKind};
use signalforge_shared::{Approach, Direction, Mode, PerDir, SignalState, Turn};

use crate::machine::{Machine, TimingConfig};

/// 實驗時長的合法範圍（秒）。
pub const MIN_DURATION_S: u32 = 60;
pub const MAX_DURATION_S: u32 = 3600;
/// 救護車間隔的下限（秒）；0 表示不放救護車。
pub const MIN_AMBULANCE_EVERY_S: u32 = 10;

/// 請求不合法。訊息直接回給呼叫端（繁體中文）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidRequest(pub String);

impl fmt::Display for InvalidRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for InvalidRequest {}

/// 檢查實驗請求。
pub fn validate(req: &ExperimentRequest) -> Result<(), InvalidRequest> {
    if !req.scenario.is_steady() {
        return Err(InvalidRequest(format!(
            "情境「{}」是暫態展示，不做穩態對照實驗；請改用尖峰不對稱或離峰均衡",
            req.scenario.label()
        )));
    }
    if !(MIN_DURATION_S..=MAX_DURATION_S).contains(&req.duration_s) {
        return Err(InvalidRequest(format!(
            "模擬時長 duration_s 必須在 {MIN_DURATION_S}–{MAX_DURATION_S} 秒之間（收到 {}）",
            req.duration_s
        )));
    }
    if req.ambulance_every_s != 0 && req.ambulance_every_s < MIN_AMBULANCE_EVERY_S {
        return Err(InvalidRequest(format!(
            "救護車間隔 ambulance_every_s 必須是 0（不放）或至少 {MIN_AMBULANCE_EVERY_S} 秒（收到 {}）",
            req.ambulance_every_s
        )));
    }
    Ok(())
}

/// 每秒時序的一列。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TickRow {
    /// 模擬秒（從 0 開始）。
    pub t: u32,
    /// 這一秒開始時的號誌狀態名稱（見 [`signal_name`]）與剩餘秒數。
    pub signal: &'static str,
    pub remaining: u8,
    /// 這一秒結束時兩向的排隊（含等待中的救護車）。
    pub queue: PerDir<u32>,
    /// 這一秒新到達的一般車輛。
    pub arrivals: PerDir<u32>,
    /// 到這一秒為止累計通過的一般車輛（不含救護車）。
    pub passed: PerDir<u64>,
}

/// 逐台紀錄的一列。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VehicleRow {
    pub vehicle_id: u64,
    pub direction: Direction,
    pub approach: Approach,
    /// 車道編號，0 = 最內側。
    pub lane: u8,
    pub turn: Turn,
    pub kind: VehicleKind,
    pub arrival_s: u32,
    /// 實驗結束時還在排隊的車為 `None`。
    pub departure_s: Option<u32>,
}

impl VehicleRow {
    pub fn wait_s(&self) -> Option<u32> {
        self.departure_s.map(|d| d - self.arrival_s)
    }
}

/// 一個模式跑完的全部紀錄。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModeRun {
    pub mode: Mode,
    pub ticks: Vec<TickRow>,
    /// 依 `vehicle_id` 排序。
    pub vehicles: Vec<VehicleRow>,
}

/// 兩個模式的結果（同一個種子、同一個情境）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchResult {
    pub fixed: ModeRun,
    pub smart: ModeRun,
}

impl BatchResult {
    pub fn modes(&self) -> [&ModeRun; 2] {
        [&self.fixed, &self.smart]
    }

    pub fn tick_rows(&self) -> u64 {
        self.modes().iter().map(|m| m.ticks.len() as u64).sum()
    }

    pub fn vehicle_rows(&self) -> u64 {
        self.modes().iter().map(|m| m.vehicles.len() as u64).sum()
    }
}

/// 模式在資料表與檔案裡的字串。
pub const fn mode_name(mode: Mode) -> &'static str {
    match mode {
        Mode::Fixed => "fixed",
        Mode::Smart => "smart",
    }
}

pub const fn direction_name(dir: Direction) -> &'static str {
    match dir {
        Direction::NorthSouth => "north_south",
        Direction::EastWest => "east_west",
    }
}

pub const fn approach_name(approach: Approach) -> &'static str {
    match approach {
        Approach::North => "north",
        Approach::South => "south",
        Approach::East => "east",
        Approach::West => "west",
    }
}

pub const fn turn_name(turn: Turn) -> &'static str {
    match turn {
        Turn::Left => "left",
        Turn::Straight => "straight",
        Turn::Right => "right",
    }
}

pub const fn kind_name(kind: VehicleKind) -> &'static str {
    match kind {
        VehicleKind::Car => "car",
        VehicleKind::Ambulance => "ambulance",
    }
}

/// 號誌狀態的名稱（與 JSON 的 `phase` 一致）。
pub const fn signal_name(state: SignalState) -> &'static str {
    match state {
        SignalState::NorthSouthGreen { .. } => "north_south_green",
        SignalState::NorthSouthYellow { .. } => "north_south_yellow",
        SignalState::EastWestGreen { .. } => "east_west_green",
        SignalState::EastWestYellow { .. } => "east_west_yellow",
        SignalState::PedestrianPhase { .. } => "pedestrian_phase",
        SignalState::AmbulancePriority { .. } => "ambulance_priority",
        SignalState::AllRed { .. } => "all_red",
    }
}

/// 實驗用的車流設定：呼叫端給的車道與轉向設定，但隨機行人與隨機救護車關掉（救護車改走固定時刻表），
/// 車流量倍率固定 1.0。儀表板即時調整的車流設定（流量、轉向、車道數）不影響對照實驗。
fn experiment_sim_config(base: &SimConfig) -> SimConfig {
    SimConfig {
        volume: 1.0,
        random_pedestrian_per_s: 0.0,
        random_ambulance_per_s: 0.0,
        ..base.clone()
    }
}

/// 第 `t` 秒要不要排救護車；要的話是哪個方向。南北、東西輪流，第一台南北。
fn ambulance_due(t: u32, every_s: u32) -> Option<Direction> {
    if every_s == 0 || t == 0 || !t.is_multiple_of(every_s) {
        return None;
    }
    Some(if (t / every_s) % 2 == 1 {
        Direction::NorthSouth
    } else {
        Direction::EastWest
    })
}

/// 同一個種子、同一個情境，固定與智慧各跑一次。請求要先通過 [`validate`]。
pub fn run_batch(
    req: &ExperimentRequest,
    timing: &TimingConfig,
    sim: &SimConfig,
) -> Result<BatchResult, InvalidRequest> {
    validate(req)?;
    sim.validate()
        .map_err(|e| InvalidRequest(format!("車道與轉向設定不合法：{e}")))?;
    Ok(BatchResult {
        fixed: run_mode(req, timing, sim, Mode::Fixed),
        smart: run_mode(req, timing, sim, Mode::Smart),
    })
}

fn run_mode(
    req: &ExperimentRequest,
    timing: &TimingConfig,
    sim_cfg: &SimConfig,
    mode: Mode,
) -> ModeRun {
    let mut sim = Intersection::new(experiment_sim_config(sim_cfg), req.seed, req.scenario);
    let mut machine = Machine::new(timing.clone(), mode);
    let mut ticks = Vec::with_capacity(req.duration_s as usize);
    let mut departures = Vec::new();

    for t in 0..req.duration_s {
        // 1. 救護車時刻表
        if let Some(dir) = ambulance_due(t, req.ambulance_every_s)
            && sim.spawn_ambulance(dir).is_some()
        {
            // 固定模式不做優先時，這裡回 NotPrioritized，什麼也不會變
            let _ = machine.request_ambulance(dir);
        }

        // 2. 車流前進一秒（用這一秒開始時的號誌）
        let state = machine.state();
        let out = sim.tick(state.green_direction());

        // 3. 救護車通過 → 結束優先時相
        for event in &out.events {
            if matches!(event, SimEvent::AmbulancePassed { .. }) {
                let _ = machine.ambulance_passed();
            }
        }
        departures.extend(out.departures.iter().copied());

        ticks.push(TickRow {
            t,
            signal: signal_name(state),
            remaining: state.remaining(),
            queue: sim.queues(),
            arrivals: out.arrivals,
            passed: PerDir::new(
                sim.stats(Direction::NorthSouth).passed,
                sim.stats(Direction::EastWest).passed,
            ),
        });

        // 4. 號誌用這一秒結束時的關鍵車道台數推進
        let _ = machine.tick(Some(sim.critical_queues()));
    }

    let mut vehicles: Vec<VehicleRow> = departures
        .into_iter()
        .map(|d| VehicleRow {
            vehicle_id: d.id,
            direction: d.direction,
            approach: d.approach,
            lane: d.lane,
            turn: d.turn,
            kind: d.kind,
            arrival_s: d.arrival_s,
            departure_s: Some(d.departure_s),
        })
        .collect();
    // 實驗結束時還在排隊的車：沒有駛離時間
    vehicles.extend(
        sim.queued_vehicles()
            .into_iter()
            .map(|(direction, v)| VehicleRow {
                vehicle_id: v.id,
                direction,
                approach: v.approach,
                lane: v.lane,
                turn: v.turn,
                kind: v.kind,
                arrival_s: v.arrival_s,
                departure_s: None,
            }),
    );
    vehicles.sort_by_key(|v| v.vehicle_id);

    ModeRun {
        mode,
        ticks,
        vehicles,
    }
}

#[cfg(test)]
/// `quantile_cont`：對已排序的資料取 `p` 分位數（線性內插）。空資料回 `None`。
fn quantile_cont(sorted: &[f64], p: f64) -> Option<f64> {
    let n = sorted.len();
    if n == 0 {
        return None;
    }
    let pos = p * (n - 1) as f64;
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    if lo == hi {
        return Some(sorted[lo]);
    }
    let frac = pos - lo as f64;
    Some(sorted[lo] + (sorted[hi] - sorted[lo]) * frac)
}

#[cfg(test)]
/// 純 Rust 版的指標，與 DuckDB 的 SQL 結果交叉比對用。等待時間只算一般車輛，救護車另計。
pub fn compute_metrics(run: &ModeRun) -> ModeMetrics {
    let cars = || run.vehicles.iter().filter(|v| v.kind == VehicleKind::Car);
    let ambulances = || {
        run.vehicles
            .iter()
            .filter(|v| v.kind == VehicleKind::Ambulance)
    };

    let mut waits: Vec<f64> = cars().filter_map(|v| v.wait_s()).map(f64::from).collect();
    waits.sort_by(f64::total_cmp);
    let arrived = cars().count() as u64;
    let passed = waits.len() as u64;
    let avg_wait_s = (passed > 0).then(|| waits.iter().sum::<f64>() / waits.len() as f64);
    let max_wait_s = waits.last().map(|&w| w as u32);

    // 直方圖：從 0 連續到最大等待所在的那一格，空格 count 為 0
    let mut wait_histogram = Vec::new();
    if let Some(max) = max_wait_s {
        let bins = (max / WAIT_HISTOGRAM_BIN_S) as usize + 1;
        let mut counts = vec![0u64; bins];
        for &w in &waits {
            counts[(w as u32 / WAIT_HISTOGRAM_BIN_S) as usize] += 1;
        }
        wait_histogram = counts
            .into_iter()
            .enumerate()
            .map(|(i, count)| HistogramBin {
                from_s: i as u32 * WAIT_HISTOGRAM_BIN_S,
                to_s: (i as u32 + 1) * WAIT_HISTOGRAM_BIN_S,
                count,
            })
            .collect();
    }

    let amb_waits: Vec<f64> = ambulances()
        .filter_map(|v| v.wait_s())
        .map(f64::from)
        .collect();

    let turn_avg = |turn: Turn| {
        let w: Vec<f64> = cars()
            .filter(|v| v.turn == turn)
            .filter_map(|v| v.wait_s())
            .map(f64::from)
            .collect();
        (!w.is_empty()).then(|| w.iter().sum::<f64>() / w.len() as f64)
    };

    ModeMetrics {
        mode: run.mode,
        arrived,
        passed,
        unfinished: arrived - passed,
        avg_wait_s,
        p50_wait_s: quantile_cont(&waits, 0.5),
        p90_wait_s: quantile_cont(&waits, 0.9),
        p99_wait_s: quantile_cont(&waits, 0.99),
        max_wait_s,
        wait_histogram,
        max_queue: PerDir::new(
            run.ticks.iter().map(|t| t.queue.ns).max().unwrap_or(0),
            run.ticks.iter().map(|t| t.queue.ew).max().unwrap_or(0),
        ),
        ambulances: ambulances().count() as u32,
        ambulances_passed: amb_waits.len() as u32,
        ambulance_avg_s: (!amb_waits.is_empty())
            .then(|| amb_waits.iter().sum::<f64>() / amb_waits.len() as f64),
        ambulance_max_s: amb_waits.iter().copied().reduce(f64::max).map(|w| w as u32),
        avg_wait_by_turn: TurnWaits {
            left: turn_avg(Turn::Left),
            straight: turn_avg(Turn::Straight),
            right: turn_avg(Turn::Right),
        },
    }
}

#[cfg(test)]
mod tests {
    use signalforge_shared::Scenario;

    use super::*;

    fn req(scenario: Scenario, seed: u64, duration_s: u32, every: u32) -> ExperimentRequest {
        ExperimentRequest {
            scenario,
            seed,
            duration_s,
            ambulance_every_s: every,
        }
    }

    fn run(r: &ExperimentRequest) -> BatchResult {
        run_batch(r, &TimingConfig::default(), &SimConfig::default()).unwrap()
    }

    #[test]
    fn 同種子跑兩次逐筆相同() {
        let r = req(Scenario::PeakAsymmetric, 20261222, 600, 120);
        let a = run(&r);
        let b = run(&r);
        assert_eq!(a, b);
        assert_ne!(
            a,
            run(&req(Scenario::PeakAsymmetric, 20261223, 600, 120)),
            "換種子結果要不同"
        );
    }

    #[test]
    fn 兩模式的到達序列逐筆相同() {
        for scenario in [Scenario::PeakAsymmetric, Scenario::OffPeakBalanced] {
            let result = run(&req(scenario, 7, 900, 120));
            let arrivals = |m: &ModeRun| m.ticks.iter().map(|t| t.arrivals).collect::<Vec<_>>();
            assert_eq!(
                arrivals(&result.fixed),
                arrivals(&result.smart),
                "{scenario:?}"
            );
            // 逐台的到達時間也要一樣：一般車輛依到達順序編號，兩模式的 (方向, 到達秒) 序列相同
            let cars = |m: &ModeRun| {
                let mut v: Vec<_> = m
                    .vehicles
                    .iter()
                    .filter(|v| v.kind == VehicleKind::Car)
                    .map(|v| (v.vehicle_id, v.approach, v.turn, v.arrival_s))
                    .collect();
                v.sort_by_key(|(id, approach, turn, arrival)| {
                    (*id, approach.index(), turn.code(), *arrival)
                });
                v
            };
            assert_eq!(cars(&result.fixed), cars(&result.smart), "{scenario:?}");
        }
    }

    #[test]
    fn 救護車時刻表兩模式相同_方向南北東西輪流() {
        let result = run(&req(Scenario::PeakAsymmetric, 3, 600, 100));
        let schedule = |m: &ModeRun| {
            m.vehicles
                .iter()
                .filter(|v| v.kind == VehicleKind::Ambulance)
                .map(|v| (v.arrival_s, v.direction))
                .collect::<Vec<_>>()
        };
        let expected = vec![
            (100, Direction::NorthSouth),
            (200, Direction::EastWest),
            (300, Direction::NorthSouth),
            (400, Direction::EastWest),
            (500, Direction::NorthSouth),
        ];
        assert_eq!(schedule(&result.fixed), expected);
        assert_eq!(schedule(&result.smart), expected);
    }

    #[test]
    fn 不放救護車時沒有救護車紀錄() {
        let result = run(&req(Scenario::OffPeakBalanced, 3, 300, 0));
        for m in result.modes() {
            assert!(m.vehicles.iter().all(|v| v.kind == VehicleKind::Car));
            let metrics = compute_metrics(m);
            assert_eq!(metrics.ambulances, 0);
            assert_eq!(metrics.ambulance_avg_s, None);
            assert_eq!(metrics.ambulance_max_s, None);
        }
    }

    #[test]
    fn 突發壅塞與超出範圍的時長與間隔被拒() {
        let timing = TimingConfig::default();
        let sim = SimConfig::default();
        let surge = run_batch(&req(Scenario::Surge, 1, 600, 120), &timing, &sim).unwrap_err();
        assert!(surge.0.contains("暫態"), "{surge}");
        for bad in [0, 59, 3601, u32::MAX] {
            let e =
                run_batch(&req(Scenario::PeakAsymmetric, 1, bad, 120), &timing, &sim).unwrap_err();
            assert!(e.0.contains("60–3600"), "{e}");
        }
        for ok in [60, 600, 3600] {
            assert!(run_batch(&req(Scenario::PeakAsymmetric, 1, ok, 120), &timing, &sim).is_ok());
        }
        for bad in [1, 9] {
            let e =
                run_batch(&req(Scenario::PeakAsymmetric, 1, 600, bad), &timing, &sim).unwrap_err();
            assert!(e.0.contains("ambulance_every_s"), "{e}");
        }
    }

    #[test]
    fn 每秒時序的長度與欄位合理() {
        let r = req(Scenario::PeakAsymmetric, 11, 600, 120);
        let result = run(&r);
        assert_eq!(result.tick_rows(), 1200);
        for m in result.modes() {
            assert_eq!(m.ticks.len(), 600);
            for (i, row) in m.ticks.iter().enumerate() {
                assert_eq!(row.t, i as u32);
            }
            // 累計通過不會倒退
            for w in m.ticks.windows(2) {
                assert!(w[1].passed.ns >= w[0].passed.ns);
                assert!(w[1].passed.ew >= w[0].passed.ew);
            }
            // 第 0 秒：南北綠燈剛開始
            assert_eq!(m.ticks[0].signal, "north_south_green");
        }
    }

    #[test]
    fn 車輛守恆_逐台紀錄與每秒時序對得上() {
        let r = req(Scenario::PeakAsymmetric, 99, 900, 120);
        let result = run(&r);
        for m in result.modes() {
            let metrics = compute_metrics(m);
            let last = m.ticks.last().unwrap();
            let arrived_total: u64 = m
                .ticks
                .iter()
                .map(|t| u64::from(t.arrivals.ns) + u64::from(t.arrivals.ew))
                .sum();
            assert_eq!(metrics.arrived, arrived_total);
            assert_eq!(metrics.passed, last.passed.ns + last.passed.ew);
            assert_eq!(metrics.arrived, metrics.passed + metrics.unfinished);
            // 沒駛離的車一定同時沒有 wait_s
            assert!(
                m.vehicles
                    .iter()
                    .all(|v| v.departure_s.is_some() == v.wait_s().is_some())
            );
            // 每台車編號唯一
            let mut ids: Vec<_> = m.vehicles.iter().map(|v| v.vehicle_id).collect();
            ids.dedup();
            assert_eq!(ids.len(), m.vehicles.len());
        }
    }

    #[test]
    fn 固定模式不做救護車優先_智慧模式有() {
        // 時間夠長、救護車夠多：智慧模式的救護車等待應明顯比固定短；這裡只驗證機制有作用，
        // 不比較具體數字（數字由實測產生）
        let result = run(&req(Scenario::PeakAsymmetric, 5, 1200, 100));
        let fixed = compute_metrics(&result.fixed);
        let smart = compute_metrics(&result.smart);
        assert!(fixed.ambulances >= 10 && smart.ambulances >= 10);
        assert!(smart.ambulances_passed > 0);
        // 智慧模式有出現救護車優先時相，固定模式沒有
        assert!(
            result
                .smart
                .ticks
                .iter()
                .any(|t| t.signal == "ambulance_priority")
        );
        assert!(
            result
                .fixed
                .ticks
                .iter()
                .all(|t| t.signal != "ambulance_priority")
        );
    }

    /// 手算的小例子：4 台一般車（等待 0、10、15、25）＋2 台救護車（等待 3、9）＋1 台沒駛離。
    fn tiny_run() -> ModeRun {
        let car = |id, arrival_s, departure_s| VehicleRow {
            vehicle_id: id,
            direction: Direction::NorthSouth,
            approach: Approach::North,
            lane: 0,
            turn: Turn::Straight,
            kind: VehicleKind::Car,
            arrival_s,
            departure_s,
        };
        let amb = |id, arrival_s, departure_s| VehicleRow {
            vehicle_id: id,
            direction: Direction::EastWest,
            approach: Approach::East,
            lane: 0,
            turn: Turn::Straight,
            kind: VehicleKind::Ambulance,
            arrival_s,
            departure_s: Some(departure_s),
        };
        let tick = |t, ns, ew| TickRow {
            t,
            signal: "all_red",
            remaining: 1,
            queue: PerDir::new(ns, ew),
            arrivals: PerDir::new(0, 0),
            passed: PerDir::new(0, 0),
        };
        ModeRun {
            mode: Mode::Smart,
            ticks: vec![tick(0, 3, 1), tick(1, 7, 0), tick(2, 5, 4)],
            vehicles: vec![
                car(1, 0, Some(0)),
                car(2, 0, Some(10)),
                car(3, 5, Some(20)),
                car(4, 5, Some(30)),
                car(5, 50, None),
                amb(6, 10, 13),
                amb(7, 20, 29),
            ],
        }
    }

    #[test]
    fn 指標手算小例子() {
        let m = compute_metrics(&tiny_run());
        assert_eq!(m.mode, Mode::Smart);
        assert_eq!((m.arrived, m.passed, m.unfinished), (5, 4, 1));
        // 等待：0、10、15、25 → 平均 12.5
        assert_eq!(m.avg_wait_s, Some(12.5));
        // quantile_cont：p50 位置 1.5 → (10+15)/2；p90 位置 2.7 → 15 + 0.7×10；p99 位置 2.97 → 15 + 0.97×10
        assert_eq!(m.p50_wait_s, Some(12.5));
        assert!((m.p90_wait_s.unwrap() - 22.0).abs() < 1e-9);
        assert!((m.p99_wait_s.unwrap() - 24.7).abs() < 1e-9);
        assert_eq!(m.max_wait_s, Some(25));
        // 直方圖每格 10 秒：[0,10)=1（等待 0）、[10,20)=2（10、15）、[20,30)=1（25）
        let counts: Vec<_> = m
            .wait_histogram
            .iter()
            .map(|b| (b.from_s, b.to_s, b.count))
            .collect();
        assert_eq!(counts, vec![(0, 10, 1), (10, 20, 2), (20, 30, 1)]);
        assert_eq!(m.max_queue, PerDir::new(7, 4));
        assert_eq!(m.ambulances, 2);
        assert_eq!(m.ambulances_passed, 2);
        assert_eq!(m.ambulance_avg_s, Some(6.0));
        assert_eq!(m.ambulance_max_s, Some(9));
        // tiny_run 的一般車輛都是直行
        assert_eq!(m.avg_wait_by_turn.straight, Some(12.5));
        assert_eq!(
            (m.avg_wait_by_turn.left, m.avg_wait_by_turn.right),
            (None, None)
        );
    }

    #[test]
    fn 依轉向分的平均等待_手算() {
        let mut run = tiny_run();
        let mut add = |id, turn, wait: u32| {
            run.vehicles.push(VehicleRow {
                vehicle_id: id,
                direction: Direction::NorthSouth,
                approach: Approach::South,
                lane: 0,
                turn,
                kind: VehicleKind::Car,
                arrival_s: 100,
                departure_s: Some(100 + wait),
            });
        };
        add(20, Turn::Left, 10);
        add(21, Turn::Left, 20);
        add(22, Turn::Right, 7);
        let m = compute_metrics(&run);
        assert_eq!(m.avg_wait_by_turn.left, Some(15.0));
        assert_eq!(m.avg_wait_by_turn.right, Some(7.0));
        assert_eq!(m.avg_wait_by_turn.straight, Some(12.5));
    }

    #[test]
    fn 逐台紀錄帶來向車道轉向_且守恆() {
        let result = run(&req(Scenario::PeakAsymmetric, 31, 900, 120));
        for m in result.modes() {
            let cars: Vec<_> = m
                .vehicles
                .iter()
                .filter(|v| v.kind == VehicleKind::Car)
                .collect();
            for v in &cars {
                assert_eq!(v.approach.axis(), v.direction);
                assert!(
                    signalforge_shared::sim::allowed_lanes(2, v.turn)
                        .contains(&usize::from(v.lane)),
                    "{v:?}"
                );
            }
            // 三種轉向都有車，且左轉等得比直行久（共用車道、對向讓行）——只驗證有資料，不比數字
            let metrics = compute_metrics(m);
            assert!(metrics.avg_wait_by_turn.left.is_some());
            assert!(metrics.avg_wait_by_turn.straight.is_some());
            assert!(metrics.avg_wait_by_turn.right.is_some());
            for v in m
                .vehicles
                .iter()
                .filter(|v| v.kind == VehicleKind::Ambulance)
            {
                assert_eq!((v.lane, v.turn), (0, Turn::Straight));
            }
        }
    }

    #[test]
    fn 車道設定改變結果_不合法的設定被拒() {
        let r = req(Scenario::PeakAsymmetric, 5, 600, 0);
        let timing = TimingConfig::default();
        let with = |lanes: u8| {
            let cfg = SimConfig {
                lanes_per_approach: lanes,
                ..SimConfig::default()
            };
            run_batch(&r, &timing, &cfg).unwrap()
        };
        let (one, three) = (with(1), with(3));
        // 到達率 = 每車道 λ × 車道數：車道越多，到達的車越多
        let arrived = |b: &BatchResult| compute_metrics(&b.fixed).arrived;
        assert!(arrived(&three) > arrived(&one) * 2);
        assert_eq!(with(2), run(&r), "預設就是 2 車道");

        let bad = SimConfig {
            lanes_per_approach: 5,
            ..SimConfig::default()
        };
        let err = run_batch(&r, &timing, &bad).unwrap_err();
        assert!(err.0.contains("lanes_per_approach"), "{err}");
    }

    #[test]
    fn 直方圖中間的空格也要列出_count_為零() {
        let mut run = tiny_run();
        // 加一台等待 45 秒的車：[30,40) 空、[40,50) 有一台
        run.vehicles.push(VehicleRow {
            vehicle_id: 8,
            direction: Direction::EastWest,
            approach: Approach::West,
            lane: 1,
            turn: Turn::Right,
            kind: VehicleKind::Car,
            arrival_s: 0,
            departure_s: Some(45),
        });
        let m = compute_metrics(&run);
        let counts: Vec<_> = m.wait_histogram.iter().map(|b| b.count).collect();
        assert_eq!(counts, vec![1, 2, 1, 0, 1]);
        assert_eq!(
            m.wait_histogram.iter().map(|b| b.count).sum::<u64>(),
            m.passed
        );
    }

    #[test]
    fn 沒有任何車駛離時的指標() {
        let run = ModeRun {
            mode: Mode::Fixed,
            ticks: vec![],
            vehicles: vec![VehicleRow {
                vehicle_id: 1,
                direction: Direction::NorthSouth,
                approach: Approach::North,
                lane: 0,
                turn: Turn::Left,
                kind: VehicleKind::Car,
                arrival_s: 0,
                departure_s: None,
            }],
        };
        let m = compute_metrics(&run);
        assert_eq!((m.arrived, m.passed, m.unfinished), (1, 0, 1));
        assert_eq!(m.avg_wait_s, None);
        assert_eq!(m.p50_wait_s, None);
        assert_eq!(m.max_wait_s, None);
        assert!(m.wait_histogram.is_empty());
        assert_eq!(m.max_queue, PerDir::new(0, 0));
    }

    #[test]
    fn 單一資料點的百分位數就是它自己() {
        assert_eq!(quantile_cont(&[7.0], 0.99), Some(7.0));
        assert_eq!(quantile_cont(&[], 0.5), None);
        assert_eq!(quantile_cont(&[1.0, 3.0], 0.5), Some(2.0));
    }

    #[test]
    fn 救護車時刻表函式() {
        assert_eq!(ambulance_due(0, 120), None);
        assert_eq!(ambulance_due(120, 120), Some(Direction::NorthSouth));
        assert_eq!(ambulance_due(240, 120), Some(Direction::EastWest));
        assert_eq!(ambulance_due(360, 120), Some(Direction::NorthSouth));
        assert_eq!(ambulance_due(121, 120), None);
        assert_eq!(ambulance_due(120, 0), None);
    }
}
