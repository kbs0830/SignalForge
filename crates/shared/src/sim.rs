//! 中正路交流道的車流模擬核心：兩個路口（W、E）加兩條連接段。
//!
//! Pi 即時模式與桌機實驗批次模式共用這一份：到達、排隊、放行、連接段、交織都在這裡算。
//! 每台車逐台建模（FIFO，記到達與駛離時間），平均等待、等待分布、
//! 救護車通過時間都由逐台時間戳算出，不是由排隊總數推估。
//!
//! # 幾何
//!
//! 幾何是 [`crate::geo`] 的資料表：每個路口四個來向（中正一路東行／西行、平面側車道、下匝道），
//! 每個來向有數條車道、每條車道有允許的去向。外部到達的進入點有 6 個
//! （[`crate::geo::ENTRY_POINTS`]）；W.Wb 與 E.Eb 只由連接段供車。
//!
//! # 亂數串流
//!
//! 每種隨機來源各用一條，號誌怎麼切都不會改變到達序列：
//!
//! - 串流 0：每秒到達台數，固定順序 W.Eb、W.Frontage、W.OffRamp、E.Wb、E.Frontage、E.OffRamp 各抽一次 Poisson。
//! - 串流 1：隨機行人／救護車事件，每秒固定抽三次（不論有沒有啟用）。
//! - 串流 2：每台車的路線抽樣。到達當下就把整條路線抽完（含通過連接段後在下游路口的去向），
//!   每台固定抽兩個數，之後不再抽亂數。
//! - 串流 3 保留（舊模型的救護車來向；新模型的救護車路線是固定的，不用亂數）。
//!
//! # 放行、匯入、交織、行人
//!
//! - 綠燈時**每條車道各自計時**，隊首車依自己的間隔放行；來向放行剛開始時第一輛要等一個間隔。
//! - 右轉匯入（平面側車道／下匝道往 `right_out`）的基本間隔：現況 3 秒、改善後 2 秒。
//! - 交織（只有現況、且交織動線的對手來向同一秒也放行且還有交織動線的車在排隊）：放行間隔取 `max(基本間隔, 4)`。
//!   一秒內兩個來向都有交織動線的車駛離，計 1 次交織衝突。
//!   **現況的號誌改成分開放（平面側車道、下匝道各一個時相）之後，這兩個來向不會同一秒放行，
//!   所以這個機制在正常的號誌下不會再觸發，計數會一直是 0。** 機制與欄位先留著（拿掉牽涉通訊格式、
//!   實驗資料庫與儀表板，之後再清），直接餵「兩股同時放行」的訊號仍會觸發，單元測試靠這個驗證機制本身。
//! - 行人觸動：`ped_hold` 為真時 W 的 (下匝道, 往西)、(平面側車道, 往西) 不放行，其他動線照常。
//!
//! # 下匝道停等區（回堵到國道）
//!
//! 每個路口的下匝道來向有「停等區」，容量以每車道可停台數表示（現況短、改善後加長，見
//! [`SimConfig::ramp_storage_per_lane_before`]）。**停等區容量目前只影響「匝道溢出」這個指標，不影響車怎麼走**：
//! 排隊模型裡車道佇列沒有長度限制，溢出的車照樣排在隊伍裡、照樣放行。這是刻意的簡化。
//! 匝道溢出台數＝下匝道各車道「排隊台數超過每車道容量的部分」加總；大於 0 的那一秒算一秒「回堵到國道」。
//!
//! # 救護車接近
//!
//! 救護車出現時在路線起點，經 [`SimConfig::ambulance_approach_s`] 秒才到停止線並排進隊首；到了以後的行為與一般排隊相同。
//! 等燈秒數、通過時間都從**到達停止線**起算，不含接近的那段。
//!
//! # 連接段
//!
//! W.Eb 往東（E.Wb 往西）的車駛離停止線後進連接段，行駛 `link_travel_s` 秒後排進下游路口被供車的來向。
//! 占用＝連接段上行駛中的車＋下游被供車來向的排隊；占用達到容量時，上游通往連接段的車不能放行
//! （車道 FIFO，隊首被擋整條擋；不通往連接段的車道照放）。

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

use crate::geo::{
    Arm, ArmSet, Dest, ENTRY_POINTS, Junction, LINK_STORAGE_PER_LANE, Layout, Link, MoveSet,
    RouteClass, crossing_partner, demand_lanes, entry_index, is_crossing, is_right_merge,
    lane_count, lane_dests, lanes_for, leads_to_link, phases, primary_lanes, route_class,
};
use crate::rng::SimRng;
use crate::traffic::TrafficSettings;
use crate::types::{Direction, Scenario};

/// 亂數串流編號（說明見模組文件）。
const STREAM_ARRIVALS: u64 = 0;
const STREAM_EVENTS: u64 = 1;
const STREAM_ROUTES: u64 = 2;

/// 模擬參數。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SimConfig {
    /// 綠燈時每條車道每幾秒放行一輛（2 秒 1 輛，即每條車道 0.5 輛/秒）。
    pub discharge_headway_s: u32,
    /// 現況：右轉匯入動線的放行間隔（匯入段短）。
    pub right_merge_headway_before_s: u32,
    /// 改善後：右轉匯入動線的放行間隔（匯入段加長，恢復一般）。
    pub right_merge_headway_after_s: u32,
    /// 現況：交織動線在對手來向也放行且有車時的放行間隔。
    pub weave_headway_s: u32,
    /// 突發壅塞持續秒數。
    pub surge_duration_s: u32,
    /// 突發壅塞期間 W 下匝道**每條車道**的到達率（輛/秒）。
    pub surge_lambda: f64,
    /// 每秒隨機觸發行人按鈕的機率，0 表示關閉。
    pub random_pedestrian_per_s: f64,
    /// 每秒隨機出現救護車的機率，0 表示關閉。
    pub random_ambulance_per_s: f64,
    /// 車流量倍率，乘在情境的到達率上（1.0 = 原本的到達率；儀表板的 50–200%）。
    pub volume: f64,
    /// 下匝道車輛右轉進中正一路的比例（0–100），其餘往平面道路。
    pub offramp_right_pct: u8,
    /// 平面側車道車輛直行上國道的比例（0–100）。
    pub frontage_onramp_pct: u8,
    /// 平面側車道不上國道的車裡，右轉的占比（0–1），其餘往平面道路。預設 0.2（即 75／5／20）。
    pub frontage_rest_right_share: f64,
    /// 中正一路進入（W.Eb、E.Wb）與連接段過來的車，轉向平面道路的比例（0–1），其餘直行。
    /// 照交通局圖面，E.Wb 禁止左右轉（全部直行），所以這個比例只用在 W.Eb（右轉）與連接段來向（左轉）。
    pub eb_turn_share: f64,
    /// 下匝道直左車道的左轉比例（0–1）：從下匝道左轉、往連接段方向匯入中正一路的車占下匝道車流的比例。
    /// **假設值**（沒有現場量測）：圖面標示下匝道有「直左」車道，取保守的 12%；
    /// 從直行平面道路的部分扣掉，右轉比例（`offramp_right_pct`）照使用者設定不動。
    pub offramp_left_share: f64,
    /// 車道配置（現況／改善後）。
    pub layout: Layout,
    /// 行人觸動停止右轉動線的秒數（模擬核心不用，由 controller 計時後以 `ped_hold` 下行；放在這裡讓兩邊共用同一個值）。
    pub ped_hold_s: u8,
    /// 連接段行駛時間（秒）。
    pub link_travel_s: u32,
    /// 連接段每車道儲車量（台）。
    pub link_storage_per_lane: u32,
    /// 現況：下匝道停等區每車道可停台數。**假設值**（沒有現場量測）：現況的停等區短，
    /// 取和橋下連接段同一個密度（每車道 9 台），不依實驗結果調整。
    pub ramp_storage_per_lane_before: u32,
    /// 改善後：下匝道停等區加長後每車道可停台數。**假設值**（沒有現場量測）：停等區加長一倍（18 台）。
    pub ramp_storage_per_lane_after: u32,
    /// 救護車從路線起點開到停止線的秒數。**假設值**：與連接段行駛時間同值（8 秒）。0 表示一出現就在停止線。
    pub ambulance_approach_s: u32,
}

impl Default for SimConfig {
    fn default() -> Self {
        Self {
            discharge_headway_s: 2,
            right_merge_headway_before_s: 3,
            right_merge_headway_after_s: 2,
            weave_headway_s: 4,
            surge_duration_s: 60,
            surge_lambda: 0.2345,
            random_pedestrian_per_s: 0.0,
            random_ambulance_per_s: 0.0,
            volume: 1.0,
            offramp_right_pct: 60,
            frontage_onramp_pct: 75,
            frontage_rest_right_share: 0.2,
            eb_turn_share: 0.15,
            offramp_left_share: 0.12,
            layout: Layout::After,
            ped_hold_s: 12,
            link_travel_s: 8,
            link_storage_per_lane: LINK_STORAGE_PER_LANE,
            ramp_storage_per_lane_before: 9,
            ramp_storage_per_lane_after: 18,
            ambulance_approach_s: 8,
        }
    }
}

impl SimConfig {
    /// 檢查設定；載入設定時呼叫，錯誤訊息直接給人看。
    pub fn validate(&self) -> Result<(), String> {
        if !self.volume.is_finite() || self.volume <= 0.0 {
            return Err(format!("volume 必須是正數（目前 {}）", self.volume));
        }
        for (name, v) in [
            ("discharge_headway_s", self.discharge_headway_s),
            (
                "right_merge_headway_before_s",
                self.right_merge_headway_before_s,
            ),
            (
                "right_merge_headway_after_s",
                self.right_merge_headway_after_s,
            ),
            ("weave_headway_s", self.weave_headway_s),
        ] {
            if v == 0 {
                return Err(format!("{name} 放行間隔必須至少 1 秒"));
            }
        }
        for (name, pct) in [
            ("offramp_right_pct", self.offramp_right_pct),
            ("frontage_onramp_pct", self.frontage_onramp_pct),
        ] {
            if pct > 100 {
                return Err(format!("{name} 必須在 0–100 之間（目前 {pct}）"));
            }
        }
        for (name, v) in [
            ("frontage_rest_right_share", self.frontage_rest_right_share),
            ("eb_turn_share", self.eb_turn_share),
            ("offramp_left_share", self.offramp_left_share),
        ] {
            if !v.is_finite() || !(0.0..=1.0).contains(&v) {
                return Err(format!("{name} 必須在 0–1 之間（目前 {v}）"));
            }
        }
        if !self.surge_lambda.is_finite() || self.surge_lambda < 0.0 {
            return Err(format!(
                "surge_lambda 必須是不小於 0 的數（目前 {}）",
                self.surge_lambda
            ));
        }
        for (name, p) in [
            ("random_pedestrian_per_s", self.random_pedestrian_per_s),
            ("random_ambulance_per_s", self.random_ambulance_per_s),
        ] {
            if !p.is_finite() || !(0.0..=1.0).contains(&p) {
                return Err(format!("{name} 必須在 0–1 之間（目前 {p}）"));
            }
        }
        if self.link_travel_s == 0 {
            return Err("link_travel_s 連接段行駛時間必須至少 1 秒".to_owned());
        }
        if self.link_storage_per_lane == 0 {
            return Err("link_storage_per_lane 連接段每車道儲車量必須至少 1 台".to_owned());
        }
        for (name, v) in [
            (
                "ramp_storage_per_lane_before",
                self.ramp_storage_per_lane_before,
            ),
            (
                "ramp_storage_per_lane_after",
                self.ramp_storage_per_lane_after,
            ),
        ] {
            if v == 0 {
                return Err(format!("{name} 下匝道停等區每車道容量必須至少 1 台"));
            }
        }
        if self.ambulance_approach_s > 120 {
            return Err(format!(
                "ambulance_approach_s 救護車接近秒數不可超過 120（目前 {}）",
                self.ambulance_approach_s
            ));
        }
        if self.ped_hold_s == 0 {
            return Err("ped_hold_s 行人觸動停止秒數必須至少 1 秒".to_owned());
        }
        Ok(())
    }

    /// 連接段某方向的容量（台）＝該方向車道數 × 每車道儲車量（東行 3 條、西行 4 條）。
    pub const fn link_capacity(&self, link: Link) -> u32 {
        link.capacity(self.link_storage_per_lane)
    }

    /// 某種配置下，下匝道停等區每車道可停台數。
    pub const fn ramp_storage_for(&self, layout: Layout) -> u32 {
        match layout {
            Layout::Before => self.ramp_storage_per_lane_before,
            Layout::After => self.ramp_storage_per_lane_after,
        }
    }

    /// 目前配置下，下匝道停等區每車道可停台數。
    pub const fn ramp_storage_per_lane(&self) -> u32 {
        self.ramp_storage_for(self.layout)
    }

    /// 所有放行間隔裡最大的一個（放行計時器的上限）。
    const fn max_headway(&self) -> u32 {
        let mut m = self.discharge_headway_s;
        if self.right_merge_headway_before_s > m {
            m = self.right_merge_headway_before_s;
        }
        if self.right_merge_headway_after_s > m {
            m = self.right_merge_headway_after_s;
        }
        if self.weave_headway_s > m {
            m = self.weave_headway_s;
        }
        m
    }

    /// 某來向的車抽到各去向的機率（加總為 1）。適用進入點，也適用連接段供車的來向（W.Wb、E.Eb）。
    pub fn route_probs(&self, junction: Junction, arm: Arm) -> Vec<(Dest, f64)> {
        match arm {
            // E.Wb 禁止左右轉：全部直行（車道表也只有直行）
            Arm::Wb if junction == Junction::E => vec![(Dest::West, 1.0)],
            Arm::Eb | Arm::Wb => {
                let straight = if arm == Arm::Eb {
                    Dest::East
                } else {
                    Dest::West
                };
                vec![
                    (straight, 1.0 - self.eb_turn_share),
                    (Dest::Surface, self.eb_turn_share),
                ]
            }
            Arm::OffRamp => {
                let right = f64::from(self.offramp_right_pct) / 100.0;
                // 左轉從直行的部分扣；右轉比例已占滿時，左轉也不能超出剩下的
                let left = self.offramp_left_share.min(1.0 - right).max(0.0);
                vec![
                    (junction.right_out(), right),
                    (junction.link_dest(), left),
                    (Dest::Surface, (1.0 - right - left).max(0.0)),
                ]
            }
            Arm::Frontage => {
                let on = f64::from(self.frontage_onramp_pct) / 100.0;
                let rest = 1.0 - on;
                vec![
                    (Dest::OnRamp, on),
                    (junction.right_out(), rest * self.frontage_rest_right_share),
                    (Dest::Surface, rest * (1.0 - self.frontage_rest_right_share)),
                ]
            }
        }
    }

