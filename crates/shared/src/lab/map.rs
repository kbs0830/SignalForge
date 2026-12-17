//! 通用路網描述（可 JSON 序列化）、模板與自訂生成。
//!
//! 座標：x 向東、y 向北，單位公尺。`angle_deg` 是「從路口中心往該來向外側」的方位角
//! （0＝東、90＝北，逆時針）。車道編號 0＝行車方向最左邊，與 `geo.rs` 一致。
//! 駕駛靠右行駛（台灣）。

use serde::{Deserialize, Serialize};
use std::fmt;

use super::params::LANE_W;

/// 中正路模板各外部來向的長度（公尺），同一模板長度一致。
const CZ_LEN: f64 = 120.0;

/// 輸入驗證或地圖不合法的錯誤，訊息直接給人看。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabError(pub String);

impl fmt::Display for LabError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LabError {}

fn err<T>(msg: impl Into<String>) -> Result<T, LabError> {
    Err(LabError(msg.into()))
}

/// 轉向類別。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Turn {
    Left,
    Through,
    Right,
}

impl Turn {
    pub const fn index(self) -> usize {
        self as usize
    }

    pub const fn label(self) -> &'static str {
        match self {
            Turn::Left => "左轉",
            Turn::Through => "直行",
            Turn::Right => "右轉",
        }
    }
}

fn norm_deg(mut d: f64) -> f64 {
    while d > 180.0 {
        d -= 360.0;
    }
    while d <= -180.0 {
        d += 360.0;
    }
    d
}

/// 由進入來向與駛離來向的方位角判斷轉向（偏離直行超過 35 度算轉彎）。
pub fn classify_turn(angle_in_deg: f64, angle_out_deg: f64) -> Turn {
    let tau = norm_deg(angle_out_deg - angle_in_deg - 180.0);
    if tau > 35.0 {
        Turn::Left
    } else if tau < -35.0 {
        Turn::Right
    } else {
        Turn::Through
    }
}

/// 左轉處理方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeftMode {
    /// 左轉與直行共用車道。
    #[default]
    Shared,
    /// 左轉專用道。
    Dedicated,
    /// 偏心式左轉專用道（左轉車停位往對向偏移，不被對向左轉車擋住視線）。
    Offset,
}

/// 左轉號誌相位方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeftPhasing {
    /// 許可式：與對向直行同時綠燈，自己找空檔。
    #[default]
    Permissive,
    /// 保護式：左轉專用時相。
    Protected,
    /// 保護＋許可：先有保護左轉，之後直行綠燈時仍可找空檔左轉。
    ProtectedPermissive,
}

impl LeftPhasing {
    pub const fn label(self) -> &'static str {
        match self {
            LeftPhasing::Permissive => "許可式",
            LeftPhasing::Protected => "保護式",
            LeftPhasing::ProtectedPermissive => "保護＋許可",
        }
    }
}

/// 號誌配時方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Timing {
    #[default]
    Fixed,
    /// 感應式（智慧配時）。
    Actuated,
}

/// 號誌設定。`None` 的欄位由系統依地圖與車流自動算（Webster、ITE）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SignalCfg {
    pub timing: Timing,
    pub left: LeftPhasing,
    /// 固定配時的週期（秒）；`None` 用 Webster 公式。
    pub cycle_s: Option<f64>,
    /// 黃燈秒數；`None` 用 ITE 公式。
    pub yellow_s: Option<f64>,
    /// 全紅秒數；`None` 依路口大小計算。
    pub all_red_s: Option<f64>,
    /// 感應式：最小綠、最大綠、車間距斷流（gap-out）秒數。
    pub min_green_s: f64,
    pub max_green_s: f64,
    pub gap_s: f64,
    /// 自訂時相：每個時相放行哪些來向（該來向全部動線）。`None` 自動產生。
    pub phases: Option<Vec<Vec<usize>>>,
    /// 行人專用時相（スクランブル）秒數：每個週期尾端加一個所有車輛紅燈的時相。只有時間成本，不模擬行人。
    pub pedestrian_s: Option<f64>,
    /// 感應式：每個時相各自的最大綠燈＝「當下流量用 Webster 法算出的該時相綠燈」× 這個倍數，下限是最小綠加空檔；
    /// `None`＝所有時相共用 `max_green_s`。流量改變（重建模擬）時跟著重算，和固定配時用同一個基準。
    #[serde(default)]
    pub max_green_factor: Option<f64>,
    /// 飢餓救濟（2026-12-17）：停著排在別人後面的車不算來車、等超過 `STARVE_S` 的排頭車優先、超過 `SIGNAL_STUCK_S` 的互等放行一輛。
    /// 預設開；比較頁的舊模板（§10.5 的鎖定數字）關掉，維持改前的行為。
    #[serde(default = "relief_default")]
    pub relief: bool,
}

fn relief_default() -> bool {
    true
}

impl Default for SignalCfg {
    fn default() -> Self {
        Self {
            timing: Timing::Fixed,
            // 預設保護式左轉（2026-12-17 起）：左轉車有自己的綠燈，不必在對向車流裡找空檔。
            // 沒有左轉專用道的進口，保護式的做法是各進口輪流放行（見 control.rs）。
            // 要比「許可式」的題目與模板（左轉時相比較、偏心式左轉道）自己明寫 `Permissive`。
            left: LeftPhasing::Protected,
            cycle_s: None,
            yellow_s: None,
            all_red_s: None,
            min_green_s: 8.0,
            max_green_s: 45.0,
            gap_s: 3.0,
            phases: None,
            pedestrian_s: None,
            max_green_factor: None,
            relief: true,
        }
    }
}

/// 車種。汽車之外的兩種「輕型車」在車道旁的次車道並行，不被汽車車隊擋住（見 LAB-MODEL.md §9）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VehicleKind {
    #[default]
    Car,
    Motorcycle,
    Bicycle,
}

impl VehicleKind {
    pub const fn label(self) -> &'static str {
        match self {
            VehicleKind::Car => "汽車",
            VehicleKind::Motorcycle => "機車",
            VehicleKind::Bicycle => "自行車",
        }
    }
}

/// 路口的標誌標線與設施（只對號誌路口有效）。
///
/// 靠左行駛（`LabMap::drive_left`）時，模型內的「左轉」就是日本的右轉：
/// `two_stage_left` 在日本對應原付的二段階右折，結果與台灣鏡像相同。
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Facility {
    /// 機車二段式左轉：機車先直行到前方的待轉區，等橫向綠燈再直行。
    pub two_stage_left: bool,
    /// 汽車停止線後退的距離（公尺）。機車停等區（台灣）或自行車前置停止線（荷蘭）：
    /// 機車與自行車停在原本的停止線位置，汽車停在其後方這麼遠。0＝沒有。
    pub advance_stop_m: f64,
    /// 自行車專用道：自行車走獨立的直行動線，與右轉車、對向左轉車有明確的衝突點。
    pub bike_lane: bool,
    /// 轉角護島：右轉車看得到直行自行車（沒有右轉死角）。
    pub protected_corner: bool,
    /// 合流規則照《道路交通安全規則》第 102 條第 1 項第 8 款：對向的左轉車與右轉車要進入同一車道時，
    /// 右轉車讓左轉車先行；進入兩條以上車道時，右轉進外側、左轉進內側（模型本來就這樣分配出口車道，不會互讓）。
    /// 「讓」只對已經駛入路口、或正在動的左轉車；還停在停止線等對向空檔的左轉車不算，免得右轉車被它卡住。
    /// 預設 `false`（先到先走，既有題目都是這樣）；八車道題目（`MapSpec::wide_arterial`）打開它。
    pub merge_rule_tw102: bool,
    /// 路邊臨停（避車灣題目）：某個進口的路段中途，一部分車會停下來一段時間再走。`None`＝沒有。
    pub curb_stop: Option<CurbStop>,
    /// 對稱路面：對向有左轉專用道時，中央的槽化區沿整個進口段保留（出口車道不往中心線收回），
    /// 路面左右對稱、直行車道在路口兩側正對。預設 `false`（既有題目的畫面與路徑維持原樣）。
    pub aligned_median: bool,
}

