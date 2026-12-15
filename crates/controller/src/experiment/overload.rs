//! 過載與長時間運轉的回歸測試（閉迴路：車流 `Interchange` ＋ 號誌 `Machine` ＋ `coord::observe`，與批次實驗同一套邏輯）。
//!
//! 背景：正式站連跑數小時後，智慧配時掉進退不出來的狀態（下匝道排上千輛、各時相綠燈都只有最短綠燈）。
//! 原因是「別的時相擠就提前切換」在三個時相都擠時，讓每個時相只拿到最短綠燈，放行量降到約等於到達量，
//! 佇列退不掉；連接段優先又會把不需要的時相給滿上限綠燈。修正見 `machine.rs`，PLAN 定案 #56。
//! 600 秒的批次實驗看不出來，所以這裡有過載後恢復、3600 秒不發散的測試，另有一個印表用的對照（`--ignored`）。

use signalforge_shared::JunctionSignal;
use signalforge_shared::Mode;
use signalforge_shared::api::ExperimentRequest;
use signalforge_shared::geo::{Junction, Layout};
use signalforge_shared::sim::{Interchange, ReleaseSignal, SimConfig};
use signalforge_shared::types::Scenario;

use super::batch::{compute_metrics, run_batch};
use crate::coord::{self, CoordParams};
use crate::machine::{Machine, TimingConfig};

/// 閉迴路跑的結果。
struct Outcome {
    /// 過載結束後，兩個路口總排隊連續 60 秒不超過 [`CALM_QUEUE`]，從哪一秒算起（相對過載結束）；沒恢復為 `None`。
    recovered_after_s: Option<u32>,
    peak_queue: u32,
    end_queue: u32,
}

/// 平常（100% 車流）穩態的總排隊上限約 100，低於它就算退回平常。
const CALM_QUEUE: u32 = 100;

/// 車流量 `vol_pct`% 跑 `burst_s` 秒，再回到 100% 跑 `after_s` 秒（尖峰不對稱，無救護車與行人）。
fn overload_then_normal(
    layout: Layout,
    mode: Mode,
    vol_pct: u16,
    burst_s: u32,
    after_s: u32,
    seed: u64,
) -> Outcome {
    let cfg = SimConfig {
        layout,
        ..SimConfig::default()
    };
    let timing = TimingConfig::default();
    let mut sim = Interchange::new(cfg, seed, Scenario::PeakAsymmetric);
    let mut traffic = sim.traffic_settings();
    traffic.volume_pct = vol_pct;
    sim.set_traffic(&traffic);
    let mut machines = Junction::ALL.map(|j| Machine::new(j, layout, timing.clone(), mode));
    let params = CoordParams {
        layout,
        link_capacity: sim.link_capacity(),
        priority_ratio: timing.link_priority_ratio,
    };
    let (mut peak_queue, mut end_queue, mut calm) = (0, 0, 0);
    let mut recovered_after_s = None;
    for t in 0..burst_s + after_s {
        if t == burst_s {
            traffic.volume_pct = 100;
            sim.set_traffic(&traffic);
        }
        let states = machines.each_ref().map(Machine::state);
        let signals: [ReleaseSignal; 2] = std::array::from_fn(|i| {
            let js = JunctionSignal::new(
                Junction::ALL[i],
                layout,
                states[i],
                machines[i].ped_hold_left_s(),
            );
            ReleaseSignal {
                release: js.release,
                ped_hold: js.ped_hold_s > 0,
            }
        });
        sim.tick(&signals);
        let obs = coord::observe(&sim, &params);
        for (machine, o) in machines.iter_mut().zip(obs.iter()) {
            let _ = machine.tick(Some(o));
        }
        end_queue = sim.queue_len(Junction::W) + sim.queue_len(Junction::E);
        peak_queue = peak_queue.max(end_queue);
        if t >= burst_s && recovered_after_s.is_none() {
            calm = if end_queue <= CALM_QUEUE { calm + 1 } else { 0 };
            if calm >= 60 {
                recovered_after_s = Some(t - burst_s - 59);
            }
        }
    }
    Outcome {
        recovered_after_s,
        peak_queue,
        end_queue,
    }
}

