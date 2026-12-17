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

/// 兩條連接段（東行 3 車道、西行 4 車道）。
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

    /// 連接段這個方向的車道數：東行 3 條（W.Eb 通往連接段的 3 條直行車道）、西行 4 條（E.Wb 的 4 條車道全往西）。
    pub const fn lanes(self) -> u32 {
        match self {
            Link::Eastbound => 3,
            Link::Westbound => 4,
        }
    }

    /// 這個方向的容量（台）＝車道數 × 每車道儲車量。
    pub const fn capacity(self, storage_per_lane: u32) -> u32 {
        self.lanes() * storage_per_lane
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

/// 連接段下游那個「被供車來向」的車道數（W.Wb、E.Eb 各 3 條，畫面上接連接段的車道）。
/// 連接段本身東行 3 條、西行 4 條，見 [`Link::lanes`]。
pub const LINK_LANES: usize = 3;

/// 兩個路口之間連接段的長度（公分）。**假設值**：使用者估計約 120 公尺，不是實測。
pub const LINK_LENGTH_CM: u32 = 12_000;
/// 一台車含前後間距占的路段長度（公分）。**假設值**：6.5 公尺（車長約 4.5 公尺加間距）。
pub const VEHICLE_PITCH_CM: u32 = 650;
/// 連接段每車道可儲的車數＝長度 ÷ 每台占用長度（無條件捨去）：120 m ÷ 6.5 m ＝ 18 台。
pub const LINK_STORAGE_PER_LANE: u32 = LINK_LENGTH_CM / VEHICLE_PITCH_CM;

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
    /// 現況：平面側車道、下匝道、中正一路、左轉專用四段輪流放；下匝道的停等區短。
    #[n(0)]
    Before,
    /// 改善後：右轉專用道＋右轉箭頭燈（右轉與左轉時相一起放）、下匝道停等區加長、行人觸動號誌。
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

/// 動線（來向 × 去向）的集合。bit ＝ `arm.index() * 4 + dest.code()`，共 16 位元；
/// 線上格式（JSON、CBOR）都是這個 u16 整數。
///
/// 時相放行的單位是「動線」而不是整個來向：同一個來向的左轉與直行可以在不同時相放行。
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, Encode, Decode,
)]
#[serde(transparent)]
#[cbor(transparent)]
pub struct MoveSet(#[n(0)] pub u16);

impl MoveSet {
    pub const EMPTY: MoveSet = MoveSet(0);
    /// 全部 16 個位元（測試與「全放行」用；不代表每個位元都是真實存在的動線）。
    pub const FULL: MoveSet = MoveSet(u16::MAX);

    const fn bit(arm: Arm, dest: Dest) -> u16 {
        1 << (arm.index() * 4 + dest.code() as usize)
    }

    pub const fn of(arm: Arm, dest: Dest) -> Self {
        MoveSet(Self::bit(arm, dest))
    }

    pub const fn contains(self, arm: Arm, dest: Dest) -> bool {
        self.0 & Self::bit(arm, dest) != 0
    }

    pub const fn union(self, other: MoveSet) -> Self {
        MoveSet(self.0 | other.0)
    }

    pub const fn intersect(self, other: MoveSet) -> Self {
        MoveSet(self.0 & other.0)
    }

    /// 去掉 `other` 裡的動線。
    pub const fn minus(self, other: MoveSet) -> Self {
        MoveSet(self.0 & !other.0)
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// 兩個集合有沒有共同的動線。
    pub const fn overlaps(self, other: MoveSet) -> bool {
        self.0 & other.0 != 0
    }

    /// 有任何動線的來向。
    pub const fn arms(self) -> ArmSet {
        let mut bits = 0u8;
        let mut i = 0;
        while i < Arm::ALL.len() {
            if (self.0 >> (i * 4)) & 0b1111 != 0 {
                bits |= 1 << i;
            }
            i += 1;
        }
        ArmSet(bits)
    }

    /// 某路口某來向車道表裡出現過的全部動線。
    pub const fn from_arm(junction: Junction, arm: Arm) -> Self {
        let lanes = lane_dests(junction, arm);
        let mut bits = 0u16;
        let mut l = 0;
        while l < lanes.len() {
            let mut d = 0;
            while d < lanes[l].len() {
                bits |= Self::bit(arm, lanes[l][d]);
                d += 1;
            }
            l += 1;
        }
        MoveSet(bits)
    }

    /// 集合裡的動線，依來向、去向編號排序。
    pub fn moves(self) -> Vec<(Arm, Dest)> {
        Arm::ALL
            .into_iter()
            .flat_map(|a| Dest::ALL.into_iter().map(move |d| (a, d)))
            .filter(|&(a, d)| self.contains(a, d))
            .collect()
    }
}

/// 一個時相的定義。
///
/// 時相放行的是**動線**（[`MoveSet`]）。`primary` 是決定這個時相綠燈長度與要不要跳過的動線；
/// `moves − primary` 是搭便車的重疊動線（例如左轉時相裡的右轉箭頭），它們自己的時相仍然會放行它們。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhaseDef {
    /// 英文代號（穩定，給 API 與紀錄用）。
    pub key: &'static str,
    /// 中文標籤（給儀表板）。
    pub label: &'static str,
    /// 這個時相放行的來向（＝ `moves.arms()`，保留給舊呼叫端；同一個來向可能出現在好幾個時相）。
    pub arms: ArmSet,
    /// 這個時相放行的動線。
    pub moves: MoveSet,
    /// 主要動線：需求（智慧配時）與綠燈長度只看它。
    pub primary: MoveSet,
}

impl PhaseDef {
    const fn new(key: &'static str, label: &'static str, moves: MoveSet, primary: MoveSet) -> Self {
        Self {
            key,
            label,
            arms: moves.arms(),
            moves,
            primary,
        }
    }

    /// 沒有重疊動線的時相：主要動線就是全部動線。
    const fn plain(key: &'static str, label: &'static str, moves: MoveSet) -> Self {
        Self::new(key, label, moves, moves)
    }
}

/// 左轉專用時相的代號：固定配時用它自己的綠燈秒數（`fixed_left_green_s`），其餘時相共用 `fixed_green_s`。
pub const LEFT_PHASE_KEY: &str = "left";

/// 下匝道時相的代號：智慧配時的匝道回堵保護要讓它優先。
pub const OFF_RAMP_PHASE_KEY: &str = "off_ramp";

/// 外部主線（通往連接段的來向）的全部動線：直行往連接段、右轉往平面道路。
const fn main_feeding(j: Junction) -> MoveSet {
    MoveSet::from_arm(j, j.link_feeding_arm())
}

/// 被連接段供車的來向的左轉動線（往平面道路）。
const fn fed_left(j: Junction) -> MoveSet {
    MoveSet::of(j.link_fed_arm(), Dest::Surface)
}

/// 被連接段供車的來向的直行動線（左轉以外的全部）。
const fn fed_straight(j: Junction) -> MoveSet {
    MoveSet::from_arm(j, j.link_fed_arm()).minus(fed_left(j))
}

/// 下匝道、平面側車道往 [`Junction::right_out`] 的右轉動線。
const fn side_rights(j: Junction) -> MoveSet {
    MoveSet::of(Arm::Frontage, j.right_out()).union(MoveSet::of(Arm::OffRamp, j.right_out()))
}

const fn main_moves(j: Junction) -> MoveSet {
    main_feeding(j).union(fed_straight(j))
}

/// 現況（現場實際的放法）：四個時相輪流放，順序固定為
/// 平面側車道 → 下匝道 → 中正一路直行 → 左轉專用。
/// 平面側車道與下匝道**不同時放行**，所以交織衝突在現況也不會觸發；
/// 現況真正的問題是下匝道匯入中正路的停等區太短（見 `SimConfig::ramp_storage_per_lane_before`）。
const fn phases_before(j: Junction) -> [PhaseDef; 4] {
    [
        PhaseDef::plain(
            "frontage",
            "平面側車道",
            MoveSet::from_arm(j, Arm::Frontage),
        ),
        PhaseDef::plain("off_ramp", "下匝道", MoveSet::from_arm(j, Arm::OffRamp)),
        PhaseDef::plain("main", "中正一路直行", main_moves(j)),
        PhaseDef::plain("left", "左轉專用", fed_left(j)),
    ]
}

const fn phases_after(j: Junction) -> [PhaseDef; 4] {
    [
        PhaseDef::plain("main", "中正一路直行", main_moves(j)),
        PhaseDef::new(
            "left",
            "左轉專用＋右轉箭頭",
            fed_left(j).union(side_rights(j)),
            fed_left(j),
        ),
        PhaseDef::plain(
            "frontage",
            "平面側車道",
            MoveSet::from_arm(j, Arm::Frontage),
        ),
        PhaseDef::plain("off_ramp", "下匝道", MoveSet::from_arm(j, Arm::OffRamp)),
    ]
}

static PHASES_W_BEFORE: [PhaseDef; 4] = phases_before(Junction::W);
static PHASES_E_BEFORE: [PhaseDef; 4] = phases_before(Junction::E);
static PHASES_W_AFTER: [PhaseDef; 4] = phases_after(Junction::W);
static PHASES_E_AFTER: [PhaseDef; 4] = phases_after(Junction::E);

/// 某路口在某種配置下的時相清單（W、E 互為鏡像，由同一組輔助函式產生）。
///
/// - 現況 4 個時相：`frontage`（平面側車道）｜`off_ramp`（下匝道）｜`main`（外部主線全部＋被供車主線直行）｜`left`（被供車主線左轉）
/// - 改善後 4 個時相：`main`｜`left`（左轉＋兩條右轉箭頭）｜`frontage`｜`off_ramp`
pub const fn phases(junction: Junction, layout: Layout) -> &'static [PhaseDef] {
    match (junction, layout) {
        (Junction::W, Layout::Before) => &PHASES_W_BEFORE,
        (Junction::E, Layout::Before) => &PHASES_E_BEFORE,
        (Junction::W, Layout::After) => &PHASES_W_AFTER,
        (Junction::E, Layout::After) => &PHASES_E_AFTER,
    }
}

