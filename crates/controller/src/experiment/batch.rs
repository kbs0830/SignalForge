//! 批次實驗引擎（純邏輯，不做 IO）：整座中正路交流道（兩個路口＋兩條連接段）。
//!
//! 與即時模式用**同一份** [`Interchange`]（車流）、[`Machine`]（號誌狀態機）與 [`coord::observe`]（兩個路口的觀測），
//! 差別只在時鐘：這裡是虛擬時鐘，迴圈全速跑、不 sleep。
//!
//! # 每個模擬秒的順序（定案）
//!
//! 對 `t = 0, 1, 2, …, duration_s - 1`：
//!
//! 1. 到了救護車時刻（`ambulance_every_s > 0` 且 `t > 0 && t % ambulance_every_s == 0`）：
//!    `sim.spawn_ambulance(dir)`，路線 `north_south`（W 下匝道直行平面道路）與 `east_west`
//!    （W 中正一路東行 → 連接段 → E 中正一路東行）輪流，第一台 `north_south`；
//!    排進去才對 W 的狀態機發優先請求（時相用 [`coord::ambulance_phase_w`]，與即時引擎同一個函式）。
//!    固定模式不做救護車優先（定案 ★1），狀態機回 `NotPrioritized`，這裡不特判。
//! 2. 東行救護車駛進連接段後 `max(0, link_travel_s − 4)` 秒（[`coord::ambulance_e_delay_s`]）才對 E 發優先請求，
//!    讓它到站時 E 的時相 0 已是綠燈（倒數的位置與即時引擎一樣：每秒開頭先倒數）。
//! 3. `out = sim.tick(兩個路口目前的放行來向)`：放行遮罩由 [`JunctionSignal::new`] 依配置與燈號算出，與下行給 Pi 的是同一個函式。
//! 4. `out.events` 裡的 `AmbulancePassed` → 對應路口的 `machine.ambulance_passed()`；
//!    東行救護車通過 W（非最後一站）時排定對 E 的請求；最後一站通過才算整趟完成。
//! 5. `coord::observe(&sim, …)` 算兩個路口這一秒結束時的觀測，兩台狀態機各 `tick` 一次。
//!
//! 與即時模式的差別只有一個：即時模式裡燈號經網路最多晚 1 秒才到 Pi（規格第 5 節），
//! 批次是同一秒內交接。兩個模式在批次裡吃的是**同一種**交接方式，所以比較仍然公平。
//!
//! 實驗不放行人按鈕：行人觸動（現況全路口全紅、改善後右轉動線停 12 秒）本身就是兩種配置的差異來源，
//! 排進固定時刻表會讓「配置」與「事件」糾在一起，且設計沒有定行人時刻表；`SimConfig` 的隨機行人也固定為 0。
//!
//! # 公平性
//!
//! - 到達與每台車的整條路線只跟「種子＋情境＋車流設定」有關（亂數串流與號誌無關，`shared::sim` 有測試），
//!   所以固定與智慧看到的是同一批車、同一批去向。
//! - 救護車用固定時刻表（不用亂數），兩模式完全相同。
//!
//! # 紀錄
//!
//! 每個模式產出每秒時序（[`TickRow`]）與逐台紀錄（[`VehicleRow`]）。
//! 一台車的「等待」＝它在各停止線排隊秒數的總和（連接段行駛時間不算）；
//! 實驗結束時還沒離開系統的車（排隊中或在連接段上）也會列出，`departure_s` 為 `None`、沒有總等待。
//!
//! # 指標
//!
//! [`compute_metrics`] 是純 Rust 版的 [`ModeMetrics`]，用來與 DuckDB 用 SQL 算出的結果交叉比對（測試）。
//! 百分位數的定義與 DuckDB 的 `quantile_cont` 相同：對排序後的 `x[0..n-1]`，
//! 位置 `p × (n - 1)`，在相鄰兩個值之間線性內插。

use std::collections::BTreeMap;
use std::fmt;

use signalforge_shared::api::ExperimentRequest;
#[cfg(test)]
use signalforge_shared::api::{HistogramBin, ModeMetrics, RouteWait, WAIT_HISTOGRAM_BIN_S};
use signalforge_shared::api::{PerJunction, PerLink};
use signalforge_shared::geo::{Dest, Junction, Layout, Link, RouteClass};
use signalforge_shared::sim::{Interchange, ReleaseSignal, SimConfig, SimEvent, VehicleKind};
use signalforge_shared::{Direction, JunctionSignal, Mode, SignalState};

