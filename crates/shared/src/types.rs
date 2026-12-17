//! 三邊共用的基本型別：救護車路線、號誌狀態、模式、情境。

use minicbor::{Decode, Encode};
use serde::{Deserialize, Serialize};

use std::time::Duration;

use crate::geo::{ENTRY_POINTS, Junction, Layout, MoveSet};

/// 即時系統允許的倍速。倍速 k 的意思：每一步仍然代表模擬的 1 秒，只是現實時間每 1000/k 毫秒就走一步。
pub const SPEEDS: [u8; 6] = [1, 2, 4, 8, 16, 32];

/// 舊版感知層（健康回報沒有 `max_speed` 欄位）最高只認到這個倍速；更高的倍速它會悄悄當成 1×。
pub const LEGACY_MAX_SPEED: u8 = 8;

/// 這一版感知層與 controller 支援的最高倍速。
pub const MAX_SPEED: u8 = 32;

/// 把收到的倍速整理成合法值：只認 [`SPEEDS`] 裡的值，其餘（含 0、缺值）一律當 1。
pub const fn normalize_speed(n: u8) -> u8 {
    match n {
        2 | 4 | 8 | 16 | 32 => n,
        _ => 1,
    }
}

/// JSON 欄位缺值時的預設倍速（舊資料相容）。
pub const fn default_speed() -> u8 {
    1
}

/// 倍速 `speed` 下，現實時間每一步（模擬 1 秒）的間隔。用微秒算：32× 是 31.25 毫秒，
/// 用整數毫秒會變成 31 毫秒（實際 32.3×）。
pub fn speed_period(speed: u8) -> Duration {
    Duration::from_micros(1_000_000 / u64::from(normalize_speed(speed)))
}

/// 救護車的行駛路線。
///
/// - `NorthSouth`：從 W 下匝道（0 號車道）直行平面道路，只通過 W 一個路口
/// - `EastWest`：從 W 的中正一路東行（0 號車道）一路往東，通過 W、經連接段、再通過 E
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Encode, Decode)]
#[serde(rename_all = "snake_case")]
#[cbor(index_only)]
pub enum Direction {
    /// 南向下匝道直行平面道路
    #[n(0)]
    NorthSouth,
    /// 中正一路東行，通過兩個路口
    #[n(1)]
    EastWest,
}

impl Direction {
    pub const ALL: [Direction; 2] = [Direction::NorthSouth, Direction::EastWest];

    pub const fn label(self) -> &'static str {
        match self {
            Direction::NorthSouth => "下匝道（南北向）",
            Direction::EastWest => "中正一路（東西向）",
        }
    }
}

/// 一個路口的號誌狀態（多時相）。`phase` 是時相清單的索引（見 [`crate::geo::phases`]），
/// `remaining` 是這個狀態還剩幾秒。JSON 用 `state` 當標籤，CBOR 是整數鍵的 map。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Encode, Decode)]
#[serde(tag = "state", rename_all = "snake_case")]
#[cbor(map)]
pub enum SignalState {
    #[n(0)]
    Green {
        #[n(0)]
        phase: u8,
        #[n(1)]
        remaining: u8,
    },
    #[n(1)]
    Yellow {
        #[n(0)]
        phase: u8,
        #[n(1)]
        remaining: u8,
    },
    #[n(2)]
    AllRed {
        #[n(0)]
        remaining: u8,
    },
    /// 行人時相：整個路口全紅。
    #[n(3)]
    Pedestrian {
        #[n(0)]
        remaining: u8,
    },
    /// 救護車優先：該時相給綠燈。
    #[n(4)]
    Ambulance {
        #[n(0)]
        phase: u8,
        #[n(1)]
        remaining: u8,
    },
}

impl SignalState {
    pub const fn green(phase: u8, remaining: u8) -> Self {
        SignalState::Green { phase, remaining }
    }

    pub const fn yellow(phase: u8, remaining: u8) -> Self {
        SignalState::Yellow { phase, remaining }
    }

    pub const fn remaining(&self) -> u8 {
        match *self {
            SignalState::Green { remaining, .. }
            | SignalState::Yellow { remaining, .. }
            | SignalState::AllRed { remaining }
            | SignalState::Pedestrian { remaining }
            | SignalState::Ambulance { remaining, .. } => remaining,
        }
    }