    /// 某進入點的到達量要不要打折：E.Wb 禁止左右轉，原本會在這個進入點右轉的 `eb_turn_share` 不會從這裡進來
    /// （禁止轉彎的車改走別條路，不是被迫直行進連接段），所以到達率只剩直行的部分。
    /// **假設**：另一種讀法是這些車硬走直行，會讓西行連接段多 15%，在尖峰會把 W.Wb 擠爆
    /// （現況尖峰 1 小時：智慧 343／固定 272 台，原本 67–145／59–97），見交付說明。
    pub fn entry_share(&self, junction: Junction, arm: Arm) -> f64 {
        if junction == Junction::E && arm == Arm::Wb {
            1.0 - self.eb_turn_share
        } else {
            1.0
        }
    }

    /// 這個動線的基本放行間隔（不含交織加長）。
    pub fn base_headway(&self, junction: Junction, arm: Arm, dest: Dest) -> u32 {
        if is_right_merge(junction, arm, dest) {
            match self.layout {
                Layout::Before => self.right_merge_headway_before_s,
                Layout::After => self.right_merge_headway_after_s,
            }
        } else {
            self.discharge_headway_s
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VehicleKind {
    Car,
    Ambulance,
}

/// 一台車（排隊中或在連接段上）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Vehicle {
    pub id: u64,
    pub kind: VehicleKind,
    pub class: RouteClass,
    /// 進入系統的模擬時間（秒）。
    pub origin_s: u32,
    /// 到達目前這個停止線的模擬時間（秒）。
    pub arrival_s: u32,
    /// 前面各停止線已經等了幾秒。
    pub waited_s: u32,
    /// 在目前（或即將到達的）路口的去向。
    pub dest: Dest,
    /// 通過連接段後在下游路口的去向；不走連接段的車沒有意義（等於 `dest`）。
    pub next_dest: Dest,
    /// 所在車道（0 = 最左）。
    pub lane: u8,
}

/// 一台車駛離一個停止線的紀錄。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Departure {
    pub id: u64,
    pub junction: Junction,
    pub arm: Arm,
    pub lane: u8,
    pub dest: Dest,
    pub kind: VehicleKind,
    pub class: RouteClass,
    /// 這個停止線的等待秒數。
    pub wait_s: u32,
    /// 到這個停止線為止累計的等待秒數（不含連接段行駛時間）。
    pub total_wait_s: u32,
    /// 進入系統的時間。
    pub origin_s: u32,
    pub departure_s: u32,
    /// 是否離開整個系統（`false` 表示進了連接段）。
    pub is_final: bool,
}

/// 單一 tick 內各路口的放行指令。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReleaseSignal {
    /// 這一秒放行的動線（來向 × 去向）。
    pub release: MoveSet,
    /// 行人觸動：W 的 (下匝道, 往西)、(平面側車道, 往西) 不放行。
    pub ped_hold: bool,
}

impl ReleaseSignal {
    pub const NONE: ReleaseSignal = ReleaseSignal {
        release: MoveSet::EMPTY,
        ped_hold: false,
    };
}

/// 模擬核心在一個 tick 內產生的事件。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SimEvent {
    /// 隨機觸發的行人按鈕。
    PedestrianButton,
    /// 隨機出現的救護車（已排進起點車道的隊首）。
    AmbulanceApproaching { direction: Direction, id: u64 },
    /// 救護車駛離一個路口的停止線。`is_final` 為真表示整趟完成（`NorthSouth` 一次通過；
    /// `EastWest` 要通過 W 再通過 E 才算完成）。
    AmbulancePassed {
        direction: Direction,
        junction: Junction,
        id: u64,
        waited_s: u32,
        is_final: bool,
    },
    /// 突發壅塞結束，回到尖峰值。
    SurgeEnded,
}

/// 單一路口的累計統計（只算一般車輛，不含救護車）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JunctionStats {
    /// 到達這個路口停止線的車（外部進入＋連接段過來）。
    pub arrived: u64,
    /// 駛離這個路口停止線的車（含進連接段的）。
    pub passed: u64,
    /// 已駛離車輛在這個路口停止線的等待秒數總和。
    pub total_wait_s: u64,
    /// 這個路口各車道排隊總和的歷史最大值。
    pub max_queue: u32,
}

/// 等待中或行進中的救護車。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AmbulanceStatus {
    pub id: u64,
    pub direction: Direction,
    /// 從出現到現在過了幾秒。
    pub elapsed_s: u32,
    /// 目前在哪個路口的停止線排隊（接近中則是正在接近的路口）；`None` 表示在連接段上。
    pub junction: Option<Junction>,
    /// 還有幾秒到停止線；0 表示已經在停止線排隊（或在連接段上）。大於 0 即「接近中」。
    pub approach_s: u32,
}

/// 一個 tick 的結果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TickOutput {
    /// 這個 tick 代表的模擬時間（秒）。
    pub time_s: u32,
    /// 各進入點這一秒到達的台數，順序同 [`ENTRY_POINTS`]。
    pub arrivals: [u32; 6],
    pub departures: Vec<Departure>,
    pub events: Vec<SimEvent>,
    /// 這一秒新增的交織衝突次數（兩個路口加總）。
    pub weaving_conflicts: u32,
    /// 這一秒結束時各路口（依 [`Junction::index`]）的下匝道溢出台數。
    pub ramp_overflow: [u32; 2],
}

#[derive(Debug, Clone, Default)]
struct Lane {
    queue: VecDeque<Vehicle>,
    /// 距離上一次放行過了幾秒（放行期間才累計）；到達這台隊首車要的間隔才能放行。
    since_release_s: u32,
}

#[derive(Debug, Clone)]
struct JunctionState {
    /// 依 [`Arm::index`] 排列，每個來向依車道表有數條車道。
    lanes: [Vec<Lane>; 4],
    stats: JunctionStats,
    weaving_conflicts: u64,
    /// 累計匝道溢出秒數（溢出台數 > 0 的秒數）。
    ramp_overflow_s: u32,
    /// 匝道溢出台數的歷史最大值。
    max_ramp_overflow: u32,
}

impl JunctionState {
    fn new(junction: Junction) -> Self {
        Self {
            lanes: std::array::from_fn(|i| {
                let arm = Arm::ALL[i];
                vec![Lane::default(); lane_count(junction, arm)]
            }),
            stats: JunctionStats::default(),
            weaving_conflicts: 0,
            ramp_overflow_s: 0,
            max_ramp_overflow: 0,
        }
    }

    fn arm_queue(&self, arm: Arm) -> u32 {
        self.lanes[arm.index()]
            .iter()
            .map(|l| l.queue.len() as u32)
            .sum()
    }
}

#[derive(Debug, Clone, Copy)]
struct InTransit {
    vehicle: Vehicle,
    ready_s: u32,
}

#[derive(Debug, Clone, Copy)]
struct AmbulanceState {
    id: u64,
    direction: Direction,
    spawned_s: u32,
    /// 還在接近停止線：到 `arrive_s` 那一秒結束時排進 `junction`／`arm` 的隊首。
    approaching: Option<Approach>,
}

/// 接近中的救護車：車還沒進任何車道。
#[derive(Debug, Clone, Copy)]
struct Approach {
    vehicle: Vehicle,
    junction: Junction,
    arm: Arm,
    lane: usize,
    /// 到達停止線的模擬時間（秒）；那一秒結束時車已在隊首，下一秒起可以放行。
    arrive_s: u32,
}

/// 一個來向各車道排隊台數超過「每車道容量」的部分加總（匝道溢出台數）。
pub fn overflow_of(lane_queues: &[u32], per_lane_capacity: u32) -> u32 {
    lane_queues
        .iter()
        .map(|&q| q.saturating_sub(per_lane_capacity))
        .sum()
}

/// 中正路交流道（兩個路口＋兩條連接段）的車流模擬。
#[derive(Debug, Clone)]
pub struct Interchange {
    cfg: SimConfig,
    arrivals_rng: SimRng,
    events_rng: SimRng,
    routes_rng: SimRng,
    now_s: u32,
    junctions: [JunctionState; 2],
    /// 依 [`Link::index`]；依駛離順序排列（行駛時間固定，所以也依到站順序）。
    links: [VecDeque<InTransit>; 2],
    /// 各連接段累計滿載秒數（占用 ≥ 容量）。
    link_full_s: [u32; 2],
    scenario: Scenario,
    surge_left_s: u32,
    next_id: u64,
    ambulance: Option<AmbulanceState>,
    /// 測試用：直接指定 6 個進入點的到達率（每秒總率），繞過「每車道 × 車道數 × 倍率」的換算。
    #[cfg(test)]
    rate_override: Option<[f64; 6]>,
}

impl Interchange {
    pub fn new(cfg: SimConfig, seed: u64, scenario: Scenario) -> Self {
        let mut this = Self {
            arrivals_rng: SimRng::new(seed, STREAM_ARRIVALS),
            events_rng: SimRng::new(seed, STREAM_EVENTS),
            routes_rng: SimRng::new(seed, STREAM_ROUTES),
            now_s: 0,
            junctions: Junction::ALL.map(JunctionState::new),
            links: [VecDeque::new(), VecDeque::new()],
            link_full_s: [0; 2],
            scenario,
            surge_left_s: 0,
            next_id: 1,
            ambulance: None,
            #[cfg(test)]
            rate_override: None,
            cfg,
        };
        this.set_scenario(scenario);
        this
    }

    /// 切換情境。切到突發壅塞會重新計時。
    pub fn set_scenario(&mut self, scenario: Scenario) {
        self.scenario = scenario;
        self.surge_left_s = if scenario == Scenario::Surge {
            self.cfg.surge_duration_s
        } else {
            0
        };
    }

    /// 實際套用中的情境（突發壅塞結束後會自動變成尖峰不對稱）。
    pub const fn scenario(&self) -> Scenario {
        self.scenario
    }

    /// 突發壅塞還剩幾秒；不在壅塞中為 0。
    pub const fn surge_left_s(&self) -> u32 {
        self.surge_left_s
    }

    pub const fn now_s(&self) -> u32 {
        self.now_s
    }

    pub const fn config(&self) -> &SimConfig {
        &self.cfg
    }

    pub const fn layout(&self) -> Layout {
        self.cfg.layout
    }

    /// 目前實際套用中的車流設定（從模擬設定讀出）。
    pub fn traffic_settings(&self) -> TrafficSettings {
        TrafficSettings::from_sim(&self.cfg)
    }

    /// 執行中套用一組車流設定：流量、去向比例、配置、隨機事件馬上生效。
    /// 排隊中的車、累計統計與亂數串流都不動。
    pub fn set_traffic(&mut self, t: &TrafficSettings) {
        self.cfg.apply_traffic(t);
    }

    // ---- 查詢 ----

    /// 某來向每條車道的排隊台數。
    pub fn lane_queues(&self, junction: Junction) -> [Vec<u32>; 4] {
        let j = &self.junctions[junction.index()];
        std::array::from_fn(|a| j.lanes[a].iter().map(|l| l.queue.len() as u32).collect())
    }

    /// 某路口每條車道前 [`Dest::HEAD_DESTS`] 台車的去向（[`Dest::pack`] 打包），順序同 [`Self::lane_queues`]。
    pub fn lane_heads(&self, junction: Junction) -> [Vec<u16>; 4] {
        let j = &self.junctions[junction.index()];
        std::array::from_fn(|a| {
            j.lanes[a]
                .iter()
                .map(|l| Dest::pack(l.queue.iter().map(|v| v.dest)))
                .collect()
        })
    }

    /// 某路口的總排隊（所有來向所有車道加總）。
    pub fn queue_len(&self, junction: Junction) -> u32 {
        Arm::ALL.iter().map(|&a| self.arm_queue(junction, a)).sum()
    }

    /// 某來向的總排隊。
    pub fn arm_queue(&self, junction: Junction, arm: Arm) -> u32 {
        self.junctions[junction.index()].arm_queue(arm)
    }

    /// 某來向的「關鍵車道」台數：該來向排最長的那條車道。
    pub fn critical_queue(&self, junction: Junction, arm: Arm) -> u32 {
        self.junctions[junction.index()].lanes[arm.index()]
            .iter()
            .map(|l| l.queue.len() as u32)
            .max()
            .unwrap_or(0)
    }

    /// 某路口四個來向各自的關鍵車道台數，依 [`Arm::ALL`] 順序。
    pub fn critical_queues(&self, junction: Junction) -> [u32; 4] {
        Arm::ALL.map(|a| self.critical_queue(junction, a))
    }

    /// 被連接段供車的來向（W.Wb、E.Eb）的排隊台數。
    pub fn link_fed_queue(&self, junction: Junction) -> u32 {
        self.arm_queue(junction, junction.link_fed_arm())
    }

    /// 連接段上行駛中的台數。
    pub fn link_in_transit(&self, link: Link) -> u32 {
        self.links[link.index()].len() as u32
    }

    /// 連接段占用＝行駛中的車＋下游被供車來向的排隊。
    pub fn link_occupancy(&self, link: Link) -> u32 {
        self.link_in_transit(link) + self.link_fed_queue(link.to_junction())
    }

    /// 連接段某方向的容量（台）。
    pub const fn link_capacity(&self, link: Link) -> u32 {
        self.cfg.link_capacity(link)
    }

    /// 連接段是否已滿（占用 ≥ 容量）。
    pub fn link_full(&self, link: Link) -> bool {
        self.link_occupancy(link) >= self.link_capacity(link)
    }

    /// 連接段累計滿載秒數。
    pub fn link_full_seconds(&self, link: Link) -> u32 {
        self.link_full_s[link.index()]
    }

    /// 累計交織衝突次數（兩個路口加總）。
    pub fn weaving_conflicts(&self) -> u64 {
        self.junctions.iter().map(|j| j.weaving_conflicts).sum()
    }

    /// 某路口累計交織衝突次數。
    pub fn weaving_conflicts_at(&self, junction: Junction) -> u64 {
        self.junctions[junction.index()].weaving_conflicts
    }

    /// 某路口目前的下匝道溢出台數：下匝道各車道排隊超過每車道停等區容量的部分加總。
    pub fn ramp_overflow(&self, junction: Junction) -> u32 {
        let queues: Vec<u32> = self.junctions[junction.index()].lanes[Arm::OffRamp.index()]
            .iter()
            .map(|l| l.queue.len() as u32)
            .collect();
        overflow_of(&queues, self.cfg.ramp_storage_per_lane())
    }

