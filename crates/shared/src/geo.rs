//! 中正路交流道的幾何資料表：兩個路口（W、E）、四個來向、車道用途、時相、連接段。
//!
//! 幾何全部是 const 資料，模擬、號誌、儀表板都從這裡讀，邏輯裡不寫死車道數或去向。
//! 圖上看不清楚的車道數與用途是判斷值，記在 `docs/PLAN.md`。
//!
//! 座標約定（北在上）：W＝西側路口（主角，照圖），E＝東側路口（鏡像、簡化）。
//! 車道編號 0＝行車方向的最左邊。

use minicbor::{Decode, Encode};
use serde::{Deserialize, Serialize};

use crate::types::SignalState;

/// 兩個路口。W 在西、E 在東，中間以連接段相連。
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, Encode, Decode,
)]
#[serde(rename_all = "snake_case")]
#[cbor(index_only)]
pub enum Junction {
    #[n(0)]
    W,
    #[n(1)]
    E,
}

impl Junction {
    pub const ALL: [Junction; 2] = [Junction::W, Junction::E];

    pub const fn index(self) -> usize {
        self as usize
    }

    pub const fn from_index(i: usize) -> Option<Self> {
        match i {
            0 => Some(Junction::W),
            1 => Some(Junction::E),
            _ => None,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Junction::W => "西側路口",
            Junction::E => "東側路口",
        }
    }

    /// 另一個路口。
    pub const fn other(self) -> Self {
        match self {
            Junction::W => Junction::E,
            Junction::E => Junction::W,
        }
    }

    /// 這個路口駛出去的連接段（W → 東行；E → 西行）。
    pub const fn out_link(self) -> Link {
        match self {
            Junction::W => Link::Eastbound,
            Junction::E => Link::Westbound,
        }
    }

    /// 駛進這個路口的連接段（W ← 西行；E ← 東行）。
    pub const fn in_link(self) -> Link {
        self.other().out_link()
    }

    /// 被連接段供車的來向（W.Wb、E.Eb）。
    pub const fn link_fed_arm(self) -> Arm {
        match self {
            Junction::W => Arm::Wb,
            Junction::E => Arm::Eb,
        }
    }

    /// 通往連接段的來向（W.Eb、E.Wb）。
    pub const fn link_feeding_arm(self) -> Arm {
        match self {
            Junction::W => Arm::Eb,
            Junction::E => Arm::Wb,
        }
    }

    /// 通往連接段的去向（W 往東、E 往西）。
    pub const fn link_dest(self) -> Dest {
        match self {
            Junction::W => Dest::East,
            Junction::E => Dest::West,
        }
    }

    /// 下匝道／平面側車道右轉進中正一路的去向（W＝往西、E＝往東）。
    pub const fn right_out(self) -> Dest {
        match self {
            Junction::W => Dest::West,
            Junction::E => Dest::East,
        }
    }
}

/// 兩條連接段（各 [`LINK_LANES`] 車道）。
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, Encode, Decode,
)]
#[serde(rename_all = "snake_case")]
#[cbor(index_only)]
pub enum Link {
    /// W → E
    #[n(0)]
    Eastbound,
    /// E → W
    #[n(1)]
    Westbound,
}

impl Link {
    pub const ALL: [Link; 2] = [Link::Eastbound, Link::Westbound];

    pub const fn index(self) -> usize {
        self as usize
    }

    pub const fn label(self) -> &'static str {
        match self {
            Link::Eastbound => "連接段東行",
            Link::Westbound => "連接段西行",
        }
    }

    /// 這條連接段的上游路口。
    pub const fn from_junction(self) -> Junction {
        match self {
            Link::Eastbound => Junction::W,
            Link::Westbound => Junction::E,
        }
    }

    /// 這條連接段的下游路口。
    pub const fn to_junction(self) -> Junction {
        self.from_junction().other()
    }
}

/// 連接段的車道數。
pub const LINK_LANES: usize = 3;

/// 路口的四個來向。
///
/// - `Eb`／`Wb`：中正一路東行／西行
/// - `Frontage`：平面側車道（W 在北邊南行、E 在南邊北行）
/// - `OffRamp`：下匝道（同側、靠高速公路）
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, Encode, Decode,
)]
#[serde(rename_all = "snake_case")]
#[cbor(index_only)]
pub enum Arm {
    #[n(0)]
    Eb,
    #[n(1)]
    Wb,
    #[n(2)]
    Frontage,
    #[n(3)]
    OffRamp,
}

