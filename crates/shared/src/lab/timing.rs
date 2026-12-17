//! 「智慧號誌：固定配時 對 智慧配時」題目的路口（2026-12-17 定案，docs/LAB-MODEL.md §16）。
//!
//! 幹道（東西向）每個進口 5 車道（1 左轉專用＋3 直行＋1 直行右轉共用）、車多；
//! 支道（南北向）每個進口 3 車道（1 左轉專用＋1 直行＋1 直行右轉共用）、車少。
//! 車道分配與流量數值都是本專題的假設（使用者只指定「幹道 5 車道、支道 3 車道、幹道車多」），沒有出處；定了就不回頭調。
//! 兩邊（固定／感應）路口與車流完全相同，只差配時方式；左轉都是保護式（左轉專用時相）。

use super::map::{Facility, LeftPhasing, MapSpec, SignalCfg, Timing};
use super::micro::LabSim;

/// 幹道每進口流量（veh/h）、支道每進口流量（veh/h）；左轉、右轉各占 10%（每個進口同比例）。
/// 100% 時幹道 4 條直行／右轉車道平均每條約 340 veh/h，遠低於飽和流量 1800；200% 時四個時相的臨界流量比加總約 0.7，接近容量。
pub const TIMING_MAJOR_VPH: f64 = 1500.0;
pub const TIMING_MINOR_VPH: f64 = 350.0;
pub const TIMING_TURN_SHARE: f64 = 0.10;

/// 最大綠燈相對於設計流量 Webster 綠燈的倍數（實務常見 1.25–1.5，取 1.5；2026-12-17 定案，不回頭調）。
pub const MAX_GREEN_FACTOR: f64 = 1.5;

/// 感應式各時相的最大綠燈（秒，依時相順序）：同一份 100% 設計車流用 Webster 法（固定配時）算出的該時相綠燈 × 1.5，
/// 下限是最小綠加一個延長單位（空檔秒數）。流量檔改變時不重算（設計流量就是 100%）。
pub fn design_max_green() -> Vec<f64> {
    let (map, demand) = timing_junction(Timing::Fixed)
        .build()
        .expect("題目的路口可建");
    let sim = LabSim::new(&map, &demand, 1).expect("題目的路網可跑");
    let cfg = SignalCfg::default();
    let floor = cfg.min_green_s + cfg.gap_s;
    sim.ctl[0]
        .as_ref()
        .expect("有號誌")
        .phases
        .iter()
        .map(|p| (p.fixed_green * MAX_GREEN_FACTOR).max(floor))
        .collect()
}

/// 題目的路口：不對稱（幹道 5 車道、支道 3 車道）。
pub fn timing_junction(timing: Timing) -> MapSpec {
    MapSpec {
        major_through_lanes: 4,
        minor_through_lanes: 2,
        left_lanes: 1,
        major_vph: TIMING_MAJOR_VPH,
        minor_vph: TIMING_MINOR_VPH,
        left_share: TIMING_TURN_SHARE,
        right_share: TIMING_TURN_SHARE,
        // 路口要對齊：對向兩端同一條直線、直行車道正對（只影響畫面幾何）
        facility: Facility {
            aligned_median: true,
            ..Facility::default()
        },
        signal: SignalCfg {
            timing,
            left: LeftPhasing::Protected,
            // 感應式每個時相各自的最大綠燈：設計車流（100%）的 Webster 綠燈 × 1.5，見 `design_max_green` 與 LAB-MODEL.md §16.1
            phase_max_green_s: if timing == Timing::Actuated {
                Some(design_max_green())
            } else {
                None
            },
            ..SignalCfg::default()
        },
        ..MapSpec::default()
    }
}

/// 對照：改版前的對稱路口（四個進口都是 2 直行＋1 左轉專用、各 500 veh/h；保護式左轉）。結果留在 §16 當對照。
pub fn timing_junction_symmetric(timing: Timing) -> MapSpec {
    MapSpec {
        left_lanes: 1,
        major_vph: 500.0,
        minor_vph: 500.0,
        facility: Facility {
            aligned_median: true,
            ..Facility::default()
        },
        signal: SignalCfg {
            timing,
            left: LeftPhasing::Protected,
            ..SignalCfg::default()
        },
        ..MapSpec::default()
    }
}
