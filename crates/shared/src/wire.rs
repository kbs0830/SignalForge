//! 感知層（Pi）與運算層（controller）之間交換的訊息（協定版本 [`PROTO_VER`] ＝ 5）。
//!
//! 連線永遠由 Pi 發起：Pi 上報，controller 在同一筆回應裡帶回兩個路口各自的燈號與指令。
//! 這些型別以 CBOR（整數鍵的 map、小整數、陣列）編碼，經 CoAP over DTLS 1.3 傳送；HTTP API 仍用 serde JSON。
//!
//! # 協定版本
//!
//! 每種上行／下行 payload 都帶 `proto_ver` 欄位（固定用編號 [`PROTO_VER_KEY`]）。
//! 這次是不相容改版（單一路口 → 交流道），所有欄位重新編號。**解碼一律走 [`decode_report`]、
//! [`decode_ack`]、[`decode_event`]、[`decode_health`]**：它們先在不解析內容的情況下偵測版本，
//! 版本不是 5（含沒有這個欄位的舊格式，視為版本 0）就回 [`WireError::UnsupportedVersion`]，
//! 不會把舊格式或未來格式解成錯誤的資料。
//!
//! 倍速欄位 `ReportAck.speed` 也是同版本內往後加（編號 5）：舊版回應沒有它就解成 1，非法值一律當 1。
//!
//! 後台功能加的兩個選用欄位（`QueueReport.traceparent`、`HealthReport.pi`）是**同版本內往後加編號**：
//! 缺值時 CBOR 不編碼，舊版收得下新封包、新版也解得開舊封包。
//!
//! 版本 3 是動線級時相：下行的 `JunctionSignal.release` 從「放行的來向遮罩」改成「放行的動線集合」
//! （[`crate::geo::MoveSet`]，來向 × 去向，一個整數）。版本 2 的封包會被拒，沒有舊格式的解碼路徑。
//!
//! 版本 4：現況時相表改成四段輪流放（`frontage`｜`off_ramp`｜`main`｜`left`，不再有 `side`），
//! 救護車多一個「接近中」階段（[`AmbulanceWaiting::approach_s`]），感知層回報多了下匝道停等區容量與救護車接近秒數
//! （[`HealthReport::ramp_storage_per_lane_before`] 等）。時相表與救護車階段的語意變了，所以不相容：
//! 新舊執行檔連不上，而不是悄悄算錯。下匝道溢出（回堵到國道）由 controller 用各車道排隊自己算，不另外上報。
//!
//! 版本 5：車道表照交通局圖面改了（W.Eb 5 條、平面側車道 4 條、E.Wb 4 條，下匝道多一個左轉動線），
//! 各路口回報的車道陣列長度（[`lane_slots`]）與路線類別（[`crate::geo::RouteClass`] 多兩種）都變了，
//! 新舊執行檔的車道對不起來，所以不相容：**感知層（樹莓派）要跟 controller 一起換**。
//!
//! 欄位與 variant 的 `#[n(..)]` 編號就是線上格式：同一版本內新增欄位只能往後加編號，不可重用或改號。

use std::fmt;

use minicbor::data::Type;
use minicbor::{Decode, Decoder, Encode};
use serde::{Deserialize, Serialize};

use crate::geo::{Arm, Dest, Junction, Layout, Link, lane_count};
use crate::pi::PiHealth;
use crate::traffic::TrafficSettings;
use crate::types::{Direction, JunctionSignal, Scenario, normalize_speed};

/// 協定版本。不相容改版時加一。
pub const PROTO_VER: u8 = 5;

/// `proto_ver` 欄位在 map 裡的編號（所有 payload 共用；舊版沒有使用這個編號）。
pub const PROTO_VER_KEY: u64 = 23;

/// 解碼 wire 訊息的錯誤。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WireError {
    /// 協定版本不符。`got = 0` 表示沒有版本欄位（舊格式）。
    UnsupportedVersion { got: u64, want: u8 },
    /// 不是合法的 CBOR、欄位缺漏，或內容與幾何對不上。
    Malformed(String),
}

impl fmt::Display for WireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WireError::UnsupportedVersion { got: 0, want } => {
                write!(
                    f,
                    "不支援的協定版本：舊格式（沒有 proto_ver 欄位），需要 {want}"
                )
            }
            WireError::UnsupportedVersion { got, want } => {
                write!(f, "不支援的協定版本：收到 {got}，需要 {want}")
            }
            WireError::Malformed(m) => write!(f, "CBOR 錯誤：{m}"),
        }
    }
}

impl std::error::Error for WireError {}

fn malformed(e: impl fmt::Display) -> WireError {
    WireError::Malformed(e.to_string())
}

/// 不解析內容，只讀出頂層 map 裡的 `proto_ver`；沒有這個欄位回 0（舊格式）。
pub fn peek_version(bytes: &[u8]) -> Result<u64, WireError> {
    fn entry(d: &mut Decoder<'_>, found: &mut u64) -> Result<(), WireError> {
        let key = d.u64().map_err(malformed)?;
        if key == PROTO_VER_KEY {
            *found = d.u64().map_err(malformed)?;
        } else {
            d.skip().map_err(malformed)?;
        }
        Ok(())
    }
    let mut d = Decoder::new(bytes);
    let mut found = 0u64;
    match d.map().map_err(malformed)? {
        Some(n) => {
            for _ in 0..n {
                entry(&mut d, &mut found)?;
            }
        }
        None => {
            while d.datatype().map_err(malformed)? != Type::Break {
                entry(&mut d, &mut found)?;
            }
        }
    }
    Ok(found)
}

fn check_version(bytes: &[u8]) -> Result<(), WireError> {
    let got = peek_version(bytes)?;
    if got == u64::from(PROTO_VER) {
        Ok(())
    } else {
        Err(WireError::UnsupportedVersion {
            got,
            want: PROTO_VER,
        })
    }
}

fn decode_checked<T>(bytes: &[u8]) -> Result<T, WireError>
where
    T: for<'b> Decode<'b, ()>,
{
    check_version(bytes)?;
    minicbor::decode(bytes).map_err(malformed)
}