impl Arm {
    pub const ALL: [Arm; 4] = [Arm::Eb, Arm::Wb, Arm::Frontage, Arm::OffRamp];

    pub const fn index(self) -> usize {
        self as usize
    }

    pub const fn from_index(i: usize) -> Option<Self> {
        match i {
            0 => Some(Arm::Eb),
            1 => Some(Arm::Wb),
            2 => Some(Arm::Frontage),
            3 => Some(Arm::OffRamp),
            _ => None,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Arm::Eb => "中正一路東行",
            Arm::Wb => "中正一路西行",
            Arm::Frontage => "平面側車道",
            Arm::OffRamp => "下匝道",
        }
    }
}

/// 去向。編號同時是線上格式，也是 2 位元的打包編碼。
///
/// - `West`／`East`：往中正一路西／東駛離（W 的 East 與 E 的 West 是進連接段）
/// - `Surface`：往平面道路（W＝武營路／三多路往南；E＝東側便道往北）
/// - `OnRamp`：直行上國道（W 往南的上匝道、E 往北的上匝道）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Encode, Decode)]
#[serde(rename_all = "snake_case")]
#[cbor(index_only)]
pub enum Dest {
    #[n(0)]
    West,
    #[n(1)]
    East,
    #[n(2)]
    Surface,
    #[n(3)]
    OnRamp,
}

impl Dest {
    pub const ALL: [Dest; 4] = [Dest::West, Dest::East, Dest::Surface, Dest::OnRamp];

    pub const fn code(self) -> u8 {
        self as u8
    }

    /// 線上格式只有 2 位元，任何值都有對應的去向。
    pub const fn from_code(code: u8) -> Self {
        match code & 0b11 {
            0 => Dest::West,
            1 => Dest::East,
            2 => Dest::Surface,
            _ => Dest::OnRamp,
        }
    }

    /// 每條車道回報前幾台車的去向（打包成 16 位元：每台 2 位元）。
    pub const HEAD_DESTS: usize = 8;

    /// 把最多 [`Dest::HEAD_DESTS`] 台車的去向打包成一個整數，第一台在最低 2 位元。
    pub fn pack(dests: impl IntoIterator<Item = Dest>) -> u16 {
        dests
            .into_iter()
            .take(Self::HEAD_DESTS)
            .enumerate()
            .fold(0u16, |acc, (i, d)| acc | (u16::from(d.code()) << (2 * i)))
    }

    /// [`Dest::pack`] 的反向；`count` 是這條車道實際有幾台（最多取前 8 台）。
    pub fn unpack(code: u16, count: usize) -> Vec<Dest> {
        (0..count.min(Self::HEAD_DESTS))
            .map(|i| Dest::from_code(((code >> (2 * i)) & 0b11) as u8))
            .collect()
    }

    pub const fn label(self) -> &'static str {
        match self {
            Dest::West => "往西",
            Dest::East => "往東",
            Dest::Surface => "往平面道路",
            Dest::OnRamp => "上國道",
        }
    }
}

/// 兩種車道配置：現況與改善後。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Encode, Decode)]
#[serde(rename_all = "snake_case")]
#[cbor(index_only)]
pub enum Layout {
    /// 現況：下匝道與平面側車道同一時相，右轉匯入段短、有交織。
    #[n(0)]
    Before,
    /// 改善後：兩股分開時相、匯入段加長、行人觸動號誌。
    #[n(1)]
    After,
}

impl Layout {
    pub const ALL: [Layout; 2] = [Layout::Before, Layout::After];

    pub const fn label(self) -> &'static str {
        match self {
            Layout::Before => "現況",
            Layout::After => "改善後",
        }
    }

    pub const fn other(self) -> Self {
        match self {
            Layout::Before => Layout::After,
            Layout::After => Layout::Before,
        }
    }
}