use crate::coord::{self, CoordParams};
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
    /// 這一秒（放行時）兩個路口的號誌：狀態名稱（見 [`signal_name`]）、剩餘秒數、所屬時相（全紅與行人時相沒有）。
    pub signal: PerJunction<&'static str>,
    pub remaining: PerJunction<u8>,
    pub phase: PerJunction<Option<u8>>,
    /// 這一秒結束時兩個路口各車道排隊總和（含等待中的救護車）。
    pub queue: PerJunction<u32>,
    /// 這一秒結束時兩條連接段的占用（行駛中的車＋下游被供車來向的排隊）。
    pub link_occupancy: PerLink<u32>,
    /// 到這一秒為止兩條連接段累計滿載秒數（占用 ≥ 容量）。
    pub link_full_s: PerLink<u32>,
    /// 到這一秒為止累計的交織衝突次數（兩個路口加總）。現況改成平面側車道與下匝道分開放行之後恆為 0。
    pub weaving_conflicts: u64,
    /// 這一秒結束時兩個路口的下匝道溢出台數（各車道排隊超過每車道停等區容量的部分加總）；大於 0 ＝ 回堵到國道。
    pub ramp_overflow: PerJunction<u32>,
    /// 到這一秒為止兩個路口累計的回堵秒數（溢出台數 > 0 的秒數）。
    pub ramp_overflow_s: PerJunction<u32>,
    /// 這一秒新到達整個系統的一般車輛（6 個進入點加總）。
    pub arrivals: u32,
    /// 到這一秒為止累計離開整個系統的一般車輛（不含救護車）。
    pub passed: u64,
}

/// 逐台紀錄的一列。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VehicleRow {
    pub vehicle_id: u64,
    pub class: RouteClass,
    pub kind: VehicleKind,
    /// 進入整個系統的模擬秒。
    pub arrival_s: u32,
    /// 在西側、東側路口停止線前排隊的秒數；沒有駛離過那個停止線為 `None`。
    pub wait_w_s: Option<u32>,
    pub wait_e_s: Option<u32>,
    /// 離開整個系統的模擬秒；實驗結束時還在系統內為 `None`。
    pub departure_s: Option<u32>,
    /// 離開時的去向；還在系統內為 `None`。
    pub final_dest: Option<Dest>,
}

impl VehicleRow {
    /// 總排隊秒數（各停止線排隊秒數的總和）。還沒離開系統的車回 `None`。
    pub fn wait_s(&self) -> Option<u32> {
        self.departure_s
            .map(|_| self.wait_w_s.unwrap_or(0) + self.wait_e_s.unwrap_or(0))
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

/// 兩個模式的結果（同一個種子、同一個情境、同一種配置）。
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

pub const fn kind_name(kind: VehicleKind) -> &'static str {
    match kind {
        VehicleKind::Car => "car",
        VehicleKind::Ambulance => "ambulance",
    }
}

pub const fn layout_name(layout: Layout) -> &'static str {
    match layout {
        Layout::Before => "before",
        Layout::After => "after",
    }
}

pub const fn dest_name(dest: Dest) -> &'static str {
    match dest {
        Dest::West => "west",
        Dest::East => "east",
        Dest::Surface => "surface",
        Dest::OnRamp => "on_ramp",
    }
}

/// 號誌狀態的名稱（時相編號另存）。
pub const fn signal_name(state: SignalState) -> &'static str {
    match state {
        SignalState::Green { .. } => "green",
        SignalState::Yellow { .. } => "yellow",
        SignalState::AllRed { .. } => "all_red",
        SignalState::Pedestrian { .. } => "pedestrian",
        SignalState::Ambulance { .. } => "ambulance",
    }
}

/// 實驗用的車流設定：沿用呼叫端給的去向比例與連接段參數，配置用請求指定的，
/// 車流量倍率固定 1.0、隨機行人與隨機救護車關掉（救護車改走固定時刻表）。
/// 儀表板即時調整的車流設定不影響對照實驗。
pub fn experiment_sim_config(base: &SimConfig, layout: Layout) -> SimConfig {
    SimConfig {
        volume: 1.0,
        random_pedestrian_per_s: 0.0,
        random_ambulance_per_s: 0.0,
        layout,
        ..base.clone()
    }
}

/// 第 `t` 秒要不要排救護車；要的話是哪條路線。南北（下匝道）、東西（中正一路東行）輪流，第一台南北。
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

/// 同一個種子、同一個情境、同一種配置，固定與智慧各跑一次。請求要先通過 [`validate`]。
pub fn run_batch(
    req: &ExperimentRequest,
    timing: &TimingConfig,
    sim: &SimConfig,
) -> Result<BatchResult, InvalidRequest> {
    validate(req)?;
    let sim = experiment_sim_config(sim, req.layout);
    sim.validate()
        .map_err(|e| InvalidRequest(format!("車流設定不合法：{e}")))?;
    timing
        .validate()
        .map_err(|e| InvalidRequest(format!("配時設定不合法：{e}")))?;
    Ok(BatchResult {
        fixed: run_mode(req, timing, &sim, Mode::Fixed),
        smart: run_mode(req, timing, &sim, Mode::Smart),
    })
}