/// 等待中的救護車。`junction` 為 `None` 表示它正在連接段上；`approach_s > 0` 表示還在接近停止線。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Encode, Decode)]
#[cbor(map)]
pub struct AmbulanceWaiting {
    #[n(0)]
    pub direction: Direction,
    #[n(1)]
    pub waited_s: u32,
    #[n(2)]
    pub junction: Option<Junction>,
    /// 還有幾秒到停止線；0 表示已在停止線排隊（或在連接段上）。大於 0 ＝ 接近中，
    /// 這時 `junction` 是它正在接近的路口。
    #[n(3)]
    pub approach_s: u32,
}

/// 這一秒駛離停止線的一台車。CBOR 用 3 元素陣列 `[來向, 車道, 去向]`，都是小整數。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Encode, Decode)]
#[cbor(array)]
pub struct DepartedVehicle {
    #[n(0)]
    pub arm: Arm,
    /// 車道編號，0 ＝行車方向最左邊。
    #[n(1)]
    pub lane: u8,
    #[n(2)]
    pub dest: Dest,
}

/// 單一路口的上報內容。車道資訊依 [`Arm::ALL`] 順序、每來向依車道編號攤平成一維
/// （長度＝該路口各來向車道數的總和，見 [`lane_slots`]），省掉巢狀陣列的標頭。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Encode, Decode)]
#[cbor(map)]
pub struct JunctionReport {
    /// 每條車道的排隊台數（含等待中的救護車）。
    #[n(0)]
    pub lane_queues: Vec<u16>,
    /// 每條車道前 [`Dest::HEAD_DESTS`]（8）台車的去向，[`Dest::pack`] 打包；
    /// 順序同 `lane_queues`，實際有幾台由 `lane_queues` 決定（最多取 8）。
    #[n(1)]
    pub lane_heads: Vec<u16>,
    /// 這一秒駛離的車。UDP 丟了就丟了（只用來畫動畫，統計以累計值為準）。
    #[n(2)]
    pub departed: Vec<DepartedVehicle>,
    /// 累計到達這個路口停止線的一般車輛。
    #[n(3)]
    pub arrived: u64,
    /// 累計駛離（含進連接段的）。
    #[n(4)]
    pub passed: u64,
    /// 已駛離車輛在這個路口停止線的等待秒數總和。
    #[n(5)]
    pub total_wait_s: u64,
    /// 各車道排隊總和的歷史最大值。
    #[n(6)]
    pub max_queue: u32,
}

/// 某路口全部車道數。
pub fn lane_slots(junction: Junction) -> usize {
    Arm::ALL.iter().map(|&a| lane_count(junction, a)).sum()
}

/// 某來向在該路口攤平車道陣列裡的起點。
pub fn lane_offset(junction: Junction, arm: Arm) -> usize {
    Arm::ALL
        .iter()
        .take(arm.index())
        .map(|&a| lane_count(junction, a))
        .sum()
}

/// 連接段上報：`[行駛中台數, 占用, 累計滿載秒數]`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Encode, Decode)]
#[cbor(array)]
pub struct LinkReport {
    #[n(0)]
    pub in_transit: u16,
    /// 占用＝行駛中的車＋下游被供車來向的排隊。
    #[n(1)]
    pub occupancy: u16,
    #[n(2)]
    pub full_s: u32,
}

/// 每秒一筆的排隊上報（`/sensors/queue`）。一個節點（Pi）模擬整座交流道。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Encode, Decode)]
#[cbor(map)]
pub struct QueueReport {
    /// Pi 這次開機的識別碼；換了就代表模擬器重啟過，序號重新算。
    #[n(0)]
    pub boot_id: u32,
    /// 遞增序號。UDP 不保證順序，controller 丟棄序號較舊的遲到封包。
    #[n(1)]
    pub seq: u32,
    /// Pi 送出時的時間（Unix 毫秒）。
    #[n(2)]
    pub sent_ms: u64,
    #[n(3)]
    pub sim_time_s: u32,
    /// 依 [`Junction::index`]：W、E。
    #[n(4)]
    pub junctions: [JunctionReport; 2],
    /// 依 [`Link::index`]：東行、西行。
    #[n(5)]
    pub links: [LinkReport; 2],
    /// 累計交織衝突次數（兩個路口加總）。
    #[n(6)]
    pub weaving_conflicts: u64,
    /// Pi 實際套用中的情境（儀表板顯示這個，不顯示按下去的）。
    #[n(7)]
    pub scenario_applied: Scenario,
    #[n(8)]
    pub surge_left_s: u32,
    /// 已套用到第幾號下行指令，以及這個編號屬於哪一次 controller 開機。
    #[n(9)]
    pub applied_command_id: u32,
    #[n(10)]
    pub controller_boot_id: u32,
    #[n(11)]
    pub ambulance: Option<AmbulanceWaiting>,
    /// Pi 是否還在依燈號放行；與 controller 失聯超過 5 秒會停止。
    #[n(12)]
    pub discharging: bool,
    /// 感知層量到的**上一筆**排隊上報的 CoAP 往返時間（微秒）；
    /// [`crate::node::SensorNode`] 產生報告時填 `None`，由模擬器在送出前填入。
    #[n(13)]
    pub last_rtt_us: Option<u32>,
    /// 感知層實際套用中的車流設定（含車道配置）。
    #[n(14)]
    pub traffic_applied: TrafficSettings,
    /// OpenTelemetry 的 W3C traceparent（二進位，固定 26 位元組）：感知層的 `sensor.report` span，
    /// controller 以它為父節點接成同一條 trace。沒啟用匯出時為 `None`（CBOR 不編碼這個欄位）。
    /// 同協定版本內新增的選用欄位：舊版 controller 會忽略它，舊版感知層沒有它也能解。
    #[n(15)]
    #[cbor(with = "minicbor::bytes")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub traceparent: Option<Vec<u8>>,
    /// 協定版本，必為 [`PROTO_VER`]。
    #[n(23)]
    pub proto_ver: u8,
}

impl QueueReport {
    /// 車道陣列長度是否與幾何對得上。
    pub fn shape_ok(&self) -> bool {
        Junction::ALL.iter().all(|&j| {
            let r = &self.junctions[j.index()];
            let n = lane_slots(j);
            r.lane_queues.len() == n && r.lane_heads.len() == n
        })
    }