    /// 某路口累計匝道溢出秒數（溢出台數 > 0 的秒數，「回堵到國道」的秒數）。
    pub fn ramp_overflow_seconds(&self, junction: Junction) -> u32 {
        self.junctions[junction.index()].ramp_overflow_s
    }

    /// 某路口匝道溢出台數的歷史最大值。
    pub fn max_ramp_overflow(&self, junction: Junction) -> u32 {
        self.junctions[junction.index()].max_ramp_overflow
    }

    pub fn stats(&self, junction: Junction) -> JunctionStats {
        self.junctions[junction.index()].stats
    }

    /// 某路口各時相的有效需求（智慧配時用）：時相**主要動線**所在的車道（混合車道整條算）中，
    /// 排最長的車道台數；但**通往連接段、而連接段已滿**的車道不算（隊首被擋，綠燈給了也走不了；回堵感知）。
    pub fn phase_demands(&self, junction: Junction, layout: Layout) -> Vec<u32> {
        let blocked = self.link_full(junction.out_link());
        phases(junction, layout)
            .iter()
            .map(|p| {
                primary_lanes(junction, p)
                    .into_iter()
                    .map(|(arm, li)| {
                        (
                            arm,
                            &self.junctions[junction.index()].lanes[arm.index()][li],
                        )
                    })
                    .filter(|(arm, lane)| {
                        let head_blocked = blocked
                            && lane.queue.front().is_some_and(|v| {
                                v.kind == VehicleKind::Car && leads_to_link(junction, *arm, v.dest)
                            });
                        !head_blocked
                    })
                    .map(|(_, l)| l.queue.len() as u32)
                    .max()
                    .unwrap_or(0)
            })
            .collect()
    }

    /// 目前的救護車（同時最多一台）。
    pub fn ambulance(&self) -> Option<AmbulanceStatus> {
        let a = self.ambulance?;
        if let Some(ap) = a.approaching {
            return Some(AmbulanceStatus {
                id: a.id,
                direction: a.direction,
                elapsed_s: self.now_s - a.spawned_s,
                junction: Some(ap.junction),
                approach_s: ap.arrive_s.saturating_sub(self.now_s).max(1),
            });
        }
        let junction = Junction::ALL.into_iter().find(|j| {
            self.junctions[j.index()]
                .lanes
                .iter()
                .flatten()
                .any(|l| l.queue.iter().any(|v| v.id == a.id))
        });
        Some(AmbulanceStatus {
            id: a.id,
            direction: a.direction,
            elapsed_s: self.now_s - a.spawned_s,
            junction,
            approach_s: 0,
        })
    }

    /// 目前還在排隊的所有車（含等待中的救護車），依路口、來向、車道、再依隊伍順序（隊首在前）列出。
    ///
    /// 唯讀。實驗結束時用它（加上 [`Self::link_vehicles`]）把「還沒離開系統」的車也記進逐台紀錄。
    pub fn queued_vehicles(&self) -> Vec<(Junction, Arm, Vehicle)> {
        let mut out = Vec::new();
        for j in Junction::ALL {
            for arm in Arm::ALL {
                for lane in &self.junctions[j.index()].lanes[arm.index()] {
                    out.extend(lane.queue.iter().map(|v| (j, arm, *v)));
                }
            }
        }
        out
    }

    /// 接近停止線中的救護車（還沒排進任何車道）：(路口, 來向, 車)。實驗結束時用它把「還在路上」的救護車也記下來。
    pub fn approaching_ambulance(&self) -> Option<(Junction, Arm, Vehicle)> {
        let ap = self.ambulance?.approaching?;
        Some((ap.junction, ap.arm, ap.vehicle))
    }

    /// 某連接段上行駛中的車。
    pub fn link_vehicles(&self, link: Link) -> Vec<Vehicle> {
        self.links[link.index()].iter().map(|t| t.vehicle).collect()
    }

    /// 目前 6 個進入點的實際到達率（輛/秒）= 每車道率 × 該來向車道數 × 車流量倍率，順序同 [`ENTRY_POINTS`]。
    /// 突發壅塞期間 W.Offramp 用 `surge_lambda`。
    pub fn arrival_rates(&self) -> [f64; 6] {
        #[cfg(test)]
        if let Some(r) = self.rate_override {
            return r;
        }
        let mut per_lane = self.scenario.base_rates();
        if self.scenario == Scenario::Surge && self.surge_left_s > 0 {
            per_lane[entry_index(Junction::W, Arm::OffRamp).unwrap_or(2)] = self.cfg.surge_lambda;
        }
        std::array::from_fn(|i| {
            let (j, a) = ENTRY_POINTS[i];
            per_lane[i] * demand_lanes(j, a) as f64 * self.cfg.entry_share(j, a) * self.cfg.volume
        })
    }

    // ---- 救護車 ----

    /// 救護車出現：從路線起點開進來，經 [`SimConfig::ambulance_approach_s`] 秒到停止線並排進隊首。
    /// `NorthSouth` 走 W 下匝道 0 號車道、去向平面道路；
    /// `EastWest` 走 W 中正一路東行 0 號車道、一路往東（經連接段到 E.Eb）。
    /// 已有救護車時不重複加入。
    pub fn spawn_ambulance(&mut self, direction: Direction) -> Option<u64> {
        if self.ambulance.is_some() {
            return None;
        }
        let (arm, dest, class) = match direction {
            Direction::NorthSouth => (Arm::OffRamp, Dest::Surface, RouteClass::WOffRampStraight),
            Direction::EastWest => (Arm::Eb, Dest::East, RouteClass::WEb),
        };
        let id = self.take_id();
        let arrive_s = self.now_s + self.cfg.ambulance_approach_s;
        let vehicle = Vehicle {
            id,
            kind: VehicleKind::Ambulance,
            class,
            origin_s: self.now_s,
            // 到達停止線的時間：等燈秒數從這裡起算，不含接近的那段
            arrival_s: arrive_s,
            waited_s: 0,
            dest,
            next_dest: Dest::East,
            lane: 0,
        };
        let approach = Approach {
            vehicle,
            junction: Junction::W,
            arm,
            lane: 0,
            arrive_s,
        };
        let approaching = if self.cfg.ambulance_approach_s == 0 {
            self.land_ambulance(approach);
            None
        } else {
            Some(approach)
        };
        self.ambulance = Some(AmbulanceState {
            id,
            direction,
            spawned_s: self.now_s,
            approaching,
        });
        Some(id)
    }

    /// 接近中的救護車到了停止線：排進隊首。
    fn land_ambulance(&mut self, a: Approach) {
        self.junctions[a.junction.index()].lanes[a.arm.index()][a.lane]
            .queue
            .push_front(a.vehicle);
    }

    // ---- 推進一秒 ----

    /// 推進一秒。`signals` 是兩個路口（依 [`Junction::index`]）這一秒的放行指令；
    /// 放行為空表示不放行（紅燈、黃燈、全紅、行人時相，或 Pi 與 controller 失聯）。
    pub fn tick(&mut self, signals: &[ReleaseSignal; 2]) -> TickOutput {
        let t = self.now_s;
        let mut out = TickOutput {
            time_s: t,
            ..TickOutput::default()
        };

        // 0. 連接段：行駛時間到了的車排進下游路口
        for link in Link::ALL {
            while self.links[link.index()]
                .front()
                .is_some_and(|x| x.ready_s <= t)
            {
                if let Some(x) = self.links[link.index()].pop_front() {
                    self.arrive_from_link(link, x.vehicle, t);
                }
            }
        }

        // 1. 到達：6 個進入點固定順序各抽一次，序列只跟種子與情境有關；
        //    每台車的路線用另一條串流抽，不擾動到達台數
        let rates = self.arrival_rates();
        for (i, &(j, arm)) in ENTRY_POINTS.iter().enumerate() {
            let n = self.arrivals_rng.poisson(rates[i]);
            out.arrivals[i] = n;
            for _ in 0..n {
                self.spawn_car(j, arm, t);
            }
        }

        // 2. 隨機事件：每個 tick 固定抽三次，不論有沒有啟用，讓序列對齊
        let ped_roll = self.events_rng.next_f64();
        let amb_roll = self.events_rng.next_f64();
        let amb_dir_roll = self.events_rng.next_f64();
        if ped_roll < self.cfg.random_pedestrian_per_s {
            out.events.push(SimEvent::PedestrianButton);
        }
        if amb_roll < self.cfg.random_ambulance_per_s {
            let direction = if amb_dir_roll < 0.5 {
                Direction::NorthSouth
            } else {
                Direction::EastWest
            };
            if let Some(id) = self.spawn_ambulance(direction) {
                out.events
                    .push(SimEvent::AmbulanceApproaching { direction, id });
            }
        }

        // 3. 放行：每條車道各自計時
        self.release(signals, t, &mut out);

        // 4. 統計與時間推進
        for link in Link::ALL {
            if self.link_full(link) {
                self.link_full_s[link.index()] += 1;
            }
        }
        for j in Junction::ALL {
            let total = self.queue_len(j);
            let st = &mut self.junctions[j.index()].stats;
            st.max_queue = st.max_queue.max(total);
        }
        // 接近中的救護車：到達時間到了就排進停止線隊首（這一秒結束時；下一秒起可放行）
        if let Some(ap) = self.ambulance.and_then(|a| a.approaching)
            && t + 1 >= ap.arrive_s
        {
            self.land_ambulance(ap);
            if let Some(a) = self.ambulance.as_mut() {
                a.approaching = None;
            }
        }
        // 下匝道溢出（回堵到國道）：每一秒各路口算一次
        for j in Junction::ALL {
            let overflow = self.ramp_overflow(j);
            out.ramp_overflow[j.index()] = overflow;
            let js = &mut self.junctions[j.index()];
            if overflow > 0 {
                js.ramp_overflow_s += 1;
            }
            js.max_ramp_overflow = js.max_ramp_overflow.max(overflow);
        }
        if self.surge_left_s > 0 {
            self.surge_left_s -= 1;
            if self.surge_left_s == 0 {
                self.scenario = Scenario::PeakAsymmetric;
                out.events.push(SimEvent::SurgeEnded);
            }
        }
        self.now_s += 1;
        out
    }

    fn release(&mut self, signals: &[ReleaseSignal; 2], t: u32, out: &mut TickOutput) {
        let cap = self.cfg.max_headway();
        let layout = self.cfg.layout;

        // 每個來向有沒有交織動線的車在排隊：這一秒開始放行前先看，不受同秒放行順序影響
        let crossing_queued: [[bool; 4]; 2] = Junction::ALL.map(|j| {
            Arm::ALL.map(|arm| {
                self.junctions[j.index()].lanes[arm.index()]
                    .iter()
                    .any(|l| {
                        l.queue
                            .iter()
                            .any(|v| v.kind == VehicleKind::Car && is_crossing(j, arm, v.dest))
                    })
            })
        });

        for j in Junction::ALL {
            let sig = signals[j.index()];
            let ji = j.index();
            let mut crossed = ArmSet::EMPTY;
            let released_arms = sig.release.arms();
            for arm in Arm::ALL {
                // 放行順序：排隊差 3 台以上的，長的先放；差不多長的依秒數輪流（起點每秒換一條車道）。
                // 連接段快滿時剩下的名額只夠一條車道放，永遠讓編號小的先放，編號大的車道就餓死、越排越長，
                // 而新到的車又都挑「比較短」的小編號車道（實測一條 11 台、另兩條 0 台）。
                // 只輪流不夠均衡（實測最大差 4）；純粹長的先放最均衡，但過載恢復實驗會變差
                // （現況智慧 2 小時後佇列升到峰值的 95%），所以兩個混合。
                let n_lanes = lane_count(j, arm);
                let mut order: Vec<usize> = (0..n_lanes).collect();
                order.sort_by_key(|&l| {
                    (
                        std::cmp::Reverse(self.junctions[ji].lanes[arm.index()][l].queue.len() / 3),
                        (l + t as usize) % n_lanes.max(1),
                    )
                });
                for li in order {
                    let lane = &mut self.junctions[ji].lanes[arm.index()][li];
                    // 這條車道有沒有任何一條動線在放行；沒有就歸零，下次亮起第一輛要等一個間隔
                    let open = lane_dests(j, arm)[li]
                        .iter()
                        .any(|&d| sig.release.contains(arm, d));
                    if !open {
                        lane.since_release_s = 0;
                        continue;
                    }
                    lane.since_release_s = (lane.since_release_s + 1).min(cap);
                    let since = lane.since_release_s;
                    let Some(front) = lane.queue.front().copied() else {
                        continue;
                    };

                    // 隊首車的動線沒有放行：整條車道被擋（混合車道被前車擋住）
                    if !sig.release.contains(arm, front.dest) {
                        continue;
                    }

                    // 救護車在隊首且放行中：立刻通過，不受放行間隔、連接段容量限制
                    if front.kind == VehicleKind::Ambulance {
                        lane.queue.pop_front();
                        self.depart(j, arm, li, front, t, out);
                        continue;
                    }

                    // 行人觸動：W 的兩條右轉動線停止，路口其他動線照常
                    if sig.ped_hold
                        && j == Junction::W
                        && matches!(arm, Arm::Frontage | Arm::OffRamp)
                        && front.dest == Dest::West
                    {
                        lane.since_release_s = 0;
                        continue;
                    }

                    let mut need = self.cfg.base_headway(j, arm, front.dest);
                    if layout == Layout::Before
                        && is_crossing(j, arm, front.dest)
                        && let Some(partner) = crossing_partner(arm)
                        && released_arms.contains(partner)
                        && crossing_queued[ji][partner.index()]
                    {
                        need = need.max(self.cfg.weave_headway_s);
                    }
                    if since < need {
                        continue;
                    }

                    // 連接段已滿：通往連接段的車不能放行（FIFO，整條車道被擋）
                    if leads_to_link(j, arm, front.dest)
                        && self.link_occupancy(j.out_link()) >= self.link_capacity(j.out_link())
                    {
                        continue;
                    }

                    let lane = &mut self.junctions[ji].lanes[arm.index()][li];
                    lane.queue.pop_front();
                    lane.since_release_s = 0;
                    if is_crossing(j, arm, front.dest) {
                        crossed = crossed.union(ArmSet::of(arm));
                    }
                    self.depart(j, arm, li, front, t, out);
                }
            }
            if crossed.contains(Arm::Frontage) && crossed.contains(Arm::OffRamp) {
                self.junctions[ji].weaving_conflicts += 1;
                out.weaving_conflicts += 1;
            }
        }
    }