    /// 這個狀態所屬的時相；全紅與行人時相沒有。
    pub const fn phase(&self) -> Option<u8> {
        match *self {
            SignalState::Green { phase, .. }
            | SignalState::Yellow { phase, .. }
            | SignalState::Ambulance { phase, .. } => Some(phase),
            SignalState::AllRed { .. } | SignalState::Pedestrian { .. } => None,
        }
    }

    /// 目前可以放行車輛的時相（一般綠燈或救護車優先）。
    pub const fn green_phase(&self) -> Option<u8> {
        match *self {
            SignalState::Green { phase, .. } | SignalState::Ambulance { phase, .. } => Some(phase),
            _ => None,
        }
    }

    /// 這個時相現在是不是綠燈（含救護車優先）。
    pub const fn is_green_for(&self, phase: u8) -> bool {
        matches!(self.green_phase(), Some(p) if p == phase)
    }

    pub const fn is_yellow(&self) -> bool {
        matches!(self, SignalState::Yellow { .. })
    }

    /// 行人是否可以通行。
    pub const fn pedestrian_walk(&self) -> bool {
        matches!(self, SignalState::Pedestrian { .. })
    }
}

impl Default for SignalState {
    fn default() -> Self {
        SignalState::AllRed { remaining: 0 }
    }
}

/// 下行給感知節點的單一路口號誌：節點只看 `release`（放行的動線）與 `ped_hold_s`，不需要知道時相表。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Encode, Decode)]
#[cbor(map)]
pub struct JunctionSignal {
    /// 號誌狀態（給顯示用）。
    #[n(0)]
    pub state: SignalState,
    /// 目前放行的動線（來向 × 去向），由 controller 依配置與狀態算好。
    #[n(1)]
    pub release: MoveSet,
    /// 行人觸動剩餘秒數：大於 0 時 W 的 (下匝道, 往西)、(平面側車道, 往西) 兩條右轉動線不放行。
    #[n(2)]
    pub ped_hold_s: u8,
}

impl JunctionSignal {
    /// 由狀態與配置算出放行遮罩。
    pub fn new(junction: Junction, layout: Layout, state: SignalState, ped_hold_s: u8) -> Self {
        Self {
            state,
            release: crate::geo::release_moves(junction, layout, &state),
            ped_hold_s,
        }
    }
}

/// 配時模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Encode, Decode)]
#[serde(rename_all = "snake_case")]
#[cbor(index_only)]
pub enum Mode {
    /// 固定配時（對照組）：兩向各固定秒數，不做救護車優先。
    #[n(0)]
    Fixed,
    /// 智慧配時：依排隊長度動態調整，含救護車優先。
    #[n(1)]
    Smart,
}

impl Mode {
    pub const fn label(self) -> &'static str {
        match self {
            Mode::Fixed => "固定配時",
            Mode::Smart => "智慧配時",
        }
    }
}

/// 車流情境（規格第 5 節；到達率依 v/c 目標訂，見 `docs/PLAN.md`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Encode, Decode)]
#[serde(rename_all = "snake_case")]
#[cbor(index_only)]
pub enum Scenario {
    /// 尖峰不對稱：下匝道與平面側車道（尤其西側）車流大。
    #[n(0)]
    PeakAsymmetric,
    /// 離峰均衡：各進入點車流都小。
    #[n(1)]
    OffPeakBalanced,
    /// 突發壅塞：西側下匝道（南向下匝道）車流暫時暴增，一段時間後自動回到尖峰值。暫態情境，不做穩態實驗。
    #[n(2)]
    Surge,
}