/// 來向的主要時相：第一個以這個來向的動線為主要動線的時相。
/// 一個來向可能跨好幾個時相（被供車的來向跨 `main` 與 `left`），要看實際走的動線請用 [`phase_of_move`]。
pub fn phase_of_arm(junction: Junction, layout: Layout, arm: Arm) -> usize {
    phases(junction, layout)
        .iter()
        .position(|p| p.primary.arms().contains(arm))
        .unwrap_or(0)
}

/// 動線屬於哪個時相：優先找以它為主要動線的時相，沒有才找放行它的時相；都沒有回 0。
pub fn phase_of_move(junction: Junction, layout: Layout, arm: Arm, dest: Dest) -> usize {
    let ps = phases(junction, layout);
    ps.iter()
        .position(|p| p.primary.contains(arm, dest))
        .or_else(|| ps.iter().position(|p| p.moves.contains(arm, dest)))
        .unwrap_or(0)
}

/// 目前號誌狀態下，這個路口放行哪些動線（Green／Ambulance → 該時相的動線；其他 → 空）。
pub fn release_moves(junction: Junction, layout: Layout, state: &SignalState) -> MoveSet {
    match *state {
        SignalState::Green { phase, .. } | SignalState::Ambulance { phase, .. } => {
            phases(junction, layout)
                .get(usize::from(phase))
                .map_or(MoveSet::EMPTY, |p| p.moves)
        }
        SignalState::Yellow { .. }
        | SignalState::AllRed { .. }
        | SignalState::Pedestrian { .. } => MoveSet::EMPTY,
    }
}

/// 目前放行的來向（有任何動線放行的來向）。舊介面，儀表板還在用；新程式請用 [`release_moves`]。
pub fn release_mask(junction: Junction, layout: Layout, state: &SignalState) -> ArmSet {
    release_moves(junction, layout, state).arms()
}

/// 時相的主要動線對應的車道：(來向, 車道編號)。只要車道能走任何一條主要動線就算
/// （混合車道整條算，因為隊首車不放行時整條車道都被擋）。
/// 智慧配時的時相需求就看這些車道，即時引擎與批次實驗共用。
pub fn primary_lanes(junction: Junction, phase: &PhaseDef) -> Vec<(Arm, usize)> {
    Arm::ALL
        .into_iter()
        .flat_map(|arm| {
            lane_dests(junction, arm)
                .iter()
                .enumerate()
                .filter(move |(_, dests)| dests.iter().any(|&d| phase.primary.contains(arm, d)))
                .map(move |(lane, _)| (arm, lane))
        })
        .collect()
}