    /// 一台車駛離停止線：記錄、更新統計；通往連接段的進連接段。
    fn depart(
        &mut self,
        j: Junction,
        arm: Arm,
        lane: usize,
        mut v: Vehicle,
        t: u32,
        out: &mut TickOutput,
    ) {
        let wait = t - v.arrival_s;
        v.waited_s += wait;
        let to_link = leads_to_link(j, arm, v.dest);
        if v.kind == VehicleKind::Car {
            let st = &mut self.junctions[j.index()].stats;
            st.passed += 1;
            st.total_wait_s += u64::from(wait);
        } else if let Some(a) = self.ambulance {
            out.events.push(SimEvent::AmbulancePassed {
                direction: a.direction,
                junction: j,
                id: v.id,
                waited_s: wait,
                is_final: !to_link,
            });
            if !to_link {
                self.ambulance = None;
            }
        }
        out.departures.push(Departure {
            id: v.id,
            junction: j,
            arm,
            lane: lane as u8,
            dest: v.dest,
            kind: v.kind,
            class: v.class,
            wait_s: wait,
            total_wait_s: v.waited_s,
            origin_s: v.origin_s,
            departure_s: t,
            is_final: !to_link,
        });
        if to_link {
            self.links[j.out_link().index()].push_back(InTransit {
                vehicle: v,
                ready_s: t + self.cfg.link_travel_s,
            });
        }
    }

    /// 連接段行駛完的車排進下游路口被供車的來向。
    fn arrive_from_link(&mut self, link: Link, mut v: Vehicle, t: u32) {
        let j = link.to_junction();
        let arm = j.link_fed_arm();
        v.arrival_s = t;
        v.dest = v.next_dest;
        self.junctions[j.index()].stats.arrived += u64::from(v.kind == VehicleKind::Car);
        if v.kind == VehicleKind::Ambulance {
            // 救護車停在能走它去向的車道的隊首（前車讓道）
            let lane = lanes_for(j, arm, v.dest).first().copied().unwrap_or(0);
            v.lane = lane as u8;
            self.junctions[j.index()].lanes[arm.index()][lane]
                .queue
                .push_front(v);
        } else {
            let lane = self.pick_lane(j, arm, v.dest);
            v.lane = lane as u8;
            self.junctions[j.index()].lanes[arm.index()][lane]
                .queue
                .push_back(v);
        }
    }

    /// 外部進入點到達一台車：抽完整條路線、排進隊伍最短的可走車道。
    fn spawn_car(&mut self, j: Junction, arm: Arm, t: u32) {
        let id = self.take_id();
        let (dest, next_dest) = self.draw_route(j, arm);
        let class = route_class(j, arm, dest).unwrap_or(RouteClass::WEb);
        let lane = self.pick_lane(j, arm, dest);
        self.junctions[j.index()].lanes[arm.index()][lane]
            .queue
            .push_back(Vehicle {
                id,
                kind: VehicleKind::Car,
                class,
                origin_s: t,
                arrival_s: t,
                waited_s: 0,
                dest,
                next_dest,
                lane: lane as u8,
            });
        self.junctions[j.index()].stats.arrived += 1;
    }

    /// 為一台新到達的車抽整條路線：第一個路口的去向，以及（若進連接段）下游路口的去向。
    /// 每台固定抽兩個數。
    fn draw_route(&mut self, j: Junction, arm: Arm) -> (Dest, Dest) {
        let u1 = self.routes_rng.next_f64();
        let u2 = self.routes_rng.next_f64();
        let dest = draw_dest(&self.cfg.route_probs(j, arm), u1);
        let next = if leads_to_link(j, arm, dest) {
            let down = j.other();
            draw_dest(&self.cfg.route_probs(down, down.link_fed_arm()), u2)
        } else {
            dest
        };
        (dest, next)
    }

    /// 去向對應的車道：可走的車道裡選隊伍最短的，同長選編號小的。
    fn pick_lane(&self, j: Junction, arm: Arm, dest: Dest) -> usize {
        lane_dests(j, arm)
            .iter()
            .enumerate()
            .filter(|(_, dests)| dests.contains(&dest))
            .min_by_key(|(i, _)| {
                (
                    self.junctions[j.index()].lanes[arm.index()][*i].queue.len(),
                    *i,
                )
            })
            .map_or(0, |(i, _)| i)
    }

    fn take_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// 測試用：直接把一台車排進指定來向（依去向挑車道，與正常到達相同），回傳車輛編號。
    /// 通往連接段的車下游直行；不是進入點的來向（W.Wb、E.Eb）類別隨便給。
    #[cfg(test)]
    fn place(&mut self, j: Junction, arm: Arm, dest: Dest) -> u64 {
        let id = self.take_id();
        let t = self.now_s;
        let class = route_class(j, arm, dest).unwrap_or(RouteClass::WEb);
        let lane = self.pick_lane(j, arm, dest);
        self.junctions[j.index()].lanes[arm.index()][lane]
            .queue
            .push_back(Vehicle {
                id,
                kind: VehicleKind::Car,
                class,
                origin_s: t,
                arrival_s: t,
                waited_s: 0,
                dest,
                next_dest: dest,
                lane: lane as u8,
            });
        self.junctions[j.index()].stats.arrived += 1;
        id
    }
}