/// 來向的集合（位元遮罩，bit＝[`Arm::index`]）。線上格式就是這個 u8。
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, Encode, Decode,
)]
#[serde(transparent)]
#[cbor(transparent)]
pub struct ArmSet(#[n(0)] pub u8);

impl ArmSet {
    pub const EMPTY: ArmSet = ArmSet(0);

    pub const fn of(arm: Arm) -> Self {
        ArmSet(1 << arm.index())
    }

    pub const fn contains(self, arm: Arm) -> bool {
        self.0 & (1 << arm.index()) != 0
    }

    pub const fn union(self, other: ArmSet) -> Self {
        ArmSet(self.0 | other.0)
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub const fn from_arms(arms: &[Arm]) -> Self {
        let mut bits = 0u8;
        let mut i = 0;
        while i < arms.len() {
            bits |= 1 << arms[i].index();
            i += 1;
        }
        ArmSet(bits)
    }

    /// 集合裡的來向，依 [`Arm::ALL`] 順序。
    pub fn arms(self) -> Vec<Arm> {
        Arm::ALL.into_iter().filter(|a| self.contains(*a)).collect()
    }
}

/// 一個時相的定義。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhaseDef {
    /// 英文代號（穩定，給 API 與紀錄用）。
    pub key: &'static str,
    /// 中文標籤（給儀表板）。
    pub label: &'static str,
    /// 這個時相放行的來向。
    pub arms: ArmSet,
}

const PHASES_BEFORE: [PhaseDef; 2] = [
    PhaseDef {
        key: "main",
        label: "中正一路東西向",
        arms: ArmSet::from_arms(&[Arm::Eb, Arm::Wb]),
    },
    PhaseDef {
        key: "side",
        label: "平面側車道＋下匝道",
        arms: ArmSet::from_arms(&[Arm::Frontage, Arm::OffRamp]),
    },
];

const PHASES_AFTER: [PhaseDef; 3] = [
    PhaseDef {
        key: "main",
        label: "中正一路東西向",
        arms: ArmSet::from_arms(&[Arm::Eb, Arm::Wb]),
    },
    PhaseDef {
        key: "frontage",
        label: "平面側車道",
        arms: ArmSet::from_arms(&[Arm::Frontage]),
    },
    PhaseDef {
        key: "off_ramp",
        label: "下匝道",
        arms: ArmSet::from_arms(&[Arm::OffRamp]),
    },
];

/// 某路口在某種配置下的時相清單（兩個路口目前相同，保留 `junction` 參數以便日後分開）。
pub const fn phases(_junction: Junction, layout: Layout) -> &'static [PhaseDef] {
    match layout {
        Layout::Before => &PHASES_BEFORE,
        Layout::After => &PHASES_AFTER,
    }
}

/// 來向屬於哪個時相（索引）。
pub fn phase_of_arm(junction: Junction, layout: Layout, arm: Arm) -> usize {
    phases(junction, layout)
        .iter()
        .position(|p| p.arms.contains(arm))
        .unwrap_or(0)
}

/// 目前號誌狀態下，這個路口放行哪些來向（Green／Ambulance → 該時相的來向；其他 → 空）。
pub fn release_mask(junction: Junction, layout: Layout, state: &SignalState) -> ArmSet {
    match *state {
        SignalState::Green { phase, .. } | SignalState::Ambulance { phase, .. } => {
            phases(junction, layout)
                .get(usize::from(phase))
                .map_or(ArmSet::EMPTY, |p| p.arms)
        }
        SignalState::Yellow { .. }
        | SignalState::AllRed { .. }
        | SignalState::Pedestrian { .. } => ArmSet::EMPTY,
    }
}

// ---- 車道表 ----

type Lanes = &'static [&'static [Dest]];

const W_EB: Lanes = &[
    &[Dest::East],
    &[Dest::East],
    &[Dest::East],
    &[Dest::East, Dest::Surface],
];
const W_WB: Lanes = &[&[Dest::Surface], &[Dest::West], &[Dest::West]];
const W_FRONTAGE: Lanes = &[
    &[Dest::OnRamp],
    &[Dest::OnRamp, Dest::Surface],
    &[Dest::Surface, Dest::West],
];
const W_OFF_RAMP: Lanes = &[
    &[Dest::Surface],
    &[Dest::Surface, Dest::West],
    &[Dest::West],
];

const E_EB: Lanes = &[&[Dest::Surface], &[Dest::East], &[Dest::East]];
const E_WB: Lanes = &[
    &[Dest::West],
    &[Dest::West],
    &[Dest::West],
    &[Dest::West, Dest::Surface],
];
const E_FRONTAGE: Lanes = &[
    &[Dest::OnRamp],
    &[Dest::OnRamp, Dest::Surface],
    &[Dest::Surface, Dest::East],
];
const E_OFF_RAMP: Lanes = &[
    &[Dest::Surface],
    &[Dest::Surface, Dest::East],
    &[Dest::East],
];