/// 路邊臨停：計程車、公車、送貨車在進口路段中途停一下。頻率與停留秒數是本專題的假設（見 LAB-MODEL.md §15）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CurbStop {
    /// 臨停發生在哪個來向的進口。
    pub arm: usize,
    /// 臨停位置離停止線的距離（公尺，車頭停的位置）。
    pub from_line_m: f64,
    /// 每小時臨停的次數（與車流量無關）。
    pub per_hour: f64,
    /// 每次停留秒數。
    pub dwell_s: f64,
    /// `true`＝停進避車灣（不占車道，停好後要等空檔匯回）；`false`＝直接停在外側車道上。
    pub bay: bool,
    /// 避車灣的停車格數（本專題假設值）。只在 `bay` 為 `true` 時有用；後到的車停在最後面那台車的後面，滿了就不停、照常往前開。
    #[serde(default = "default_bay_slots")]
    pub bay_slots: u32,
}

fn default_bay_slots() -> u32 {
    1
}

/// 路口管制方式。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Control {
    Signal(SignalCfg),
    /// 全向停車再開：每台都要停，先到先走。
    AllWayStop,
    /// 兩向停車：次要道路（`minor`）停車再開，找主要道路空檔。
    TwoWayStop,
    /// 兩向讓路：次要道路不必完全停下，但要讓主要道路。
    TwoWayYield,
    /// 無管制（沒有停止線、標誌、號誌）：先到先走，不強制停車，不讓行；衝突會被計數。
    Uncontrolled,
    /// 圓環：進入前讓環內車。`radius_m` 是環道外緣半徑。
    Roundabout {
        radius_m: f64,
        ring_lanes: u8,
        /// 渦輪式（turbo）：進口車道決定環道車道，環道內不換車道（簡化版，見 LAB-MODEL.md）。
        #[serde(default)]
        turbo: bool,
    },
}

/// 一條進口車道，`to` 是允許駛往的出口來向（同一路口的來向索引）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lane {
    pub to: Vec<usize>,
}

/// 路口的一個來向（進口與出口合稱一個 arm）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Arm {
    pub label: String,
    pub angle_deg: f64,
    /// 進口車道，索引 0＝最左。空表示這個來向沒有進口（只有出口）。
    pub in_lanes: Vec<Lane>,
    /// 出口車道數，0 表示沒有出口。
    pub out_lanes: u8,
    /// 外部來向的進口／出口段長度（公尺）；有 link 的來向以兩路口間的幾何距離為準。
    pub length_m: f64,
    pub speed_kmh: f64,
    pub left_mode: LeftMode,
    /// 次要道路（兩向停車／讓路用）。
    pub minor: bool,
    /// 來向中心線（分向線）相對路口中心的橫向偏移（公尺）。0＝中心線通過路口中心；
    /// 正值往「進口車道那一側」（駕駛進入時的右手邊）移。兩條同方向的平行來向（例如中正路的平面側車道與下匝道）用它錯開。
    #[serde(default)]
    pub lateral_m: f64,
}

/// 一個路口（或圓環）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub label: String,
    pub x: f64,
    pub y: f64,
    pub control: Control,
    pub arms: Vec<Arm>,
    /// 標誌標線與設施。
    #[serde(default)]
    pub facility: Facility,
}

/// 兩個路口之間的連接段：A 的出口接 B 的進口，B 的出口接 A 的進口。
/// 兩個 arm 的進口車道數與出口車道數必須互相相等。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkSpec {
    pub a_node: usize,
    pub a_arm: usize,
    pub b_node: usize,
    pub b_arm: usize,
}

/// 路網。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LabMap {
    pub name: String,
    /// 靠左行駛（日本）。模型在靠右的座標系裡計算，輸出座標左右鏡像；見 LAB-MODEL.md。
    #[serde(default)]
    pub drive_left: bool,
    pub nodes: Vec<Node>,
    pub links: Vec<LinkSpec>,
}

impl Node {
    /// 路口半徑（停止線到中心的距離）。圓環用環道外緣半徑加 1 公尺。
    pub fn radius(&self) -> f64 {
        if let Control::Roundabout { radius_m, .. } = self.control {
            return radius_m + 1.0;
        }
        let widest = self
            .arms
            .iter()
            .map(|a| a.in_lanes.len() + usize::from(a.out_lanes))
            .max()
            .unwrap_or(2);
        (widest as f64 * LANE_W / 2.0 + 2.0).clamp(8.0, 40.0)
    }
}

impl LabMap {
    /// 所有號誌路口改成智慧（感應）號誌（2026-12-17，使用者要求實驗室每個題目的號誌都是智慧號誌）：
    /// 最小綠、空檔延長、每個時相的最大綠燈＝當下流量 Webster 綠燈 ×1.5、沒有呼叫的時相跳過；
    /// 有左轉專用時相時左轉也跟著感應（智慧左轉）。參數沿用「智慧號誌」題目的感應式，不逐題調。
    pub fn smart_signals(&mut self) {
        for n in &mut self.nodes {
            if let Control::Signal(c) = &mut n.control {
                c.timing = Timing::Actuated;
                c.max_green_factor = Some(super::timing::MAX_GREEN_FACTOR);
            }
        }
    }

    /// 某來向若有連接段，回傳對面的 (node, arm)。
    pub fn link_of(&self, node: usize, arm: usize) -> Option<(usize, usize)> {
        self.links.iter().find_map(|l| {
            if l.a_node == node && l.a_arm == arm {
                Some((l.b_node, l.b_arm))
            } else if l.b_node == node && l.b_arm == arm {
                Some((l.a_node, l.a_arm))
            } else {
                None
            }
        })
    }