/// 逐台紀錄的累積器：每次駛離停止線更新一次。
struct Acc {
    class: RouteClass,
    kind: VehicleKind,
    arrival_s: u32,
    wait_w_s: Option<u32>,
    wait_e_s: Option<u32>,
    departure_s: Option<u32>,
    final_dest: Option<Dest>,
}

fn run_mode(
    req: &ExperimentRequest,
    timing: &TimingConfig,
    sim_cfg: &SimConfig,
    mode: Mode,
) -> ModeRun {
    let layout = sim_cfg.layout;
    let mut sim = Interchange::new(sim_cfg.clone(), req.seed, req.scenario);
    let mut machines = Junction::ALL.map(|j| Machine::new(j, layout, timing.clone(), mode));
    let params = CoordParams {
        layout,
        link_capacity: Link::ALL.map(|l| sim.link_capacity(l)),
        priority_ratio: timing.link_priority_ratio,
        ramp_storage_per_lane: sim_cfg.ramp_storage_per_lane(),
        ramp_priority_ratio: timing.ramp_priority_ratio,
    };
    let link_travel_s = sim_cfg.link_travel_s;

    let mut ticks = Vec::with_capacity(req.duration_s as usize);
    let mut rows: BTreeMap<u64, Acc> = BTreeMap::new();
    let mut passed: u64 = 0;
    // 東行救護車駛進連接段後，還要幾秒對 E 發優先請求
    let mut e_ambulance_in: Option<u32> = None;
    // 這台救護車有沒有被 W 受理優先（固定模式不受理，也就不會對 E 發請求）
    let mut ambulance_prioritized = false;

    for t in 0..req.duration_s {
        // 1. 救護車時刻表
        if let Some(dir) = ambulance_due(t, req.ambulance_every_s)
            && sim.spawn_ambulance(dir).is_some()
        {
            let phase = coord::ambulance_phase_w(layout, dir);
            let _ = machines[Junction::W.index()].request_ambulance(phase);
            ambulance_prioritized = machines[Junction::W.index()].prioritizes_ambulance();
            e_ambulance_in = None;
        }

        // 2. 東行救護車進連接段後，在它到達前讓 E 的時相 0 轉綠
        if let Some(left) = e_ambulance_in {
            if left <= 1 {
                e_ambulance_in = None;
                request_ambulance_at_e(&mut machines, layout);
            } else {
                e_ambulance_in = Some(left - 1);
            }
        }

        // 3. 車流前進一秒（用這一秒開始時的號誌）
        let states = machines.each_ref().map(Machine::state);
        let signals: [ReleaseSignal; 2] = std::array::from_fn(|i| {
            let j = Junction::ALL[i];
            let js = JunctionSignal::new(j, layout, states[i], machines[i].ped_hold_left_s());
            ReleaseSignal {
                release: js.release,
                ped_hold: js.ped_hold_s > 0,
            }
        });
        let out = sim.tick(&signals);

        // 4. 救護車通過 → 結束該路口的優先時相；東行的非最後一站要排定對 E 的請求
        for event in &out.events {
            if let SimEvent::AmbulancePassed {
                direction,
                junction,
                is_final,
                ..
            } = *event
            {
                let _ = machines[junction.index()].ambulance_passed();
                if is_final {
                    e_ambulance_in = None;
                } else if ambulance_prioritized
                    && junction == Junction::W
                    && direction == Direction::EastWest
                {
                    let delay = coord::ambulance_e_delay_s(link_travel_s);
                    if delay == 0 {
                        request_ambulance_at_e(&mut machines, layout);
                    } else {
                        e_ambulance_in = Some(delay);
                    }
                }
            }
        }

        // 逐台紀錄
        for d in &out.departures {
            let acc = rows.entry(d.id).or_insert(Acc {
                class: d.class,
                kind: d.kind,
                arrival_s: d.origin_s,
                wait_w_s: None,
                wait_e_s: None,
                departure_s: None,
                final_dest: None,
            });
            match d.junction {
                Junction::W => acc.wait_w_s = Some(d.wait_s),
                Junction::E => acc.wait_e_s = Some(d.wait_s),
            }
            if d.is_final {
                acc.departure_s = Some(d.departure_s);
                acc.final_dest = Some(d.dest);
                if d.kind == VehicleKind::Car {
                    passed += 1;
                }
            }
        }

        ticks.push(TickRow {
            t,
            signal: PerJunction {
                w: signal_name(states[0]),
                e: signal_name(states[1]),
            },
            remaining: PerJunction {
                w: states[0].remaining(),
                e: states[1].remaining(),
            },
            phase: PerJunction {
                w: states[0].phase(),
                e: states[1].phase(),
            },
            queue: PerJunction {
                w: sim.queue_len(Junction::W),
                e: sim.queue_len(Junction::E),
            },
            link_occupancy: PerLink {
                eastbound: sim.link_occupancy(Link::Eastbound),
                westbound: sim.link_occupancy(Link::Westbound),
            },
            link_full_s: PerLink {
                eastbound: sim.link_full_seconds(Link::Eastbound),
                westbound: sim.link_full_seconds(Link::Westbound),
            },
            weaving_conflicts: sim.weaving_conflicts(),
            ramp_overflow: PerJunction {
                w: out.ramp_overflow[Junction::W.index()],
                e: out.ramp_overflow[Junction::E.index()],
            },
            ramp_overflow_s: PerJunction {
                w: sim.ramp_overflow_seconds(Junction::W),
                e: sim.ramp_overflow_seconds(Junction::E),
            },
            arrivals: out.arrivals.iter().sum(),
            passed,
        });

        // 5. 號誌用這一秒結束時的觀測推進（兩個路口、連接段占用，與即時模式同一個函式）
        let obs = coord::observe(&sim, &params);
        for (machine, o) in machines.iter_mut().zip(obs.iter()) {
            let _ = machine.tick(Some(o));
        }
    }

    // 實驗結束時還在系統內的車（排隊中或在連接段上）：沒離開時間；已經駛離過某個停止線的保留那段等待
    let unfinished = sim
        .queued_vehicles()
        .into_iter()
        .map(|(_, _, v)| v)
        .chain(Link::ALL.into_iter().flat_map(|l| sim.link_vehicles(l)))
        // 還在路線起點開過來、沒到停止線的救護車
        .chain(sim.approaching_ambulance().map(|(_, _, v)| v));
    for v in unfinished {
        rows.entry(v.id).or_insert(Acc {
            class: v.class,
            kind: v.kind,
            arrival_s: v.origin_s,
            wait_w_s: None,
            wait_e_s: None,
            departure_s: None,
            final_dest: None,
        });
    }

    let vehicles = rows
        .into_iter()
        .map(|(vehicle_id, a)| VehicleRow {
            vehicle_id,
            class: a.class,
            kind: a.kind,
            arrival_s: a.arrival_s,
            wait_w_s: a.wait_w_s,
            wait_e_s: a.wait_e_s,
            departure_s: a.departure_s,
            final_dest: a.final_dest,
        })
        .collect();

    ModeRun {
        mode,
        ticks,
        vehicles,
    }
}