// ---- 動線衝突 ----

/// 左轉動線：被連接段供車的來向往平面道路（左轉專用時相放行的那一條）。
/// 下匝道直左車道的左轉不在這裡：它和下匝道的直行同一個時相放行，衝突判斷走 [`is_side_through`]。
pub fn is_left_turn(junction: Junction, arm: Arm, dest: Dest) -> bool {
    arm == junction.link_fed_arm() && dest == Dest::Surface
}

/// 右轉動線：外部主線往平面道路，以及下匝道、平面側車道往中正一路。
pub fn is_right_turn(junction: Junction, arm: Arm, dest: Dest) -> bool {
    (arm == junction.link_feeding_arm() && dest == Dest::Surface)
        || is_right_merge(junction, arm, dest)
}

/// 側向來向（平面側車道、下匝道）往對向走完路口的動線（直行上國道、直行平面道路）。
fn is_side_through(junction: Junction, arm: Arm, dest: Dest) -> bool {
    matches!(arm, Arm::Frontage | Arm::OffRamp) && dest != junction.right_out()
}

/// 兩條動線同時放行會不會衝突：交叉，或匯入同一個出口。同一個來向的動線彼此分流，不算衝突。
///
/// 這是自己判斷的簡化幾何（沒有現場量測）：
/// - **匯入同一個出口**：去向相同、來向不同。例外：下匝道右轉與平面側車道右轉各有自己的右轉車道，
///   改善後匯入段加長（見 PLAN §9.2），視為匯入而不是衝突（模型用右轉匯入間隔處理）。
/// - **交叉**：被供車主線左轉 × 外部主線直行；側向直行 × 主線全部動線（直行、左轉、右轉）；
///   既有的交織（下匝道右轉 × 平面側車道直行上國道）。
pub fn moves_conflict(junction: Junction, a: (Arm, Dest), b: (Arm, Dest)) -> bool {
    if a.0 == b.0 {
        return false;
    }
    if a.1 == b.1 {
        let side_rights = is_right_merge(junction, a.0, a.1) && is_right_merge(junction, b.0, b.1);
        return !side_rights;
    }
    crossing_one_way(junction, a, b) || crossing_one_way(junction, b, a)
}

fn crossing_one_way(junction: Junction, a: (Arm, Dest), b: (Arm, Dest)) -> bool {
    let feeding_main = |m: (Arm, Dest)| m.0 == junction.link_feeding_arm();
    let any_main = |m: (Arm, Dest)| feeding_main(m) || m.0 == junction.link_fed_arm();
    (is_left_turn(junction, a.0, a.1) && feeding_main(b) && b.1 == junction.link_dest())
        || (is_side_through(junction, a.0, a.1) && any_main(b))
        || (is_crossing(junction, a.0, a.1) && is_crossing(junction, b.0, b.1))
}

/// 集合裡第一組互相衝突的動線；沒有衝突回 `None`。
pub fn first_conflict(junction: Junction, set: MoveSet) -> Option<((Arm, Dest), (Arm, Dest))> {
    let ms = set.moves();
    for (i, &a) in ms.iter().enumerate() {
        for &b in &ms[i + 1..] {
            if moves_conflict(junction, a, b) {
                return Some((a, b));
            }
        }
    }
    None
}

// ---- 燈頭 ----

/// 燈頭種類。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeadKind {
    /// 圓形燈（直行，或直行＋右轉同時放行）。
    Round,
    /// 左轉箭頭燈。
    LeftArrow,
    /// 右轉箭頭燈。
    RightArrow,
}

/// 燈頭目前的顏色。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeadAspect {
    Green,
    Yellow,
    Red,
}

/// 一個燈頭：同一個來向裡「在哪些時相放行」完全相同的動線共用一個燈頭。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeadDef {
    pub arm: Arm,
    pub kind: HeadKind,
    /// 這個燈頭管的動線。
    pub moves: MoveSet,
    /// 對應的車道（車道編號由小到大）：能走這個燈頭任一動線的車道。
    /// 混合車道（例如平面側車道 L2 同時能直行與右轉）會同時出現在兩個燈頭裡。
    pub lanes: Vec<usize>,
}

/// 某路口某種配置的全部燈頭，依來向、再依最左邊的車道排序。
///
/// 例：改善後 W 的下匝道有兩個燈頭：圓形（直行平面道路）與右轉箭頭（往西，`left` 時相也放行）；
/// W.Wb 有圓形（直行）與左轉箭頭。
pub fn heads(junction: Junction, layout: Layout) -> Vec<HeadDef> {
    let ps = phases(junction, layout);
    let mut out = Vec::new();
    for arm in Arm::ALL {
        // 動線 → 它出現在哪些時相（位元遮罩）
        let sig = |dest: Dest| -> u32 {
            ps.iter()
                .enumerate()
                .filter(|(_, p)| p.moves.contains(arm, dest))
                .fold(0u32, |acc, (i, _)| acc | (1 << i))
        };
        let mut groups: Vec<(u32, MoveSet)> = Vec::new();
        for dest in Dest::ALL {
            if !MoveSet::from_arm(junction, arm).contains(arm, dest) {
                continue;
            }
            let s = sig(dest);
            match groups.iter_mut().find(|(gs, _)| *gs == s) {
                Some((_, m)) => *m = m.union(MoveSet::of(arm, dest)),
                None => groups.push((s, MoveSet::of(arm, dest))),
            }
        }
        let mut arm_heads: Vec<HeadDef> = groups
            .into_iter()
            .map(|(_, moves)| {
                let ms = moves.moves();
                let kind = if ms.iter().all(|&(a, d)| is_left_turn(junction, a, d)) {
                    HeadKind::LeftArrow
                } else if ms.iter().all(|&(a, d)| is_right_turn(junction, a, d)) {
                    HeadKind::RightArrow
                } else {
                    HeadKind::Round
                };
                let lanes = lane_dests(junction, arm)
                    .iter()
                    .enumerate()
                    .filter(|(_, ds)| ds.iter().any(|&d| moves.contains(arm, d)))
                    .map(|(i, _)| i)
                    .collect();
                HeadDef {
                    arm,
                    kind,
                    moves,
                    lanes,
                }
            })
            .collect();
        arm_heads.sort_by_key(|h| h.lanes.first().copied().unwrap_or(usize::MAX));
        out.extend(arm_heads);
    }
    out
}

