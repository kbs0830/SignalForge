//! 三邊共用的基本型別：方向、號誌狀態、模式、情境。

use std::ops::{Index, IndexMut};

use minicbor::{Decode, Encode};
use serde::{Deserialize, Serialize};

/// 路口的兩個車流方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Encode, Decode)]
#[serde(rename_all = "snake_case")]
#[cbor(index_only)]
pub enum Direction {
    /// 南北向
    #[n(0)]
    NorthSouth,
    /// 東西向
    #[n(1)]
    EastWest,
}

impl Direction {
    pub const ALL: [Direction; 2] = [Direction::NorthSouth, Direction::EastWest];

    /// 橫向（對向）車流。
    pub const fn other(self) -> Self {
        match self {
            Direction::NorthSouth => Direction::EastWest,
            Direction::EastWest => Direction::NorthSouth,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Direction::NorthSouth => "南北",
            Direction::EastWest => "東西",
        }
    }
}

/// 路口的四個來向。南北軸＝北＋南，東西軸＝東＋西；號誌仍以軸為單位。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Encode, Decode)]
#[serde(rename_all = "snake_case")]
#[cbor(index_only)]
pub enum Approach {
    #[n(0)]
    North,
    #[n(1)]
    South,
    #[n(2)]
    East,
    #[n(3)]
    West,
}

impl Approach {
    /// 固定順序：北、南、東、西。線上格式與陣列索引都依這個順序。
    pub const ALL: [Approach; 4] = [
        Approach::North,
        Approach::South,
        Approach::East,
        Approach::West,
    ];

    pub const fn index(self) -> usize {
        match self {
            Approach::North => 0,
            Approach::South => 1,
            Approach::East => 2,
            Approach::West => 3,
        }
    }

    /// 所屬的號誌軸。
    pub const fn axis(self) -> Direction {
        match self {
            Approach::North | Approach::South => Direction::NorthSouth,
            Approach::East | Approach::West => Direction::EastWest,
        }
    }

    /// 同一軸的對向來向（北↔南、東↔西）。
    pub const fn opposite(self) -> Self {
        match self {
            Approach::North => Approach::South,
            Approach::South => Approach::North,
            Approach::East => Approach::West,
            Approach::West => Approach::East,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Approach::North => "北",
            Approach::South => "南",
            Approach::East => "東",
            Approach::West => "西",
        }
    }
}

/// 車輛的轉向。編號同時是線上格式（也是 2 位元的打包編碼）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Encode, Decode)]
#[serde(rename_all = "snake_case")]
#[cbor(index_only)]
pub enum Turn {
    #[n(0)]
    Left,
    #[n(1)]
    Straight,
    #[n(2)]
    Right,
}

impl Turn {
    pub const ALL: [Turn; 3] = [Turn::Left, Turn::Straight, Turn::Right];

    pub const fn code(self) -> u8 {
        match self {
            Turn::Left => 0,
            Turn::Straight => 1,
            Turn::Right => 2,
        }
    }

    /// 不認得的編號（3）當直行，不 panic。
    pub const fn from_code(code: u8) -> Self {
        match code {
            0 => Turn::Left,
            2 => Turn::Right,
            _ => Turn::Straight,
        }
    }

    /// 每條車道回報前幾台車的轉向（打包成 16 位元：每台 2 位元）。
    pub const HEAD_TURNS: usize = 8;

    /// 把最多 [`Turn::HEAD_TURNS`] 台車的轉向打包成一個整數，第一台在最低 2 位元。
    pub fn pack(turns: impl IntoIterator<Item = Turn>) -> u16 {
        turns
            .into_iter()
            .take(Self::HEAD_TURNS)
            .enumerate()
            .fold(0u16, |acc, (i, t)| acc | (u16::from(t.code()) << (2 * i)))
    }

    /// [`Turn::pack`] 的反向；`count` 是這條車道實際有幾台（最多取前 8 台）。
    pub fn unpack(code: u16, count: usize) -> Vec<Turn> {
        (0..count.min(Self::HEAD_TURNS))
            .map(|i| Turn::from_code(((code >> (2 * i)) & 0b11) as u8))
            .collect()
    }

    pub const fn label(self) -> &'static str {
        match self {
            Turn::Left => "左轉",
            Turn::Straight => "直行",
            Turn::Right => "右轉",
        }
    }
}

impl Direction {
    /// 這一軸的兩個來向。
    pub const fn approaches(self) -> [Approach; 2] {
        match self {
            Direction::NorthSouth => [Approach::North, Approach::South],
            Direction::EastWest => [Approach::East, Approach::West],
        }
    }
}

/// 每個方向各一份的資料。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Encode, Decode)]
#[cbor(map)]
pub struct PerDir<T> {
    #[n(0)]
    pub ns: T,
    #[n(1)]
    pub ew: T,
}