/// 對 E 路口發救護車優先請求（東行救護車即將抵達）。
fn request_ambulance_at_e(machines: &mut [Machine; 2], layout: Layout) {
    let phase = coord::ambulance_phase_e(layout);
    let _ = machines[Junction::E.index()].request_ambulance(phase);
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
/// 純 Rust 版的指標，與 DuckDB 的 SQL 結果交叉比對用。等待時間只算已離開系統的一般車輛，救護車另計。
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

    let avg_wait_by_route = RouteClass::ALL
        .iter()
        .map(|&class| {
            let w: Vec<f64> = cars()
                .filter(|v| v.class == class)
                .filter_map(|v| v.wait_s())
                .map(f64::from)
                .collect();
            let avg = (!w.is_empty()).then(|| w.iter().sum::<f64>() / w.len() as f64);
            RouteWait::new(class, w.len() as u64, avg)
        })
        .collect();

    let last = run.ticks.last();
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
        max_queue: Default::default(),
        ambulances: ambulances().count() as u32,
        ambulances_passed: amb_waits.len() as u32,
        ambulance_avg_s: (!amb_waits.is_empty())
            .then(|| amb_waits.iter().sum::<f64>() / amb_waits.len() as f64),
        ambulance_max_s: amb_waits.iter().copied().reduce(f64::max).map(|w| w as u32),
        avg_wait_by_turn: Default::default(),
        max_queue_by_junction: PerJunction {
            w: run.ticks.iter().map(|t| t.queue.w).max().unwrap_or(0),
            e: run.ticks.iter().map(|t| t.queue.e).max().unwrap_or(0),
        },
        link_full_s: last.map(|t| t.link_full_s).unwrap_or_default(),
        weaving_conflicts: last.map_or(0, |t| t.weaving_conflicts),
        ramp_overflow_s: last.map(|t| t.ramp_overflow_s).unwrap_or_default(),
        max_ramp_overflow: PerJunction {
            w: run
                .ticks
                .iter()
                .map(|t| t.ramp_overflow.w)
                .max()
                .unwrap_or(0),
            e: run
                .ticks
                .iter()
                .map(|t| t.ramp_overflow.e)
                .max()
                .unwrap_or(0),
        },
        avg_wait_by_route,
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
            layout: Layout::After,
        }
    }

    fn req_layout(layout: Layout, seed: u64) -> ExperimentRequest {
        ExperimentRequest {
            layout,
            ..req(Scenario::PeakAsymmetric, seed, 600, 120)
        }
    }

    fn run(r: &ExperimentRequest) -> BatchResult {
        run_batch(r, &TimingConfig::default(), &SimConfig::default()).unwrap()
    }

    #[test]
    fn 同種子跑兩次逐筆相同() {
        for layout in Layout::ALL {
            let r = req_layout(layout, 20261222);
            let a = run(&r);
            let b = run(&r);
            assert_eq!(a, b, "{layout:?}");
            assert_ne!(a, run(&req_layout(layout, 20261223)), "換種子結果要不同");
        }
    }

    #[test]
    fn 兩模式的到達與路線逐筆相同() {
        for scenario in [Scenario::PeakAsymmetric, Scenario::OffPeakBalanced] {
            for layout in Layout::ALL {
                let r = ExperimentRequest {
                    layout,
                    ..req(scenario, 7, 900, 120)
                };
                let result = run(&r);
                let arrivals = |m: &ModeRun| m.ticks.iter().map(|t| t.arrivals).collect::<Vec<_>>();
                assert_eq!(
                    arrivals(&result.fixed),
                    arrivals(&result.smart),
                    "{scenario:?} {layout:?}"
                );
                // 逐台：車輛編號、路線類別、進入系統的秒數都一樣（去向在到達當下就抽完，與號誌無關）
                let cars = |m: &ModeRun| {
                    m.vehicles
                        .iter()
                        .filter(|v| v.kind == VehicleKind::Car)
                        .map(|v| (v.vehicle_id, v.class, v.arrival_s))
                        .collect::<Vec<_>>()
                };
                assert_eq!(cars(&result.fixed), cars(&result.smart), "{scenario:?}");
            }
        }
    }

    #[test]
    fn 救護車時刻表兩模式相同_路線南北東西輪流() {
        let result = run(&req(Scenario::PeakAsymmetric, 3, 600, 100));
        let schedule = |m: &ModeRun| {
            m.vehicles
                .iter()
                .filter(|v| v.kind == VehicleKind::Ambulance)
                .map(|v| (v.arrival_s, v.class))
                .collect::<Vec<_>>()
        };
        // 南北＝W 下匝道直行平面道路；東西＝W 中正一路東行
        let expected = vec![
            (100, RouteClass::WOffRampStraight),
            (200, RouteClass::WEb),
            (300, RouteClass::WOffRampStraight),
            (400, RouteClass::WEb),
            (500, RouteClass::WOffRampStraight),
        ];
        assert_eq!(schedule(&result.fixed), expected);
        assert_eq!(schedule(&result.smart), expected);
    }

    #[test]
    fn 救護車兩條路線在批次中都完成_全程等燈秒數是各停止線加總() {
        let result = run(&req(Scenario::PeakAsymmetric, 20261222, 600, 120));
        // 預設 600 秒：t = 120、240、360、480 共 4 台
        for m in result.modes() {
            let ambs: Vec<_> = m
                .vehicles
                .iter()
                .filter(|v| v.kind == VehicleKind::Ambulance)
                .collect();
            assert_eq!(ambs.len(), 4, "{:?}", m.mode);
            assert_eq!(
                ambs.iter().map(|v| v.arrival_s).collect::<Vec<_>>(),
                vec![120, 240, 360, 480]
            );
        }
        let smart_ambs: Vec<_> = result
            .smart
            .vehicles
            .iter()
            .filter(|v| v.kind == VehicleKind::Ambulance)
            .collect();
        // 智慧模式有優先：兩條路線的救護車都要通過
        assert!(
            smart_ambs.iter().all(|v| v.departure_s.is_some()),
            "{smart_ambs:?}"
        );
        for v in smart_ambs {
            match v.class {
                RouteClass::WOffRampStraight => {
                    assert_eq!(v.final_dest, Some(Dest::Surface));
                    assert!(v.wait_w_s.is_some() && v.wait_e_s.is_none(), "{v:?}");
                }
                RouteClass::WEb => {
                    // 東西向：W 與 E 各通過一次，最後去向中正一路往東
                    assert_eq!(v.final_dest, Some(Dest::East));
                    assert!(v.wait_w_s.is_some() && v.wait_e_s.is_some(), "{v:?}");
                }
                other => panic!("救護車不該是 {other:?}"),
            }
            assert_eq!(
                v.wait_s(),
                Some(v.wait_w_s.unwrap_or(0) + v.wait_e_s.unwrap_or(0))
            );
        }
        // 兩條路線都出現過
        assert!(
            result
                .smart
                .vehicles
                .iter()
                .any(|v| v.kind == VehicleKind::Ambulance && v.class == RouteClass::WEb)
        );
    }

    #[test]
    fn 智慧模式救護車優先_固定模式沒有() {
        let result = run(&req(Scenario::PeakAsymmetric, 5, 1200, 100));
        let fixed = compute_metrics(&result.fixed);
        let smart = compute_metrics(&result.smart);
        assert!(fixed.ambulances >= 10 && smart.ambulances >= 10);
        assert!(smart.ambulances_passed > 0);
        let has_amb = |m: &ModeRun| {
            m.ticks
                .iter()
                .any(|t| t.signal.w == "ambulance" || t.signal.e == "ambulance")
        };
        assert!(has_amb(&result.smart));
        assert!(!has_amb(&result.fixed));
    }

    #[test]
    fn 兩種配置的交織衝突都為零_現況改成四個時相輪流放行() {
        let before = run(&req_layout(Layout::Before, 20261222));
        let after = run(&req_layout(Layout::After, 20261222));
        for m in before.modes().into_iter().chain(after.modes()) {
            assert_eq!(
                compute_metrics(m).weaving_conflicts,
                0,
                "平面側車道與下匝道分開時相、不會同時放行：{:?}",
                m.mode
            );
        }
    }

    #[test]
    fn 匝道回堵指標_累計秒數與最大溢出台數和逐秒資料一致() {
        for layout in [Layout::Before, Layout::After] {
            let b = run(&req_layout(layout, 20261222));
            for m in b.modes() {
                let metrics = compute_metrics(m);
                for j in Junction::ALL {
                    let secs = m
                        .ticks
                        .iter()
                        .filter(|t| t.ramp_overflow.get(j) > 0)
                        .count() as u32;
                    assert_eq!(
                        metrics.ramp_overflow_s.get(j),
                        secs,
                        "{layout:?} {:?} {j:?}",
                        m.mode
                    );
                    let max = m
                        .ticks
                        .iter()
                        .map(|t| t.ramp_overflow.get(j))
                        .max()
                        .unwrap();
                    assert_eq!(metrics.max_ramp_overflow.get(j), max);
                }
            }
        }
    }

    #[test]
    fn 連接段滿載秒數_小容量設定下出現_預設容量下較少() {
        let r = req(Scenario::PeakAsymmetric, 11, 600, 0);
        let timing = TimingConfig::default();
        let small = SimConfig {
            link_storage_per_lane: 1,
            ..SimConfig::default()
        };
        let tight = run_batch(&r, &timing, &small).unwrap();
        let normal = run(&r);
        let full = |b: &BatchResult| {
            let m = compute_metrics(&b.fixed).link_full_s;
            m.eastbound + m.westbound
        };
        assert!(full(&tight) > 0, "容量 3 台時連接段一定會滿");
        assert!(full(&tight) >= full(&normal));
        // 累計值：每秒時序不會倒退，且與最後一列一致
        for m in tight.modes() {
            for w in m.ticks.windows(2) {
                assert!(w[1].link_full_s.eastbound >= w[0].link_full_s.eastbound);
                assert!(w[1].link_full_s.westbound >= w[0].link_full_s.westbound);
            }
            let metrics = compute_metrics(m);
            assert_eq!(metrics.link_full_s, m.ticks.last().unwrap().link_full_s);
            // 滿載秒數不可能超過實驗時長
            assert!(metrics.link_full_s.eastbound <= 600 && metrics.link_full_s.westbound <= 600);
        }
        // 滿的那一秒占用要真的 ≥ 容量
        let cap = small.link_capacity(Link::Eastbound);
        let full_ticks = tight
            .fixed
            .ticks
            .iter()
            .filter(|t| t.link_occupancy.eastbound >= cap)
            .count() as u32;
        assert!(full_ticks > 0);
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
        let result = run(&req(Scenario::PeakAsymmetric, 11, 600, 120));
        assert_eq!(result.tick_rows(), 1200);
        for m in result.modes() {
            assert_eq!(m.ticks.len(), 600);
            for (i, row) in m.ticks.iter().enumerate() {
                assert_eq!(row.t, i as u32);
            }
            // 累計值不會倒退
            for w in m.ticks.windows(2) {
                assert!(w[1].passed >= w[0].passed);
                assert!(w[1].weaving_conflicts >= w[0].weaving_conflicts);
            }
            // 第 0 秒：W 時相 0 綠燈剛開始
            assert_eq!(m.ticks[0].signal.w, "green");
            assert_eq!(m.ticks[0].phase.w, Some(0));
        }
        // 固定模式：E 比 W 晚 10 秒（初始狀態是週期快轉），第 0 秒不在同一個狀態
        let t0 = result.fixed.ticks[0];
        assert_ne!((t0.signal.e, t0.remaining.e), (t0.signal.w, t0.remaining.w));
    }

    #[test]
    fn 車輛守恆_逐台紀錄與每秒時序對得上() {
        let result = run(&req(Scenario::PeakAsymmetric, 99, 900, 120));
        for m in result.modes() {
            let metrics = compute_metrics(m);
            let last = m.ticks.last().unwrap();
            let arrived_total: u64 = m.ticks.iter().map(|t| u64::from(t.arrivals)).sum();
            assert_eq!(metrics.arrived, arrived_total);
            assert_eq!(metrics.passed, last.passed);
            assert_eq!(metrics.arrived, metrics.passed + metrics.unfinished);
            // 沒離開系統的車一定沒有總等待；離開的一定有，且去向有值
            for v in &m.vehicles {
                assert_eq!(v.departure_s.is_some(), v.wait_s().is_some());
                assert_eq!(v.departure_s.is_some(), v.final_dest.is_some());
                // 排隊秒數不可能超過在系統內的時間
                if let Some(d) = v.departure_s {
                    assert!(v.wait_s().unwrap() <= d - v.arrival_s, "{v:?}");
                }
            }
            // 車輛編號唯一、依編號排序
            let ids: Vec<_> = m.vehicles.iter().map(|v| v.vehicle_id).collect();
            assert!(ids.windows(2).all(|w| w[0] < w[1]));
            // 在 E 路口排隊過的車：不是 E 進入的（類別代號 e_ 開頭），就一定先在 W 排過隊
            for v in m.vehicles.iter().filter(|v| v.wait_e_s.is_some()) {
                assert!(
                    v.wait_w_s.is_some() || v.class.key().starts_with("e_"),
                    "{v:?}"
                );
            }
        }
    }

    #[test]
    fn 路線類別的平均等待_有車的類別有數字_沒車的是_none() {
        let result = run(&req(Scenario::PeakAsymmetric, 20261222, 600, 120));
        let m = compute_metrics(&result.fixed);
        assert_eq!(m.avg_wait_by_route.len(), 14);
        for rw in &m.avg_wait_by_route {
            assert_eq!(rw.label, rw.class.label());
            assert_eq!(rw.avg_wait_s.is_some(), rw.n > 0, "{:?}", rw.class);
        }
        // 各類別已離開車輛數加總 = 總通過
        assert_eq!(
            m.avg_wait_by_route.iter().map(|r| r.n).sum::<u64>(),
            m.passed
        );
        // 尖峰 600 秒六個進入點都有車
        assert!(m.avg_wait_by_route.iter().filter(|r| r.n > 0).count() >= 10);
    }

    /// 手算的小例子：4 台一般車（總排隊 0、10、15、25）＋2 台救護車（3、9）＋1 台沒離開。
    fn tiny_run() -> ModeRun {
        let car = |id, class, wait_w, wait_e, arrival_s, departure_s| VehicleRow {
            vehicle_id: id,
            class,
            kind: VehicleKind::Car,
            arrival_s,
            wait_w_s: wait_w,
            wait_e_s: wait_e,
            departure_s,
            final_dest: departure_s.map(|_| Dest::Surface),
        };
        let amb = |id, wait_w, wait_e, arrival_s, departure_s| VehicleRow {
            vehicle_id: id,
            class: RouteClass::WEb,
            kind: VehicleKind::Ambulance,
            arrival_s,
            wait_w_s: wait_w,
            wait_e_s: wait_e,
            departure_s: Some(departure_s),
            final_dest: Some(Dest::East),
        };
        let tick = |t, qw, qe, eb_full, wb_full, weave| TickRow {
            t,
            signal: PerJunction {
                w: "green",
                e: "all_red",
            },
            remaining: PerJunction { w: 5, e: 1 },
            phase: PerJunction {
                w: Some(0),
                e: None,
            },
            queue: PerJunction { w: qw, e: qe },
            link_occupancy: PerLink {
                eastbound: 0,
                westbound: 0,
            },
            link_full_s: PerLink {
                eastbound: eb_full,
                westbound: wb_full,
            },
            weaving_conflicts: weave,
            ramp_overflow: PerJunction { w: 0, e: 0 },
            ramp_overflow_s: PerJunction { w: 0, e: 0 },
            arrivals: 0,
            passed: 0,
        };
        ModeRun {
            mode: Mode::Smart,
            ticks: vec![
                tick(0, 3, 1, 0, 0, 0),
                tick(1, 7, 0, 1, 0, 1),
                tick(2, 5, 4, 3, 2, 4),
            ],
            vehicles: vec![
                car(1, RouteClass::WEb, Some(0), Some(0), 0, Some(10)),
                // 兩個停止線各等 6、4 秒 → 總排隊 10
                car(2, RouteClass::WEb, Some(6), Some(4), 0, Some(30)),
                car(3, RouteClass::EOffRampRight, None, Some(15), 5, Some(20)),
                car(4, RouteClass::EOffRampRight, None, Some(25), 5, Some(30)),
                // 沒離開：在連接段上，W 等了 8 秒
                car(5, RouteClass::WEb, Some(8), None, 50, None),
                amb(6, Some(1), Some(2), 10, 20),
                amb(7, Some(9), None, 20, 29),
            ],
        }
    }

    #[test]
    fn 指標手算小例子() {
        let m = compute_metrics(&tiny_run());
        assert_eq!(m.mode, Mode::Smart);
        assert_eq!((m.arrived, m.passed, m.unfinished), (5, 4, 1));
        // 總排隊：0、10、15、25 → 平均 12.5（沒離開的第 5 台不算）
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
        assert_eq!(m.max_queue_by_junction, PerJunction { w: 7, e: 4 });
        // 連接段滿載秒數與交織衝突：取最後一列的累計值
        assert_eq!(
            m.link_full_s,
            PerLink {
                eastbound: 3,
                westbound: 2
            }
        );
        assert_eq!(m.weaving_conflicts, 4);
        // 救護車：總等燈 1+2 = 3、9
        assert_eq!(m.ambulances, 2);
        assert_eq!(m.ambulances_passed, 2);
        assert_eq!(m.ambulance_avg_s, Some(6.0));
        assert_eq!(m.ambulance_max_s, Some(9));
    }

    #[test]
    fn 路線類別平均等待_手算() {
        let m = compute_metrics(&tiny_run());
        let by = |c: RouteClass| m.avg_wait_by_route.iter().find(|r| r.class == c).unwrap();
        // w_eb 已離開的：第 1 台（0）、第 2 台（10）→ 平均 5，n=2；第 5 台沒離開不算
        assert_eq!(
            (by(RouteClass::WEb).n, by(RouteClass::WEb).avg_wait_s),
            (2, Some(5.0))
        );
        // e_off_ramp_right：15、25 → 20
        assert_eq!(
            (
                by(RouteClass::EOffRampRight).n,
                by(RouteClass::EOffRampRight).avg_wait_s
            ),
            (2, Some(20.0))
        );
        // 沒有車的類別
        assert_eq!(
            (by(RouteClass::EWb).n, by(RouteClass::EWb).avg_wait_s),
            (0, None)
        );
        assert_eq!(m.avg_wait_by_route.len(), 14);
    }

    #[test]
    fn 直方圖中間的空格也要列出_count_為零() {
        let mut run = tiny_run();
        // 加一台總排隊 45 秒的車：[30,40) 空、[40,50) 有一台
        run.vehicles.push(VehicleRow {
            vehicle_id: 8,
            class: RouteClass::EWb,
            kind: VehicleKind::Car,
            arrival_s: 0,
            wait_w_s: None,
            wait_e_s: Some(45),
            departure_s: Some(60),
            final_dest: Some(Dest::West),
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
    fn 沒有任何車離開時的指標() {
        let run = ModeRun {
            mode: Mode::Fixed,
            ticks: vec![],
            vehicles: vec![VehicleRow {
                vehicle_id: 1,
                class: RouteClass::WEb,
                kind: VehicleKind::Car,
                arrival_s: 0,
                wait_w_s: None,
                wait_e_s: None,
                departure_s: None,
                final_dest: None,
            }],
        };
        let m = compute_metrics(&run);
        assert_eq!((m.arrived, m.passed, m.unfinished), (1, 0, 1));
        assert_eq!(m.avg_wait_s, None);
        assert_eq!(m.p50_wait_s, None);
        assert_eq!(m.max_wait_s, None);
        assert!(m.wait_histogram.is_empty());
        assert_eq!(m.max_queue_by_junction, PerJunction { w: 0, e: 0 });
        assert_eq!(m.weaving_conflicts, 0);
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

    #[test]
    fn 實驗用的車流設定_沿用去向比例與連接段_配置依請求() {
        let base = SimConfig {
            volume: 2.0,
            random_pedestrian_per_s: 0.5,
            random_ambulance_per_s: 0.5,
            offramp_right_pct: 33,
            link_travel_s: 12,
            layout: Layout::Before,
            ..SimConfig::default()
        };
        let cfg = experiment_sim_config(&base, Layout::After);
        assert_eq!(cfg.volume, 1.0);
        assert_eq!(cfg.random_pedestrian_per_s, 0.0);
        assert_eq!(cfg.random_ambulance_per_s, 0.0);
        assert_eq!((cfg.offramp_right_pct, cfg.link_travel_s), (33, 12));
        assert_eq!(cfg.layout, Layout::After);
    }
}