#[test]
fn 過載後智慧配時退得回來_現況與改善後都是() {
    // 200% 車流跑 10 分鐘再回到 100%：修正前改善後的智慧配時 2 小時內退不回來（結束時還排 772 輛），
    // 修正後約 47 分鐘退回平常水準（現況約 25 分鐘）。門檻留餘裕，不鎖死數字
    for (layout, limit_s) in [(Layout::Before, 3600), (Layout::After, 5400)] {
        let o = overload_then_normal(layout, Mode::Smart, 200, 600, 7200, 20261222);
        let rec = o.recovered_after_s.unwrap_or_else(|| {
            panic!(
                "{layout:?} 智慧配時 2 小時內沒有退回平常（結束時佇列 {}）",
                o.end_queue
            )
        });
        assert!(
            rec <= limit_s,
            "{layout:?} 恢復花了 {rec} 秒（峰值佇列 {}）",
            o.peak_queue
        );
    }
}

#[test]
fn 智慧配時在過載時不比固定配時更早塞死() {
    // 過載中兩個模式都會排很長；但智慧配時的放行量不可低於固定配時（修正前三個時相都只拿最短綠燈，放行量比固定還低）
    for layout in [Layout::Before, Layout::After] {
        let fixed = overload_then_normal(layout, Mode::Fixed, 150, 1800, 0, 20261222);
        let smart = overload_then_normal(layout, Mode::Smart, 150, 1800, 0, 20261222);
        assert!(
            smart.end_queue <= fixed.end_queue,
            "{layout:?} 過載 30 分鐘後智慧配時佇列 {} 比固定配時 {} 長",
            smart.end_queue,
            fixed.end_queue
        );
    }
}

#[test]
fn 尖峰一小時智慧配時佇列不發散() {
    // 600 秒的實驗看不出發散；3600 秒、5 個種子：智慧配時結束時兩個路口合計的排隊都在合理範圍
    for layout in [Layout::Before, Layout::After] {
        for seed in 20261222..20261227u64 {
            let req = ExperimentRequest {
                scenario: Scenario::PeakAsymmetric,
                seed,
                duration_s: 3600,
                ambulance_every_s: 120,
                layout,
            };
            let r = run_batch(&req, &TimingConfig::default(), &SimConfig::default()).unwrap();
            let last = r.smart.ticks.last().unwrap();
            let end_queue = last.queue.w + last.queue.e;
            assert!(
                end_queue <= 200,
                "{layout:?} 種子 {seed}：3600 秒結束時佇列 {end_queue}"
            );
        }
    }
}

/// 印表用：before／after × 尖峰／離峰 × 600／3600 秒，5 個種子平均，固定／智慧。
/// `cargo test -p signalforge-controller --bin signalforge-controller 長時間對照 -- --ignored --nocapture`
#[test]
#[ignore = "印表用，不是檢查"]
fn 長時間對照() {
    let seeds = 5u64;
    for scenario in [Scenario::PeakAsymmetric, Scenario::OffPeakBalanced] {
        for layout in [Layout::Before, Layout::After] {
            for duration_s in [600u32, 3600] {
                // 平均等待、p90、結束時佇列、未駛離
                let mut acc = [[0.0f64; 4]; 2];
                for k in 0..seeds {
                    let req = ExperimentRequest {
                        scenario,
                        seed: 20261222 + k,
                        duration_s,
                        ambulance_every_s: 120,
                        layout,
                    };
                    let r =
                        run_batch(&req, &TimingConfig::default(), &SimConfig::default()).unwrap();
                    for (i, run) in r.modes().into_iter().enumerate() {
                        let m = compute_metrics(run);
                        let last = run.ticks.last().unwrap();
                        acc[i][0] += m.avg_wait_s.unwrap_or(0.0);
                        acc[i][1] += m.p90_wait_s.unwrap_or(0.0);
                        acc[i][2] += f64::from(last.queue.w + last.queue.e);
                        acc[i][3] += m.unfinished as f64;
                    }
                }
                let n = seeds as f64;
                eprintln!(
                    "{scenario:?} {layout:?} {duration_s:>4}s | 平均等待 {:5.1}/{:5.1} | p90 {:5.1}/{:5.1} | 結束佇列 {:5.1}/{:5.1} | 未駛離 {:5.1}/{:5.1}   （固定/智慧）",
                    acc[0][0] / n,
                    acc[1][0] / n,
                    acc[0][1] / n,
                    acc[1][1] / n,
                    acc[0][2] / n,
                    acc[1][2] / n,
                    acc[0][3] / n,
                    acc[1][3] / n,
                );
            }
        }
    }
}