    /// 某來向某車道的排隊台數；超出範圍回 0。
    pub fn lane_queue(&self, junction: Junction, arm: Arm, lane: usize) -> u32 {
        if lane >= lane_count(junction, arm) {
            return 0;
        }
        self.junctions[junction.index()]
            .lane_queues
            .get(lane_offset(junction, arm) + lane)
            .map_or(0, |&q| u32::from(q))
    }

    /// 某來向每條車道的排隊台數。
    pub fn arm_lane_queues(&self, junction: Junction, arm: Arm) -> Vec<u32> {
        (0..lane_count(junction, arm))
            .map(|l| self.lane_queue(junction, arm, l))
            .collect()
    }

    /// 某來向每條車道前 8 台的去向（隊首在前）。
    pub fn arm_lane_heads(&self, junction: Junction, arm: Arm) -> Vec<Vec<Dest>> {
        let off = lane_offset(junction, arm);
        (0..lane_count(junction, arm))
            .map(|l| {
                let code = self.junctions[junction.index()]
                    .lane_heads
                    .get(off + l)
                    .copied()
                    .unwrap_or(0);
                Dest::unpack(code, self.lane_queue(junction, arm, l) as usize)
            })
            .collect()
    }

    /// 某來向的總排隊。
    pub fn arm_queue(&self, junction: Junction, arm: Arm) -> u32 {
        self.arm_lane_queues(junction, arm).iter().sum()
    }

    /// 某來向的關鍵車道台數（排最長的那條車道）。
    pub fn critical_queue(&self, junction: Junction, arm: Arm) -> u32 {
        self.arm_lane_queues(junction, arm)
            .into_iter()
            .max()
            .unwrap_or(0)
    }

    /// 某路口的總排隊。
    pub fn queue_len(&self, junction: Junction) -> u32 {
        self.junctions[junction.index()]
            .lane_queues
            .iter()
            .map(|&q| u32::from(q))
            .sum()
    }

    /// 連接段上報。
    pub fn link(&self, link: Link) -> LinkReport {
        self.links[link.index()]
    }

    /// 編碼成 CBOR。
    pub fn to_cbor(&self) -> Vec<u8> {
        cbor::to_vec(self)
    }
}

/// 下行指令的內容。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Encode, Decode)]
#[cbor(map)]
#[serde(rename_all = "snake_case")]
pub enum CommandKind {
    /// 重置模擬：清空排隊與統計，亂數從種子重新開始（沿用目前的車流設定）。
    #[n(0)]
    Reset,
    #[n(1)]
    SetScenario(#[n(0)] Scenario),
    /// 救護車到達指定路線。
    #[n(2)]
    SpawnAmbulance(#[n(0)] Direction),
    /// 套用一整組車流設定（流量、去向比例、車道配置、隨機事件）。
    #[n(3)]
    SetTraffic(#[n(0)] TrafficSettings),
}

/// 一筆下行指令。編號遞增，Pi 只套用比自己已套用編號更新的。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Encode, Decode)]
#[cbor(map)]
pub struct DownCommand {
    #[n(0)]
    pub id: u32,
    #[n(1)]
    pub kind: CommandKind,
}

/// controller 對排隊上報的回應：兩個路口各自的燈號＋尚未被確認的指令。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Encode, Decode)]
#[cbor(map)]
pub struct ReportAck {
    #[n(0)]
    pub controller_boot_id: u32,
    /// 這筆回應對應的上報序號。
    #[n(1)]
    pub ack_seq: u32,
    #[n(2)]
    pub server_ms: u64,
    /// 依 [`Junction::index`]：W、E。
    #[n(3)]
    pub signals: [JunctionSignal; 2],
    #[n(4)]
    pub commands: Vec<DownCommand>,
    /// 目前要的倍速（1、2、4、8、16、32）。每筆回應都帶，感知層重連後自然對齊。
    /// 同版本內往後加的欄位：舊版回應沒有它，解碼時補成 1；非法值也當 1（見 [`decode_ack`]）。
    #[n(5)]
    #[cbor(default)]
    pub speed: u8,
    #[n(23)]
    pub proto_ver: u8,
}

/// 即時事件（`/sensors/event`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Encode, Decode)]
#[cbor(map)]
#[serde(rename_all = "snake_case")]
pub enum SensorEvent {
    #[n(0)]
    PedestrianButton,
    #[n(1)]
    AmbulanceApproaching {
        #[n(0)]
        direction: Direction,
    },
    /// 救護車駛離一個路口的停止線；`is_final` 為真表示整趟完成。
    #[n(2)]
    AmbulancePassed {
        #[n(0)]
        direction: Direction,
        #[n(1)]
        junction: Junction,
        #[n(2)]
        waited_s: u32,
        #[n(3)]
        is_final: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Encode, Decode)]
#[cbor(map)]
pub struct EventReport {
    #[n(0)]
    pub boot_id: u32,
    #[n(1)]
    pub sent_ms: u64,
    #[n(2)]
    pub event: SensorEvent,
    #[n(23)]
    pub proto_ver: u8,
}

/// 每 10 秒一筆的健康回報（`/sensors/health`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Encode, Decode)]
#[cbor(map)]
pub struct HealthReport {
    #[n(0)]
    pub boot_id: u32,
    #[n(1)]
    pub sent_ms: u64,
    #[n(2)]
    pub uptime_s: u64,
    #[n(3)]
    pub version: String,
    /// 累計送出的上報數與沒收到回應的次數。
    #[n(4)]
    pub reports_sent: u64,
    #[n(5)]
    pub reports_unanswered: u64,
    /// 感知層實際套用的車道配置與參數（controller 以這個為準，與自己的設定不同時記警告）。
    #[n(6)]
    pub layout: Layout,
    #[n(7)]
    pub link_travel_s: u16,
    #[n(8)]
    pub link_storage_per_lane: u16,
    #[n(9)]
    pub discharge_headway_s: u8,
    #[n(10)]
    pub right_merge_headway_before_s: u8,
    #[n(11)]
    pub right_merge_headway_after_s: u8,
    #[n(12)]
    pub weave_headway_s: u8,
    #[n(13)]
    pub ped_hold_s: u8,
    /// 下匝道停等區每車道可停台數（現況、改善後）。controller 用它算匝道溢出，與自己的設定不同時記警告。
    #[n(15)]
    pub ramp_storage_per_lane_before: u16,
    #[n(16)]
    pub ramp_storage_per_lane_after: u16,
    /// 救護車從路線起點開到停止線的秒數。
    #[n(17)]
    pub ambulance_approach_s: u8,
    /// Pi 的主機數值（溫度、時脈、負載、Wi-Fi、FR24 雷達）；讀不到的欄位缺值，整組讀不到就是 `None`。
    /// 同協定版本內新增的選用欄位，只給後台看。
    #[n(14)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pi: Option<PiHealth>,
    /// 這一版感知層認得的最高倍速。同協定版本內新增的選用欄位：舊版感知層沒有它，
    /// controller 就當它最高只到 [`crate::types::LEGACY_MAX_SPEED`]，不讓使用者切到它會悄悄當成 1× 的倍速。
    #[n(18)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_speed: Option<u8>,
    #[n(23)]
    pub proto_ver: u8,
}

/// 解碼排隊上報：先驗版本，再驗車道陣列長度與幾何一致。
pub fn decode_report(bytes: &[u8]) -> Result<QueueReport, WireError> {
    let r: QueueReport = decode_checked(bytes)?;
    if !r.shape_ok() {
        return Err(WireError::Malformed("車道陣列長度與幾何不符".to_owned()));
    }
    Ok(r)
}

/// 解碼 controller 的回應（先驗版本）。
pub fn decode_ack(bytes: &[u8]) -> Result<ReportAck, WireError> {
    let mut ack: ReportAck = decode_checked(bytes)?;
    ack.speed = normalize_speed(ack.speed);
    Ok(ack)
}

/// 解碼即時事件（先驗版本）。
pub fn decode_event(bytes: &[u8]) -> Result<EventReport, WireError> {
    decode_checked(bytes)
}

/// 解碼健康回報（先驗版本）。
pub fn decode_health(bytes: &[u8]) -> Result<HealthReport, WireError> {
    decode_checked(bytes)
}

/// CBOR 編解碼的薄包裝，其他 crate 不必直接依賴 minicbor。
///
/// 上行／下行 payload 請用上面的 `decode_*`（會驗協定版本）；[`from_slice`] 不驗版本，
/// 只給沒有版本欄位的內部型別用。
pub mod cbor {
    use std::fmt;

    use minicbor::{Decode, Encode};

    /// CBOR 編解碼失敗。解碼垃圾或截斷資料只會回這個錯誤，不會 panic。
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct CborError(String);

    impl fmt::Display for CborError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "CBOR 錯誤：{}", self.0)
        }
    }