/// 燈頭現在的顏色：綠燈（含救護車優先）時，該時相放行了它的動線＝綠；黃燈時，正要結束的時相放行了它的動線＝黃；
/// 行人時相、全紅、別的時相＝紅。
pub fn head_aspect(
    junction: Junction,
    layout: Layout,
    head: &HeadDef,
    state: &SignalState,
) -> HeadAspect {
    let serves = |phase: u8| {
        phases(junction, layout)
            .get(usize::from(phase))
            .is_some_and(|p| p.moves.overlaps(head.moves))
    };
    match *state {
        SignalState::Green { phase, .. } | SignalState::Ambulance { phase, .. }
            if serves(phase) =>
        {
            HeadAspect::Green
        }
        SignalState::Yellow { phase, .. } if serves(phase) => HeadAspect::Yellow,
        _ => HeadAspect::Red,
    }
}

// ---- 車道表 ----

type Lanes = &'static [&'static [Dest]];

// 車道表依「高雄市政府交通局公開的現況分析圖與改善構想圖」的車道配置標示（2026-12 對照）。
// 圖面著作權屬高雄市政府交通局：只當參考，沒有複製進本專案；畫面是自己重畫的示意圖。
// 圖上看不清楚或標示互相矛盾的部分沒有改（見 docs/ISSUES-LOG 與交付說明），機車道只畫、不模擬。
//
// - W.Eb（中正一路東向，汽車專用號誌、禁止左轉）：3 條直行＋2 條右轉專用（外加機車道，不在這裡）
// - E.Wb（中正一路西向，標線分隔，禁止左右轉）：3 條直行＋最外側 1 條，全部直行
// - 平面側車道（87 巷南向，平面道路專用號誌）：2 直、1 直右、1 右轉專用
// - 下匝道（下匝道專用號誌）：1 直左、1 直右、1 右轉
const W_EB: Lanes = &[
    &[Dest::East],
    &[Dest::East],
    &[Dest::East],
    &[Dest::Surface],
    &[Dest::Surface],
];
const W_WB: Lanes = &[&[Dest::Surface], &[Dest::West], &[Dest::West]];
const W_FRONTAGE: Lanes = &[
    &[Dest::OnRamp],
    &[Dest::OnRamp, Dest::Surface],
    &[Dest::Surface, Dest::West],
    &[Dest::West],
];
const W_OFF_RAMP: Lanes = &[
    &[Dest::Surface, Dest::East],
    &[Dest::Surface, Dest::West],
    &[Dest::West],
];