impl<T> PerDir<T> {
    pub const fn new(ns: T, ew: T) -> Self {
        Self { ns, ew }
    }

    pub fn map<U>(&self, mut f: impl FnMut(&T) -> U) -> PerDir<U> {
        PerDir {
            ns: f(&self.ns),
            ew: f(&self.ew),
        }
    }
}

impl<T> Index<Direction> for PerDir<T> {
    type Output = T;

    fn index(&self, dir: Direction) -> &T {
        match dir {
            Direction::NorthSouth => &self.ns,
            Direction::EastWest => &self.ew,
        }
    }
}

impl<T> IndexMut<Direction> for PerDir<T> {
    fn index_mut(&mut self, dir: Direction) -> &mut T {
        match dir {
            Direction::NorthSouth => &mut self.ns,
            Direction::EastWest => &mut self.ew,
        }
    }
}

/// 單一方向看到的燈色。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Encode, Decode)]
#[serde(rename_all = "snake_case")]
#[cbor(index_only)]
pub enum Lamp {
    #[n(0)]
    Red,
    #[n(1)]
    Yellow,
    #[n(2)]
    Green,
}

/// 號誌狀態機的狀態（規格 6.1）。`remaining` 是這個狀態還剩幾秒。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Encode, Decode)]
#[serde(tag = "phase", rename_all = "snake_case")]
#[cbor(map)]
pub enum SignalState {
    #[n(0)]
    NorthSouthGreen {
        #[n(0)]
        remaining: u8,
    },
    #[n(1)]
    NorthSouthYellow {
        #[n(0)]
        remaining: u8,
    },
    #[n(2)]
    EastWestGreen {
        #[n(0)]
        remaining: u8,
    },
    #[n(3)]
    EastWestYellow {
        #[n(0)]
        remaining: u8,
    },
    #[n(4)]
    PedestrianPhase {
        #[n(0)]
        remaining: u8,
    },
    #[n(5)]
    AmbulancePriority {
        #[n(0)]
        direction: Direction,
        #[n(1)]
        remaining: u8,
    },
    #[n(6)]
    AllRed {
        #[n(0)]
        remaining: u8,
    },
}

impl SignalState {
    pub const fn green(direction: Direction, remaining: u8) -> Self {
        match direction {
            Direction::NorthSouth => SignalState::NorthSouthGreen { remaining },
            Direction::EastWest => SignalState::EastWestGreen { remaining },
        }
    }

    pub const fn yellow(direction: Direction, remaining: u8) -> Self {
        match direction {
            Direction::NorthSouth => SignalState::NorthSouthYellow { remaining },
            Direction::EastWest => SignalState::EastWestYellow { remaining },
        }
    }

    pub const fn remaining(&self) -> u8 {
        match *self {
            SignalState::NorthSouthGreen { remaining }
            | SignalState::NorthSouthYellow { remaining }
            | SignalState::EastWestGreen { remaining }
            | SignalState::EastWestYellow { remaining }
            | SignalState::PedestrianPhase { remaining }
            | SignalState::AmbulancePriority { remaining, .. }
            | SignalState::AllRed { remaining } => remaining,
        }
    }

    /// 目前可以放行車輛的方向（一般綠燈或救護車優先）。
    pub const fn green_direction(&self) -> Option<Direction> {
        match *self {
            SignalState::NorthSouthGreen { .. } => Some(Direction::NorthSouth),
            SignalState::EastWestGreen { .. } => Some(Direction::EastWest),
            SignalState::AmbulancePriority { direction, .. } => Some(direction),
            SignalState::NorthSouthYellow { .. }
            | SignalState::EastWestYellow { .. }
            | SignalState::PedestrianPhase { .. }
            | SignalState::AllRed { .. } => None,
        }
    }

    /// 某個方向的駕駛看到的燈色。
    pub const fn lamp(&self, dir: Direction) -> Lamp {
        match (*self, dir) {
            (SignalState::NorthSouthGreen { .. }, Direction::NorthSouth)
            | (SignalState::EastWestGreen { .. }, Direction::EastWest) => Lamp::Green,
            (SignalState::NorthSouthYellow { .. }, Direction::NorthSouth)
            | (SignalState::EastWestYellow { .. }, Direction::EastWest) => Lamp::Yellow,
            (SignalState::AmbulancePriority { direction, .. }, d) => {
                if matches!(
                    (direction, d),
                    (Direction::NorthSouth, Direction::NorthSouth)
                        | (Direction::EastWest, Direction::EastWest)
                ) {
                    Lamp::Green
                } else {
                    Lamp::Red
                }
            }
            _ => Lamp::Red,
        }
    }