impl Scenario {
    pub const fn label(self) -> &'static str {
        match self {
            Scenario::PeakAsymmetric => "尖峰不對稱",
            Scenario::OffPeakBalanced => "離峰均衡",
            Scenario::Surge => "突發壅塞",
        }
    }

    /// 穩態到達率（輛/秒），**每條車道**；順序同 [`ENTRY_POINTS`]：
    /// W.Eb、W.Frontage、W.OffRamp、E.Wb、E.Frontage、E.OffRamp。
    /// 該進入點的實際到達率 = 這個值 × 該來向車道數 × 車流量倍率（見 `sim`）。
    /// `Surge` 回傳的是壅塞結束後的尖峰值，壅塞期間 W.OffRamp 的率由模擬設定的 `surge_lambda` 決定。
    pub const fn base_rates(self) -> [f64; ENTRY_POINTS.len()] {
        match self {
            Scenario::PeakAsymmetric | Scenario::Surge => {
                [0.0782, 0.0782, 0.0938, 0.0782, 0.0391, 0.0469]
            }
            Scenario::OffPeakBalanced => [0.0391, 0.0352, 0.0391, 0.0391, 0.0274, 0.0313],
        }
    }

    /// 可以拿來做穩態對照實驗的情境。
    pub const fn is_steady(self) -> bool {
        !matches!(self, Scenario::Surge)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geo::Arm;

    #[test]
    fn 號誌狀態輔助函式() {
        let g = SignalState::green(1, 20);
        assert_eq!(g.remaining(), 20);
        assert_eq!(g.phase(), Some(1));
        assert!(g.is_green_for(1));
        assert!(!g.is_green_for(0));
        assert_eq!(g.green_phase(), Some(1));

        let y = SignalState::yellow(1, 2);
        assert!(y.is_yellow());
        assert_eq!(y.phase(), Some(1));
        assert!(!y.is_green_for(1));
        assert_eq!(y.green_phase(), None);

        let a = SignalState::Ambulance {
            phase: 0,
            remaining: 15,
        };
        assert!(a.is_green_for(0));

        for s in [
            SignalState::AllRed { remaining: 1 },
            SignalState::Pedestrian { remaining: 15 },
        ] {
            assert_eq!(s.phase(), None);
            assert!(!s.is_green_for(0));
        }
        assert!(SignalState::Pedestrian { remaining: 3 }.pedestrian_walk());
        assert!(!SignalState::AllRed { remaining: 3 }.pedestrian_walk());
    }

    #[test]
    fn json_格式穩定() {
        let s = SignalState::Ambulance {
            phase: 2,
            remaining: 15,
        };
        let json = serde_json::to_string(&s).unwrap();
        assert_eq!(json, r#"{"state":"ambulance","phase":2,"remaining":15}"#);
        assert_eq!(serde_json::from_str::<SignalState>(&json).unwrap(), s);
        assert_eq!(
            serde_json::to_string(&SignalState::AllRed { remaining: 1 }).unwrap(),
            r#"{"state":"all_red","remaining":1}"#
        );
    }

    #[test]
    fn cbor_往返() {
        for s in [
            SignalState::green(0, 30),
            SignalState::yellow(2, 3),
            SignalState::AllRed { remaining: 1 },
            SignalState::Pedestrian { remaining: 15 },
            SignalState::Ambulance {
                phase: 1,
                remaining: 9,
            },
        ] {
            let mut buf = Vec::new();
            minicbor::encode(s, &mut buf).unwrap();
            assert_eq!(minicbor::decode::<SignalState>(&buf).unwrap(), s);
        }
        let js = JunctionSignal::new(Junction::W, Layout::After, SignalState::green(3, 12), 7);
        assert_eq!(js.release, MoveSet::from_arm(Junction::W, Arm::OffRamp));
        let mut buf = Vec::new();
        minicbor::encode(js, &mut buf).unwrap();
        assert_eq!(minicbor::decode::<JunctionSignal>(&buf).unwrap(), js);
        let json = serde_json::to_string(&js).unwrap();
        assert_eq!(serde_json::from_str::<JunctionSignal>(&json).unwrap(), js);
    }

    #[test]
    fn 穩態情境到達率_順序與數值() {
        assert_eq!(
            Scenario::PeakAsymmetric.base_rates(),
            [0.0782, 0.0782, 0.0938, 0.0782, 0.0391, 0.0469]
        );
        assert_eq!(
            Scenario::Surge.base_rates(),
            Scenario::PeakAsymmetric.base_rates()
        );
        assert!(
            Scenario::OffPeakBalanced
                .base_rates()
                .iter()
                .zip(Scenario::PeakAsymmetric.base_rates())
                .all(|(off, peak)| *off < peak)
        );
        assert!(Scenario::PeakAsymmetric.is_steady() && !Scenario::Surge.is_steady());
    }
}