/// 某路口某來向每條車道允許的去向（索引＝車道編號，0＝最左）。
pub const fn lane_dests(junction: Junction, arm: Arm) -> Lanes {
    match (junction, arm) {
        (Junction::W, Arm::Eb) => W_EB,
        (Junction::W, Arm::Wb) => W_WB,
        (Junction::W, Arm::Frontage) => W_FRONTAGE,
        (Junction::W, Arm::OffRamp) => W_OFF_RAMP,
        (Junction::E, Arm::Eb) => E_EB,
        (Junction::E, Arm::Wb) => E_WB,
        (Junction::E, Arm::Frontage) => E_FRONTAGE,
        (Junction::E, Arm::OffRamp) => E_OFF_RAMP,
    }
}

/// 某來向的車道數。
pub const fn lane_count(junction: Junction, arm: Arm) -> usize {
    lane_dests(junction, arm).len()
}

/// 某來向哪幾條車道可以走這個去向（車道編號由小到大）。
pub fn lanes_for(junction: Junction, arm: Arm, dest: Dest) -> Vec<usize> {
    lane_dests(junction, arm)
        .iter()
        .enumerate()
        .filter(|(_, dests)| dests.contains(&dest))
        .map(|(i, _)| i)
        .collect()
}

/// 外部到達（進入點）的 6 個來向，固定順序：W.Eb、W.Frontage、W.OffRamp、E.Wb、E.Frontage、E.OffRamp。
/// 到達率陣列、到達台數陣列都依這個順序。
pub const ENTRY_POINTS: [(Junction, Arm); 6] = [
    (Junction::W, Arm::Eb),
    (Junction::W, Arm::Frontage),
    (Junction::W, Arm::OffRamp),
    (Junction::E, Arm::Wb),
    (Junction::E, Arm::Frontage),
    (Junction::E, Arm::OffRamp),
];

/// 這個來向是不是外部進入點（W.Wb、E.Eb 只由連接段供車）。
pub fn entry_index(junction: Junction, arm: Arm) -> Option<usize> {
    ENTRY_POINTS
        .iter()
        .position(|&(j, a)| j == junction && a == arm)
}

/// 這個去向是不是進連接段（W.Eb→East、E.Wb→West）。
pub fn leads_to_link(junction: Junction, arm: Arm, dest: Dest) -> bool {
    arm == junction.link_feeding_arm() && dest == junction.link_dest()
}

/// 下匝道／平面側車道往 [`Junction::right_out`] 的右轉匯入動線（匯入間隔較長）。
pub fn is_right_merge(junction: Junction, arm: Arm, dest: Dest) -> bool {
    matches!(arm, Arm::Frontage | Arm::OffRamp) && dest == junction.right_out()
}

/// 交織動線：(OffRamp, right_out) 與 (Frontage, OnRamp)。
pub fn is_crossing(junction: Junction, arm: Arm, dest: Dest) -> bool {
    (arm == Arm::OffRamp && dest == junction.right_out())
        || (arm == Arm::Frontage && dest == Dest::OnRamp)
}

/// 交織的對手來向（Frontage ↔ OffRamp）；其他來向沒有。
pub const fn crossing_partner(arm: Arm) -> Option<Arm> {
    match arm {
        Arm::Frontage => Some(Arm::OffRamp),
        Arm::OffRamp => Some(Arm::Frontage),
        Arm::Eb | Arm::Wb => None,
    }
}

// ---- 路線類別 ----

/// 路線類別：依「進入點＋第一個路口的去向」分 12 種，實驗依它分組平均等待。
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, Encode, Decode,
)]
#[serde(rename_all = "snake_case")]
#[cbor(index_only)]
pub enum RouteClass {
    #[n(0)]
    WEb,
    #[n(1)]
    EWb,
    #[n(2)]
    WOffRampRight,
    #[n(3)]
    WOffRampStraight,
    #[n(4)]
    WFrontageOnRamp,
    #[n(5)]
    WFrontageStraight,
    #[n(6)]
    WFrontageRight,
    #[n(7)]
    EOffRampRight,
    #[n(8)]
    EOffRampStraight,
    #[n(9)]
    EFrontageOnRamp,
    #[n(10)]
    EFrontageStraight,
    #[n(11)]
    EFrontageRight,
}

impl RouteClass {
    pub const ALL: [RouteClass; 12] = [
        RouteClass::WEb,
        RouteClass::EWb,
        RouteClass::WOffRampRight,
        RouteClass::WOffRampStraight,
        RouteClass::WFrontageOnRamp,
        RouteClass::WFrontageStraight,
        RouteClass::WFrontageRight,
        RouteClass::EOffRampRight,
        RouteClass::EOffRampStraight,
        RouteClass::EFrontageOnRamp,
        RouteClass::EFrontageStraight,
        RouteClass::EFrontageRight,
    ];

