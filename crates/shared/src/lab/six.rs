//! 六岔路口：六條路在同一個路口交會（每 60 度一條），每條路雙向各 1 車道。
//! 「圓環 對 紅綠燈」那一題用：同樣的六個進口、同一組車流，只差管制（號誌或圓環）。
//!
//! 模型沿用既有的通用路網：每個進口車道的 `to` 列出五個去向、衝突由各動線幾何路徑是否相交決定（`net.rs`），
//! 不另做一套轉向型別。每個參數的出處與假設見 `docs/LAB-MODEL.md` 第 13 節。

use super::map::{
    Arm, Control, Demand, EntryFlow, Facility, LabMap, Lane, LeftMode, Node, SignalCfg,
};

/// 路口的來向數。
pub const SIX_LEGS: usize = 6;
/// 每個進口、每個方向的車道數。
pub const SIX_LANES: u8 = 1;
/// 進口與出口段長度（公尺），與其他題目的預設相同。
pub const SIX_APPROACH_M: f64 = 150.0;
/// 速限（km/h），與其他題目的預設相同。
pub const SIX_SPEED_KMH: f64 = 50.0;
/// 圓環外緣半徑（公尺）。定法：既有單車道圓環（`roundabout_1`）是 4 個來向、半徑 18 m；
/// 六個來向要讓相鄰兩個進出口的間距（環道外緣上的弧長）與它相同，半徑就是 18 × 6 ÷ 4 ＝ 27 m
/// （外徑 54 m）。出處的內切圓直徑範圍（27–55 m）見 LAB-MODEL.md §13，落在範圍的上緣；本專題的取法，不是設計規範。
pub const SIX_RING_RADIUS_M: f64 = 27.0;
/// 去向分配：(往前數第幾條路, 比例)。0 是自己，3 是正對面。**本專題的假設**，不是實測；不迴轉。
/// 正對面 40%、與正對面相鄰的兩條各 20%、最近的兩條（左右各一）各 10%。
pub const SIX_SHARES: [(usize, f64); 5] = [(3, 0.40), (2, 0.20), (4, 0.20), (1, 0.10), (5, 0.10)];
/// 100% 的每個進口流量（veh/h）。怎麼取的見 LAB-MODEL.md §13.3：先把號誌路口的流量逐步加大、
/// 5 個種子各跑 600 秒，量出它最多每個進口通過約 165 veh/h（Webster 公式算的理想容量高得多，但單車道許可式左轉、
/// 左右轉共占 6 成時，左轉車會擋住整條車道）；100% 取其中約 79%（七、八成）。這是量出來再取整的值，不是公式。
pub const SIX_BASE_VPH: f64 = 130.0;

/// 管制方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SixControl {
    /// 三時相號誌：每個時相放行正對面的一對路（1 與 4、2 與 5、3 與 6），許可式轉向，Webster 自動配時。
    Signal,
    /// 單環道圓環，進環讓環內車。
    Roundabout,
}

/// 六岔路口的地圖與 100% 車流。兩種管制的進口、車道、車流完全相同。
pub fn six_leg(control: SixControl) -> (LabMap, Demand) {
    let ctl = match control {
        // 三時相、許可式左轉是使用者指定的配置（LAB-MODEL.md §13）；不用預設的保護式（六個進口輪流放行會變成另一個設計）
        SixControl::Signal => Control::Signal(SignalCfg {
            left: super::map::LeftPhasing::Permissive,
            ..SignalCfg::default()
        }),
        SixControl::Roundabout => Control::Roundabout {
            radius_m: SIX_RING_RADIUS_M,
            ring_lanes: 1,
            turbo: false,
        },
    };
    let arms: Vec<Arm> = (0..SIX_LEGS)
        .map(|i| Arm {
            label: format!("路{}", i + 1),
            angle_deg: 360.0 / SIX_LEGS as f64 * i as f64,
            in_lanes: vec![
                Lane {
                    to: (0..SIX_LEGS).filter(|&j| j != i).collect(),
                };
                usize::from(SIX_LANES)
            ],
            out_lanes: SIX_LANES,
            length_m: SIX_APPROACH_M,
            speed_kmh: SIX_SPEED_KMH,
            left_mode: LeftMode::Shared,
            minor: false,
            lateral_m: 0.0,
        })
        .collect();
    let map = LabMap {
        name: "六岔路口".into(),
        drive_left: false,
        nodes: vec![Node {
            label: "六岔路口".into(),
            x: 0.0,
            y: 0.0,
            control: ctl,
            arms,
            facility: Facility::default(),
        }],
        links: vec![],
    };
    let flows = (0..SIX_LEGS)
        .map(|i| EntryFlow {
            node: 0,
            arm: i,
            veh_per_hour: SIX_BASE_VPH,
            left: 0.0,
            through: 0.0,
            right: 0.0,
            to: SIX_SHARES
                .iter()
                .map(|&(k, p)| ((i + k) % SIX_LEGS, p))
                .collect(),
        })
        .collect();
    let demand = Demand {
        flows,
        ..Demand::default()
    };
    (map, demand)
}