    impl std::error::Error for CborError {}

    /// 編碼成 CBOR 位元組。寫入 `Vec` 不會失敗。
    pub fn to_vec<T: Encode<()>>(value: &T) -> Vec<u8> {
        minicbor::to_vec(value).expect("寫入 Vec 不會失敗")
    }

    /// 從 CBOR 位元組解碼（不驗協定版本）。
    pub fn from_slice<T>(bytes: &[u8]) -> Result<T, CborError>
    where
        T: for<'b> Decode<'b, ()>,
    {
        minicbor::decode(bytes).map_err(|e| CborError(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::cbor::to_vec;
    use super::*;
    use crate::geo::ArmSet;
    use crate::node::SensorNode;
    use crate::sim::SimConfig;
    use crate::types::SignalState;
    use std::time::Duration;

    fn roundtrip<T>(value: &T)
    where
        T: Encode<()> + for<'b> Decode<'b, ()> + PartialEq + std::fmt::Debug,
    {
        let bytes = to_vec(value);
        let back: T = cbor::from_slice(&bytes).expect("應能解回來");
        assert_eq!(&back, value);
    }

    fn empty_junction(j: Junction) -> JunctionReport {
        let n = lane_slots(j);
        JunctionReport {
            lane_queues: vec![0; n],
            lane_heads: vec![0; n],
            departed: vec![],
            arrived: 0,
            passed: 0,
            total_wait_s: 0,
            max_queue: 0,
        }
    }

    fn sample_report() -> QueueReport {
        let mut w = empty_junction(Junction::W);
        w.lane_queues[0] = 3;
        w.lane_heads[0] = Dest::pack([Dest::East, Dest::East, Dest::Surface]);
        w.departed = vec![DepartedVehicle {
            arm: Arm::OffRamp,
            lane: 2,
            dest: Dest::West,
        }];
        w.arrived = 370;
        w.passed = 363;
        w.total_wait_s = 4210;
        w.max_queue = 15;
        QueueReport {
            boot_id: 0x5f3a_91c2,
            seq: 1234,
            sent_ms: 1_765_000_000_000,
            sim_time_s: 1234,
            junctions: [w, empty_junction(Junction::E)],
            links: [
                LinkReport {
                    in_transit: 4,
                    occupancy: 9,
                    full_s: 0,
                },
                LinkReport {
                    in_transit: 0,
                    occupancy: 0,
                    full_s: 0,
                },
            ],
            weaving_conflicts: 12,
            scenario_applied: Scenario::PeakAsymmetric,
            surge_left_s: 0,
            applied_command_id: 4,
            controller_boot_id: 0x77aa_01bc,
            ambulance: None,
            discharging: true,
            last_rtt_us: Some(842),
            traffic_applied: TrafficSettings::default(),
            traceparent: None,
            proto_ver: PROTO_VER,
        }
    }

    fn sample_ack() -> ReportAck {
        ReportAck {
            controller_boot_id: 0x77aa_01bc,
            ack_seq: 1234,
            server_ms: 1_765_000_000_020,
            signals: [
                JunctionSignal::new(Junction::W, Layout::After, SignalState::green(1, 14), 0),
                JunctionSignal::new(Junction::E, Layout::After, SignalState::yellow(0, 2), 5),
            ],
            commands: vec![DownCommand {
                id: 5,
                kind: CommandKind::SetScenario(Scenario::Surge),
            }],
            speed: 4,
            proto_ver: PROTO_VER,
        }
    }

    fn all_kinds() -> Vec<CommandKind> {
        let mut v = vec![CommandKind::Reset];
        v.extend(
            [
                Scenario::PeakAsymmetric,
                Scenario::OffPeakBalanced,
                Scenario::Surge,
            ]
            .map(CommandKind::SetScenario),
        );
        v.extend(Direction::ALL.map(CommandKind::SpawnAmbulance));
        v.push(CommandKind::SetTraffic(TrafficSettings::default()));
        v.push(CommandKind::SetTraffic(TrafficSettings {
            volume_pct: 200,
            offramp_right_pct: 0,
            frontage_onramp_pct: 100,
            layout: Layout::Before,
            random_pedestrians: true,
            random_ambulances: true,
        }));
        v
    }

    #[test]
    fn 正確版本往返相等() {
        let r = sample_report();
        assert_eq!(decode_report(&to_vec(&r)).unwrap(), r);
        let mut r2 = r.clone();
        r2.ambulance = Some(AmbulanceWaiting {
            direction: Direction::EastWest,
            waited_s: 9,
            junction: None,
            approach_s: 0,
        });
        r2.discharging = false;
        assert_eq!(decode_report(&to_vec(&r2)).unwrap(), r2);

        let a = sample_ack();
        assert_eq!(decode_ack(&to_vec(&a)).unwrap(), a);
        for kind in all_kinds() {
            roundtrip(&DownCommand { id: 99, kind });
            let mut ack = sample_ack();
            ack.commands = vec![DownCommand { id: 1, kind }];
            assert_eq!(decode_ack(&to_vec(&ack)).unwrap(), ack);
        }

        let events = [
            SensorEvent::PedestrianButton,
            SensorEvent::AmbulanceApproaching {
                direction: Direction::NorthSouth,
            },
            SensorEvent::AmbulancePassed {
                direction: Direction::EastWest,
                junction: Junction::E,
                waited_s: 17,
                is_final: true,
            },
        ];
        for event in events {
            let ev = EventReport {
                boot_id: 1,
                sent_ms: 1_765_000_000_000,
                event,
                proto_ver: PROTO_VER,
            };
            assert_eq!(decode_event(&to_vec(&ev)).unwrap(), ev);
        }
        let h = HealthReport {
            boot_id: 1,
            sent_ms: 1_765_000_010_000,
            uptime_s: 86_400,
            version: "0.1.0".to_owned(),
            reports_sent: 86_000,
            reports_unanswered: 12,
            layout: Layout::After,
            link_travel_s: 8,
            link_storage_per_lane: 18,
            discharge_headway_s: 2,
            right_merge_headway_before_s: 3,
            right_merge_headway_after_s: 2,
            weave_headway_s: 4,
            ped_hold_s: 12,
            ramp_storage_per_lane_before: 9,
            ramp_storage_per_lane_after: 18,
            ambulance_approach_s: 8,
            pi: None,
            max_speed: Some(crate::types::MAX_SPEED),
            proto_ver: PROTO_VER,
        };
        assert_eq!(decode_health(&to_vec(&h)).unwrap(), h);
    }

    /// 舊版（單一路口）的 QueueReport 編號：0–20，沒有 proto_ver。
    #[derive(Encode)]
    #[cbor(map)]
    struct OldQueueReport {
        #[n(0)]
        boot_id: u32,
        #[n(1)]
        seq: u32,
        #[n(2)]
        sent_ms: u64,
        #[n(3)]
        sim_time_s: u32,
        #[n(15)]
        last_rtt_us: Option<u32>,
        #[n(16)]
        lanes_per_approach: u8,
        #[n(17)]
        lane_queues: Vec<u16>,
    }

    #[derive(Encode)]
    #[cbor(map)]
    struct OldAck {
        #[n(0)]
        controller_boot_id: u32,
        #[n(1)]
        ack_seq: u32,
        #[n(2)]
        server_ms: u64,
        #[n(4)]
        commands: Vec<DownCommand>,
    }

    /// 倍速欄位加進來之前的回應（當時的協定版本，只是沒有編號 5）。
    #[derive(Encode)]
    #[cbor(map)]
    struct AckWithoutSpeed {
        #[n(0)]
        controller_boot_id: u32,
        #[n(1)]
        ack_seq: u32,
        #[n(2)]
        server_ms: u64,
        #[n(3)]
        signals: [JunctionSignal; 2],
        #[n(4)]
        commands: Vec<DownCommand>,
        #[n(23)]
        proto_ver: u8,
    }

    #[test]
    fn 倍速欄位_所有合法值編解碼來回一致() {
        for k in crate::types::SPEEDS {
            let mut ack = sample_ack();
            ack.speed = k;
            let back = decode_ack(&to_vec(&ack)).unwrap();
            assert_eq!(back.speed, k);
            assert_eq!(back, ack);
        }
    }

    #[test]
    fn 倍速欄位_舊格式沒有該欄位解成一倍() {
        let base = sample_ack();
        let old = to_vec(&AckWithoutSpeed {
            controller_boot_id: base.controller_boot_id,
            ack_seq: base.ack_seq,
            server_ms: base.server_ms,
            signals: base.signals,
            commands: base.commands.clone(),
            proto_ver: PROTO_VER,
        });
        let ack = decode_ack(&old).expect("版本相同、只是少一個欄位，要能解");
        assert_eq!(ack.speed, 1);
        assert_eq!(ack.commands, base.commands);
    }

    #[test]
    fn 倍速欄位_非法值一律當一倍() {
        for bad in [0u8, 3, 5, 6, 7, 9, 10, 15, 17, 31, 33, 64, 100, 255] {
            let mut ack = sample_ack();
            ack.speed = bad;
            assert_eq!(decode_ack(&to_vec(&ack)).unwrap().speed, 1, "收到 {bad}");
        }
    }

    #[test]
    fn 倍速的節拍間隔是千分之一秒除以倍速() {
        use crate::types::{normalize_speed, speed_period};
        assert_eq!(speed_period(1), Duration::from_millis(1000));
        assert_eq!(speed_period(2), Duration::from_millis(500));
        assert_eq!(speed_period(4), Duration::from_millis(250));
        assert_eq!(speed_period(8), Duration::from_millis(125));
        assert_eq!(speed_period(16), Duration::from_micros(62_500));
        assert_eq!(speed_period(32), Duration::from_micros(31_250));
        assert_eq!(speed_period(3), Duration::from_millis(1000), "非法值當 1×");
        assert_eq!(normalize_speed(0), 1);
    }

    #[test]
    fn 舊版格式被拒_不會解成錯誤資料() {
        let old = to_vec(&OldQueueReport {
            boot_id: 2, // 刻意用小整數，確認不會被當成版本
            seq: 7,
            sent_ms: 1,
            sim_time_s: 1,
            last_rtt_us: None,
            lanes_per_approach: 2,
            lane_queues: vec![1, 2, 3, 4, 5, 6, 7, 8],
        });
        assert_eq!(
            decode_report(&old),
            Err(WireError::UnsupportedVersion {
                got: 0,
                want: PROTO_VER
            })
        );
        let old_ack = to_vec(&OldAck {
            controller_boot_id: 2,
            ack_seq: 1,
            server_ms: 1,
            commands: vec![],
        });
        assert_eq!(
            decode_ack(&old_ack),
            Err(WireError::UnsupportedVersion {
                got: 0,
                want: PROTO_VER
            })
        );
        let msg = decode_ack(&old_ack).unwrap_err().to_string();
        assert!(msg.contains("舊格式"), "{msg}");
        // 舊版事件 { 0: boot_id, 1: sent_ms, 2: [0, {}] }
        assert!(matches!(
            decode_event(&[0xa3, 0x00, 0x01, 0x01, 0x01, 0x02, 0x82, 0x00, 0xa0]),
            Err(WireError::UnsupportedVersion { got: 0, .. })
        ));
        assert!(matches!(
            decode_health(&[0xa1, 0x00, 0x01]),
            Err(WireError::UnsupportedVersion { got: 0, .. })
        ));
    }

    #[test]
    fn 其他版本被拒_包含內容形狀完全不同的未來格式() {
        for bad in [0u8, 1, 2, 3, 4, 255] {
            let mut r = sample_report();
            r.proto_ver = bad;
            assert_eq!(
                decode_report(&to_vec(&r)).unwrap_err(),
                WireError::UnsupportedVersion {
                    got: u64::from(bad),
                    want: PROTO_VER,
                }
            );
            let mut a = sample_ack();
            a.proto_ver = bad;
            assert!(matches!(
                decode_ack(&to_vec(&a)),
                Err(WireError::UnsupportedVersion { got, .. }) if got == u64::from(bad)
            ));
        }
        // 版本 6（未來）且其他欄位的型別跟現在完全不同：仍然先回版本錯誤，而不是解碼錯誤
        // { 0: "future", 23: 6 }
        let mut future = vec![0xa2, 0x00, 0x66];
        future.extend_from_slice(b"future");
        future.extend_from_slice(&[0x17, 0x06]);
        assert_eq!(
            decode_report(&future),
            Err(WireError::UnsupportedVersion {
                got: 6,
                want: PROTO_VER
            })
        );
        // 不定長度的 map 也能偵測：{_ 0: 1, 23: 9 }
        assert_eq!(
            peek_version(&[0xbf, 0x00, 0x01, 0x17, 0x09, 0xff]).unwrap(),
            9
        );
    }

    #[test]
    fn 壞資料與截斷回錯誤而不是_panic() {
        assert!(decode_report(&[]).is_err());
        assert!(decode_ack(&[0xff, 0xff, 0xff]).is_err());
        assert!(decode_health(b"not cbor at all").is_err());
        assert!(decode_event(&[0x80]).is_err(), "頂層不是 map");
        let full = to_vec(&sample_report());
        for n in 0..full.len() {
            assert!(decode_report(&full[..n]).is_err(), "截到 {n} 位元組應失敗");
        }
        let ack = to_vec(&sample_ack());
        for n in 0..ack.len() {
            assert!(decode_ack(&ack[..n]).is_err());
        }
        assert!(!decode_ack(&[]).unwrap_err().to_string().is_empty());
    }

    #[test]
    fn 車道陣列長度與幾何不符被拒() {
        let mut r = sample_report();
        r.junctions[0].lane_queues.pop();
        assert!(matches!(
            decode_report(&to_vec(&r)),
            Err(WireError::Malformed(_))
        ));
        let mut r = sample_report();
        r.junctions[1].lane_heads.push(0);
        assert!(!r.shape_ok());
        assert!(decode_report(&to_vec(&r)).is_err());
    }

    #[test]
    fn 車道存取函式() {
        let mut r = sample_report();
        let off = lane_offset(Junction::W, Arm::Frontage);
        assert_eq!(off, 5 + 3);
        assert_eq!(lane_slots(Junction::W), 15);
        r.junctions[0].lane_queues[off + 1] = 5;
        r.junctions[0].lane_queues[off] = 2;
        r.junctions[0].lane_heads[off + 1] = Dest::pack([Dest::OnRamp, Dest::Surface]);
        assert_eq!(r.lane_queue(Junction::W, Arm::Frontage, 1), 5);
        assert_eq!(r.lane_queue(Junction::W, Arm::Frontage, 4), 0, "超出車道數");
        assert_eq!(r.arm_queue(Junction::W, Arm::Frontage), 7);
        assert_eq!(r.critical_queue(Junction::W, Arm::Frontage), 5);
        assert_eq!(r.queue_len(Junction::W), 3 + 7);
        let heads = r.arm_lane_heads(Junction::W, Arm::Frontage);
        assert_eq!(
            heads[1],
            vec![
                Dest::OnRamp,
                Dest::Surface,
                Dest::West,
                Dest::West,
                Dest::West
            ]
        );
        assert_eq!(r.link(Link::Eastbound).occupancy, 9);
    }

    // ---- 大小 ----

    /// 讓節點跑 `secs` 秒，兩個路口輪流給主線與側向綠燈（固定配時 30／34 秒），回傳每秒的上報。
    fn run_node(secs: u32, layout: Layout) -> Vec<QueueReport> {
        let mut n = SensorNode::new(SimConfig::default(), 2026, 1, Scenario::PeakAsymmetric);
        let mut reports = Vec::new();
        for t in 0..secs {
            let rep = n.tick(1_765_000_000_000 + u64::from(t) * 1000).report;
            let sigs = [Junction::W, Junction::E].map(|j| {
                let off = if j == Junction::E { 10 } else { 0 };
                let c = (t + 68 - off) % 68;
                let state = if c < 30 {
                    SignalState::green(0, 30 - c as u8)
                } else if c < 34 {
                    SignalState::AllRed { remaining: 1 }
                } else if c < 64 {
                    SignalState::green(1, 64 - c as u8)
                } else {
                    SignalState::AllRed { remaining: 1 }
                };
                JunctionSignal::new(j, layout, state, 0)
            });
            n.apply_ack(&ReportAck {
                controller_boot_id: 77,
                ack_seq: t + 1,
                server_ms: 0,
                signals: sigs,
                commands: vec![],
                speed: 1,
                proto_ver: PROTO_VER,
            });
            reports.push(rep);
        }
        reports
    }

    /// 最壞情形：每條車道都有 8 台以上排隊且去向各不相同、每路口每秒 7 台駛離、
    /// 累計值很大、救護車在場、設定全開。
    fn saturated_report() -> QueueReport {
        let junction = |j: Junction| {
            let n = lane_slots(j);
            JunctionReport {
                lane_queues: (0..n).map(|i| 300 + i as u16).collect(),
                lane_heads: (0..n)
                    .map(|i| {
                        Dest::pack((0..8).map(|k| Dest::from_code(((i + k * 3) % 4) as u8)))
                            | 0b1100_0000_0000_0000
                    })
                    .collect(),
                departed: (0..7)
                    .map(|i| DepartedVehicle {
                        arm: Arm::ALL[i % 4],
                        lane: (i % 3) as u8 + 1,
                        dest: Dest::ALL[i % 4],
                    })
                    .collect(),
                arrived: 5_000_000_000,
                passed: 4_999_999_000,
                total_wait_s: 900_000_000_000,
                max_queue: 4_000_000,
            }
        };
        let mut r = sample_report();
        r.boot_id = u32::MAX;
        r.seq = u32::MAX;
        r.sent_ms = u64::MAX;
        r.sim_time_s = u32::MAX;
        r.junctions = [junction(Junction::W), junction(Junction::E)];
        r.links = [LinkReport {
            in_transit: 27,
            occupancy: u16::MAX,
            full_s: u32::MAX,
        }; 2];
        r.weaving_conflicts = u64::MAX;
        r.scenario_applied = Scenario::Surge;
        r.surge_left_s = u32::MAX;
        r.applied_command_id = u32::MAX;
        r.controller_boot_id = u32::MAX;
        r.ambulance = Some(AmbulanceWaiting {
            direction: Direction::EastWest,
            waited_s: u32::MAX,
            junction: Some(Junction::E),
            approach_s: u32::MAX,
        });
        r.last_rtt_us = Some(u32::MAX);
        // 最壞情況：帶著 26 位元組的 traceparent（全 0xff，每個位元組都用滿 2 位元組編碼）
        r.traceparent = Some(vec![0xff; 26]);
        r.traffic_applied = TrafficSettings {
            volume_pct: 200,
            offramp_right_pct: 100,
            frontage_onramp_pct: 100,
            layout: Layout::Before,
            random_pedestrians: true,
            random_ambulances: true,
        };
        r
    }

    #[test]
    fn 編碼大小_一般與飽和() {
        let size = |r: &QueueReport| (to_vec(r).len(), serde_json::to_vec(r).unwrap().len());

        // 一般：尖峰、改善後配置、跑到第 300 秒（約半個實驗）
        let reports = run_node(600, Layout::After);
        let mid = &reports[300];
        let normal = size(mid);
        let sizes: Vec<_> = reports[200..].iter().map(|r| size(r).0).collect();
        let (lo, hi) = (sizes.iter().min().unwrap(), sizes.iter().max().unwrap());
        let avg = sizes.iter().sum::<usize>() as f64 / sizes.len() as f64;
        println!(
            "QueueReport 一般（尖峰第 300 秒，排隊 W {} / E {} 台，駛離 {}+{} 台）：CBOR {} B，JSON {} B",
            mid.queue_len(Junction::W),
            mid.queue_len(Junction::E),
            mid.junctions[0].departed.len(),
            mid.junctions[1].departed.len(),
            normal.0,
            normal.1
        );
        println!("QueueReport 第 200–600 秒 CBOR：最小 {lo} B，平均 {avg:.0} B，最大 {hi} B");

        let sat_report = saturated_report();
        assert!(sat_report.shape_ok());
        for j in Junction::ALL {
            for arm in Arm::ALL {
                for l in 0..lane_count(j, arm) {
                    assert!(sat_report.lane_queue(j, arm, l) >= 8);
                }
            }
        }
        let sat = size(&sat_report);
        println!(
            "QueueReport 飽和（每車道 300+ 台、每路口每秒 7 台駛離、累計值取大）：CBOR {} B，JSON {} B",
            sat.0, sat.1
        );
        let ack = sample_ack();
        let (ac, aj) = (to_vec(&ack).len(), serde_json::to_vec(&ack).unwrap().len());
        println!("ReportAck（一筆指令）：CBOR {ac} B，JSON {aj} B");

        assert!(normal.0 < normal.1 && sat.0 < sat.1 && ac < aj);
        assert!(sat.0 < 1100, "飽和 CBOR {} B 超過上限 1100", sat.0);
        assert!(*hi < sat.0);
        // 往返不失真
        assert_eq!(decode_report(&to_vec(&sat_report)).unwrap(), sat_report);
        let _ = ArmSet::EMPTY;
    }

    #[test]
    fn 固定位元組不得改動() {
        // 線上格式的 golden bytes：編號被改到這裡會失敗。
        let ev = EventReport {
            boot_id: 1,
            sent_ms: 1000,
            event: SensorEvent::AmbulancePassed {
                direction: Direction::EastWest,
                junction: Junction::E,
                waited_s: 7,
                is_final: true,
            },
            proto_ver: PROTO_VER,
        };
        let expected: &[u8] = &[
            0xa4, // map(4)
            0x00, 0x01, // 0: boot_id = 1
            0x01, 0x19, 0x03, 0xe8, // 1: sent_ms = 1000
            0x02, 0x82, 0x02, // 2: event = [2, ...]（AmbulancePassed）
            0xa4, 0x00, 0x01, // { 0: direction = EastWest(1),
            0x01, 0x01, //   1: junction = E(1),
            0x02, 0x07, //   2: waited_s = 7,
            0x03, 0xf5, //   3: is_final = true }
            0x17, 0x05, // 23: proto_ver = 5
        ];
        assert_eq!(to_vec(&ev), expected);
        assert_eq!(decode_event(expected).unwrap(), ev);
    }

    #[test]
    fn 未知欄位會被忽略以便同版本內加欄位() {
        // 多塞一個編號 9 的欄位，仍應能解
        let bytes: &[u8] = &[
            0xa5, 0x00, 0x01, 0x01, 0x01, 0x02, 0x82, 0x00, 0xa0, 0x09, 0x00, 0x17, 0x05,
        ];
        let ev = decode_event(bytes).unwrap();
        assert_eq!(ev.event, SensorEvent::PedestrianButton);
    }

    #[test]
    fn json_也能往返_給_api_與除錯用() {
        let r = sample_report();
        let json = serde_json::to_string(&r).unwrap();
        assert_eq!(serde_json::from_str::<QueueReport>(&json).unwrap(), r);
    }

    // ---------- 後台加的選用欄位：traceparent 與 Pi 數值 ----------

    /// 最壞情況的 Pi 數值：所有欄位都有值、數字取各型別最大。
    fn worst_pi() -> crate::pi::PiHealth {
        use crate::pi::{PiHealth, RadarHealth};
        PiHealth {
            temp_c10: Some(i32::MIN),
            throttled: Some(u32::MAX),
            undervolt_alarm: Some(true),
            arm_mhz: Some(u32::MAX),
            load_x100: Some([u32::MAX; 3]),
            mem_total_mb: Some(u32::MAX),
            mem_avail_mb: Some(u32::MAX),
            uptime_s: Some(u32::MAX),
            wifi_link: Some(u32::MAX),
            wifi_dbm: Some(i32::MIN),
            radar: Some(RadarHealth {
                feed_connected: true,
                rx_connected: Some(true),
                aircraft_tracked: Some(u32::MAX),
                shutdown_stuck: Some(true),
            }),
        }
    }

    fn sample_health() -> HealthReport {
        HealthReport {
            boot_id: u32::MAX,
            sent_ms: u64::MAX,
            uptime_s: u64::MAX,
            version: "0.1.0-xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx".to_owned(),
            reports_sent: u64::MAX,
            reports_unanswered: u64::MAX,
            layout: Layout::After,
            link_travel_s: u16::MAX,
            link_storage_per_lane: u16::MAX,
            discharge_headway_s: u8::MAX,
            right_merge_headway_before_s: u8::MAX,
            right_merge_headway_after_s: u8::MAX,
            weave_headway_s: u8::MAX,
            ped_hold_s: u8::MAX,
            ramp_storage_per_lane_before: u16::MAX,
            ramp_storage_per_lane_after: u16::MAX,
            ambulance_approach_s: u8::MAX,
            pi: None,
            max_speed: Some(crate::types::MAX_SPEED),
            proto_ver: PROTO_VER,
        }
    }

    #[test]
    fn pi_數值最壞大小遠小於上限且缺值不編碼() {
        let mut h = sample_health();
        let without = to_vec(&h).len();
        h.pi = Some(worst_pi());
        let bytes = to_vec(&h);
        println!(
            "HealthReport 最壞（Pi 全欄位、數字取最大）：CBOR {} B（沒有 Pi 數值 {without} B）",
            bytes.len()
        );
        assert!(
            bytes.len() < 1100,
            "健康回報 CBOR {} B 超過上限 1100",
            bytes.len()
        );
        assert_eq!(decode_health(&bytes).unwrap(), h);

        // 缺值：整組 None 不編碼；個別欄位 None 也不編碼
        h.pi = None;
        assert_eq!(to_vec(&h).len(), without);
        let mut sparse = worst_pi();
        sparse.throttled = None;
        sparse.radar = None;
        sparse.wifi_dbm = None;
        h.pi = Some(sparse);
        let sparse_bytes = to_vec(&h);
        assert!(sparse_bytes.len() < bytes.len());
        assert_eq!(decode_health(&sparse_bytes).unwrap(), h);
        // 空的 PiHealth（Windows 或讀不到）也能往返
        h.pi = Some(crate::pi::PiHealth::default());
        assert_eq!(decode_health(&to_vec(&h)).unwrap(), h);
    }

    #[test]
    fn 舊版的健康回報與排隊上報沒有新欄位也解得開() {
        // 舊版健康回報：沒有編號 14 的 pi
        let old = HealthReport {
            pi: None,
            ..sample_health()
        };
        let decoded = decode_health(&to_vec(&old)).unwrap();
        assert_eq!(decoded.pi, None);
        // 舊版排隊上報：沒有編號 15 的 traceparent
        let mut r = sample_report();
        r.traceparent = None;
        assert_eq!(decode_report(&to_vec(&r)).unwrap().traceparent, None);
        // 有 traceparent 時是 byte string，往返相同
        r.traceparent = Some((0u8..26).collect());
        let back = decode_report(&to_vec(&r)).unwrap();
        assert_eq!(back.traceparent.as_deref().map(<[u8]>::len), Some(26));
        assert_eq!(back, r);
    }

    #[test]
    fn pi_欄位的編號不得改動() {
        // 線上格式的 golden bytes：只有溫度 52.3°C（523）與欠壓警報
        let pi = crate::pi::PiHealth {
            temp_c10: Some(523),
            undervolt_alarm: Some(false),
            ..Default::default()
        };
        let expected: &[u8] = &[
            0xa2, // map(2)
            0x00, 0x19, 0x02, 0x0b, // 0: temp_c10 = 523
            0x02, 0xf4, // 2: undervolt_alarm = false
        ];
        assert_eq!(to_vec(&pi), expected);
        assert_eq!(
            cbor::from_slice::<crate::pi::PiHealth>(expected).unwrap(),
            pi
        );
    }
}