    /// 行人是否可以通行。
    pub const fn pedestrian_walk(&self) -> bool {
        matches!(self, SignalState::PedestrianPhase { .. })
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

/// 車流情境（規格第 5 節）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Encode, Decode)]
#[serde(rename_all = "snake_case")]
#[cbor(index_only)]
pub enum Scenario {
    /// 尖峰不對稱：每條車道南北 λ=0.30、東西 λ=0.10 輛/秒
    #[n(0)]
    PeakAsymmetric,
    /// 離峰均衡：每條車道兩向 λ=0.12 輛/秒
    #[n(1)]
    OffPeakBalanced,
    /// 突發壅塞：南北每條車道 λ 升到 0.8 持續一段時間後自動回到尖峰值。暫態情境，不做穩態實驗。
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

    /// 穩態到達率（輛/秒），**每條車道**；一軸的實際到達率 = 這個值 × 該軸車道數（見 `sim`）。
    /// `Surge` 回傳的是壅塞結束後的尖峰值，壅塞期間的 λ 由模擬設定決定。
    pub const fn base_lambda(self) -> PerDir<f64> {
        match self {
            Scenario::PeakAsymmetric | Scenario::Surge => PerDir::new(0.30, 0.10),
            Scenario::OffPeakBalanced => PerDir::new(0.12, 0.12),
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

    #[test]
    fn 來向與軸_對向_轉向編號() {
        for a in Approach::ALL {
            assert_eq!(a.opposite().opposite(), a);
            assert_eq!(a.opposite().axis(), a.axis());
            assert!(a.axis().approaches().contains(&a));
            assert_eq!(Approach::ALL[a.index()], a);
        }
        assert_eq!(Approach::North.axis(), Direction::NorthSouth);
        assert_eq!(Approach::West.axis(), Direction::EastWest);
        for t in Turn::ALL {
            assert_eq!(Turn::from_code(t.code()), t);
        }
        assert_eq!(Turn::from_code(3), Turn::Straight);
        let turns = [
            Turn::Left,
            Turn::Straight,
            Turn::Right,
            Turn::Right,
            Turn::Left,
        ];
        assert_eq!(Turn::unpack(Turn::pack(turns), 5), turns);
        assert_eq!(Turn::unpack(Turn::pack(turns), 2), &turns[..2]);
        assert_eq!(
            Turn::unpack(Turn::pack([Turn::Right; 12]), 12).len(),
            8,
            "最多 8 台"
        );
        assert_eq!(
            serde_json::to_string(&(Approach::East, Turn::Left)).unwrap(),
            r#"["east","left"]"#
        );
    }

    #[test]
    fn 燈色對應() {
        let s = SignalState::NorthSouthGreen { remaining: 5 };
        assert_eq!(s.lamp(Direction::NorthSouth), Lamp::Green);
        assert_eq!(s.lamp(Direction::EastWest), Lamp::Red);
        assert_eq!(s.green_direction(), Some(Direction::NorthSouth));

        let s = SignalState::EastWestYellow { remaining: 2 };
        assert_eq!(s.lamp(Direction::EastWest), Lamp::Yellow);
        assert_eq!(s.lamp(Direction::NorthSouth), Lamp::Red);
        assert_eq!(s.green_direction(), None);

        let s = SignalState::AmbulancePriority {
            direction: Direction::EastWest,
            remaining: 15,
        };
        assert_eq!(s.lamp(Direction::EastWest), Lamp::Green);
        assert_eq!(s.lamp(Direction::NorthSouth), Lamp::Red);

        for s in [
            SignalState::AllRed { remaining: 1 },
            SignalState::PedestrianPhase { remaining: 15 },
        ] {
            assert_eq!(s.lamp(Direction::NorthSouth), Lamp::Red);
            assert_eq!(s.lamp(Direction::EastWest), Lamp::Red);
        }
    }

    #[test]
    fn json_格式穩定() {
        let s = SignalState::AmbulancePriority {
            direction: Direction::NorthSouth,
            remaining: 15,
        };
        let json = serde_json::to_string(&s).unwrap();
        assert_eq!(
            json,
            r#"{"phase":"ambulance_priority","direction":"north_south","remaining":15}"#
        );
        assert_eq!(serde_json::from_str::<SignalState>(&json).unwrap(), s);
    }

    #[test]
    fn 穩態情境的綠燈需求小於一() {
        // 規格第 5 節：兩向所需綠燈占比合計須小於 100%，每條車道通過速率 0.5 輛/秒
        // （到達率與通過速率都以「每條車道」計，比值與車道數無關）
        for sc in [Scenario::PeakAsymmetric, Scenario::OffPeakBalanced] {
            let l = sc.base_lambda();
            assert!((l.ns + l.ew) / 0.5 < 1.0, "{sc:?}");
        }
    }
}