/// 依累積機率抽去向（`u` 在 [0,1)）；浮點誤差造成沒抽中時取最後一個。
fn draw_dest(probs: &[(Dest, f64)], u: f64) -> Dest {
    let mut acc = 0.0;
    for &(d, p) in probs {
        acc += p;
        if u < acc {
            return d;
        }
    }
    probs.last().map_or(Dest::Surface, |&(d, _)| d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geo::{LEFT_PHASE_KEY, is_left_turn};
    use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

    fn sim(seed: u64, scenario: Scenario) -> Interchange {
        Interchange::new(SimConfig::default(), seed, scenario)
    }

    /// 沒有隨機到達的交流道，手動排車用。
    fn empty(cfg: SimConfig) -> Interchange {
        let mut s = Interchange::new(cfg, 1, Scenario::OffPeakBalanced);
        s.rate_override = Some([0.0; 6]);
        s
    }

    /// 救護車一出現就在停止線（接近秒數 0）：測試排隊與放行時不想算接近的那一段。
    fn no_approach() -> SimConfig {
        SimConfig {
            ambulance_approach_s: 0,
            ..SimConfig::default()
        }
    }

    fn cfg_layout(layout: Layout) -> SimConfig {
        SimConfig {
            layout,
            ..SimConfig::default()
        }
    }

    /// 放行這些來向的全部動線。W、E 的動線表只有去向不同（往西／往東），聯集對任一路口都等於它自己的動線。
    fn rel_moves(arms: &[Arm]) -> MoveSet {
        arms.iter().fold(MoveSet::EMPTY, |acc, &a| {
            acc.union(MoveSet::from_arm(Junction::W, a))
                .union(MoveSet::from_arm(Junction::E, a))
        })
    }

    fn rel(arms: &[Arm]) -> ReleaseSignal {
        ReleaseSignal {
            release: rel_moves(arms),
            ped_hold: false,
        }
    }

    /// 簡單的固定號誌：每個時相輪流綠燈 30 秒，中間 4 秒不放行；兩個路口同步。
    fn program(t: u32, layout: Layout) -> [ReleaseSignal; 2] {
        let slot = 34u32;
        let cycle = slot * phases(Junction::W, layout).len() as u32;
        let p = ((t % cycle) / slot) as usize;
        Junction::ALL.map(|j| ReleaseSignal {
            release: if t % slot < 30 {
                phases(j, layout)[p].moves
            } else {
                MoveSet::EMPTY
            },
            ped_hold: false,
        })
    }

    fn all_released() -> [ReleaseSignal; 2] {
        [rel(&Arm::ALL); 2]
    }

    fn run(
        s: &mut Interchange,
        ticks: u32,
        mut f: impl FnMut(u32) -> [ReleaseSignal; 2],
    ) -> Vec<TickOutput> {
        (0..ticks).map(|_| s.tick(&f(s.now_s()))).collect()
    }

    fn departure_times(outs: &[TickOutput], j: Junction, arm: Arm, dest: Dest) -> Vec<u32> {
        outs.iter()
            .flat_map(|o| &o.departures)
            .filter(|d| d.junction == j && d.arm == arm && d.dest == dest)
            .map(|d| d.departure_s)
            .collect()
    }

    // ---- 到達 ----

    #[test]
    fn 同種子兩次結果逐筆相同() {
        let go = |seed| {
            let mut s = sim(seed, Scenario::PeakAsymmetric);
            run(&mut s, 800, |t| program(t, Layout::Before))
        };
        assert_eq!(go(2026), go(2026));
        assert_ne!(go(2026), go(2027));
    }

    #[test]
    fn 到達序列不受號誌影響() {
        // 對照實驗的前提：兩種配時看到的是同一批車（含路線）
        let arrivals = |layout: Layout| {
            let mut s = sim(99, Scenario::PeakAsymmetric);
            run(&mut s, 800, |t| program(t, layout))
                .iter()
                .map(|o| o.arrivals)
                .collect::<Vec<_>>()
        };
        assert_eq!(arrivals(Layout::Before), arrivals(Layout::After));

        // 同一台車的路線類別與去向也一樣（車道會因隊伍長短而不同，所以不比車道）
        let routes = |layout: Layout| {
            let mut s = sim(99, Scenario::PeakAsymmetric);
            let mut seen = BTreeMap::new();
            for t in 0..800 {
                s.tick(&program(t, layout));
                for (_, _, v) in s.queued_vehicles() {
                    seen.entry(v.id).or_insert((v.class, v.dest, v.next_dest));
                }
            }
            seen
        };
        let (a, b) = (routes(Layout::Before), routes(Layout::After));
        assert!(a.len() > 500);
        for (id, route) in &a {
            if let Some(other) = b.get(id) {
                assert_eq!(route.0, other.0, "車 {id} 路線類別");
                assert_eq!(route.2, other.2, "車 {id} 下游去向");
            }
        }
    }

    #[test]
    fn 到達率等於每車道率乘基準車道數乘倍率() {
        let s = sim(1, Scenario::PeakAsymmetric);
        // 順序：W.Eb、W.Frontage、W.OffRamp、E.Wb、E.Frontage、E.OffRamp。
        // 基準車道數是照圖面調整車道之前的 4／3／3／4／3／3（整個來向的需求量不跟著車道數變）；
        // E.Wb 禁止左右轉，原本會右轉的 15% 不從這裡進來
        let r = s.arrival_rates();
        let expect = [
            0.0782 * 4.0,
            0.0782 * 3.0,
            0.0938 * 3.0,
            0.0782 * 4.0 * (1.0 - 0.15),
            0.0391 * 3.0,
            0.0469 * 3.0,
        ];
        for (a, b) in r.iter().zip(expect) {
            assert!((a - b).abs() < 1e-12, "{a} vs {b}");
        }

        let cfg = SimConfig {
            volume: 1.5,
            ..SimConfig::default()
        };
        let s2 = Interchange::new(cfg, 1, Scenario::PeakAsymmetric);
        for (a, b) in s2.arrival_rates().iter().zip(expect) {
            assert!((a - b * 1.5).abs() < 1e-12);
        }

        // 實測平均接近設定（不放行，只看到達）
        for volume in [1.0, 2.0] {
            let cfg = SimConfig {
                volume,
                ..SimConfig::default()
            };
            let mut s = Interchange::new(cfg, 7, Scenario::PeakAsymmetric);
            let n = 20_000u32;
            let mut sum = [0u64; 6];
            for _ in 0..n {
                let o = s.tick(&[ReleaseSignal::NONE; 2]);
                for (acc, a) in sum.iter_mut().zip(o.arrivals) {
                    *acc += u64::from(a);
                }
            }
            for (i, total) in sum.iter().enumerate() {
                let mean = *total as f64 / f64::from(n);
                let want = expect[i] * volume;
                assert!(
                    (mean - want).abs() / want < 0.05,
                    "進入點 {i} 倍率 {volume}：實測 {mean} 預期 {want}"
                );
            }
        }
    }

    #[test]
    fn 去向比例接近設定() {
        // 全部放行，讓每台車都走完第一個停止線；統計第一個停止線的去向
        let mut s = sim(31, Scenario::PeakAsymmetric);
        let outs = run(&mut s, 30_000, |_| all_released());
        let mut count: HashMap<(Junction, Arm, Dest), u32> = HashMap::new();
        for d in outs.iter().flat_map(|o| &o.departures) {
            if entry_index(d.junction, d.arm).is_some() {
                *count.entry((d.junction, d.arm, d.dest)).or_default() += 1;
            }
        }
        let frac = |j, arm, dest: Dest| {
            let total: u32 = Dest::ALL
                .iter()
                .map(|d| count.get(&(j, arm, *d)).copied().unwrap_or(0))
                .sum();
            f64::from(count.get(&(j, arm, dest)).copied().unwrap_or(0)) / f64::from(total)
        };
        let close = |a: f64, b: f64| assert!((a - b).abs() < 0.02, "{a} vs {b}");
        close(frac(Junction::W, Arm::OffRamp, Dest::West), 0.60);
        close(frac(Junction::E, Arm::OffRamp, Dest::East), 0.60);
        close(frac(Junction::W, Arm::Frontage, Dest::OnRamp), 0.75);
        close(frac(Junction::W, Arm::Frontage, Dest::West), 0.05);
        close(frac(Junction::W, Arm::Frontage, Dest::Surface), 0.20);
        close(frac(Junction::E, Arm::Frontage, Dest::East), 0.05);
        close(frac(Junction::W, Arm::Eb, Dest::Surface), 0.15);
        // E.Wb 禁止左右轉：全部直行；下匝道直左車道的左轉比例是假設值 12%（從直行的部分扣）
        close(frac(Junction::E, Arm::Wb, Dest::West), 1.0);
        close(frac(Junction::W, Arm::OffRamp, Dest::East), 0.12);
        close(frac(Junction::E, Arm::OffRamp, Dest::West), 0.12);
        close(frac(Junction::W, Arm::OffRamp, Dest::Surface), 0.28);
        // 連接段過來的車在下游路口也用同一比例
        let down_total: u32 = Dest::ALL
            .iter()
            .map(|d| count_fed(&outs, Junction::E, *d))
            .sum();
        let down_surface = count_fed(&outs, Junction::E, Dest::Surface);
        close(f64::from(down_surface) / f64::from(down_total), 0.15);
    }

    fn count_fed(outs: &[TickOutput], j: Junction, dest: Dest) -> u32 {
        outs.iter()
            .flat_map(|o| &o.departures)
            .filter(|d| d.junction == j && d.arm == j.link_fed_arm() && d.dest == dest)
            .count() as u32
    }

    #[test]
    fn 進入車道選隊伍最短的可走車道() {
        let mut s = empty(SimConfig::default());
        for _ in 0..4 {
            s.place(Junction::W, Arm::Eb, Dest::East);
        }
        assert_eq!(
            s.lane_queues(Junction::W)[Arm::Eb.index()],
            vec![2, 1, 1, 0, 0]
        );
        // 往平面道路（右轉）只能走最右兩條右轉專用車道，輪流排
        s.place(Junction::W, Arm::Eb, Dest::Surface);
        s.place(Junction::W, Arm::Eb, Dest::Surface);
        s.place(Junction::W, Arm::Eb, Dest::Surface);
        assert_eq!(
            s.lane_queues(Junction::W)[Arm::Eb.index()],
            vec![2, 1, 1, 2, 1]
        );
        // 下匝道往西：L1、L2 輪流
        for _ in 0..3 {
            s.place(Junction::W, Arm::OffRamp, Dest::West);
        }
        assert_eq!(
            s.lane_queues(Junction::W)[Arm::OffRamp.index()],
            vec![0, 2, 1]
        );
    }

    // ---- 交織與匯入 ----

    fn intervals(times: &[u32]) -> Vec<u32> {
        times.windows(2).map(|w| w[1] - w[0]).collect()
    }

    /// 某來向某去向每條車道各自的駛離時間序列。
    fn per_lane_times(outs: &[TickOutput], j: Junction, arm: Arm, dest: Dest) -> Vec<Vec<u32>> {
        let mut by_lane: BTreeMap<u8, Vec<u32>> = BTreeMap::new();
        for d in outs.iter().flat_map(|o| &o.departures) {
            if d.junction == j && d.arm == arm && d.dest == dest {
                by_lane.entry(d.lane).or_default().push(d.departure_s);
            }
        }
        by_lane.into_values().collect()
    }

    #[test]
    fn 現況兩股同時放行_交織動線間隔四秒_衝突增加() {
        let mut s = empty(cfg_layout(Layout::Before));
        for _ in 0..6 {
            s.place(Junction::W, Arm::OffRamp, Dest::West);
            s.place(Junction::W, Arm::Frontage, Dest::OnRamp);
        }
        let outs = run(&mut s, 12, |_| {
            [rel(&[Arm::Frontage, Arm::OffRamp]), ReleaseSignal::NONE]
        });
        for (arm, dest) in [(Arm::OffRamp, Dest::West), (Arm::Frontage, Dest::OnRamp)] {
            let lanes = per_lane_times(&outs, Junction::W, arm, dest);
            assert_eq!(lanes.len(), 2);
            for times in lanes {
                assert_eq!(times, vec![3, 7, 11], "{arm:?}");
            }
        }
        // 3、7、11 秒兩股同時駛離
        assert_eq!(s.weaving_conflicts(), 3);
        assert_eq!(s.weaving_conflicts_at(Junction::W), 3);
        assert_eq!(s.weaving_conflicts_at(Junction::E), 0);
        assert_eq!(outs.iter().map(|o| o.weaving_conflicts).sum::<u32>(), 3);
    }

    #[test]
    fn 現況只有一股有交織動線的車_間隔不加長() {
        // 只有下匝道右轉有車：右轉匯入間隔 3 秒，不是 4 秒
        let mut s = empty(cfg_layout(Layout::Before));
        for _ in 0..8 {
            s.place(Junction::W, Arm::OffRamp, Dest::West);
        }
        let outs = run(&mut s, 12, |_| {
            [rel(&[Arm::Frontage, Arm::OffRamp]), ReleaseSignal::NONE]
        });
        for times in per_lane_times(&outs, Junction::W, Arm::OffRamp, Dest::West) {
            assert_eq!(times, vec![2, 5, 8, 11]);
        }
        assert_eq!(s.weaving_conflicts(), 0);

        // 只有平面側車道上國道有車：一般間隔 2 秒
        let mut s = empty(cfg_layout(Layout::Before));
        for _ in 0..8 {
            s.place(Junction::W, Arm::Frontage, Dest::OnRamp);
        }
        let outs = run(&mut s, 8, |_| {
            [rel(&[Arm::Frontage, Arm::OffRamp]), ReleaseSignal::NONE]
        });
        for times in per_lane_times(&outs, Junction::W, Arm::Frontage, Dest::OnRamp) {
            assert_eq!(times, vec![1, 3, 5, 7]);
        }
        assert_eq!(s.weaving_conflicts(), 0);
    }

    #[test]
    fn 現況對手來向的交織車走完後_間隔恢復() {
        // 平面側車道只有 1 台上國道、下匝道有 4 台右轉：平面側車道那台走了之後，
        // 下匝道剩下的車不再被加長
        let mut s = empty(cfg_layout(Layout::Before));
        s.place(Junction::W, Arm::Frontage, Dest::OnRamp);
        for _ in 0..6 {
            s.place(Junction::W, Arm::OffRamp, Dest::West);
        }
        let outs = run(&mut s, 12, |_| {
            [rel(&[Arm::Frontage, Arm::OffRamp]), ReleaseSignal::NONE]
        });
        let lanes = per_lane_times(&outs, Junction::W, Arm::OffRamp, Dest::West);
        // 第一台在 3（被加長）；平面側車道那台 3 秒時走了；之後 3 秒一台
        assert_eq!(lanes[0], vec![3, 6, 9]);
        assert_eq!(lanes[1], vec![3, 6, 9]);
    }

    #[test]
    fn 分開時相_兩種配置交織衝突都為零() {
        let mut s = empty(cfg_layout(Layout::After));
        for _ in 0..6 {
            s.place(Junction::W, Arm::OffRamp, Dest::West);
            s.place(Junction::W, Arm::Frontage, Dest::OnRamp);
        }
        let outs = run(&mut s, 40, |t| {
            let arm = if t < 20 { Arm::Frontage } else { Arm::OffRamp };
            [rel(&[arm]), ReleaseSignal::NONE]
        });
        assert_eq!(s.weaving_conflicts(), 0);
        // 右轉匯入間隔 2 秒（改善後）
        let lanes = per_lane_times(&outs, Junction::W, Arm::OffRamp, Dest::West);
        for times in lanes {
            assert_eq!(intervals(&times), vec![2, 2]);
        }
        // 整個模擬跑一段，用真實的三時相號誌也是 0
        let mut s = sim(5, Scenario::PeakAsymmetric);
        run(&mut s, 2000, |t| program(t, Layout::After));
        assert_eq!(s.weaving_conflicts(), 0);
        // 現況也是分開放（平面側車道、下匝道各一個時相），交織衝突為 0；
        // 上面「兩股同時放行」的測試證明機制本身還在，只是正常的號誌不會再觸發它
        let mut s = sim(5, Scenario::PeakAsymmetric);
        run(&mut s, 2000, |t| program(t, Layout::Before));
        assert_eq!(s.weaving_conflicts(), 0, "現況分開放行，交織衝突應為 0");
    }

    #[test]
    fn 右轉匯入間隔_現況三秒_改善後兩秒() {
        let measure = |layout| {
            let mut s = empty(cfg_layout(layout));
            // 平面側車道右轉：非交織動線。右轉有兩條車道，8 台輪流排，每條車道 4 台
            for _ in 0..8 {
                s.place(Junction::W, Arm::Frontage, Dest::West);
            }
            let outs = run(&mut s, 14, |_| [rel(&[Arm::Frontage]), ReleaseSignal::NONE]);
            per_lane_times(&outs, Junction::W, Arm::Frontage, Dest::West)
        };
        assert_eq!(measure(Layout::Before), vec![vec![2, 5, 8, 11]; 2]);
        assert_eq!(measure(Layout::After), vec![vec![1, 3, 5, 7]; 2]);

        // E 路口同樣規則（右轉往東）
        let mut s = empty(cfg_layout(Layout::Before));
        for _ in 0..3 {
            s.place(Junction::E, Arm::OffRamp, Dest::East);
        }
        let outs = run(&mut s, 12, |_| [ReleaseSignal::NONE, rel(&[Arm::OffRamp])]);
        let lanes = per_lane_times(&outs, Junction::E, Arm::OffRamp, Dest::East);
        assert_eq!(lanes[0], vec![2, 5]);
    }

    // ---- 行人 ----

    #[test]
    fn 行人觸動_兩條右轉動線停止_其他動線照放() {
        let setup = || {
            let mut s = empty(cfg_layout(Layout::After));
            s.place(Junction::W, Arm::OffRamp, Dest::Surface);
            s.place(Junction::W, Arm::OffRamp, Dest::West);
            s.place(Junction::W, Arm::Frontage, Dest::OnRamp);
            s.place(Junction::W, Arm::Frontage, Dest::West);
            s
        };
        let sig = |hold: bool| {
            [
                ReleaseSignal {
                    release: rel_moves(&[Arm::Frontage, Arm::OffRamp]),
                    ped_hold: hold,
                },
                ReleaseSignal::NONE,
            ]
        };

        let mut s = setup();
        let outs = run(&mut s, 10, |_| sig(true));
        assert_eq!(
            departure_times(&outs, Junction::W, Arm::OffRamp, Dest::West),
            Vec::<u32>::new()
        );
        assert_eq!(
            departure_times(&outs, Junction::W, Arm::Frontage, Dest::West),
            Vec::<u32>::new()
        );
        assert_eq!(
            departure_times(&outs, Junction::W, Arm::OffRamp, Dest::Surface).len(),
            1
        );
        assert_eq!(
            departure_times(&outs, Junction::W, Arm::Frontage, Dest::OnRamp).len(),
            1
        );
        // hold 結束後放行（第一台再等一個間隔）
        let outs = run(&mut s, 4, |_| sig(false));
        assert_eq!(
            departure_times(&outs, Junction::W, Arm::OffRamp, Dest::West).len(),
            1
        );
        assert_eq!(
            departure_times(&outs, Junction::W, Arm::Frontage, Dest::West).len(),
            1
        );

        // 沒有 hold：全部放行
        let mut s = setup();
        let outs = run(&mut s, 10, |_| sig(false));
        assert_eq!(outs.iter().map(|o| o.departures.len()).sum::<usize>(), 4);
    }

    #[test]
    fn 行人觸動只影響_w_路口() {
        let mut s = empty(cfg_layout(Layout::After));
        s.place(Junction::E, Arm::OffRamp, Dest::East);
        let hold = ReleaseSignal {
            release: rel_moves(&[Arm::OffRamp]),
            ped_hold: true,
        };
        let outs = run(&mut s, 5, |_| [ReleaseSignal::NONE, hold]);
        assert_eq!(
            departure_times(&outs, Junction::E, Arm::OffRamp, Dest::East).len(),
            1
        );
    }

    // ---- 連接段 ----

    #[test]
    fn 連接段行駛時間_w_離開後第八秒進_e_排隊() {
        let mut s = empty(SimConfig::default());
        s.place(Junction::W, Arm::Eb, Dest::East);
        let mut outs = Vec::new();
        for t in 0..=9 {
            let o = s.tick(&[rel(&[Arm::Eb]), ReleaseSignal::NONE]);
            if t == 1 {
                // 放行間隔 2 秒：第 1 秒（0 起算）駛離停止線，進連接段
                assert_eq!(o.departures.len(), 1);
                assert!(!o.departures[0].is_final);
                assert_eq!(s.link_in_transit(Link::Eastbound), 1);
                assert_eq!(s.link_occupancy(Link::Eastbound), 1);
            }
            if t == 8 {
                assert_eq!(s.link_in_transit(Link::Eastbound), 1, "第 8 秒還在路上");
                assert_eq!(s.link_fed_queue(Junction::E), 0);
            }
            if t == 9 {
                assert_eq!(s.link_in_transit(Link::Eastbound), 0);
                assert_eq!(s.link_fed_queue(Junction::E), 1, "離開後第 8 秒進排隊");
                assert_eq!(s.link_occupancy(Link::Eastbound), 1);
            }
            outs.push(o);
        }
        // 到站車輛的等待秒數從 E 的停止線重新算
        let v = s.queued_vehicles();
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].0, Junction::E);
        assert_eq!(v[0].1, Arm::Eb);
        assert_eq!(v[0].2.arrival_s, 9);
        assert_eq!(v[0].2.origin_s, 0);
        // 去向是下游去向：直行往東，走 E.Eb 的 1 號車道
        assert_eq!(v[0].2.dest, Dest::East);
        assert_eq!(v[0].2.lane, 1);
    }

    #[test]
    fn 連接段占用是行駛中加下游排隊() {
        let mut s = empty(SimConfig::default());
        for _ in 0..3 {
            s.place(Junction::E, Arm::Eb, Dest::East);
        }
        s.place(Junction::W, Arm::Eb, Dest::East);
        s.tick(&[rel(&[Arm::Eb]), ReleaseSignal::NONE]);
        s.tick(&[rel(&[Arm::Eb]), ReleaseSignal::NONE]);
        assert_eq!(s.link_in_transit(Link::Eastbound), 1);
        assert_eq!(s.link_fed_queue(Junction::E), 3);
        assert_eq!(s.link_occupancy(Link::Eastbound), 4);
        // 每車道 120 m ÷ 6.5 m ＝ 18 台（假設值）：東行 3 車道 54 台、西行 4 車道 72 台
        assert_eq!(s.link_capacity(Link::Eastbound), 54);
        assert_eq!(s.link_capacity(Link::Westbound), 72);
        assert_eq!(s.link_occupancy(Link::Westbound), 0);
        assert!(!s.link_full(Link::Eastbound));
    }

    #[test]
    fn 連接段滿載時上游通往連接段的車不放行_其他車道照放() {
        let mut s = empty(SimConfig::default());
        // E.Eb 排 54 台（東行容量）：占用 = 容量
        for _ in 0..54 {
            s.place(Junction::E, Arm::Eb, Dest::East);
        }
        assert!(s.link_full(Link::Eastbound));
        // W.Eb 往東 4 台排在三條直行車道（[2, 1, 1]）；再加一台右轉往平面道路（右轉專用車道 L3，不被往東的車擋住）
        for _ in 0..4 {
            s.place(Junction::W, Arm::Eb, Dest::East);
        }
        s.place(Junction::W, Arm::Eb, Dest::Surface);
        // W.Frontage 往平面道路：不通往連接段，照放
        s.place(Junction::W, Arm::Frontage, Dest::Surface);

        let go = |s: &mut Interchange, n: u32, e_release: bool| {
            run(s, n, |_| {
                [
                    rel(&[Arm::Eb, Arm::Frontage]),
                    if e_release {
                        rel(&[Arm::Eb])
                    } else {
                        ReleaseSignal::NONE
                    },
                ]
            })
        };
        let outs = go(&mut s, 10, false);
        let w_deps: Vec<&Departure> = outs
            .iter()
            .flat_map(|o| &o.departures)
            .filter(|d| d.junction == Junction::W)
            .collect();
        assert_eq!(
            w_deps.len(),
            2,
            "只有平面側車道那台與右轉專用車道那台走得掉"
        );
        assert!(w_deps.iter().all(|d| d.dest == Dest::Surface));
        assert_eq!(s.link_in_transit(Link::Eastbound), 0);
        // 往東的四台全被擋住（直行車道各自 FIFO）；右轉專用車道不受連接段滿載影響
        assert_eq!(
            s.lane_queues(Junction::W)[Arm::Eb.index()],
            vec![2, 1, 1, 0, 0]
        );

        // E 放行後占用降下來，W.Eb 的車才走
        let outs = go(&mut s, 16, true);
        let w_after = outs
            .iter()
            .flat_map(|o| &o.departures)
            .filter(|d| d.junction == Junction::W)
            .count();
        assert_eq!(w_after, 4, "E 排隊消化後 W.Eb 往東四台全數放行");
        assert!(s.link_full_seconds(Link::Eastbound) >= 10);
    }

    #[test]
    fn 連接段滿載時不通往連接段的車道照放() {
        // 往平面道路（右轉）的車排在 W.Eb 的右轉專用車道隊首：滿載時照走
        let mut s = empty(SimConfig::default());
        for _ in 0..54 {
            s.place(Junction::E, Arm::Eb, Dest::East);
        }
        s.place(Junction::W, Arm::Eb, Dest::Surface);
        let outs = run(&mut s, 4, |_| [rel(&[Arm::Eb]), ReleaseSignal::NONE]);
        let n: usize = outs.iter().map(|o| o.departures.len()).sum();
        assert_eq!(n, 1);
        assert!(outs[1].departures[0].is_final);
    }

    #[test]
    fn 西行連接段對稱() {
        let mut s = empty(SimConfig::default());
        s.place(Junction::E, Arm::Wb, Dest::West);
        run(&mut s, 10, |_| [ReleaseSignal::NONE, rel(&[Arm::Wb])]);
        assert_eq!(s.link_fed_queue(Junction::W), 1);
        let v = s.queued_vehicles();
        assert_eq!(
            (v[0].0, v[0].1, v[0].2.dest),
            (Junction::W, Arm::Wb, Dest::West)
        );
    }

    // ---- 救護車 ----

    #[test]
    fn 救護車_從路線起點開進來_接近秒數後才到停止線_等燈秒數從到達起算() {
        // 預設接近 8 秒；號誌第 0 秒起就是綠燈，但救護車第 8 秒才到停止線
        let mut s = empty(SimConfig::default());
        let id = s.spawn_ambulance(Direction::NorthSouth).unwrap();
        let st = s.ambulance().unwrap();
        assert_eq!((st.junction, st.approach_s), (Some(Junction::W), 8));
        assert!(s.queued_vehicles().is_empty(), "接近中還不在任何車道");
        let mut passed_at = None;
        for t in 0..20 {
            let o = s.tick(&[rel(&[Arm::OffRamp]), ReleaseSignal::NONE]);
            if let Some(SimEvent::AmbulancePassed { waited_s, .. }) = o.events.first() {
                passed_at = Some((t, *waited_s));
            }
            if t < 7 {
                // 還在接近：倒數、不在隊伍裡
                assert_eq!(s.ambulance().unwrap().approach_s, 7 - t, "t={t}");
                assert!(s.queued_vehicles().is_empty(), "t={t}");
            }
        }
        // 第 8 秒到停止線、綠燈中立刻通過；等燈 0 秒，不含接近的 8 秒
        assert_eq!(passed_at, Some((8, 0)), "id={id}");

        // 紅燈時：到了停止線才開始算等燈（第 8 秒到、第 13 秒放行 → 等 5 秒）
        let mut s = empty(SimConfig::default());
        s.spawn_ambulance(Direction::NorthSouth).unwrap();
        let mut waited = None;
        for t in 0..20 {
            let sig = if t >= 13 {
                rel(&[Arm::OffRamp])
            } else {
                ReleaseSignal::NONE
            };
            let o = s.tick(&[sig, ReleaseSignal::NONE]);
            if let Some(SimEvent::AmbulancePassed { waited_s, .. }) = o.events.first() {
                waited = Some(*waited_s);
            }
        }
        assert_eq!(waited, Some(5));

        // 接近秒數 0：與舊行為相同，一出現就在停止線
        let mut s = empty(no_approach());
        s.spawn_ambulance(Direction::NorthSouth).unwrap();
        assert_eq!(s.ambulance().unwrap().approach_s, 0);
        assert_eq!(s.queued_vehicles().len(), 1);
    }

    #[test]
    fn 救護車_北南路線一次通過() {
        let mut s = empty(no_approach());
        for _ in 0..3 {
            s.place(Junction::W, Arm::OffRamp, Dest::Surface);
        }
        let id = s.spawn_ambulance(Direction::NorthSouth).unwrap();
        assert!(
            s.spawn_ambulance(Direction::EastWest).is_none(),
            "同時最多一台"
        );
        let amb = s.ambulance().unwrap();
        assert_eq!((amb.id, amb.junction), (id, Some(Junction::W)));
        // 沒放行：等待
        for _ in 0..5 {
            s.tick(&[ReleaseSignal::NONE; 2]);
        }
        assert_eq!(s.ambulance().unwrap().elapsed_s, 5);
        // 放行：立刻通過，不受間隔限制
        let o = s.tick(&[rel(&[Arm::OffRamp]), ReleaseSignal::NONE]);
        assert_eq!(
            o.events,
            vec![SimEvent::AmbulancePassed {
                direction: Direction::NorthSouth,
                junction: Junction::W,
                id,
                waited_s: 5,
                is_final: true
            }]
        );
        assert!(s.ambulance().is_none());
        assert!(o.departures[0].is_final && o.departures[0].kind == VehicleKind::Ambulance);
        // 救護車不計入一般車輛統計
        assert_eq!(s.stats(Junction::W).passed, 0);
    }

    #[test]
    fn 救護車_東西路線通過_w_經連接段通過_e() {
        let mut s = empty(no_approach());
        // 隊伍前面有一般車：救護車在 0 號車道隊首
        for _ in 0..4 {
            s.place(Junction::W, Arm::Eb, Dest::East);
        }
        let id = s.spawn_ambulance(Direction::EastWest).unwrap();
        let mut events = Vec::new();
        for t in 0..20 {
            // W 在第 0 秒放行；E 從第 8 秒（救護車抵達）才放行
            let e = if t >= 8 {
                rel(&[Arm::Eb])
            } else {
                ReleaseSignal::NONE
            };
            let o = s.tick(&[
                if t == 0 {
                    rel(&[Arm::Eb])
                } else {
                    ReleaseSignal::NONE
                },
                e,
            ]);
            events.extend(o.events.iter().map(|e| (t, *e)));
            if t == 3 {
                let a = s.ambulance().unwrap();
                assert_eq!(a.junction, None, "在連接段上");
                assert_eq!(s.link_in_transit(Link::Eastbound), 1);
            }
        }
        assert_eq!(
            events,
            vec![
                (
                    0,
                    SimEvent::AmbulancePassed {
                        direction: Direction::EastWest,
                        junction: Junction::W,
                        id,
                        waited_s: 0,
                        is_final: false
                    }
                ),
                (
                    8,
                    SimEvent::AmbulancePassed {
                        direction: Direction::EastWest,
                        junction: Junction::E,
                        id,
                        waited_s: 0,
                        is_final: true
                    }
                ),
            ]
        );
        assert!(s.ambulance().is_none());
    }

    #[test]
    fn 救護車_東西路線在_e_等紅燈時排在能走往東的車道隊首() {
        let mut s = empty(no_approach());
        for _ in 0..3 {
            s.place(Junction::E, Arm::Eb, Dest::East);
        }
        let id = s.spawn_ambulance(Direction::EastWest).unwrap();
        run(&mut s, 12, |t| {
            [
                if t == 0 {
                    rel(&[Arm::Eb])
                } else {
                    ReleaseSignal::NONE
                },
                ReleaseSignal::NONE,
            ]
        });
        let a = s.ambulance().unwrap();
        assert_eq!((a.id, a.junction), (id, Some(Junction::E)));
        let q = s.queued_vehicles();
        let first = q
            .iter()
            .find(|(j, arm, v)| {
                *j == Junction::E
                    && *arm == Arm::Eb
                    && v.lane == lanes_for(Junction::E, Arm::Eb, Dest::East)[0] as u8
            })
            .unwrap();
        // E.Eb 的 0 號車道是左轉專用，救護車要往東直行，所以排進第一條能走往東的車道
        assert_eq!(first.2.kind, VehicleKind::Ambulance);
        assert_eq!(first.2.lane, 1);
        // E 放行：救護車先走，後面的車依間隔
        let o = s.tick(&[ReleaseSignal::NONE, rel(&[Arm::Eb])]);
        assert!(o.events.iter().any(|e| matches!(
            e,
            SimEvent::AmbulancePassed {
                junction: Junction::E,
                is_final: true,
                ..
            }
        )));
    }

    #[test]
    fn 隨機救護車與行人事件() {
        let cfg = SimConfig {
            random_pedestrian_per_s: 0.05,
            random_ambulance_per_s: 0.02,
            ..SimConfig::default()
        };
        let mut s = Interchange::new(cfg, 3, Scenario::PeakAsymmetric);
        let outs = run(&mut s, 3000, |_| all_released());
        let peds = outs
            .iter()
            .flat_map(|o| &o.events)
            .filter(|e| matches!(e, SimEvent::PedestrianButton))
            .count();
        let ambs = outs
            .iter()
            .flat_map(|o| &o.events)
            .filter(|e| matches!(e, SimEvent::AmbulanceApproaching { .. }))
            .count();
        assert!((80..=230).contains(&peds), "{peds}");
        assert!(ambs >= 10, "{ambs}");
    }

    #[test]
    fn 救護車事件用獨立亂數_不改變到達序列() {
        let arrivals = |amb: f64| {
            let cfg = SimConfig {
                random_ambulance_per_s: amb,
                ..SimConfig::default()
            };
            let mut s = Interchange::new(cfg, 77, Scenario::PeakAsymmetric);
            run(&mut s, 600, |_| all_released())
                .iter()
                .map(|o| o.arrivals)
                .collect::<Vec<_>>()
        };
        assert_eq!(arrivals(0.0), arrivals(0.05));
    }

    // ---- 守恆、等待、統計 ----

    #[test]
    fn 車輛守恆() {
        for layout in Layout::ALL {
            let mut s = sim(11, Scenario::PeakAsymmetric);
            let outs = run(&mut s, 1500, |t| program(t, layout));
            let arrived: u32 = outs.iter().flat_map(|o| o.arrivals).sum();
            let finals = outs
                .iter()
                .flat_map(|o| &o.departures)
                .filter(|d| d.is_final)
                .count() as u32;
            let queued = s.queued_vehicles().len() as u32;
            let in_link: u32 = Link::ALL.iter().map(|&l| s.link_in_transit(l)).sum();
            assert_eq!(arrived, finals + queued + in_link, "{layout:?}");
            // 路口統計：到達 = 駛離 + 還在排隊
            for j in Junction::ALL {
                let st = s.stats(j);
                assert_eq!(st.arrived, st.passed + u64::from(s.queue_len(j)), "{j:?}");
            }
            // 沒有重複的車
            let ids: HashSet<u64> = s
                .queued_vehicles()
                .iter()
                .map(|(_, _, v)| v.id)
                .chain(
                    Link::ALL
                        .iter()
                        .flat_map(|&l| s.link_vehicles(l))
                        .map(|v| v.id),
                )
                .collect();
            assert_eq!(ids.len() as u32, queued + in_link);
        }
    }

    #[test]
    fn 等待時間由逐台時間戳算出() {
        let mut s = sim(21, Scenario::PeakAsymmetric);
        let outs = run(&mut s, 1500, |t| program(t, Layout::Before));
        let via_link: BTreeSet<u64> = outs
            .iter()
            .flat_map(|o| &o.departures)
            .filter(|d| !d.is_final)
            .map(|d| d.id)
            .collect();
        assert!(!via_link.is_empty());
        let mut sum_by_junction = [0u64; 2];
        let mut finals = 0;
        for d in outs.iter().flat_map(|o| &o.departures) {
            sum_by_junction[d.junction.index()] += u64::from(d.wait_s);
            if d.is_final {
                finals += 1;
                let link_s = if via_link.contains(&d.id) { 8 } else { 0 };
                assert_eq!(
                    d.total_wait_s + link_s,
                    d.departure_s - d.origin_s,
                    "車 {} 的總等待加連接段行駛時間應等於在系統內的時間",
                    d.id
                );
            }
        }
        assert!(finals > 500);
        for j in Junction::ALL {
            assert_eq!(s.stats(j).total_wait_s, sum_by_junction[j.index()], "{j:?}");
        }
    }

    #[test]
    fn 紅燈不放行() {
        let mut s = empty(SimConfig::default());
        s.place(Junction::W, Arm::Frontage, Dest::OnRamp);
        let outs = run(&mut s, 20, |_| [ReleaseSignal::NONE; 2]);
        assert!(outs.iter().all(|o| o.departures.is_empty()));
        // 放行後等了 20 秒 + 間隔
        let o = run(&mut s, 3, |_| [rel(&[Arm::Frontage]), ReleaseSignal::NONE]);
        let d = o.iter().flat_map(|o| &o.departures).next().unwrap();
        assert_eq!(d.wait_s, 21);
        assert_eq!(s.stats(Junction::W).total_wait_s, 21);
        assert_eq!(s.stats(Junction::W).max_queue, 1);
    }

    #[test]
    fn 關鍵車道與總排隊與去向打包() {
        let mut s = empty(SimConfig::default());
        for _ in 0..3 {
            s.place(Junction::W, Arm::Frontage, Dest::OnRamp);
        }
        s.place(Junction::W, Arm::Frontage, Dest::Surface);
        // OnRamp：L0、L1、L0；Surface：L1（隊伍較短，L2 只在 Surface 與 West 才進；取 L1 與 L2 較短者）
        let q = s.lane_queues(Junction::W)[Arm::Frontage.index()].clone();
        assert_eq!(q.iter().sum::<u32>(), 4);
        assert_eq!(
            s.critical_queue(Junction::W, Arm::Frontage),
            *q.iter().max().unwrap()
        );
        assert_eq!(s.queue_len(Junction::W), 4);
        assert_eq!(s.critical_queues(Junction::W)[Arm::Eb.index()], 0);
        let heads = s.lane_heads(Junction::W)[Arm::Frontage.index()].clone();
        for (li, packed) in heads.iter().enumerate() {
            let dests = Dest::unpack(*packed, q[li] as usize);
            assert_eq!(dests.len(), q[li] as usize);
            for d in dests {
                assert!(lane_dests(Junction::W, Arm::Frontage)[li].contains(&d));
            }
        }
    }

    #[test]
    fn 時相需求取關鍵車道_回堵的車道不算() {
        let mut s = empty(SimConfig::default());
        // Before：Frontage 上國道 4 台（L0、L1 各 2）、OffRamp 右轉 3 台（L1 2、L2 1）
        for _ in 0..4 {
            s.place(Junction::W, Arm::Frontage, Dest::OnRamp);
        }
        for _ in 0..3 {
            s.place(Junction::W, Arm::OffRamp, Dest::West);
        }
        // P0：W.Eb 往東 6 台（L0–L3：2、2、1、1）
        for _ in 0..6 {
            s.place(Junction::W, Arm::Eb, Dest::East);
        }
        // 現況時相：frontage｜off_ramp｜main｜left（沒有左轉車）
        assert_eq!(
            s.phase_demands(Junction::W, Layout::Before),
            vec![2, 2, 2, 0]
        );
        // After：main｜left｜frontage｜off_ramp；下匝道右轉車在 left 時相只是搭便車，不計入 left 的需求
        assert_eq!(
            s.phase_demands(Junction::W, Layout::After),
            vec![2, 0, 2, 2]
        );

        // 讓 W.Eb 某車道排更長，確認取最長那條
        for _ in 0..3 {
            s.place(Junction::W, Arm::OffRamp, Dest::Surface);
        }
        assert_eq!(s.phase_demands(Junction::W, Layout::After)[3], 3);

        // 連接段滿載：W.Eb 全是往東（通往連接段）的車道不算 → P0 需求 0；
        // 但 L3 隊首若是往平面道路就仍算
        for _ in 0..54 {
            s.place(Junction::E, Arm::Eb, Dest::East);
        }
        assert!(s.link_full(Link::Eastbound));
        assert_eq!(s.phase_demands(Junction::W, Layout::Before)[2], 0);
        // E.Eb 自己的 main（連接段供車的來向）不受影響
        assert_eq!(s.phase_demands(Junction::E, Layout::Before)[2], 27);
        // W 的 Wb（被連接段供車）排隊
        s.place(Junction::W, Arm::Wb, Dest::West);
        assert_eq!(s.link_fed_queue(Junction::W), 1);
        assert_eq!(s.phase_demands(Junction::W, Layout::Before)[2], 1);
    }

    #[test]
    fn 隊首往平面道路的車道在連接段滿載時仍計入需求() {
        let mut s = empty(SimConfig::default());
        for _ in 0..54 {
            s.place(Junction::E, Arm::Eb, Dest::East);
        }
        // W.Eb：往平面道路（右轉）走 L3、L4，先放 3 台；再放往東的 4 台（L0、L1、L2 各 1，第 4 台回到 L0）
        for _ in 0..3 {
            s.place(Junction::W, Arm::Eb, Dest::Surface);
        }
        for _ in 0..4 {
            s.place(Junction::W, Arm::Eb, Dest::East);
        }
        assert_eq!(
            s.lane_queues(Junction::W)[Arm::Eb.index()],
            vec![2, 1, 1, 2, 1]
        );
        // L0–L2 隊首往東（被擋）不算；右轉專用車道 L3 排 2 台、L4 排 1 台，取最長的 2
        assert_eq!(s.phase_demands(Junction::W, Layout::Before)[2], 2);
    }

    // ---- 動線級放行（左轉專用時相與右轉箭頭）----

    /// W 在某時相的放行（E 全紅）。
    fn w_phase(layout: Layout, phase: usize) -> [ReleaseSignal; 2] {
        [
            ReleaseSignal {
                release: phases(Junction::W, layout)[phase].moves,
                ped_hold: false,
            },
            ReleaseSignal::NONE,
        ]
    }

    #[test]
    fn 左轉時相只放行左轉與兩條右轉_其他動線被擋() {
        let mut s = empty(cfg_layout(Layout::After));
        for (arm, dest) in [
            (Arm::Wb, Dest::Surface),
            (Arm::Wb, Dest::West),
            (Arm::Frontage, Dest::West),
            (Arm::Frontage, Dest::Surface),
            (Arm::Frontage, Dest::OnRamp),
            (Arm::OffRamp, Dest::West),
            (Arm::OffRamp, Dest::Surface),
            (Arm::Eb, Dest::East),
        ] {
            for _ in 0..2 {
                s.place(Junction::W, arm, dest);
            }
        }
        let outs = run(&mut s, 20, |_| w_phase(Layout::After, 1));
        let mut seen = BTreeSet::new();
        for d in outs.iter().flat_map(|o| &o.departures) {
            seen.insert((d.arm.index(), d.dest.code()));
        }
        let want: BTreeSet<_> = [
            (Arm::Wb, Dest::Surface),
            (Arm::Frontage, Dest::West),
            (Arm::OffRamp, Dest::West),
        ]
        .into_iter()
        .map(|(a, d)| (a.index(), d.code()))
        .collect();
        assert_eq!(seen, want, "left 時相只該有左轉與兩條右轉駛離");
    }

    #[test]
    fn 混合車道隊首的動線沒放行_整條車道被擋() {
        let mut s = empty(cfg_layout(Layout::After));
        // 平面側車道 L2 能走往平面道路與右轉往西（L3 是右轉專用）：
        // 前面兩台往平面道路（L1、L2 各一），再兩台右轉：第一台去較短的 L3、第二台排在 L2 的往平面道路那台後面
        s.place(Junction::W, Arm::Frontage, Dest::Surface);
        s.place(Junction::W, Arm::Frontage, Dest::Surface);
        s.place(Junction::W, Arm::Frontage, Dest::West);
        s.place(Junction::W, Arm::Frontage, Dest::West);
        let lanes = s.lane_queues(Junction::W)[Arm::Frontage.index()].clone();
        assert_eq!(lanes, vec![0, 1, 2, 1]);
        // left 時相只放行右轉：L3 的右轉走得掉，L2 隊首要往平面道路，後面那台右轉被擋住
        let outs = run(&mut s, 12, |_| w_phase(Layout::After, 1));
        let by_lane = per_lane_times(&outs, Junction::W, Arm::Frontage, Dest::West);
        assert_eq!(by_lane.len(), 1, "只有 L3 的右轉能走，L2 被前車擋住");
        // frontage 時相：前車先走，L2 的右轉跟著走
        let outs = run(&mut s, 12, |_| w_phase(Layout::After, 2));
        assert_eq!(
            departure_times(&outs, Junction::W, Arm::Frontage, Dest::West).len(),
            1
        );
    }

    #[test]
    fn 同來向別的動線先亮_也要重新等一個間隔() {
        let mut s = empty(cfg_layout(Layout::After));
        s.place(Junction::W, Arm::Wb, Dest::West);
        // 先放行左轉 10 秒（Wb 這個來向一直在放行），緊接著放行直行：直行車道要等一個間隔，不能立刻走
        let outs = run(&mut s, 14, |t| {
            if t < 10 {
                w_phase(Layout::After, 1)
            } else {
                w_phase(Layout::After, 0)
            }
        });
        assert_eq!(
            departure_times(&outs, Junction::W, Arm::Wb, Dest::West),
            vec![11],
            "直行綠燈第一秒是 t=10，要等 2 秒間隔：t=11 才駛離"
        );
    }

    #[test]
    fn 右轉箭頭沿用右轉匯入間隔與行人觸動() {
        let cfg = SimConfig {
            right_merge_headway_after_s: 3,
            ..cfg_layout(Layout::After)
        };
        let mut s = empty(cfg.clone());
        s.place(Junction::W, Arm::OffRamp, Dest::West);
        let outs = run(&mut s, 8, |_| w_phase(Layout::After, 1));
        assert_eq!(
            departure_times(&outs, Junction::W, Arm::OffRamp, Dest::West),
            vec![2],
            "右轉匯入間隔 3 秒：第 3 秒（t=2）駛離"
        );
        // 行人觸動：left 時相裡的右轉也停，左轉照常
        let mut s = empty(cfg);
        s.place(Junction::W, Arm::OffRamp, Dest::West);
        s.place(Junction::W, Arm::Frontage, Dest::West);
        s.place(Junction::W, Arm::Wb, Dest::Surface);
        let outs = run(&mut s, 12, |_| {
            let mut sig = w_phase(Layout::After, 1);
            sig[0].ped_hold = true;
            sig
        });
        assert!(departure_times(&outs, Junction::W, Arm::OffRamp, Dest::West).is_empty());
        assert!(departure_times(&outs, Junction::W, Arm::Frontage, Dest::West).is_empty());
        assert_eq!(
            departure_times(&outs, Junction::W, Arm::Wb, Dest::Surface).len(),
            1
        );
    }

    #[test]
    fn 整段模擬中左轉車只在左轉時相駛離() {
        for layout in Layout::ALL {
            let cfg = SimConfig {
                volume: 1.5,
                ..cfg_layout(layout)
            };
            let mut s = Interchange::new(cfg, 20_261_222, Scenario::PeakAsymmetric);
            let outs = run(&mut s, 3000, |t| program(t, layout));
            // program：每 34 秒一個時相，時相 1＝left
            let mut left_total = 0;
            for o in &outs {
                for d in &o.departures {
                    if is_left_turn(d.junction, d.arm, d.dest) {
                        let ps = phases(d.junction, layout);
                        let slot = (d.departure_s % (34 * ps.len() as u32)) / 34;
                        assert_eq!(ps[slot as usize].key, "left", "t={}", d.departure_s);
                        left_total += 1;
                    }
                }
            }
            assert!(left_total > 20, "{layout:?} 左轉駛離只有 {left_total} 輛");
        }
    }

    #[test]
    fn 時相需求只看主要動線所在的車道() {
        let mut s = empty(cfg_layout(Layout::After));
        // 被供車來向：左轉 5 台（L0）、直行 3 台（L1、L2）
        for _ in 0..5 {
            s.place(Junction::W, Arm::Wb, Dest::Surface);
        }
        for _ in 0..3 {
            s.place(Junction::W, Arm::Wb, Dest::West);
        }
        // 下匝道右轉 4 台：在 left 時相只是搭便車，需求算在 off_ramp
        for _ in 0..4 {
            s.place(Junction::W, Arm::OffRamp, Dest::West);
        }
        let d = s.phase_demands(Junction::W, Layout::After);
        assert_eq!(d[0], 2, "main：直行 3 台分兩條車道，關鍵車道 2 台");
        assert_eq!(d[1], 5, "left：只看左轉車道");
        assert_eq!(d[2], 0);
        assert_eq!(d[3], 2, "off_ramp：右轉 4 台分兩條車道");
    }

    // ---- 下匝道停等區（回堵到國道）----

    #[test]
    fn 匝道溢出_排隊超過每車道容量的部分加總_現況短改善後長() {
        assert_eq!(overflow_of(&[10, 3, 9], 9), 1);
        assert_eq!(overflow_of(&[0, 0, 0], 9), 0);
        for (layout, cap, expect) in [(Layout::Before, 9, 2), (Layout::After, 18, 0)] {
            let mut s = empty(cfg_layout(layout));
            assert_eq!(s.config().ramp_storage_per_lane(), cap);
            // 下匝道右轉 20 台：L1、L2 各 10（L0 只走平面道路）
            for _ in 0..20 {
                s.place(Junction::W, Arm::OffRamp, Dest::West);
            }
            assert_eq!(s.ramp_overflow(Junction::W), expect, "{layout:?}");
            assert_eq!(s.ramp_overflow(Junction::E), 0);
            let o = s.tick(&[ReleaseSignal::NONE; 2]);
            assert_eq!(o.ramp_overflow, [expect, 0], "{layout:?}");
            assert_eq!(
                s.ramp_overflow_seconds(Junction::W),
                u32::from(expect > 0),
                "{layout:?}"
            );
            assert_eq!(s.max_ramp_overflow(Junction::W), expect);
        }
    }

    #[test]
    fn 匝道溢出_每秒累計_溢出消失後不再增加_不影響車怎麼走() {
        // 下匝道右轉 22 台（L1、L2 各 11，現況容量 9 → 溢出 4），之後放行讓隊伍縮短
        let go = |storage_before: u32| {
            let mut s = empty(SimConfig {
                layout: Layout::Before,
                ramp_storage_per_lane_before: storage_before,
                ..SimConfig::default()
            });
            for _ in 0..22 {
                s.place(Junction::W, Arm::OffRamp, Dest::West);
            }
            let outs = run(&mut s, 40, |_| [rel(&[Arm::OffRamp]), ReleaseSignal::NONE]);
            let departures: Vec<_> = outs.iter().map(|o| o.departures.clone()).collect();
            (departures, s.ramp_overflow_seconds(Junction::W))
        };
        let (dep_small, secs_small) = go(9);
        let (dep_large, secs_large) = go(30);
        assert!(secs_small > 0, "現況容量 9 應該溢出過");
        assert_eq!(secs_large, 0, "容量 30 不會溢出");
        // 容量只影響指標：每一台車的駛離時間完全相同
        assert_eq!(dep_small, dep_large);
        // 溢出秒數 ＝ 溢出台數 > 0 的秒數，不會超過模擬秒數
        assert!(secs_small <= 40);
    }

    #[test]
    fn 設定驗證_停等區容量與救護車接近秒數() {
        for (cfg, expect) in [
            (
                SimConfig {
                    ramp_storage_per_lane_before: 0,
                    ..SimConfig::default()
                },
                "ramp_storage_per_lane_before",
            ),
            (
                SimConfig {
                    ramp_storage_per_lane_after: 0,
                    ..SimConfig::default()
                },
                "ramp_storage_per_lane_after",
            ),
            (
                SimConfig {
                    ambulance_approach_s: 121,
                    ..SimConfig::default()
                },
                "ambulance_approach_s",
            ),
        ] {
            let err = cfg.validate().unwrap_err();
            assert!(err.contains(expect), "{err}");
        }
        let d = SimConfig::default();
        assert_eq!(
            (
                d.ramp_storage_per_lane_before,
                d.ramp_storage_per_lane_after,
                d.ambulance_approach_s
            ),
            (9, 18, 8)
        );
    }

    // ---- 驗算 ----

    /// 用公式算某進入點某去向的關鍵車道 v/c（一個週期內每條車道的到達台數 ÷ 一個綠燈能放行的台數）。
    fn lane_vc(
        cfg: &SimConfig,
        scenario: Scenario,
        (j, arm, dest): (Junction, Arm, Dest),
        cycle_s: f64,
        green_s: u32,
    ) -> f64 {
        let idx = entry_index(j, arm).unwrap();
        let rate = scenario.base_rates()[idx]
            * demand_lanes(j, arm) as f64
            * cfg.entry_share(j, arm)
            * cfg.volume;
        let p = cfg
            .route_probs(j, arm)
            .into_iter()
            .find(|(d, _)| *d == dest)
            .map_or(0.0, |(_, p)| p);
        let serving = lanes_for_count(j, arm, dest);
        let per_lane_cycle = rate * p / serving * cycle_s;
        // 現況也分開放，平面側車道與下匝道不會同時放行，所以沒有交織加長的間隔
        let headway = cfg.base_headway(j, arm, dest);
        per_lane_cycle / f64::from(green_s / headway)
    }

    fn lanes_for_count(j: Junction, arm: Arm, dest: Dest) -> f64 {
        crate::geo::lanes_for(j, arm, dest).len() as f64
    }

    fn critical_vc(layout: Layout, scenario: Scenario) -> (f64, (Junction, Arm, Dest)) {
        let cfg = cfg_layout(layout);
        // 固定配時：一般時相綠 30、左轉專用時相綠 15（`fixed_left_green_s`），各加黃 3、全紅 1
        let cycle: f64 = phases(Junction::W, layout)
            .iter()
            .map(|p| if p.key == LEFT_PHASE_KEY { 15.0 } else { 30.0 } + 4.0)
            .sum();
        let mut best = (0.0, (Junction::W, Arm::Eb, Dest::East));
        for (j, arm) in ENTRY_POINTS {
            for (dest, p) in cfg.route_probs(j, arm) {
                if p <= 0.0 {
                    continue;
                }
                let vc = lane_vc(&cfg, scenario, (j, arm, dest), cycle, 30);
                if vc > best.0 {
                    best = (vc, (j, arm, dest));
                }
            }
        }
        best
    }

    #[test]
    fn 驗算_尖峰現況關鍵車道_vc_在一點零到一點一五() {
        let (vc, who) = critical_vc(Layout::Before, Scenario::PeakAsymmetric);
        println!("尖峰 Before 關鍵車道 v/c = {vc:.4}（{who:?}）");
        // 到達率沒有因為現況改成四段輪流放而調整（PLAN §9.4 是依週期 87 秒推的；現況現在也是四時相、週期 121 秒，
        // 同一組到達率下關鍵車道由 v/c 約 1.05 變成約 1.02：下匝道右轉，右轉匯入間隔 3 秒）。數字照實算，不為了好看調到達率。
        assert!((1.0..=1.15).contains(&vc), "{vc} {who:?}");
        assert_eq!(
            who,
            (Junction::W, Arm::OffRamp, Dest::West),
            "關鍵動線是下匝道右轉"
        );

        // 例：W 下匝道右轉 0.0938×3 車道×60%÷2 車道 = 0.08442/s，×121 秒 = 10.2 輛 ÷ 10 = 1.02
        let cfg = cfg_layout(Layout::Before);
        let off = lane_vc(
            &cfg,
            Scenario::PeakAsymmetric,
            (Junction::W, Arm::OffRamp, Dest::West),
            121.0,
            30,
        );
        assert!(
            (off - 0.0938 * 3.0 * 0.6 / 2.0 * 121.0 / 10.0).abs() < 1e-9,
            "{off}"
        );
        // W 平面側車道上國道 0.0782×3×75%÷2 = 0.087975/s，×121 = 10.6 輛 ÷ 15 = 0.71
        let fr = lane_vc(
            &cfg,
            Scenario::PeakAsymmetric,
            (Junction::W, Arm::Frontage, Dest::OnRamp),
            121.0,
            30,
        );
        assert!(
            (fr - 0.0782 * 3.0 * 0.75 / 2.0 * 121.0 / 15.0).abs() < 1e-9,
            "{fr}"
        );
        assert!(off > fr);
    }

    #[test]
    fn 驗算_離峰現況關鍵車道_vc_約零點五() {
        let (vc, who) = critical_vc(Layout::Before, Scenario::OffPeakBalanced);
        println!("離峰 Before 關鍵車道 v/c = {vc:.4}（{who:?}）");
        // 現況改成四段輪流放後週期是 121 秒（原三時相 87 秒），到達率沒有為此調整，
        // 關鍵車道 v/c 由約 0.49 變成約 0.43（下匝道右轉）；照實驗算的值，不調到達率去湊 0.5
        assert!((0.40..=0.55).contains(&vc), "{vc} {who:?}");
    }

    #[test]
    fn 驗算_尖峰改善後關鍵車道_vc_小於一() {
        // 四時相週期 121 秒（原三時相 102 秒），每時相每車道仍可放行 15 輛。
        // 原本的結果是 0.765；週期變 121 秒、到達率乘 68/87 後約 0.71（以印出的值為準）。
        let (vc, who) = critical_vc(Layout::After, Scenario::PeakAsymmetric);
        println!("尖峰 After 關鍵車道 v/c = {vc:.4}（{who:?}）");
        assert!((0.65..=0.78).contains(&vc), "{vc} {who:?}");
    }

    // ---- 情境與設定 ----

    #[test]
    fn 突發壅塞六十秒後自動回到尖峰() {
        let mut s = sim(5, Scenario::Surge);
        let off = entry_index(Junction::W, Arm::OffRamp).unwrap();
        assert_eq!(s.surge_left_s(), 60);
        // 壅塞期間 W.OffRamp 每車道 0.2345 → 3 車道
        assert!((s.arrival_rates()[off] - 0.2345 * 3.0).abs() < 1e-12);
        // 其他進入點不變
        assert!((s.arrival_rates()[0] - 0.0782 * 4.0).abs() < 1e-12);
        let mut ended_at = None;
        for t in 0..80 {
            let o = s.tick(&[ReleaseSignal::NONE; 2]);
            if o.events.contains(&SimEvent::SurgeEnded) {
                ended_at = Some(t);
            }
        }
        assert_eq!(ended_at, Some(59));
        assert_eq!(s.scenario(), Scenario::PeakAsymmetric);
        assert_eq!(s.surge_left_s(), 0);
        assert!((s.arrival_rates()[off] - 0.0938 * 3.0).abs() < 1e-12);
        // 切到突發壅塞會重新計時
        s.set_scenario(Scenario::Surge);
        assert_eq!(s.surge_left_s(), 60);
    }

    #[test]
    fn 突發壅塞讓下匝道排隊暴增() {
        // 60 秒內的到達台數是隨機的（尖峰約 17、壅塞約 42），單一種子的差距會被雜訊吃掉一部分，
        // 所以加總 10 個種子再比；期望值比約 2.5 倍。
        let total = |scenario| -> u32 {
            (1..=10)
                .map(|seed| {
                    let mut s = sim(seed, scenario);
                    run(&mut s, 60, |_| [ReleaseSignal::NONE; 2]);
                    s.arm_queue(Junction::W, Arm::OffRamp)
                })
                .sum()
        };
        assert!(total(Scenario::Surge) > total(Scenario::PeakAsymmetric) * 2);
    }

    #[test]
    fn 套用車流設定_馬上生效() {
        let mut s = sim(3, Scenario::PeakAsymmetric);
        let t = TrafficSettings {
            volume_pct: 150,
            offramp_right_pct: 20,
            frontage_onramp_pct: 50,
            layout: Layout::Before,
            random_pedestrians: true,
            random_ambulances: true,
        };
        s.set_traffic(&t);
        assert_eq!(s.traffic_settings(), t);
        assert_eq!(s.layout(), Layout::Before);
        assert!((s.arrival_rates()[0] - 0.0782 * 4.0 * 1.5).abs() < 1e-12);
        assert!(s.config().random_pedestrian_per_s > 0.0);
    }

    #[test]
    fn 設定驗證() {
        SimConfig::default().validate().unwrap();
        let bad: Vec<(SimConfig, &str)> = vec![
            (
                SimConfig {
                    volume: 0.0,
                    ..SimConfig::default()
                },
                "volume",
            ),
            (
                SimConfig {
                    volume: f64::NAN,
                    ..SimConfig::default()
                },
                "volume",
            ),
            (
                SimConfig {
                    discharge_headway_s: 0,
                    ..SimConfig::default()
                },
                "放行間隔",
            ),
            (
                SimConfig {
                    weave_headway_s: 0,
                    ..SimConfig::default()
                },
                "weave_headway_s",
            ),
            (
                SimConfig {
                    offramp_right_pct: 101,
                    ..SimConfig::default()
                },
                "offramp_right_pct",
            ),
            (
                SimConfig {
                    frontage_onramp_pct: 150,
                    ..SimConfig::default()
                },
                "frontage_onramp_pct",
            ),
            (
                SimConfig {
                    eb_turn_share: 1.5,
                    ..SimConfig::default()
                },
                "eb_turn_share",
            ),
            (
                SimConfig {
                    frontage_rest_right_share: -0.1,
                    ..SimConfig::default()
                },
                "frontage_rest_right_share",
            ),
            (
                SimConfig {
                    surge_lambda: -1.0,
                    ..SimConfig::default()
                },
                "surge_lambda",
            ),
            (
                SimConfig {
                    random_ambulance_per_s: 2.0,
                    ..SimConfig::default()
                },
                "random_ambulance_per_s",
            ),
            (
                SimConfig {
                    link_travel_s: 0,
                    ..SimConfig::default()
                },
                "link_travel_s",
            ),
            (
                SimConfig {
                    link_storage_per_lane: 0,
                    ..SimConfig::default()
                },
                "link_storage_per_lane",
            ),
            (
                SimConfig {
                    ped_hold_s: 0,
                    ..SimConfig::default()
                },
                "ped_hold_s",
            ),
        ];
        for (cfg, expect) in bad {
            let err = cfg.validate().unwrap_err();
            assert!(err.contains(expect), "{err}");
        }
        assert_eq!(SimConfig::default().link_capacity(Link::Eastbound), 54);
        assert_eq!(SimConfig::default().link_capacity(Link::Westbound), 72);
    }

    #[test]
    fn 設定檔缺欄位用預設值() {
        let cfg: SimConfig = serde_json::from_str(r#"{"link_travel_s": 6}"#).unwrap();
        assert_eq!(cfg.link_travel_s, 6);
        assert_eq!(cfg.discharge_headway_s, 2);
        assert_eq!(cfg.layout, Layout::After);
    }

    #[test]
    fn 去向機率加總為一() {
        let cfg = SimConfig::default();
        for j in Junction::ALL {
            for arm in Arm::ALL {
                let sum: f64 = cfg.route_probs(j, arm).iter().map(|(_, p)| p).sum();
                assert!((sum - 1.0).abs() < 1e-12, "{j:?} {arm:?}");
            }
        }
        // 預設 75／5／20
        let p = cfg.route_probs(Junction::W, Arm::Frontage);
        assert!((p[0].1 - 0.75).abs() < 1e-12);
        assert!((p[1].1 - 0.05).abs() < 1e-12);
        assert!((p[2].1 - 0.20).abs() < 1e-12);
    }

    /// 同一去向可用車道（車道的去向清單相同）之間的排隊差（各車道總排隊數）：各路口、來向、去向分組，取每秒最大差。
    fn dest_gap(s: &Interchange) -> (u32, String) {
        let (mut worst, mut who) = (0u32, String::new());
        for j in Junction::ALL {
            for arm in Arm::ALL {
                let tbl = lane_dests(j, arm);
                for dest in [Dest::East, Dest::West, Dest::Surface, Dest::OnRamp] {
                    let lanes: Vec<usize> =
                        (0..tbl.len()).filter(|&l| tbl[l].contains(&dest)).collect();
                    // 只比「清單完全相同」的車道：混合車道（含別的去向）的隊伍長短取決於別的去向的需求，
                    // 不是選車道造成的
                    if lanes.len() < 2 || lanes.iter().any(|&l| tbl[l] != tbl[lanes[0]]) {
                        continue;
                    }
                    let n: Vec<u32> = lanes
                        .iter()
                        .map(|&l| s.junctions[j.index()].lanes[arm.index()][l].queue.len() as u32)
                        .collect();
                    let d = n.iter().max().unwrap_or(&0) - n.iter().min().unwrap_or(&0);
                    if d > worst {
                        worst = d;
                        who = format!("{j:?}/{arm:?}/{dest:?} 車道{lanes:?} 車道排隊{n:?}");
                    }
                }
            }
        }
        (worst, who)
    }

    /// 同一去向可以走好幾條（去向清單相同的）車道時，各車道排隊數最多差 3 台。
    /// （門檻 3 而不是 2：實測 5 個種子、現況／改善後、尖峰／突發壅塞，最大差 2～3；修好之前 7～11。）
    /// 修好之前：連接段快滿時剩下的名額永遠先給編號小的車道，編號大的車道餓死、排到 11 台，
    /// 新到的車又都挑「比較短」的小編號車道（一條 11 台、另兩條 0 台）。
    #[test]
    fn 同去向車道排隊差不超過三台() {
        for layout in [Layout::Before, Layout::After] {
            for scenario in [Scenario::PeakAsymmetric, Scenario::Surge] {
                let (mut worst, mut who) = (0, String::new());
                for seed in 20_261_222u64..20_261_227 {
                    let mut s = Interchange::new(cfg_layout(layout), seed, scenario);
                    for t in 0..600u32 {
                        s.tick(&program(t, layout));
                        let (d, w) = dest_gap(&s);
                        if d > worst {
                            worst = d;
                            who = w;
                        }
                    }
                }
                eprintln!("GAP {layout:?} {scenario:?} 最大差{worst} {who}");
                assert!(worst <= 3, "{layout:?} {scenario:?} 最大差 {worst}：{who}");
            }
        }
    }
}