const E_EB: Lanes = &[&[Dest::Surface], &[Dest::East], &[Dest::East]];
const E_WB: Lanes = &[&[Dest::West], &[Dest::West], &[Dest::West], &[Dest::West]];
const E_FRONTAGE: Lanes = &[
    &[Dest::OnRamp],
    &[Dest::OnRamp, Dest::Surface],
    &[Dest::Surface, Dest::East],
    &[Dest::East],
];
const E_OFF_RAMP: Lanes = &[
    &[Dest::Surface, Dest::West],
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

/// 到達率對應的「基準車道數」：情境的到達率是每條車道的率，乘上這個數才是整個來向的到達率。
///
/// 照交通局圖面調整車道配置（W.Eb 4→5、平面側車道 3→4）時，**整個來向的需求量維持原來的數字**
/// （沿用原本 4／3／3／4／3／3 條車道的總量），多出來的車道只增加容量、不增加車流；
/// 否則「車道變多」會同時讓車變多，前後比較就不是同一個題目。
pub const fn demand_lanes(junction: Junction, arm: Arm) -> usize {
    match (junction, arm) {
        (Junction::W, Arm::Eb) | (Junction::E, Arm::Wb) => 4,
        (_, Arm::Frontage) => 3,
        _ => lane_count(junction, arm),
    }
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

/// 這個去向是不是進連接段：外部主線直行（W.Eb→East、E.Wb→West），
/// 以及下匝道的左轉（W.OffRamp→East、E.OffRamp→West，匯入中正一路往連接段的方向）。
pub fn leads_to_link(junction: Junction, arm: Arm, dest: Dest) -> bool {
    (arm == junction.link_feeding_arm() || arm == Arm::OffRamp) && dest == junction.link_dest()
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

/// 路線類別：依「進入點＋第一個路口的去向」分 14 種，實驗依它分組平均等待。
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
    /// 下匝道直左車道的左轉（往連接段方向匯入中正一路）。2026-12 依交通局圖面新增，編號接在後面。
    #[n(12)]
    WOffRampLeft,
    #[n(13)]
    EOffRampLeft,
}

impl RouteClass {
    pub const ALL: [RouteClass; 14] = [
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
        RouteClass::WOffRampLeft,
        RouteClass::EOffRampLeft,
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
            RouteClass::WOffRampLeft => "w_off_ramp_left",
            RouteClass::EOffRampLeft => "e_off_ramp_left",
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
            RouteClass::WOffRampLeft => "西側下匝道左轉中正一路（往連接段）",
            RouteClass::EOffRampLeft => "東側下匝道左轉中正一路（往連接段）",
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
        Arm::OffRamp => match (w, dest) {
            (true, d) if d == junction.right_out() => RouteClass::WOffRampRight,
            (true, d) if d == junction.link_dest() => RouteClass::WOffRampLeft,
            (true, _) => RouteClass::WOffRampStraight,
            (false, d) if d == junction.right_out() => RouteClass::EOffRampRight,
            (false, d) if d == junction.link_dest() => RouteClass::EOffRampLeft,
            (false, _) => RouteClass::EOffRampStraight,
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
    /// 有任何動線放行的來向（舊欄位，保留給舊呼叫端）。
    pub arms: Vec<Arm>,
    /// 這個時相放行的動線。
    #[serde(default)]
    pub moves: Vec<MoveView>,
    /// 主要動線：智慧配時的需求與綠燈長度只看它；`moves` 裡其餘的是搭便車的重疊動線。
    #[serde(default)]
    pub primary: Vec<MoveView>,
}

/// 一條動線（來向 × 去向），給 API 與儀表板讀。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoveView {
    pub arm: Arm,
    pub dest: Dest,
}

impl MoveView {
    pub fn list(set: MoveSet) -> Vec<MoveView> {
        set.moves()
            .into_iter()
            .map(|(arm, dest)| MoveView { arm, dest })
            .collect()
    }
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
    /// 這個方向的車道數。
    pub lanes: u32,
    /// 這個方向的容量（台）＝車道數 × 每車道儲車量。
    pub capacity: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LinkParams {
    /// 行駛時間（秒）。
    pub travel_s: u32,
    /// 每車道儲車量（台）。預設由長度 ÷ 每台占用長度算出（見 [`LINK_STORAGE_PER_LANE`]）。
    pub storage_per_lane: u32,
    /// 連接段長度（公分），假設值。
    pub length_cm: u32,
    /// 每台車含間距占用的長度（公分），假設值。
    pub vehicle_pitch_cm: u32,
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
                        moves: MoveView::list(p.moves),
                        primary: MoveView::list(p.primary),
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
                lanes: l.lanes(),
                capacity: l.capacity(link_storage_per_lane),
            })
            .collect();
        Self {
            junctions,
            layouts,
            links,
            link: LinkParams {
                travel_s: link_travel_s,
                storage_per_lane: link_storage_per_lane,
                length_cm: LINK_LENGTH_CM,
                vehicle_pitch_cm: VEHICLE_PITCH_CM,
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
        // 照交通局圖面：W.Eb 3 直 2 右（左轉禁止）、E.Wb 3 直＋最外側 1（左右轉禁止）、
        // 平面側車道 2 直 1 直右 1 右、下匝道 1 直左 1 直右 1 右
        assert_eq!(counts(Junction::W, Arm::Eb), 5);
        assert_eq!(counts(Junction::W, Arm::Wb), 3);
        assert_eq!(counts(Junction::W, Arm::Frontage), 4);
        assert_eq!(counts(Junction::W, Arm::OffRamp), 3);
        assert_eq!(counts(Junction::E, Arm::Eb), 3);
        assert_eq!(counts(Junction::E, Arm::Wb), 4);
        assert_eq!(counts(Junction::E, Arm::Frontage), 4);
        assert_eq!(counts(Junction::E, Arm::OffRamp), 3);

        // W.Eb：前三條只能往東，最右兩條右轉專用往南（禁止左轉）
        assert_eq!(lanes_for(Junction::W, Arm::Eb, Dest::East), vec![0, 1, 2]);
        assert_eq!(lanes_for(Junction::W, Arm::Eb, Dest::Surface), vec![3, 4]);
        // E.Wb：4 條全是直行，沒有任何轉向車道
        assert_eq!(
            lanes_for(Junction::E, Arm::Wb, Dest::West),
            vec![0, 1, 2, 3]
        );
        assert!(lanes_for(Junction::E, Arm::Wb, Dest::Surface).is_empty());
        // 下匝道 L0 是直左：左轉進連接段方向的中正一路
        assert_eq!(lanes_for(Junction::W, Arm::OffRamp, Dest::East), vec![0]);
        assert_eq!(lanes_for(Junction::E, Arm::OffRamp, Dest::West), vec![0]);
        // W 下匝道 L1 與平面側車道 L0 相鄰（交織處）：下匝道右轉車道在最右
        assert_eq!(lanes_for(Junction::W, Arm::OffRamp, Dest::West), vec![1, 2]);
        assert_eq!(
            lanes_for(Junction::W, Arm::Frontage, Dest::OnRamp),
            vec![0, 1]
        );
        assert_eq!(
            lanes_for(Junction::W, Arm::Frontage, Dest::West),
            vec![2, 3]
        );
        assert_eq!(lanes_for(Junction::E, Arm::Eb, Dest::Surface), vec![0]);
        assert_eq!(lanes_for(Junction::E, Arm::OffRamp, Dest::East), vec![1, 2]);
    }

    #[test]
    fn 每個來向會抽到的去向都有車道可走() {
        // 進入點會抽到的去向（見 sim 的路線抽樣）
        let drawn = |j: Junction, arm: Arm| -> Vec<Dest> {
            match arm {
                // E.Wb 禁止左右轉：只抽得到直行
                Arm::Wb if j == Junction::E => vec![j.link_dest()],
                Arm::Eb | Arm::Wb => vec![j.link_dest(), Dest::Surface],
                Arm::Frontage => vec![Dest::OnRamp, j.right_out(), Dest::Surface],
                Arm::OffRamp => vec![j.right_out(), j.link_dest(), Dest::Surface],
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

    fn keys(j: Junction, layout: Layout) -> Vec<&'static str> {
        phases(j, layout).iter().map(|p| p.key).collect()
    }

    #[test]
    fn 時相表依配置與路口產生_鍵值穩定() {
        for j in Junction::ALL {
            assert_eq!(
                keys(j, Layout::Before),
                ["frontage", "off_ramp", "main", "left"]
            );
            assert_eq!(
                keys(j, Layout::After),
                ["main", "left", "frontage", "off_ramp"]
            );
        }
        assert_eq!(phases(Junction::W, Layout::Before).len(), 4);
        assert_eq!(phases(Junction::E, Layout::After).len(), 4);
    }

    #[test]
    fn 時相的動線_w_與_e_互為鏡像() {
        let w = Junction::W;
        let ps = phases(w, Layout::After);
        // main：Eb 全部（往東、右轉往南）＋Wb 直行往西
        let main = ps[0].moves;
        assert_eq!(
            main.moves(),
            vec![
                (Arm::Eb, Dest::East),
                (Arm::Eb, Dest::Surface),
                (Arm::Wb, Dest::West)
            ]
        );
        assert_eq!(ps[0].primary, main);
        // left：Wb 左轉為主，搭便車的是下匝道與平面側車道往西的右轉
        assert_eq!(ps[1].primary, MoveSet::of(Arm::Wb, Dest::Surface));
        assert_eq!(
            ps[1].moves,
            MoveSet::of(Arm::Wb, Dest::Surface)
                .union(MoveSet::of(Arm::Frontage, Dest::West))
                .union(MoveSet::of(Arm::OffRamp, Dest::West))
        );
        assert_eq!(
            ps[1].arms,
            ArmSet::from_arms(&[Arm::Wb, Arm::Frontage, Arm::OffRamp])
        );
        assert_eq!(ps[2].moves, MoveSet::from_arm(w, Arm::Frontage));
        assert_eq!(ps[3].moves, MoveSet::from_arm(w, Arm::OffRamp));
        // 現況：四段輪流放。left 只有左轉；平面側車道與下匝道各自一個時相
        let before = phases(w, Layout::Before);
        assert_eq!(before[0].moves, MoveSet::from_arm(w, Arm::Frontage));
        assert_eq!(before[1].moves, MoveSet::from_arm(w, Arm::OffRamp));
        assert_eq!(before[3].moves, MoveSet::of(Arm::Wb, Dest::Surface));
        assert_eq!(before[2].key, "main");
        // E 是鏡像：被供車的是 Eb、外部主線是 Wb、右轉往東
        let e = phases(Junction::E, Layout::After);
        assert_eq!(
            e[0].moves.moves(),
            vec![(Arm::Eb, Dest::East), (Arm::Wb, Dest::West)]
        );
        assert_eq!(e[1].primary, MoveSet::of(Arm::Eb, Dest::Surface));
        assert!(e[1].moves.contains(Arm::Frontage, Dest::East));
        assert!(e[1].moves.contains(Arm::OffRamp, Dest::East));
    }

    #[test]
    fn 每條動線至少在一個時相放行_且只在一個時相是主要動線() {
        for j in Junction::ALL {
            for layout in Layout::ALL {
                let ps = phases(j, layout);
                for arm in Arm::ALL {
                    for (a, d) in MoveSet::from_arm(j, arm).moves() {
                        let primary = ps.iter().filter(|p| p.primary.contains(a, d)).count();
                        assert_eq!(primary, 1, "{j:?} {layout:?} {a:?}->{d:?}");
                        assert!(ps.iter().any(|p| p.moves.contains(a, d)));
                    }
                }
                for p in ps {
                    assert!(p.moves.intersect(p.primary) == p.primary, "{}", p.key);
                    assert!(!p.primary.is_empty());
                    assert_eq!(p.arms, p.moves.arms());
                    // 時相裡的動線都真的存在於車道表
                    for (a, d) in p.moves.moves() {
                        assert!(!lanes_for(j, a, d).is_empty(), "{j:?} {a:?}->{d:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn 時相裡的動線兩兩不衝突() {
        // 現況也分開放（平面側車道、下匝道各一個時相），沒有例外
        for j in Junction::ALL {
            for layout in Layout::ALL {
                for p in phases(j, layout) {
                    assert_eq!(
                        first_conflict(j, p.moves),
                        None,
                        "{j:?} {layout:?} {}",
                        p.key
                    );
                }
            }
        }
    }

    #[test]
    fn 衝突表的幾個關鍵判斷() {
        let w = Junction::W;
        let left = (Arm::Wb, Dest::Surface);
        let eb_through = (Arm::Eb, Dest::East);
        let wb_through = (Arm::Wb, Dest::West);
        // 左轉與對向直行交叉；與同向直行不衝突（同來向）
        assert!(moves_conflict(w, left, eb_through));
        assert!(!moves_conflict(w, left, wb_through));
        // 左轉與外部主線右轉匯入同一個出口
        assert!(moves_conflict(w, left, (Arm::Eb, Dest::Surface)));
        // 側向右轉與被供車主線直行匯入同一個出口，所以不能放在 main
        assert!(moves_conflict(w, (Arm::OffRamp, Dest::West), wb_through));
        assert!(moves_conflict(w, (Arm::Frontage, Dest::West), wb_through));
        // 側向右轉與左轉、與外部主線都不衝突
        for r in [(Arm::OffRamp, Dest::West), (Arm::Frontage, Dest::West)] {
            assert!(!moves_conflict(w, r, left));
            assert!(!moves_conflict(w, r, eb_through));
            assert!(!moves_conflict(w, r, (Arm::Eb, Dest::Surface)));
        }
        // 側向直行穿越主線
        assert!(moves_conflict(w, (Arm::Frontage, Dest::OnRamp), eb_through));
        assert!(moves_conflict(w, (Arm::OffRamp, Dest::Surface), wb_through));
        // 交織：下匝道右轉 × 平面側車道直行上國道
        assert!(moves_conflict(
            w,
            (Arm::OffRamp, Dest::West),
            (Arm::Frontage, Dest::OnRamp)
        ));
        // 兩條側向右轉各有右轉車道，不算衝突
        assert!(!moves_conflict(
            w,
            (Arm::OffRamp, Dest::West),
            (Arm::Frontage, Dest::West)
        ));
        // 對稱
        assert_eq!(
            moves_conflict(w, eb_through, left),
            moves_conflict(w, left, eb_through)
        );
        // E 鏡像
        assert!(moves_conflict(
            Junction::E,
            (Arm::Eb, Dest::Surface),
            (Arm::Wb, Dest::West)
        ));
        assert!(!moves_conflict(
            Junction::E,
            (Arm::OffRamp, Dest::East),
            (Arm::Eb, Dest::Surface)
        ));
    }

    #[test]
    fn 放行動線與來向遮罩() {
        let g = SignalState::Green {
            phase: 1,
            remaining: 10,
        };
        let left_moves = phases(Junction::W, Layout::After)[1].moves;
        assert_eq!(release_moves(Junction::W, Layout::After, &g), left_moves);
        assert_eq!(
            release_mask(Junction::W, Layout::After, &g),
            ArmSet::from_arms(&[Arm::Wb, Arm::Frontage, Arm::OffRamp])
        );
        // 現況 phase 0＝平面側車道、1＝下匝道：各自單獨放行
        for (phase, arm) in [(0, Arm::Frontage), (1, Arm::OffRamp)] {
            let st = SignalState::Green {
                phase,
                remaining: 10,
            };
            assert_eq!(
                release_mask(Junction::W, Layout::Before, &st),
                ArmSet::of(arm)
            );
        }
        let a = SignalState::Ambulance {
            phase: 0,
            remaining: 10,
        };
        assert_eq!(
            release_moves(Junction::E, Layout::After, &a),
            phases(Junction::E, Layout::After)[0].moves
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
            assert!(release_moves(Junction::W, Layout::Before, &s).is_empty());
            assert!(release_mask(Junction::W, Layout::Before, &s).is_empty());
        }
    }

    #[test]
    fn 動線所在的時相() {
        let w = Junction::W;
        // 被供車來向跨兩個時相：左轉在 left、直行在 main
        assert_eq!(phase_of_move(w, Layout::After, Arm::Wb, Dest::Surface), 1);
        assert_eq!(phase_of_move(w, Layout::After, Arm::Wb, Dest::West), 0);
        assert_eq!(phase_of_move(w, Layout::After, Arm::Eb, Dest::East), 0);
        // 右轉在 left 搭便車，但以自己的時相為主
        assert_eq!(phase_of_move(w, Layout::After, Arm::OffRamp, Dest::West), 3);
        assert_eq!(
            phase_of_move(w, Layout::After, Arm::Frontage, Dest::West),
            2
        );
        assert_eq!(
            phase_of_move(w, Layout::Before, Arm::OffRamp, Dest::Surface),
            1
        );
        assert_eq!(
            phase_of_move(Junction::E, Layout::After, Arm::Eb, Dest::Surface),
            1
        );
        // 來向層級的舊介面：看主要時相
        assert_eq!(phase_of_arm(w, Layout::After, Arm::Wb), 0);
        assert_eq!(phase_of_arm(w, Layout::After, Arm::Frontage), 2);
        assert_eq!(phase_of_arm(w, Layout::After, Arm::OffRamp), 3);
        assert_eq!(phase_of_arm(w, Layout::Before, Arm::Frontage), 0);
        assert_eq!(phase_of_arm(w, Layout::Before, Arm::OffRamp), 1);
        assert_eq!(phase_of_arm(w, Layout::Before, Arm::Wb), 2);
    }

    fn head_of(hs: &[HeadDef], arm: Arm, kind: HeadKind) -> &HeadDef {
        hs.iter()
            .find(|h| h.arm == arm && h.kind == kind)
            .unwrap_or_else(|| panic!("找不到 {arm:?} {kind:?} 燈頭"))
    }

    #[test]
    fn 燈頭依放行時相分組() {
        for j in Junction::ALL {
            for layout in Layout::ALL {
                let hs = heads(j, layout);
                for arm in Arm::ALL {
                    // 一個來向的燈頭動線不重疊，聯集就是該來向全部動線
                    let mine: Vec<&HeadDef> = hs.iter().filter(|h| h.arm == arm).collect();
                    let union = mine
                        .iter()
                        .fold(MoveSet::EMPTY, |acc, h| acc.union(h.moves));
                    assert_eq!(union, MoveSet::from_arm(j, arm));
                    for (i, a) in mine.iter().enumerate() {
                        assert!(!a.lanes.is_empty());
                        for b in &mine[i + 1..] {
                            assert!(!a.moves.overlaps(b.moves));
                        }
                    }
                }
            }
        }
        let after = heads(Junction::W, Layout::After);
        // 下匝道：圓形（直行平面道路）＋右轉箭頭（往西）
        let off: Vec<_> = after.iter().filter(|h| h.arm == Arm::OffRamp).collect();
        assert_eq!(off.len(), 2);
        // 圓形燈頭管直行平面道路與直左車道的左轉（同一個時相放行）
        assert_eq!(
            head_of(&after, Arm::OffRamp, HeadKind::Round).moves,
            MoveSet::of(Arm::OffRamp, Dest::Surface).union(MoveSet::of(Arm::OffRamp, Dest::East))
        );
        assert_eq!(
            head_of(&after, Arm::OffRamp, HeadKind::RightArrow).moves,
            MoveSet::of(Arm::OffRamp, Dest::West)
        );
        assert_eq!(
            head_of(&after, Arm::OffRamp, HeadKind::RightArrow).lanes,
            vec![1, 2]
        );
        // 平面側車道同理；Wb 是圓形（直行）＋左轉箭頭；Eb 全部同時相＝單一圓形
        assert_eq!(after.iter().filter(|h| h.arm == Arm::Frontage).count(), 2);
        assert_eq!(head_of(&after, Arm::Wb, HeadKind::LeftArrow).lanes, vec![0]);
        assert_eq!(head_of(&after, Arm::Wb, HeadKind::Round).lanes, vec![1, 2]);
        assert_eq!(after.iter().filter(|h| h.arm == Arm::Eb).count(), 1);
        // 現況：只有 Wb 有兩個燈頭
        let before = heads(Junction::W, Layout::Before);
        assert_eq!(before.len(), 5);
        assert_eq!(before.iter().filter(|h| h.arm == Arm::Wb).count(), 2);
        // E 鏡像：被供車的是 Eb
        let e = heads(Junction::E, Layout::After);
        assert_eq!(
            head_of(&e, Arm::Eb, HeadKind::LeftArrow).moves,
            MoveSet::of(Arm::Eb, Dest::Surface)
        );
        assert_eq!(
            head_of(&e, Arm::Wb, HeadKind::Round).moves.arms(),
            ArmSet::of(Arm::Wb)
        );
    }

    #[test]
    fn 燈頭顏色隨時相變化() {
        let j = Junction::W;
        let layout = Layout::After;
        let hs = heads(j, layout);
        let round = head_of(&hs, Arm::OffRamp, HeadKind::Round);
        let arrow = head_of(&hs, Arm::OffRamp, HeadKind::RightArrow);
        let left = head_of(&hs, Arm::Wb, HeadKind::LeftArrow);
        let wb = head_of(&hs, Arm::Wb, HeadKind::Round);
        let aspect = |h: &HeadDef, s: SignalState| head_aspect(j, layout, h, &s);
        // left 時相：下匝道圓形紅、右轉箭頭綠、Wb 左轉綠、Wb 直行紅
        let g = SignalState::green(1, 10);
        assert_eq!(aspect(round, g), HeadAspect::Red);
        assert_eq!(aspect(arrow, g), HeadAspect::Green);
        assert_eq!(aspect(left, g), HeadAspect::Green);
        assert_eq!(aspect(wb, g), HeadAspect::Red);
        // left 時相的黃燈：只有放行的燈頭黃
        let y = SignalState::yellow(1, 3);
        assert_eq!(aspect(arrow, y), HeadAspect::Yellow);
        assert_eq!(aspect(round, y), HeadAspect::Red);
        // off_ramp 時相：兩個都綠
        let g3 = SignalState::green(3, 10);
        assert_eq!(aspect(round, g3), HeadAspect::Green);
        assert_eq!(aspect(arrow, g3), HeadAspect::Green);
        assert_eq!(aspect(wb, g3), HeadAspect::Red);
        // 救護車優先＝綠；全紅、行人＝紅
        let amb = SignalState::Ambulance {
            phase: 0,
            remaining: 5,
        };
        assert_eq!(aspect(wb, amb), HeadAspect::Green);
        assert_eq!(aspect(arrow, amb), HeadAspect::Red);
        for s in [
            SignalState::AllRed { remaining: 1 },
            SignalState::Pedestrian { remaining: 5 },
        ] {
            for h in &hs {
                assert_eq!(head_aspect(j, layout, h, &s), HeadAspect::Red);
            }
        }
        // 任何時刻，綠或黃的燈頭動線聯集就是放行（或正要結束）時相的動線
        for phase in 0..4u8 {
            let g = SignalState::green(phase, 5);
            let lit = hs
                .iter()
                .filter(|h| head_aspect(j, layout, h, &g) == HeadAspect::Green)
                .fold(MoveSet::EMPTY, |acc, h| acc.union(h.moves));
            assert_eq!(lit, release_moves(j, layout, &g));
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
    fn 路線類別十四種_由進入點與去向決定() {
        assert_eq!(RouteClass::ALL.len(), 14);
        // 每種類別都能由某個進入點與去向得到，且代號與 serde 一致
        let mut seen = std::collections::BTreeSet::new();
        for (j, a) in ENTRY_POINTS {
            for d in Dest::ALL {
                if let Some(c) = route_class(j, a, d) {
                    seen.insert(c);
                }
            }
        }
        assert_eq!(seen.len(), 14);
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
            route_class(Junction::W, Arm::OffRamp, Dest::East),
            Some(RouteClass::WOffRampLeft)
        );
        assert_eq!(
            route_class(Junction::E, Arm::OffRamp, Dest::West),
            Some(RouteClass::EOffRampLeft)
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
        // MoveSet：bit ＝ 來向編號 × 4 ＋ 去向編號，JSON 與 CBOR 都是一個整數
        let moves =
            MoveSet::of(Arm::Wb, Dest::Surface).union(MoveSet::of(Arm::OffRamp, Dest::West));
        assert_eq!(moves.0, (1 << 6) | (1 << 12));
        assert_eq!(serde_json::to_string(&moves).unwrap(), "4160");
        let mut buf = Vec::new();
        minicbor::encode(moves, &mut buf).unwrap();
        assert_eq!(buf, [0x19, 0x10, 0x40], "MoveSet 在 CBOR 裡就是一個整數");
        assert_eq!(minicbor::decode::<MoveSet>(&buf).unwrap(), moves);
        assert_eq!(moves.arms(), ArmSet::from_arms(&[Arm::Wb, Arm::OffRamp]));
        assert!(moves.contains(Arm::Wb, Dest::Surface) && !moves.contains(Arm::Wb, Dest::West));
        let mut buf = Vec::new();
        minicbor::encode(RouteClass::EFrontageRight, &mut buf).unwrap();
        assert_eq!(
            minicbor::decode::<RouteClass>(&buf).unwrap(),
            RouteClass::EFrontageRight
        );
    }

    #[test]
    fn 連接段車道數與進連接段的車道配置一致() {
        // 東行連接段由 W.Eb 通往東的車道供車，西行由 E.Wb 通往西的車道供車（下匝道的左轉併入另算，不改車道數）
        let feeding = |j: Junction, arm: Arm| {
            lane_dests(j, arm)
                .iter()
                .filter(|d| d.contains(&j.link_dest()))
                .count() as u32
        };
        assert_eq!(feeding(Junction::W, Arm::Eb), Link::Eastbound.lanes());
        assert_eq!(feeding(Junction::E, Arm::Wb), Link::Westbound.lanes());
    }

    #[test]
    fn 幾何快照由資料表建出() {
        let g = GeometryView::build(8, 18);
        assert_eq!(g.junctions.len(), 2);
        let w = &g.junctions[0];
        assert_eq!(w.junction, Junction::W);
        assert_eq!(w.arms[Arm::Eb.index()].lanes.len(), 5);
        assert!(w.arms[Arm::Eb.index()].entry);
        assert!(!w.arms[Arm::Wb.index()].entry);
        assert_eq!(g.layouts[0].phases.len(), 4);
        assert_eq!(g.layouts[0].phases[0].key, "frontage");
        assert_eq!(g.layouts[1].phases.len(), 4);
        assert_eq!(g.layouts[1].phases[2].key, "frontage");
        let left = &g.layouts[1].phases[1];
        assert_eq!(left.key, "left");
        assert_eq!(left.moves.len(), 3);
        assert_eq!(
            left.primary,
            vec![MoveView {
                arm: Arm::Wb,
                dest: Dest::Surface
            }]
        );
        // 連接段容量：每車道 120 m ÷ 6.5 m ＝ 18 台（假設值），東行 3 條 54 台、西行 4 條 72 台
        assert_eq!(LINK_STORAGE_PER_LANE, 18);
        assert_eq!(g.links[Link::Eastbound.index()].capacity, 54);
        assert_eq!(g.links[Link::Westbound.index()].capacity, 72);
        assert_eq!(g.route_classes.len(), 14);
        let json = serde_json::to_string(&g).unwrap();
        assert!(json.contains("平面側車道"));
        assert_eq!(serde_json::from_str::<GeometryView>(&json).unwrap(), g);
    }
}