    pub const fn index(self) -> usize {
        self as usize
    }

    /// snake_case 代號（與 serde 輸出一致，給紀錄與匯出用）。
    pub const fn key(self) -> &'static str {
        match self {
            RouteClass::WEb => "w_eb",
            RouteClass::EWb => "e_wb",
            RouteClass::WOffRampRight => "w_off_ramp_right",
            RouteClass::WOffRampStraight => "w_off_ramp_straight",
            RouteClass::WFrontageOnRamp => "w_frontage_on_ramp",
            RouteClass::WFrontageStraight => "w_frontage_straight",
            RouteClass::WFrontageRight => "w_frontage_right",
            RouteClass::EOffRampRight => "e_off_ramp_right",
            RouteClass::EOffRampStraight => "e_off_ramp_straight",
            RouteClass::EFrontageOnRamp => "e_frontage_on_ramp",
            RouteClass::EFrontageStraight => "e_frontage_straight",
            RouteClass::EFrontageRight => "e_frontage_right",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            RouteClass::WEb => "中正一路東行（西側進入）",
            RouteClass::EWb => "中正一路西行（東側進入）",
            RouteClass::WOffRampRight => "西側下匝道右轉中正一路",
            RouteClass::WOffRampStraight => "西側下匝道直行平面道路",
            RouteClass::WFrontageOnRamp => "西側平面側車道直行上國道",
            RouteClass::WFrontageStraight => "西側平面側車道直行平面道路",
            RouteClass::WFrontageRight => "西側平面側車道右轉中正一路",
            RouteClass::EOffRampRight => "東側下匝道右轉中正一路",
            RouteClass::EOffRampStraight => "東側下匝道直行平面道路",
            RouteClass::EFrontageOnRamp => "東側平面側車道直行上國道",
            RouteClass::EFrontageStraight => "東側平面側車道直行平面道路",
            RouteClass::EFrontageRight => "東側平面側車道右轉中正一路",
        }
    }
}

/// 外部進入的車依「進入點＋第一個去向」歸類；不是進入點回 `None`。
pub fn route_class(junction: Junction, arm: Arm, dest: Dest) -> Option<RouteClass> {
    let w = junction == Junction::W;
    Some(match arm {
        Arm::Eb if w => RouteClass::WEb,
        Arm::Wb if !w => RouteClass::EWb,
        Arm::Eb | Arm::Wb => return None,
        Arm::OffRamp => match (w, dest == junction.right_out()) {
            (true, true) => RouteClass::WOffRampRight,
            (true, false) => RouteClass::WOffRampStraight,
            (false, true) => RouteClass::EOffRampRight,
            (false, false) => RouteClass::EOffRampStraight,
        },
        Arm::Frontage => match (w, dest) {
            (true, Dest::OnRamp) => RouteClass::WFrontageOnRamp,
            (true, d) if d == junction.right_out() => RouteClass::WFrontageRight,
            (true, _) => RouteClass::WFrontageStraight,
            (false, Dest::OnRamp) => RouteClass::EFrontageOnRamp,
            (false, d) if d == junction.right_out() => RouteClass::EFrontageRight,
            (false, _) => RouteClass::EFrontageStraight,
        },
    })
}