    /// 檢查地圖是否合法，錯誤訊息直接給人看。
    pub fn validate(&self) -> Result<(), LabError> {
        if self.nodes.is_empty() {
            return err("地圖至少要有一個路口");
        }
        for (ni, n) in self.nodes.iter().enumerate() {
            if n.arms.len() < 3 {
                return err(format!("路口「{}」至少要有 3 個來向", n.label));
            }
            for (ai, a) in n.arms.iter().enumerate() {
                let tag = format!("路口「{}」來向「{}」", n.label, a.label);
                if a.in_lanes.len() > 6 || a.out_lanes > 6 {
                    return err(format!("{tag}車道數不可超過 6"));
                }
                if a.in_lanes.is_empty() && a.out_lanes == 0 {
                    return err(format!("{tag}沒有進口也沒有出口"));
                }
                if !(5.0..=1500.0).contains(&a.length_m) && self.link_of(ni, ai).is_none() {
                    return err(format!("{tag}長度必須在 5–1500 公尺"));
                }
                if !(10.0..=100.0).contains(&a.speed_kmh) {
                    return err(format!("{tag}速限必須在 10–100 km/h"));
                }
                for (li, lane) in a.in_lanes.iter().enumerate() {
                    if lane.to.is_empty() {
                        return err(format!("{tag}第 {li} 車道沒有任何可去的方向"));
                    }
                    for &o in &lane.to {
                        if o >= n.arms.len() || o == ai {
                            return err(format!("{tag}第 {li} 車道的去向 {o} 不合法"));
                        }
                        if n.arms[o].out_lanes == 0 {
                            return err(format!(
                                "{tag}第 {li} 車道通往沒有出口的來向「{}」",
                                n.arms[o].label
                            ));
                        }
                    }
                }
            }
            if let Some(c) = &n.facility.curb_stop {
                let Some(a) = n.arms.get(c.arm) else {
                    return err(format!("路口「{}」臨停指向不存在的來向", n.label));
                };
                if !matches!(n.control, Control::Signal(_)) {
                    return err(format!("路口「{}」路邊臨停只支援號誌路口", n.label));
                }
                if a.in_lanes.is_empty() {
                    return err(format!("路口「{}」臨停的來向沒有進口", n.label));
                }
                if !(5.0..=a.length_m - 10.0).contains(&c.from_line_m)
                    || !(0.0..=3600.0).contains(&c.per_hour)
                    || !(1.0..=300.0).contains(&c.dwell_s)
                    || !(1..=8).contains(&c.bay_slots)
                {
                    return err(format!(
                        "路口「{}」臨停的位置、頻率或停留秒數不合理",
                        n.label
                    ));
                }
            }
            if !(0.0..=6.0).contains(&n.facility.advance_stop_m) {
                return err(format!(
                    "路口「{}」汽車停止線後退距離必須在 0–6 公尺",
                    n.label
                ));
            }
            match &n.control {
                Control::Roundabout {
                    radius_m,
                    ring_lanes,
                    ..
                } => {
                    if !(8.0..=60.0).contains(radius_m) {
                        return err("圓環外緣半徑必須在 8–60 公尺");
                    }
                    if !(1..=2).contains(ring_lanes) {
                        return err("圓環車道數只支援 1 或 2");
                    }
                    if n.arms.len() > 6 {
                        return err("圓環最多 6 個來向");
                    }
                }
                Control::Signal(cfg) => {
                    if let Some(p) = &cfg.phases {
                        if p.is_empty() {
                            return err(format!("路口「{}」自訂時相不可為空", n.label));
                        }
                        if p.iter().flatten().any(|&a| a >= n.arms.len()) {
                            return err(format!("路口「{}」自訂時相含不存在的來向", n.label));
                        }
                    }
                    for (name, v) in [("黃燈", cfg.yellow_s), ("全紅", cfg.all_red_s)] {
                        if let Some(v) = v
                            && !(0.0..=10.0).contains(&v)
                        {
                            return err(format!("{name}必須在 0–10 秒"));
                        }
                    }
                    if let Some(c) = cfg.cycle_s
                        && !(20.0..=300.0).contains(&c)
                    {
                        return err("週期必須在 20–300 秒");
                    }
                    if cfg.min_green_s < 2.0 || cfg.max_green_s < cfg.min_green_s {
                        return err("感應式最小綠燈至少 2 秒且不可大於最大綠燈");
                    }
                    if !(0.5..=10.0).contains(&cfg.gap_s) {
                        return err("車間距斷流秒數必須在 0.5–10 秒");
                    }
                }
                _ => {}
            }
        }
        for l in &self.links {
            let get = |n: usize, a: usize| self.nodes.get(n).and_then(|n| n.arms.get(a));
            let (Some(a), Some(b)) = (get(l.a_node, l.a_arm), get(l.b_node, l.b_arm)) else {
                return err("連接段指向不存在的來向");
            };
            if a.out_lanes as usize != b.in_lanes.len() || b.out_lanes as usize != a.in_lanes.len()
            {
                return err(format!(
                    "連接段「{}」↔「{}」兩端的進出口車道數不一致",
                    a.label, b.label
                ));
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// 車流需求
// ---------------------------------------------------------------------------

/// 一個進入點的車流。`left/through/right` 是轉向比例（會正規化到實際存在的轉向）；
/// `to` 非空時改用「出口來向 → 權重」。有連接段的來向 `veh_per_hour` 填 0，
/// 這時比例只用來決定「從連接段進來的車」怎麼走。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EntryFlow {
    pub node: usize,
    pub arm: usize,
    pub veh_per_hour: f64,
    #[serde(default)]
    pub left: f64,
    #[serde(default)]
    pub through: f64,
    #[serde(default)]
    pub right: f64,
    #[serde(default)]
    pub to: Vec<(usize, f64)>,
}

/// 整張地圖的車流需求。
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Demand {
    pub flows: Vec<EntryFlow>,
    /// 各進入點的車輛中，機車所占比例（0–1）。預設 0＝全是汽車（結果與加入車種之前逐位相同）。
    #[serde(default)]
    pub moto_share: f64,
    /// 自行車所占比例（0–1）。機車與自行車比例合計不可超過 1；總流量不變，只是把一部分汽車換成輕型車。
    #[serde(default)]
    pub bike_share: f64,
    /// 機車速度上限（km/h）。日本原付法定 30 km/h；`None`＝不限（跟汽車一樣）。
    #[serde(default)]
    pub moto_vmax_kmh: Option<f64>,
}

impl Demand {
    /// 每個外部進口給定流量與轉向比例（主要／次要道路各一個流量）。
    pub fn uniform(map: &LabMap, major_vph: f64, minor_vph: f64, left: f64, right: f64) -> Self {
        let mut flows = Vec::new();
        for (ni, n) in map.nodes.iter().enumerate() {
            for (ai, a) in n.arms.iter().enumerate() {
                if a.in_lanes.is_empty() {
                    continue;
                }
                let external = map.link_of(ni, ai).is_none();
                flows.push(EntryFlow {
                    node: ni,
                    arm: ai,
                    veh_per_hour: if !external {
                        0.0
                    } else if a.minor {
                        minor_vph
                    } else {
                        major_vph
                    },
                    left,
                    through: (1.0 - left - right).max(0.0),
                    right,
                    to: Vec::new(),
                });
            }
        }
        Self {
            flows,
            ..Self::default()
        }
    }

    /// 全部流量乘上倍率（保留轉向比例）。
    pub fn scaled(&self, k: f64) -> Self {
        let mut d = self.clone();
        for f in &mut d.flows {
            f.veh_per_hour *= k;
        }
        d
    }

    /// 總進入流量（veh/h）。
    pub fn total_vph(&self) -> f64 {
        self.flows.iter().map(|f| f.veh_per_hour).sum()
    }

    pub(crate) fn find(&self, node: usize, arm: usize) -> Option<&EntryFlow> {
        self.flows.iter().find(|f| f.node == node && f.arm == arm)
    }

    pub fn validate(&self, map: &LabMap) -> Result<(), LabError> {
        if !(0.0..=1.0).contains(&self.moto_share) || !(0.0..=1.0).contains(&self.bike_share) {
            return err("機車與自行車比例必須在 0–1");
        }
        if self.moto_share + self.bike_share > 1.0 + 1e-9 {
            return err("機車與自行車比例合計不可超過 1");
        }
        if let Some(v) = self.moto_vmax_kmh
            && !(10.0..=100.0).contains(&v)
        {
            return err("機車速度上限必須在 10–100 km/h");
        }
        for f in &self.flows {
            let Some(a) = map.nodes.get(f.node).and_then(|n| n.arms.get(f.arm)) else {
                return err("車流指向不存在的來向");
            };
            if a.in_lanes.is_empty() {
                return err(format!("來向「{}」沒有進口，不能設車流", a.label));
            }
            if !(0.0..=4000.0).contains(&f.veh_per_hour) {
                return err(format!("來向「{}」流量必須在 0–4000 veh/h", a.label));
            }
            if f.left < 0.0 || f.through < 0.0 || f.right < 0.0 {
                return err("轉向比例不可為負");
            }
            if f.veh_per_hour > 0.0 && f.left + f.through + f.right + f.to.len() as f64 <= 0.0 {
                return err(format!("來向「{}」沒有任何轉向比例", a.label));
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// 自訂生成
// ---------------------------------------------------------------------------

/// 路口類型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JunctionKind {
    Cross,
    Tee,
    Roundabout,
}

/// 管制方式（不含細節）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlKind {
    Signal,
    AllWayStop,
    TwoWayStop,
    TwoWayYield,
    Uncontrolled,
}

/// 使用者自訂路口的規格。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MapSpec {
    pub kind: JunctionKind,
    /// 主要道路（東西向）、次要道路（南北向）每個進口的直行車道數（右轉共用最右車道）。
    pub major_through_lanes: u8,
    pub minor_through_lanes: u8,
    /// 左轉車道數：0＝與直行共用；1＝專用；2＝雙左轉專用。
    pub left_lanes: u8,
    /// 左轉專用道是否偏心式（需 `left_lanes` ≥ 1）。
    pub left_offset: bool,
    pub control: ControlKind,
    pub signal: SignalCfg,
    /// 圓環：外緣半徑、環道車道數（進口車道數同環道）、來向數（3–5）。
    pub ring_radius_m: f64,
    pub ring_lanes: u8,
    pub legs: u8,
    /// 各來向進入流量（veh/h）與轉向比例。
    pub major_vph: f64,
    pub minor_vph: f64,
    pub left_share: f64,
    pub right_share: f64,
    pub approach_len_m: f64,
    pub speed_kmh: f64,
    /// 靠左行駛（鏡像輸出）。
    pub drive_left: bool,
    /// 圓環：渦輪式。
    pub turbo: bool,
    /// 號誌路口的標誌標線設施。
    pub facility: Facility,
    /// 機車、自行車占各進入點車流的比例；機車速度上限。
    pub moto_share: f64,
    pub bike_share: f64,
    pub moto_vmax_kmh: Option<f64>,
}

impl Default for MapSpec {
    fn default() -> Self {
        Self {
            kind: JunctionKind::Cross,
            major_through_lanes: 2,
            minor_through_lanes: 2,
            left_lanes: 1,
            left_offset: false,
            control: ControlKind::Signal,
            signal: SignalCfg::default(),
            ring_radius_m: 18.0,
            ring_lanes: 1,
            legs: 4,
            major_vph: 500.0,
            minor_vph: 500.0,
            left_share: 0.15,
            right_share: 0.15,
            approach_len_m: 150.0,
            speed_kmh: 50.0,
            drive_left: false,
            turbo: false,
            facility: Facility::default(),
            moto_share: 0.0,
            bike_share: 0.0,
            moto_vmax_kmh: None,
        }
    }
}

impl MapSpec {
    /// 八車道幹道：幹道（東西向）雙向各 4 車道、支道（南北向）雙向各 1 車道的十字路口，左轉與直行共用車道。
    /// 「停車再開 對 紅綠燈」那一題用：`ControlKind::TwoWayStop`（支道停車再開、幹道不管制）或
    /// `ControlKind::Signal`（固定配時、兩時相、許可式左轉、Webster 自動配時），其餘完全相同。
    ///
    /// 每個參數的出處（沒有出處的就是本專題的假設）：
    /// - 車道數 4＋4＋1＋1：使用者指定的題目。
    /// - 流量：幹道每進口 1000 veh/h、支道 250 veh/h，**本專題的假設**。沿用既有號誌題目的做法：每條進口車道約 250 veh/h
    ///   （`cross` 每進口 500 veh/h、2 車道＋左轉專用道；`two_way_stop` 每進口 300 veh/h、單車道）。不是實測。
    /// - 轉向比例左 15%／直 70%／右 15%、速限 50 km/h、進口長 150 m：`MapSpec` 預設，所有既有題目相同。
    /// - 停車再開的臨界空檔：《2022 年臺灣公路容量手冊》表 14.5（p.14-14）小型車支道左轉 4.7 s、直進 4.0 s、右轉 2.5 s，
    ///   「停」管制再乘 1.07／1.18／1.0，與其他題目完全相同（`params.rs`）。手冊表 14.5 的附註只有「停」管制、幹道平均速率、
    ///   轉角半徑三種調整，**沒有依幹道車道數調整的值**（docs/lab/references-addendum.md §3.2），所以沒有另外加數字。
    /// - 穿越八車道要多久：模型的讓行判斷本來就要求「空檔 ≥ 自己從停止線走到各衝突點所需時間＋0.5 s」
    ///   （`micro.rs` 的 `guard`、`CLEAR_MARGIN_S`），衝突點越遠（幹道越寬）要的空檔越長，由幾何與 `IDM_A` 算出來，不是另外給的數字。
    /// - 號誌：黃燈依速限取 3 s（設置規則第 231 條）、全紅依路口大小算、Webster 週期（飽和流量 `SAT_FLOW`），與其他固定配時題目相同。
    /// - `Facility::merge_rule_tw102 = true`：合流照道安規則第 102 條第 1 項第 8 款（右轉車讓左轉車），見該欄位說明。
    pub fn wide_arterial(control: ControlKind) -> MapSpec {
        MapSpec {
            major_through_lanes: 4,
            minor_through_lanes: 1,
            left_lanes: 0,
            control,
            // 兩時相、許可式左轉（LAB-MODEL.md §12）：不用預設的保護式（四個進口輪流放行會變成另一個設計）
            signal: SignalCfg {
                left: LeftPhasing::Permissive,
                ..SignalCfg::default()
            },
            facility: Facility {
                merge_rule_tw102: true,
                ..Facility::default()
            },
            major_vph: 1000.0,
            minor_vph: 250.0,
            ..MapSpec::default()
        }
    }

    /// 驗證輸入，回傳清楚的錯誤訊息。
    pub fn validate(&self) -> Result<(), LabError> {
        if !(1..=4).contains(&self.major_through_lanes)
            || !(1..=4).contains(&self.minor_through_lanes)
        {
            return err("主要與次要道路的直行車道數必須在 1–4");
        }
        if self.left_lanes > 2 {
            return err("左轉車道數只能是 0（共用）、1（專用）或 2（雙左轉）");
        }
        if self.left_offset && self.left_lanes == 0 {
            return err("偏心式左轉需要左轉專用道（左轉車道數至少 1）");
        }
        if self.kind == JunctionKind::Roundabout {
            if !(8.0..=60.0).contains(&self.ring_radius_m) {
                return err("圓環外緣半徑必須在 8–60 公尺");
            }
            if !(1..=2).contains(&self.ring_lanes) {
                return err("圓環車道數只支援 1 或 2");
            }
            if !(3..=5).contains(&self.legs) {
                return err("圓環來向數必須在 3–5");
            }
            if self.ring_lanes == 2 && self.ring_radius_m < 14.0 {
                return err("雙車道圓環外緣半徑至少 14 公尺");
            }
        } else if self.control == ControlKind::Signal {
            let s = &self.signal;
            if self.left_lanes == 0
                && s.left != LeftPhasing::Permissive
                && self.kind == JunctionKind::Cross
            {
                // 共用車道配保護式左轉：左轉與直行同車道，保護時相會讓直行也被卡住，仍允許但不報錯
            }
            if s.phases.is_some() {
                return err("自訂生成不支援自訂時相（請改用地圖 JSON）");
            }
        }
        for (name, v) in [
            ("主要道路流量", self.major_vph),
            ("次要道路流量", self.minor_vph),
        ] {
            if !(0.0..=3000.0).contains(&v) {
                return err(format!("{name}必須在 0–3000 veh/h"));
            }
        }
        if self.left_share < 0.0
            || self.right_share < 0.0
            || self.left_share + self.right_share > 1.0
        {
            return err("左轉與右轉比例不可為負，且總和不可超過 100%");
        }
        if !(30.0..=800.0).contains(&self.approach_len_m) {
            return err("進口長度必須在 30–800 公尺");
        }
        if !(20.0..=80.0).contains(&self.speed_kmh) {
            return err("速限必須在 20–80 km/h");
        }
        Ok(())
    }

    /// 產生地圖與對應的車流需求。
    pub fn build(&self) -> Result<(LabMap, Demand), LabError> {
        self.validate()?;
        let map = self.build_map();
        map.validate()?;
        let mut demand = Demand::uniform(
            &map,
            self.major_vph,
            self.minor_vph,
            self.left_share,
            self.right_share,
        );
        demand.moto_share = self.moto_share;
        demand.bike_share = self.bike_share;
        demand.moto_vmax_kmh = self.moto_vmax_kmh;
        demand.validate(&map)?;
        Ok((map, demand))
    }

    fn build_map(&self) -> LabMap {
        let (name, ctl, defs): (String, Control, Vec<(&str, f64, bool)>) = match self.kind {
            JunctionKind::Roundabout => {
                let n = usize::from(self.legs);
                let defs = (0..n)
                    .map(|i| ("進口", 360.0 / n as f64 * i as f64, false))
                    .collect();
                (
                    format!("{}車道圓環", self.ring_lanes),
                    Control::Roundabout {
                        radius_m: self.ring_radius_m,
                        ring_lanes: self.ring_lanes,
                        turbo: self.turbo,
                    },
                    defs,
                )
            }
            kind => {
                let defs = if kind == JunctionKind::Cross {
                    vec![
                        ("東", 0.0, false),
                        ("北", 90.0, true),
                        ("西", 180.0, false),
                        ("南", 270.0, true),
                    ]
                } else {
                    vec![
                        ("東", 0.0, false),
                        ("西", 180.0, false),
                        ("南", 270.0, true),
                    ]
                };
                let ctl = match self.control {
                    ControlKind::Signal => Control::Signal(self.signal.clone()),
                    ControlKind::AllWayStop => Control::AllWayStop,
                    ControlKind::TwoWayStop => Control::TwoWayStop,
                    ControlKind::TwoWayYield => Control::TwoWayYield,
                    ControlKind::Uncontrolled => Control::Uncontrolled,
                };
                let kind_s = if kind == JunctionKind::Cross {
                    "十字"
                } else {
                    "T 字"
                };
                (format!("{kind_s}路口"), ctl, defs)
            }
        };
        let angles: Vec<f64> = defs.iter().map(|d| d.1).collect();
        let roundabout = self.kind == JunctionKind::Roundabout;
        let arms = defs
            .iter()
            .enumerate()
            .map(|(i, &(label, ang, minor))| {
                let (mut ls, mut ts, mut rs) = (vec![], vec![], vec![]);
                for (j, &aj) in angles.iter().enumerate() {
                    if j == i {
                        continue;
                    }
                    match classify_turn(ang, aj) {
                        Turn::Left => ls.push(j),
                        Turn::Through => ts.push(j),
                        Turn::Right => rs.push(j),
                    }
                }
                let (lanes, out, mode) = if roundabout {
                    let n = usize::from(self.ring_lanes);
                    let lanes = if n == 1 {
                        vec![Lane {
                            to: (0..angles.len()).filter(|&j| j != i).collect(),
                        }]
                    } else {
                        let l0: Vec<usize> = ls.iter().chain(&ts).copied().collect();
                        let l1: Vec<usize> = ts.iter().chain(&rs).copied().collect();
                        vec![
                            Lane {
                                to: if l0.is_empty() { l1.clone() } else { l0 },
                            },
                            Lane {
                                to: if l1.is_empty() { ls.clone() } else { l1 },
                            },
                        ]
                    };
                    (lanes, self.ring_lanes, LeftMode::Shared)
                } else {
                    let thru = if minor {
                        self.minor_through_lanes
                    } else {
                        self.major_through_lanes
                    };
                    let left = if ls.is_empty() { 0 } else { self.left_lanes };
                    let mode = match (left, self.left_offset) {
                        (0, _) => LeftMode::Shared,
                        (_, true) => LeftMode::Offset,
                        _ => LeftMode::Dedicated,
                    };
                    let lanes = make_lanes(thru, left, &ls, &ts, &rs);
                    let out = thru.max(self.left_lanes);
                    (lanes, out, mode)
                };
                Arm {
                    label: format!("{label}向來"),
                    angle_deg: ang,
                    in_lanes: lanes,
                    out_lanes: out,
                    length_m: self.approach_len_m,
                    speed_kmh: self.speed_kmh,
                    left_mode: mode,
                    minor,
                    lateral_m: 0.0,
                }
            })
            .collect();
        LabMap {
            name,
            drive_left: self.drive_left,
            nodes: vec![Node {
                label: "路口".into(),
                x: 0.0,
                y: 0.0,
                control: ctl,
                arms,
                facility: self.facility.clone(),
            }],
            links: vec![],
        }
    }
}

/// 由車道數與各轉向可去的來向，產生進口車道表（0＝最左）。
fn make_lanes(thru: u8, left: u8, ls: &[usize], ts: &[usize], rs: &[usize]) -> Vec<Lane> {
    let left = if ls.is_empty() { 0 } else { usize::from(left) };
    let thru = usize::from(thru).max(1);
    let mut lanes = Vec::new();
    for _ in 0..left {
        lanes.push(Lane { to: ls.to_vec() });
    }
    for k in 0..thru {
        let mut to = ts.to_vec();
        if k == 0 && left == 0 {
            to.extend_from_slice(ls);
        }
        if k == thru - 1 {
            to.extend_from_slice(rs);
        }
        if to.is_empty() {
            to = ts.iter().chain(ls).chain(rs).copied().collect();
        }
        lanes.push(Lane { to });
    }
    lanes
}

// ---------------------------------------------------------------------------
// 模板
// ---------------------------------------------------------------------------

/// 模板簡介（給畫面選單）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TemplateInfo {
    pub id: &'static str,
    pub label: &'static str,
    pub description: &'static str,
}

/// 模板附帶的預設車流。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    pub map: LabMap,
    pub demand: Demand,
}

/// 全部模板。
pub fn templates() -> Vec<TemplateInfo> {
    vec![
        TemplateInfo {
            id: "simple_cross",
            label: "簡單十字路口",
            description: "雙向各 1 車道，左轉與直行共用，固定配時、許可式左轉",
        },
        TemplateInfo {
            id: "cross",
            label: "一般十字路口",
            description: "各進口 2 車道＋左轉專用道，固定配時、保護＋許可左轉",
        },
        TemplateInfo {
            id: "large_cross",
            label: "大型十字路口",
            description: "各進口 3 車道＋雙左轉專用道，固定配時、保護式左轉",
        },
        TemplateInfo {
            id: "offset_left_cross",
            label: "偏心式左轉十字路口",
            description: "各進口 2 車道＋偏心式左轉專用道，固定配時、許可式左轉",
        },
        TemplateInfo {
            id: "tee",
            label: "T 字路口",
            description: "主線 2 車道＋左轉專用道，次要道路 1 車道，固定配時",
        },
        TemplateInfo {
            id: "all_way_stop",
            label: "全向停車再開十字路口",
            description: "四向各 1 車道，每台都要停，先到先走",
        },
        TemplateInfo {
            id: "two_way_stop",
            label: "兩向停車十字路口",
            description: "次要道路停車再開，主要道路優先",
        },
        TemplateInfo {
            id: "roundabout_1",
            label: "單車道圓環",
            description: "4 個來向，環道 1 車道，進入前讓環內車",
        },
        TemplateInfo {
            id: "roundabout_2",
            label: "雙車道圓環",
            description: "4 個來向，環道與進口各 2 車道",
        },
        TemplateInfo {
            id: "jp_right_turn_lane",
            label: "日本：右轉專用車道＋許可式（靠左行駛）",
            description: "右折専用レーン；靠左行駛，右轉＝穿越對向（模型內等同我方左轉專用道，輸出左右鏡像）",
        },
        TemplateInfo {
            id: "jp_right_arrow",
            label: "日本：右折矢印（保護＋許可）",
            description: "右轉專用車道配右折矢印信號：先有保護右轉，直行綠燈時仍可找空檔",
        },
        TemplateInfo {
            id: "jp_two_way_stop",
            label: "日本：止まれ（兩向停車）",
            description: "次要道路設「止まれ」，停車再開；靠左行駛",
        },
        TemplateInfo {
            id: "jp_all_way_stop",
            label: "日本：全向停止",
            description: "四向皆「止まれ」；靠左行駛",
        },
        TemplateInfo {
            id: "jp_scramble",
            label: "日本：行人專用時相（スクランブル）",
            description: "每週期尾端加 20 秒所有車輛紅燈（行人全向穿越，只計時間成本）；靠左行駛",
        },
        TemplateInfo {
            id: "nl_turbo_roundabout",
            label: "荷蘭：渦輪式圓環（簡化）",
            description: "雙車道環道，進口車道決定環道車道、環道內不換道（簡化版；容量與安全參數未依 Fortuijn 校正）",
        },
        TemplateInfo {
            id: "tw_moto_two_stage",
            label: "台灣：機車兩段式左轉待轉區",
            description: "一般十字路口，機車占 40%；左轉機車先直行到待轉區，等橫向綠燈再直行（設置規則第 191 條）",
        },
        TemplateInfo {
            id: "tw_moto_box",
            label: "台灣：機車停等區",
            description: "同車流；機車停在停止線前方 3 公尺的停等區，汽車停在其後（設置規則第 174-2 條，縱深 2.5–6 公尺）；機車左轉仍與汽車同道",
        },
        TemplateInfo {
            id: "tw_moto_none",
            label: "台灣：機車（無待轉區、無停等區，對照）",
            description: "同車流；機車與汽車同一條停止線，左轉機車直接左轉",
        },
        TemplateInfo {
            id: "nl_protected_intersection",
            label: "荷蘭：保護型路口",
            description: "自行車專用道＋轉角護島＋汽車停止線後退 5 公尺；右轉車與對向左轉車讓直行自行車，且看得到自行車（模型假設）",
        },
        TemplateInfo {
            id: "nl_conventional",
            label: "荷蘭：一般路口（對照）",
            description: "同車流、同自行車專用道，但沒有護島與退縮；右轉車有 20% 機率沒看到直行自行車（模型假設）",
        },
        TemplateInfo {
            id: "jp_genpatsu_two_stage",
            label: "日本：原付二段階右折",
            description: "靠左行駛；原付（法定時速 30 公里）先直行到待轉位置，等橫向綠燈再直行；模型內是左右鏡像的二段式左轉",
        },
        TemplateInfo {
            id: "jp_genpatsu_none",
            label: "日本：原付（無二段階右折，對照）",
            description: "同車流、同 30 公里速限的原付，但直接右轉",
        },
        TemplateInfo {
            id: "chongzheng",
            label: "中正路交流道（現況）",
            description: "兩個路口＋連接段＋匝道，下匝道與平面側車道同一時相",
        },
        TemplateInfo {
            id: "chongzheng_split",
            label: "中正路交流道（分流時相）",
            description: "兩個路口＋連接段＋匝道，平面側車道與下匝道各一個時相",
        },
    ]
}

fn spec_template(id: &str) -> Option<(MapSpec, f64)> {
    let base = MapSpec::default();
    let sig = |left: LeftPhasing| SignalCfg {
        left,
        ..SignalCfg::default()
    };
    Some(match id {
        "simple_cross" => (
            MapSpec {
                major_through_lanes: 1,
                minor_through_lanes: 1,
                left_lanes: 0,
                signal: sig(LeftPhasing::Permissive),
                ..base
            },
            350.0,
        ),
        "cross" => (
            MapSpec {
                signal: sig(LeftPhasing::ProtectedPermissive),
                ..base
            },
            500.0,
        ),
        "large_cross" => (
            MapSpec {
                major_through_lanes: 3,
                minor_through_lanes: 3,
                left_lanes: 2,
                signal: sig(LeftPhasing::Protected),
                ..base
            },
            700.0,
        ),
        "offset_left_cross" => (
            MapSpec {
                left_offset: true,
                signal: sig(LeftPhasing::Permissive),
                ..base
            },
            500.0,
        ),
        "tee" => (
            MapSpec {
                kind: JunctionKind::Tee,
                minor_through_lanes: 1,
                signal: sig(LeftPhasing::Permissive),
                ..base
            },
            450.0,
        ),
        "all_way_stop" => (
            MapSpec {
                major_through_lanes: 1,
                minor_through_lanes: 1,
                left_lanes: 0,
                control: ControlKind::AllWayStop,
                ..base
            },
            250.0,
        ),
        "two_way_stop" => (
            MapSpec {
                major_through_lanes: 1,
                minor_through_lanes: 1,
                left_lanes: 0,
                control: ControlKind::TwoWayStop,
                ..base
            },
            300.0,
        ),
        "jp_right_turn_lane" => (
            MapSpec {
                drive_left: true,
                signal: sig(LeftPhasing::Permissive),
                ..base
            },
            500.0,
        ),
        "jp_right_arrow" => (
            MapSpec {
                drive_left: true,
                signal: sig(LeftPhasing::ProtectedPermissive),
                ..base
            },
            500.0,
        ),
        "jp_two_way_stop" => (
            MapSpec {
                major_through_lanes: 1,
                minor_through_lanes: 1,
                left_lanes: 0,
                control: ControlKind::TwoWayStop,
                drive_left: true,
                ..base
            },
            300.0,
        ),
        "jp_all_way_stop" => (
            MapSpec {
                major_through_lanes: 1,
                minor_through_lanes: 1,
                left_lanes: 0,
                control: ControlKind::AllWayStop,
                drive_left: true,
                ..base
            },
            250.0,
        ),
        "jp_scramble" => (
            MapSpec {
                drive_left: true,
                signal: SignalCfg {
                    pedestrian_s: Some(20.0),
                    ..sig(LeftPhasing::Permissive)
                },
                ..base
            },
            500.0,
        ),
        "tw_moto_two_stage" => (
            MapSpec {
                moto_share: 0.4,
                facility: Facility {
                    two_stage_left: true,
                    ..Facility::default()
                },
                signal: sig(LeftPhasing::Protected),
                ..base
            },
            500.0,
        ),
        "tw_moto_box" => (
            MapSpec {
                moto_share: 0.4,
                facility: Facility {
                    advance_stop_m: 3.0,
                    ..Facility::default()
                },
                signal: sig(LeftPhasing::Protected),
                ..base
            },
            500.0,
        ),
        "tw_moto_none" => (
            MapSpec {
                moto_share: 0.4,
                signal: sig(LeftPhasing::Protected),
                ..base
            },
            500.0,
        ),
        "nl_protected_intersection" => (
            MapSpec {
                major_through_lanes: 1,
                minor_through_lanes: 1,
                bike_share: 0.3,
                facility: Facility {
                    advance_stop_m: 5.0,
                    bike_lane: true,
                    protected_corner: true,
                    ..Facility::default()
                },
                signal: sig(LeftPhasing::Permissive),
                ..base
            },
            400.0,
        ),
        "nl_conventional" => (
            MapSpec {
                major_through_lanes: 1,
                minor_through_lanes: 1,
                bike_share: 0.3,
                facility: Facility {
                    bike_lane: true,
                    ..Facility::default()
                },
                signal: sig(LeftPhasing::Permissive),
                ..base
            },
            400.0,
        ),
        "jp_genpatsu_two_stage" => (
            MapSpec {
                drive_left: true,
                moto_share: 0.3,
                moto_vmax_kmh: Some(30.0),
                facility: Facility {
                    two_stage_left: true,
                    ..Facility::default()
                },
                signal: sig(LeftPhasing::Permissive),
                ..base
            },
            500.0,
        ),
        "jp_genpatsu_none" => (
            MapSpec {
                drive_left: true,
                moto_share: 0.3,
                moto_vmax_kmh: Some(30.0),
                signal: sig(LeftPhasing::Permissive),
                ..base
            },
            500.0,
        ),
        "nl_turbo_roundabout" => (
            MapSpec {
                kind: JunctionKind::Roundabout,
                ring_lanes: 2,
                ring_radius_m: 26.0,
                turbo: true,
                ..base
            },
            500.0,
        ),
        "roundabout_1" => (
            MapSpec {
                kind: JunctionKind::Roundabout,
                ring_lanes: 1,
                ring_radius_m: 18.0,
                ..base
            },
            350.0,
        ),
        "roundabout_2" => (
            MapSpec {
                kind: JunctionKind::Roundabout,
                ring_lanes: 2,
                ring_radius_m: 26.0,
                ..base
            },
            500.0,
        ),
        _ => return None,
    })
}

impl LabMap {
    /// 依模板編號產生地圖與預設車流。
    pub fn template(id: &str) -> Result<Preset, LabError> {
        if id == "chongzheng" || id == "chongzheng_split" {
            return Ok(chongzheng(id == "chongzheng_split"));
        }
        let Some((spec, vph)) = spec_template(id) else {
            return err(format!("沒有這個模板：{id}"));
        };
        let spec = MapSpec {
            major_vph: vph,
            minor_vph: vph,
            ..spec
        };
        let (mut map, demand) = spec.build()?;
        map.name = templates()
            .iter()
            .find(|t| t.id == id)
            .map_or_else(|| id.to_string(), |t| t.label.to_string());
        Ok(Preset { map, demand })
    }

    /// 依規格自訂生成地圖（不含車流；要車流用 [`MapSpec::build`]）。
    pub fn generate(spec: &MapSpec) -> Result<LabMap, LabError> {
        spec.build().map(|(m, _)| m)
    }
}

/// 中正路交流道：把 `geo.rs` 的車道表轉成通用格式。
///
/// 路口 W（西）與 E（東，W 轉 180 度）各 6 個來向：
/// 0 中正一路外部端、1 連接段、2 平面側車道（進）、3 下匝道（進）、4 往平面道路（出）、5 往國道匝道（出）。
/// 車道用途照 `geo::lane_dests`（Dest::East／West＝往連接段或外部端，Surface＝來向 4，OnRamp＝來向 5）。
///
/// 平面配置（北在上，對齊即時儀表板 `scene.rs`／`world.rs` 的 W 路口）：中正一路東西向；
/// 平面側車道與下匝道兩股都是從北邊往南進來的平行來向（`lateral_m` 錯開，中間隔一個分隔島），
/// 平面道路與上國道的出口都在南邊，也是平行的兩股。路只在路口內相交。
fn chongzheng(split: bool) -> Preset {
    /// 平面側車道與下匝道之間的分隔島寬度（公尺）。模型假設，大小照即時儀表板的比例。
    const ISLAND_W: f64 = 4.0;
    let lane = |to: &[usize]| Lane { to: to.to_vec() };
    let make_node = |label: &str, x: f64, y: f64, sig: SignalCfg| {
        let arm =
            |label: &str, a: f64, lat: f64, ins: Vec<Lane>, out: u8, len: f64, minor: bool| Arm {
                label: label.into(),
                angle_deg: a,
                in_lanes: ins,
                out_lanes: out,
                length_m: len,
                speed_kmh: 50.0,
                left_mode: LeftMode::Shared,
                minor,
                lateral_m: lat,
            };
        Node {
            label: label.into(),
            x,
            y,
            facility: Facility::default(),
            control: Control::Signal(sig),
            arms: vec![
                // 0 外部端：W 的 Eb 進口 4 車道（直行×3＋直行右轉），出口往西 3 車道
                arm(
                    "中正一路外側",
                    180.0,
                    0.0,
                    vec![lane(&[1]), lane(&[1]), lane(&[1]), lane(&[1, 4])],
                    3,
                    CZ_LEN,
                    false,
                ),
                // 1 連接段：進口 3 車道（左轉往平面、直行×2 往外部端），出口 3 車道
                arm(
                    "連接段",
                    0.0,
                    0.0,
                    vec![lane(&[4]), lane(&[0]), lane(&[0])],
                    3,
                    66.0,
                    false,
                ),
                // 2 平面側車道（北來南行，在西側）：中心線在路口中心西邊 ISLAND_W/2，進口車道往西排
                arm(
                    "平面側車道",
                    90.0,
                    ISLAND_W / 2.0,
                    vec![lane(&[5]), lane(&[5, 4]), lane(&[4, 0])],
                    0,
                    CZ_LEN,
                    true,
                ),
                // 3 下匝道（北來南行，在東側）：中心線在路口中心東邊，進口車道往西排到分隔島旁
                arm(
                    "下匝道",
                    90.0,
                    -(ISLAND_W / 2.0 + 3.0 * LANE_W),
                    vec![lane(&[4]), lane(&[4, 0]), lane(&[0])],
                    0,
                    CZ_LEN,
                    true,
                ),
                // 4 往平面道路（南，在西側，接在平面側車道正下方）
                arm(
                    "往平面道路",
                    270.0,
                    -ISLAND_W / 2.0,
                    vec![],
                    2,
                    CZ_LEN,
                    true,
                ),
                // 5 往國道（南，在東側，接在下匝道正下方）
                arm(
                    "往國道",
                    270.0,
                    ISLAND_W / 2.0 + 2.0 * LANE_W,
                    vec![],
                    2,
                    CZ_LEN,
                    true,
                ),
            ],
        }
    };
    let rot_arms = |n: &mut Node| {
        // E 路口：整個 W 轉 180 度（外部端在東、連接段在西、匝道在南）
        for a in &mut n.arms {
            a.angle_deg = norm_deg(a.angle_deg + 180.0);
        }
    };
    let sig = SignalCfg {
        left: LeftPhasing::Permissive,
        phases: Some(if split {
            vec![vec![0, 1], vec![2], vec![3]]
        } else {
            vec![vec![0, 1], vec![2, 3]]
        }),
        ..SignalCfg::default()
    };
    let w = make_node("西側路口（W）", 0.0, 0.0, sig.clone());
    let mut e = make_node("東側路口（E）", 0.0, 0.0, sig);
    // W 的連接段在東（0 度），外部端在西（180 度）；E 整個轉 180 度。
    rot_arms(&mut e);
    let mut map = LabMap {
        drive_left: false,
        name: if split {
            "中正路交流道（分流時相）".into()
        } else {
            "中正路交流道（現況）".into()
        },
        nodes: vec![w, e],
        links: vec![LinkSpec {
            a_node: 0,
            a_arm: 1,
            b_node: 1,
            b_arm: 1,
        }],
    };
    // 兩路口中心距離：兩邊連接段的停止線距離加連接段 66 公尺
    let geo = super::geom::compute(&map);
    map.nodes[1].x = geo[0].arms[1].d_stop + geo[1].arms[1].d_stop + 66.0;
    // 車流：外部三個進口（W.外部端、W 平面／下匝道；E 同）。
    // 去向照 geo.rs：下匝道 60% 右轉進中正一路、其餘往平面；平面側車道 75% 上國道、20% 往平面、5% 右轉。
    let ext = |node: usize, arm: usize, vph: f64, to: Vec<(usize, f64)>| EntryFlow {
        node,
        arm,
        veh_per_hour: vph,
        left: 0.0,
        through: 0.0,
        right: 0.0,
        to,
    };
    let mut flows = Vec::new();
    for node in 0..2 {
        flows.push(ext(node, 0, 700.0, vec![(1, 0.85), (4, 0.15)]));
        flows.push(ext(node, 2, 450.0, vec![(5, 0.75), (4, 0.20), (0, 0.05)]));
        flows.push(ext(node, 3, 300.0, vec![(0, 0.60), (4, 0.40)]));
        // 連接段進來的車：85% 直行到外部端、15% 轉往平面
        flows.push(ext(node, 1, 0.0, vec![(0, 0.85), (4, 0.15)]));
    }
    Preset {
        map,
        demand: Demand {
            flows,
            ..Demand::default()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 每個模板都合法() {
        for t in templates() {
            let p = LabMap::template(t.id).unwrap_or_else(|e| panic!("{}: {e}", t.id));
            p.map.validate().unwrap();
            p.demand.validate(&p.map).unwrap();
        }
    }

    #[test]
    fn 地圖可以_json_往返() {
        let p = LabMap::template("chongzheng").unwrap();
        let s = serde_json::to_string(&p).unwrap();
        let back: Preset = serde_json::from_str(&s).unwrap();
        assert_eq!(p, back);
    }

    #[test]
    fn 自訂生成的驗證錯誤() {
        let bad = |f: &dyn Fn(&mut MapSpec)| {
            let mut s = MapSpec::default();
            f(&mut s);
            s.validate().unwrap_err().0
        };
        assert!(bad(&|s| s.major_through_lanes = 0).contains("直行車道數"));
        assert!(bad(&|s| s.left_lanes = 3).contains("左轉車道數"));
        assert!(
            bad(&|s| {
                s.left_lanes = 0;
                s.left_offset = true;
            })
            .contains("偏心式")
        );
        assert!(bad(&|s| s.major_vph = 9999.0).contains("流量"));
        assert!(
            bad(&|s| {
                s.left_share = 0.7;
                s.right_share = 0.5;
            })
            .contains("總和")
        );
        assert!(
            bad(&|s| {
                s.kind = JunctionKind::Roundabout;
                s.ring_radius_m = 3.0;
            })
            .contains("半徑")
        );
        assert!(
            bad(&|s| {
                s.kind = JunctionKind::Roundabout;
                s.legs = 8;
            })
            .contains("來向數")
        );
    }

    #[test]
    fn 車道表照轉向分配() {
        let (m, _) = MapSpec::default().build().unwrap();
        let east = &m.nodes[0].arms[0];
        // 左轉專用道（0）只能去「左」；最右車道含右轉
        assert_eq!(east.in_lanes.len(), 3);
        assert_eq!(east.left_mode, LeftMode::Dedicated);
        assert_eq!(east.in_lanes[0].to.len(), 1);
        assert_eq!(classify_turn(0.0, 90.0), Turn::Right);
        assert_eq!(classify_turn(0.0, 270.0), Turn::Left);
        assert_eq!(classify_turn(0.0, 180.0), Turn::Through);
    }
}