// ---- 可序列化的幾何快照（`/api/geometry`、儀表板用）----

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LaneView {
    pub dests: Vec<Dest>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArmView {
    pub arm: Arm,
    pub label: String,
    /// 外部進入點（有隨機到達）；`false` 表示只由連接段供車。
    pub entry: bool,
    pub lanes: Vec<LaneView>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JunctionView {
    pub junction: Junction,
    pub label: String,
    pub arms: Vec<ArmView>,
    /// 下匝道／平面側車道右轉進中正一路的去向。
    pub right_out: Dest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PhaseView {
    pub key: String,
    pub label: String,
    pub arms: Vec<Arm>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayoutView {
    pub layout: Layout,
    pub label: String,
    pub phases: Vec<PhaseView>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LinkView {
    pub link: Link,
    pub label: String,
    pub from: Junction,
    pub to: Junction,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LinkParams {
    pub lanes: u32,
    /// 行駛時間（秒）。
    pub travel_s: u32,
    /// 每車道儲車量（台）。
    pub storage_per_lane: u32,
    /// 容量（台）＝車道數 × 每車道儲車量。
    pub capacity: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RouteClassView {
    pub class: RouteClass,
    pub label: String,
}

/// 幾何快照：兩個路口的來向與車道、兩種配置的時相、連接段、路線類別標籤。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GeometryView {
    pub junctions: Vec<JunctionView>,
    pub layouts: Vec<LayoutView>,
    pub links: Vec<LinkView>,
    pub link: LinkParams,
    pub route_classes: Vec<RouteClassView>,
}

impl GeometryView {
    /// 由資料表建出快照；連接段的行駛時間與儲車量是設定值，由呼叫端給。
    pub fn build(link_travel_s: u32, link_storage_per_lane: u32) -> Self {
        let junctions = Junction::ALL
            .into_iter()
            .map(|j| JunctionView {
                junction: j,
                label: j.label().to_owned(),
                right_out: j.right_out(),
                arms: Arm::ALL
                    .into_iter()
                    .map(|a| ArmView {
                        arm: a,
                        label: a.label().to_owned(),
                        entry: entry_index(j, a).is_some(),
                        lanes: lane_dests(j, a)
                            .iter()
                            .map(|d| LaneView { dests: d.to_vec() })
                            .collect(),
                    })
                    .collect(),
            })
            .collect();
        let layouts = Layout::ALL
            .into_iter()
            .map(|l| LayoutView {
                layout: l,
                label: l.label().to_owned(),
                phases: phases(Junction::W, l)
                    .iter()
                    .map(|p| PhaseView {
                        key: p.key.to_owned(),
                        label: p.label.to_owned(),
                        arms: p.arms.arms(),
                    })
                    .collect(),
            })
            .collect();
        let links = Link::ALL
            .into_iter()
            .map(|l| LinkView {
                link: l,
                label: l.label().to_owned(),
                from: l.from_junction(),
                to: l.to_junction(),
            })
            .collect();
        Self {
            junctions,
            layouts,
            links,
            link: LinkParams {
                lanes: LINK_LANES as u32,
                travel_s: link_travel_s,
                storage_per_lane: link_storage_per_lane,
                capacity: LINK_LANES as u32 * link_storage_per_lane,
            },
            route_classes: RouteClass::ALL
                .into_iter()
                .map(|c| RouteClassView {
                    class: c,
                    label: c.label().to_owned(),
                })
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 車道表與圖一致() {
        let counts = |j, a| lane_count(j, a);
        assert_eq!(counts(Junction::W, Arm::Eb), 4);
        assert_eq!(counts(Junction::W, Arm::Wb), 3);
        assert_eq!(counts(Junction::W, Arm::Frontage), 3);
        assert_eq!(counts(Junction::W, Arm::OffRamp), 3);
        assert_eq!(counts(Junction::E, Arm::Eb), 3);
        assert_eq!(counts(Junction::E, Arm::Wb), 4);
        assert_eq!(counts(Junction::E, Arm::Frontage), 3);
        assert_eq!(counts(Junction::E, Arm::OffRamp), 3);

        // W.Eb：前三條只能往東，最右一條可右轉往南
        assert_eq!(W_EB[3], &[Dest::East, Dest::Surface]);
        // W 下匝道 L1 與平面側車道 L0 相鄰（交織處）：下匝道右轉車道在最右
        assert_eq!(lanes_for(Junction::W, Arm::OffRamp, Dest::West), vec![1, 2]);
        assert_eq!(
            lanes_for(Junction::W, Arm::Frontage, Dest::OnRamp),
            vec![0, 1]
        );
        assert_eq!(lanes_for(Junction::W, Arm::Frontage, Dest::West), vec![2]);
        assert_eq!(lanes_for(Junction::E, Arm::Eb, Dest::Surface), vec![0]);
        assert_eq!(lanes_for(Junction::E, Arm::OffRamp, Dest::East), vec![1, 2]);
    }

    #[test]
    fn 每個來向會抽到的去向都有車道可走() {
        // 進入點會抽到的去向（見 sim 的路線抽樣）
        let drawn = |j: Junction, arm: Arm| -> Vec<Dest> {
            match arm {
                Arm::Eb | Arm::Wb => vec![j.link_dest(), Dest::Surface],
                Arm::Frontage => vec![Dest::OnRamp, j.right_out(), Dest::Surface],
                Arm::OffRamp => vec![j.right_out(), Dest::Surface],
            }
        };
        for (j, a) in ENTRY_POINTS {
            for d in drawn(j, a) {
                assert!(
                    !lanes_for(j, a, d).is_empty(),
                    "{j:?}.{a:?} 沒有車道可走 {d:?}"
                );
            }
        }
        // 連接段供車的來向在下游路口：直行與轉向 Surface
        for j in Junction::ALL {
            let fed = j.link_fed_arm();
            let straight = if j == Junction::W {
                Dest::West
            } else {
                Dest::East
            };
            for d in [straight, Dest::Surface] {
                assert!(!lanes_for(j, fed, d).is_empty(), "{j:?}.{fed:?} {d:?}");
            }
        }
        // 救護車路線
        assert!(lane_dests(Junction::W, Arm::OffRamp)[0].contains(&Dest::Surface));
        assert!(lane_dests(Junction::W, Arm::Eb)[0].contains(&Dest::East));
    }

    #[test]
    fn 進入點六個_順序固定() {
        assert_eq!(ENTRY_POINTS.len(), 6);
        assert_eq!(entry_index(Junction::W, Arm::Eb), Some(0));
        assert_eq!(entry_index(Junction::E, Arm::OffRamp), Some(5));
        assert_eq!(entry_index(Junction::W, Arm::Wb), None);
        assert_eq!(entry_index(Junction::E, Arm::Eb), None);
        for j in Junction::ALL {
            assert_eq!(entry_index(j, j.link_fed_arm()), None);
            assert!(entry_index(j, j.link_feeding_arm()).is_some());
        }
    }

    #[test]
    fn 時相對應與來向遮罩() {
        for j in Junction::ALL {
            for layout in Layout::ALL {
                let ps = phases(j, layout);
                // 每個來向剛好屬於一個時相
                for a in Arm::ALL {
                    let n = ps.iter().filter(|p| p.arms.contains(a)).count();
                    assert_eq!(n, 1, "{layout:?} {a:?}");
                    assert!(phase_of_arm(j, layout, a) < ps.len());
                }
            }
        }
        assert_eq!(phases(Junction::W, Layout::Before).len(), 2);
        assert_eq!(phases(Junction::E, Layout::After).len(), 3);
        // Before：下匝道與平面側車道同時相；After 分開
        assert_eq!(
            phase_of_arm(Junction::W, Layout::Before, Arm::Frontage),
            phase_of_arm(Junction::W, Layout::Before, Arm::OffRamp)
        );
        assert_ne!(
            phase_of_arm(Junction::W, Layout::After, Arm::Frontage),
            phase_of_arm(Junction::W, Layout::After, Arm::OffRamp)
        );

        let g = SignalState::Green {
            phase: 1,
            remaining: 10,
        };
        assert_eq!(
            release_mask(Junction::W, Layout::Before, &g),
            ArmSet::from_arms(&[Arm::Frontage, Arm::OffRamp])
        );
        assert_eq!(
            release_mask(Junction::W, Layout::After, &g),
            ArmSet::of(Arm::Frontage)
        );
        let a = SignalState::Ambulance {
            phase: 0,
            remaining: 10,
        };
        assert_eq!(
            release_mask(Junction::E, Layout::After, &a),
            ArmSet::from_arms(&[Arm::Eb, Arm::Wb])
        );
        for s in [
            SignalState::Yellow {
                phase: 0,
                remaining: 2,
            },
            SignalState::AllRed { remaining: 1 },
            SignalState::Pedestrian { remaining: 5 },
            SignalState::Green {
                phase: 9,
                remaining: 5,
            },
        ] {
            assert!(release_mask(Junction::W, Layout::Before, &s).is_empty());
        }
    }

    #[test]
    fn 右轉交織與連接段判斷() {
        assert_eq!(Junction::W.right_out(), Dest::West);
        assert_eq!(Junction::E.right_out(), Dest::East);
        assert!(is_crossing(Junction::W, Arm::OffRamp, Dest::West));
        assert!(is_crossing(Junction::W, Arm::Frontage, Dest::OnRamp));
        assert!(!is_crossing(Junction::W, Arm::Frontage, Dest::West));
        assert!(!is_crossing(Junction::W, Arm::OffRamp, Dest::Surface));
        assert!(is_crossing(Junction::E, Arm::OffRamp, Dest::East));
        assert!(!is_crossing(Junction::E, Arm::OffRamp, Dest::West));
        assert!(is_right_merge(Junction::W, Arm::Frontage, Dest::West));
        assert!(!is_right_merge(Junction::W, Arm::Eb, Dest::East));
        assert!(leads_to_link(Junction::W, Arm::Eb, Dest::East));
        assert!(!leads_to_link(Junction::W, Arm::Eb, Dest::Surface));
        assert!(leads_to_link(Junction::E, Arm::Wb, Dest::West));
        assert!(!leads_to_link(Junction::E, Arm::Eb, Dest::East));
        assert_eq!(Junction::W.out_link(), Link::Eastbound);
        assert_eq!(Junction::W.in_link(), Link::Westbound);
        assert_eq!(Link::Eastbound.to_junction(), Junction::E);
        assert_eq!(crossing_partner(Arm::Frontage), Some(Arm::OffRamp));
        assert_eq!(crossing_partner(Arm::Eb), None);
    }

    #[test]
    fn 路線類別十二種_由進入點與去向決定() {
        assert_eq!(RouteClass::ALL.len(), 12);
        // 每種類別都能由某個進入點與去向得到，且代號與 serde 一致
        let mut seen = std::collections::BTreeSet::new();
        for (j, a) in ENTRY_POINTS {
            for d in Dest::ALL {
                if let Some(c) = route_class(j, a, d) {
                    seen.insert(c);
                }
            }
        }
        assert_eq!(seen.len(), 12);
        for c in RouteClass::ALL {
            assert_eq!(
                serde_json::to_string(&c).unwrap(),
                format!("\"{}\"", c.key())
            );
            assert!(!c.label().is_empty());
            assert_eq!(RouteClass::ALL[c.index()], c);
        }
        assert_eq!(
            route_class(Junction::W, Arm::OffRamp, Dest::West),
            Some(RouteClass::WOffRampRight)
        );
        assert_eq!(
            route_class(Junction::E, Arm::Frontage, Dest::East),
            Some(RouteClass::EFrontageRight)
        );
        assert_eq!(route_class(Junction::W, Arm::Wb, Dest::West), None);
    }

    #[test]
    fn 去向打包與解包() {
        for d in Dest::ALL {
            assert_eq!(Dest::from_code(d.code()), d);
        }
        let dests = [
            Dest::West,
            Dest::OnRamp,
            Dest::Surface,
            Dest::East,
            Dest::West,
        ];
        assert_eq!(Dest::unpack(Dest::pack(dests), 5), dests);
        assert_eq!(Dest::unpack(Dest::pack(dests), 2), &dests[..2]);
        assert_eq!(Dest::unpack(Dest::pack([Dest::East; 12]), 12).len(), 8);
    }

    #[test]
    fn json_與_cbor_格式() {
        assert_eq!(
            serde_json::to_string(&(Junction::W, Arm::OffRamp, Dest::OnRamp, Layout::After))
                .unwrap(),
            r#"["w","off_ramp","on_ramp","after"]"#
        );
        let set = ArmSet::from_arms(&[Arm::Frontage, Arm::OffRamp]);
        assert_eq!(serde_json::to_string(&set).unwrap(), "12");
        let mut buf = Vec::new();
        minicbor::encode(set, &mut buf).unwrap();
        assert_eq!(buf, [0x0c], "ArmSet 在 CBOR 裡就是一個小整數");
        assert_eq!(minicbor::decode::<ArmSet>(&buf).unwrap(), set);
        let mut buf = Vec::new();
        minicbor::encode(RouteClass::EFrontageRight, &mut buf).unwrap();
        assert_eq!(
            minicbor::decode::<RouteClass>(&buf).unwrap(),
            RouteClass::EFrontageRight
        );
    }

    #[test]
    fn 幾何快照由資料表建出() {
        let g = GeometryView::build(8, 9);
        assert_eq!(g.junctions.len(), 2);
        let w = &g.junctions[0];
        assert_eq!(w.junction, Junction::W);
        assert_eq!(w.arms[Arm::Eb.index()].lanes.len(), 4);
        assert!(w.arms[Arm::Eb.index()].entry);
        assert!(!w.arms[Arm::Wb.index()].entry);
        assert_eq!(g.layouts[0].phases.len(), 2);
        assert_eq!(g.layouts[1].phases.len(), 3);
        assert_eq!(g.layouts[1].phases[1].key, "frontage");
        assert_eq!(g.link.capacity, 27);
        assert_eq!(g.route_classes.len(), 12);
        let json = serde_json::to_string(&g).unwrap();
        assert!(json.contains("平面側車道"));
        assert_eq!(serde_json::from_str::<GeometryView>(&json).unwrap(), g);
    }
}
