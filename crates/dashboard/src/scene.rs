//! 交流道的視覺模型：把每秒一筆的 `LiveState` 對帳成逐台車輛，每一幀用 `dt` 內插。
//!
//! - 排隊車：每條車道一個佇列，數量永遠等於後端回報的排隊數（超過可見長度的只顯示「+N」）。
//! - 駛離：上報裡的 `departed`（車道、去向）讓隊首車沿著軌跡開走；開進連接段的變成「連接段上的車」，
//!   到另一個路口時被下游的排隊接手，所以連接段上看到的車數與後端的行駛中台數一致。
//! - 救護車（含從路線起點開過來的接近階段）、行人都由狀態推出來。
//!
//! 外觀（車色、行人位置）用簡單的亂數決定，不影響任何統計；所有數字都來自後端。

use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use signalforge_shared::api::LiveState;
use signalforge_shared::geo::{
    Arm, Dest, Junction, LINK_LANES, Layout, lane_count, lane_dests, release_moves,
};
use signalforge_shared::types::{Direction, SignalState};

use crate::follow::{
    AMBULANCE, B_MAX, BRAKE_ON, CAR, GO_FRAC, HARD_GAP, HARD_PITCH, START_TRIGGER, V_TURN, accel,
    arrive_speed, react_first, react_follow, step_smooth,
};
use crate::world::{
    self, BOX_B, BOX_L, BOX_R, BOX_T, CAR_L, CAR_W, Frame, LINK_START, PITCH, Path, SLOT0,
    arm_heading, arm_len, build_path, enters_link, lane_cap, lane_lat, queue_xy, slot_s, spawn_s,
    to_queue_coords, turn_of, y_eb,
};

/// 外觀用的車色數。
pub const CAR_STYLES: usize = 8;
/// 車型數：0 小客車、1 休旅／掀背、2 箱型車、3 小貨車（車身長寬都一樣，只有車頂與車斗的畫法不同）。
pub const CAR_KINDS: usize = 4;
/// 排隊中的車超過這個離停止線距離就不打方向燈（只有隊首附近的幾台才打，不然整排都在閃）。
const SIGNAL_RANGE_S: f64 = SLOT0 + 2.0 * PITCH + 8.0;

/// 外觀編號：車色 ＋ 車型（`style % CAR_STYLES` 是車色、`style / CAR_STYLES` 是車型）。
/// 車型比例以小客車為主：為了畫面調整，不是統計值。
pub fn random_style(rng: &mut Lcg) -> usize {
    let color = rng.below(CAR_STYLES);
    let r = rng.next_f64();
    let kind = if r < 0.62 {
        0
    } else if r < 0.82 {
        1
    } else if r < 0.93 {
        2
    } else {
        3
    };
    color + CAR_STYLES * kind
}

/// 連接段上的車最久停留（秒，超過就丟掉：後端若沒有對應的到達，不讓它一直掛著）。
const TRANSIT_TTL_S: f64 = 40.0;
/// 連接段巡航速度的上下限（px/s）。
/// 欠著的抵達最多等多久（秒）就改從遠端生車。
const OWED_MAX_S: f64 = 6.0;
/// 上游路口還有進連接段的車停在線前等燈時，欠著的抵達最多等多久（約一個完整紅燈）。
const OWED_HELD_MAX_S: f64 = 80.0;
/// 欠的抵達等超過這麼久還接不到，就不管換車道會不會貼到旁邊的車，硬接。
const FORCE_ADOPT_S: f64 = 2.5;
/// 連接段上的車過了後端抵達時刻這麼久還沒人接手、也沒有欠它的車位，就收掉。
const ORPHAN_S: f64 = 3.0;
const V_TRANSIT_MIN: f64 = 14.0;
const V_TRANSIT_MAX: f64 = 90.0;
/// 積分單步上限（秒）。
const MAX_STEP: f64 = 1.0 / 30.0;
/// 每條車道最多記幾台待放行（背景分頁回來時不讓它無限累積）。
const MAX_PENDING: usize = 12;
/// 兩條併進同一條出口車道的軌跡，距離小於這個值才互相算前車。
const MERGE_RANGE: f64 = 70.0;
/// 離併入起點這麼近（沿軌跡，px）才開始互相排先後，約是從 36 km/h 煞到停的距離再留一點。為了畫面調整。
const MERGE_ZONE: f64 = 90.0;
/// 預先起步：綠燈亮、該車道有車在排隊，隊首立刻慢慢往前爬，
/// 最遠爬到「車頭剛好到斑馬線遠端」（中心離停止線 `XWALK - CAR_L/2` 之外）就停住等放行回報。
/// 後端的放行是「車通過停止線」的時刻（綠燈後 2–3 秒），畫面收到回報才開始加速會晚好幾秒。
const PRESTART_FLOOR: f64 = -(world::XWALK - CAR_L / 2.0);
/// 預先起步的爬行速度，大約讓隊首在綠燈後這麼多模擬秒爬到定位。
const PRESTART_ARRIVE_S: f64 = 2.0;
/// 左轉車讓對向直行車的最長時間（模擬秒）：有上限，所以不會互相卡死。
const LEFT_YIELD_S: f64 = 2.0;
/// 左轉車放行後，在軌跡距離這麼遠（方框入口前）停住等對向直行車清空；
/// 放行後最多等這麼多模擬秒（含放行前讓的那段），之後照常開。為了畫面調整。
const LEFT_HOLD_DIST: f64 = 14.0;
const LEFT_HOLD_S: f64 = 3.0;
/// 連接段來向從遠端生車時，生出點前後這麼遠內不能有別的車（px）。
const SPAWN_CLEAR: f64 = 90.0;
/// 找前車的最遠距離（px）。
const LEAD_RANGE: f64 = 120.0;
/// 差分太大（分頁在背景很久）就不演動畫，直接重建。
pub const RESUME_GAP_S: f64 = 1.0;
const MAX_PEDS: usize = 60;

/// 極簡 LCG：只拿來決定車色、行人位置這類外觀。
#[derive(Debug, Clone)]
pub struct Lcg(u64);

impl Lcg {
    pub const fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn next_f64(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) as f64) / ((1u64 << 31) as f64)
    }

    pub fn below(&mut self, n: usize) -> usize {
        ((self.next_f64() * n as f64) as usize).min(n.saturating_sub(1))
    }
}

#[derive(Debug, Clone)]
pub enum Mode {
    /// 在車道隊列裡。
    Queue,
    /// 已放行，沿軌跡通過路口。
    Depart {
        path: Rc<Path>,
        dist: f64,
        rot: bool,
        link: bool,
    },
    /// 在連接段上行駛；`dir` ＋1 往東（去 E）、－1 往西（去 W）。
    Transit { dir: f64, age: f64 },
}

#[derive(Debug, Clone)]
pub struct Car {
    #[allow(dead_code)]
    pub id: u64,
    pub x: f64,
    pub y: f64,
    pub heading: f64,
    pub v: f64,
    pub style: usize,
    pub amb: bool,
    /// 本地座標的去向與轉向（打方向燈用）。
    pub dest: Dest,
    pub turn: i8,
    /// 排隊座標（本地座標）：離停止線的距離與橫向位置。
    pub s: f64,
    pub lat: f64,
    /// 排隊中還在移動（煞車燈用）。
    pub moving: bool,
    /// 上一步的加速度（px/s²），給起步的加速度變化率限制用。
    pub acc: f64,
    /// 平滑後的加速度（煞車燈用，避免跟車時微小的忽快忽慢讓燈閃爍）。
    acc_s: f64,
    /// 煞車燈是否亮著（減速中）；停等中的排隊車由畫面另外判斷。
    pub brake: bool,
    /// 隊首等待起步的反應計時（秒）。
    pub react: f64,
    /// 放行順序（全場遞增，除錯用）。
    pub seq: u64,
    /// 進連接段的車：後端記的抵達時刻（場景時間，秒）。連接段上的車依它調整車速，
    /// 讓畫面上的車大約在後端「抵達下游」的那一刻到隊尾，被排隊接手時不會跳位。
    pub eta: f64,
    /// 放行瞬間車身偏離軌跡的位移（世界座標），之後很快歸零，避免橫向瞬移。
    pub slip: (f64, f64),
    /// 連續靜止（速度 < 1）的秒數；卡住的保險用。
    pub still_s: f64,
    /// 淡出進度：0 ＝ 沒在淡出，0 到 1 ＝ 淡出中（1 就收掉）。
    pub fade: f64,
    /// 救護車在方框裡靜止超過 `AMB_FORCE_S` 後鎖定：開走之前不再等側向的車（不然動一下又被擋、永遠算不到門檻）。
    pub push: bool,
    pub mode: Mode,
}

impl Car {
    /// 現在要不要打方向燈：排隊時一直打，駛離時打到轉完彎為止。
    /// 記下這一步的加速度並更新煞車燈（平滑＋遲滯：減速超過門檻才亮，明顯放鬆了才滅）。
    fn note_acc(&mut self, acc: f64, dt: f64) {
        self.acc = acc;
        self.acc_s += (acc - self.acc_s) * (1.0 - (-dt / 0.12).exp());
        if self.acc_s < -BRAKE_ON && self.v > 2.0 {
            self.brake = true;
        } else if self.acc_s > -0.4 * BRAKE_ON || self.v <= 2.0 {
            self.brake = false;
        }
    }

    pub fn signaling(&self) -> i8 {
        match &self.mode {
            Mode::Queue if self.s <= SIGNAL_RANGE_S => self.turn,
            Mode::Queue => 0,
            Mode::Depart { path, dist, .. } if *dist < path.turn_end => self.turn,
            _ => 0,
        }
    }
}

#[derive(Debug)]
pub struct Lane {
    pub j: Junction,
    /// 路口自己的來向名稱與本地座標的來向。
    pub own_arm: Arm,
    pub arm: Arm,
    pub lane: usize,
    pub cars: VecDeque<Car>,
    /// 後端回報的排隊總數（含已放行但還沒起步的）。
    pub total: u32,
    /// 後端已回報放行、畫面上還沒起步的車（本路口自己的去向與已等了多久）。
    pub pending: VecDeque<Pending>,
    /// 連接段供車的來向：後端已經回報抵達、但畫面上對應的車還沒開到（等連接段上的車接手）的台數。
    pub owed: u32,
    /// 最舊那台等了多久（秒）；等太久就改從遠端生一台。
    pub owed_age: f64,
}

/// 一個路口這一輪時相走到哪：智慧配時沒有左轉需求時會整個跳過 `left`，
/// 時相列要看得出來，所以記「走過」與「被跳過」。
#[derive(Debug, Clone, Default)]
pub struct PhaseTrack {
    /// 最後一個綠燈／黃燈所屬的時相。
    pub last: Option<usize>,
    pub visited: Vec<bool>,
    pub skipped: Vec<bool>,
}

/// 智慧配時提早結束的綠燈：記下是哪個時相、綠燈走了計畫長度的多少比例，
/// 時相列據此畫「被截短」的那一格，不讓它看起來像跑滿。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EarlyCut {
    pub phase: usize,
    /// 切換當下綠燈已走的比例（0..1）。
    pub frac: f64,
}

/// 這個號誌狀態的倒數秒數是不是「上限」而不是實際剩餘時間。
///
/// 智慧配時的綠燈滿最短綠燈後，本時相清空或別的時相排隊多就會提早結束（`green_tick`），
/// 救護車優先綠燈在車通過時也會提早結束，所以兩者的倒數都只是「最多還有幾秒」。
/// 感知離線時智慧配時照輪轉、不提早結束，倒數是準的。黃燈、全紅、行人時相一定走滿。
pub const fn countdown_is_cap(smart: bool, sensor_online: bool, signal: &SignalState) -> bool {
    match signal {
        SignalState::Green { .. } => smart && sensor_online,
        SignalState::Ambulance { .. } => true,
        SignalState::Yellow { .. }
        | SignalState::AllRed { .. }
        | SignalState::Pedestrian { .. } => false,
    }
}

/// 倒數文字：上限寫「最多再 N 秒」，準確的寫「N 秒」。
pub fn countdown_text(rem: u32, cap: bool) -> String {
    if cap {
        format!("最多再 {rem} 秒")
    } else {
        format!("{rem} 秒")
    }
}

/// 路口小卡上、倒數數字前面的字：說清楚「最多」是什麼的最多。
/// 綠燈寫「綠燈最多再」（智慧配時的綠燈清空就會提早換燈）；救護車優先寫「優先最多再」（車一通過就收）。
/// 不是上限的倒數（黃燈、全紅、行人時相、固定配時）回空字串。
pub const fn countdown_prefix(signal: &SignalState, cap: bool) -> &'static str {
    match (cap, signal) {
        (false, _) => "",
        (true, SignalState::Ambulance { .. }) => "優先最多再",
        (true, _) => "綠燈最多再",
    }
}

/// 兩筆相鄰狀態之間是不是發生了提早換燈：上一筆是某時相的綠燈、這一筆變成同一時相的黃燈，
/// 而且經過的 tick 數比上一筆的剩餘秒數少（正常跑完剛好等於剩餘秒數；中間掉了幾筆也不會誤判）。
/// 只看真的狀態轉移；`smart` 要求前後兩筆都是智慧配時。
pub fn early_cut(
    prev: (&SignalState, u64, u8),
    cur: (&SignalState, u64),
    smart: bool,
) -> Option<EarlyCut> {
    let (SignalState::Green { phase, remaining }, prev_tick, prev_total) = (prev.0, prev.1, prev.2)
    else {
        return None;
    };
    let SignalState::Yellow { phase: yp, .. } = cur.0 else {
        return None;
    };
    let dt = cur.1.checked_sub(prev_tick)?;
    if !smart || yp != phase || *remaining < 2 || dt == 0 || dt >= u64::from(*remaining) {
        return None;
    }
    let total = f64::from(prev_total.max(*remaining)).max(1.0);
    Some(EarlyCut {
        phase: usize::from(*phase),
        frac: (1.0 - f64::from(*remaining) / total).clamp(0.0, 1.0),
    })
}

impl PhaseTrack {
    /// 收到新的狀態：`phase` 是目前綠燈／黃燈的時相（全紅、行人時相為 `None`），`n` 是時相數。
    pub fn observe(&mut self, phase: Option<usize>, n: usize) {
        if self.visited.len() != n {
            self.visited = vec![false; n];
            self.skipped = vec![false; n];
            self.last = None;
        }
        let Some(q) = phase.filter(|q| *q < n) else {
            return;
        };
        if self.last == Some(q) {
            return;
        }
        match self.last {
            // 往後走：中間沒走到的算跳過
            Some(p) if q > p => {
                self.skipped[p + 1..q].fill(true);
            }
            // 回到前面（或第一次看到）＝新的一輪：重來，這一輪在 q 之前的時相算跳過
            Some(_) => {
                self.visited.fill(false);
                self.skipped.fill(false);
                self.skipped[..q].fill(true);
            }
            None => {
                self.visited.fill(false);
                self.skipped.fill(false);
            }
        }
        self.visited[q] = true;
        self.skipped[q] = false;
        self.last = Some(q);
    }
}

/// 後端回報放行、畫面還沒讓它起步的一台車。
#[derive(Debug, Clone, Copy)]
pub struct Pending {
    pub dest: Dest,
    /// 收到回報後經過的秒數。
    pub age: f64,
}

impl Lane {
    pub fn overflow(&self) -> u32 {
        self.total
            .saturating_sub(self.cars.len() as u32 + self.owed)
    }
}

impl Approach {
    /// 路線上「照時間表」該在的位置（離停止線的距離）：從 `spawn_s` 開到隊首位置，到站前減速。
    fn path_s(&self) -> f64 {
        let p = self.prog.clamp(0.0, 1.0);
        let k = 1.0 - (1.0 - p).powf(APPROACH_EASE);
        let from = world::approach_from_s(self.arm);
        from + (SLOT0 - from) * k
    }

    /// 依進度把車擺到路線上；中途偏向車道邊緣，到停止線時回到車道中心。
    ///
    /// `limit` 是同車道前方最近一台車的位置加上跟車距離（沒有前車為負無限大）：救護車不穿過前車，
    /// 照時間表該在的位置被前車擋住時就跟在後面，前車開走了再追上去。為了不急煞，離 `limit` 還有
    /// 一段煞車距離（`v² / 2b`）就先減速。位置只往停止線的方向走（不倒退），每步最多走 `AMB_VMAX × dt`。
    fn place(&mut self, limit: f64, dt: f64) {
        let p = self.prog.clamp(0.0, 1.0);
        let path_s = self.path_s();
        let s = if self.placed && dt > 0.0 {
            let prev = self.car.s;
            let v = self.car.v.max(0.0);
            let target = path_s.max(limit + v * v / (2.0 * AMB_BRAKE));
            let s = target.max(prev - AMB_VMAX * dt).min(prev.max(limit));
            self.car.v = ((prev - s) / dt).max(0.0);
            s
        } else {
            self.placed = true;
            self.car.v = 0.0;
            path_s.max(limit)
        };
        // 偏向讓路方向的另一側一點點，和讓到路邊的排隊車錯開
        let shift =
            -pull_dir(self.arm, self.lane) * AMB_SHIFT * (std::f64::consts::PI * p).sin().max(0.0);
        let lat = lane_lat(self.arm, self.lane) + shift;
        let f = Frame::of(self.j);
        let (lx, ly, lh) = queue_xy(self.arm, lat, s);
        let (x, y) = f.pt((lx, ly));
        let c = &mut self.car;
        c.x = x;
        c.y = y;
        c.heading = f.heading(lh);
        c.s = s;
        c.lat = lat;
        c.moving = c.v > 2.0;
    }
}

#[derive(Debug, Clone)]
pub struct Ped {
    pub from: (f64, f64),
    pub to: (f64, f64),
    pub t: f64,
    pub speed: f64,
    pub tone: usize,
    pub phase: f64,
}

/// 高架上的裝飾車（只是風景，與後端數據無關）。
#[derive(Debug, Clone, Copy)]
pub struct DecoCar {
    pub x: f64,
    pub y: f64,
    pub v: f64,
    pub style: usize,
}

/// 畫面與後端對帳用的累計數（驗證「畫面通過的車數＝後端回報的放行數」）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    /// 後端回報放行（`departed`）的車數累計。
    pub reported: u64,
    /// 畫面上已經讓它起步的車數累計。
    pub started: u64,
    /// 畫面來不及演、直接略過的放行數（待放行佇列滿了才會發生）。
    pub dropped: u64,
    pub transit_in: u64,
    pub adopted: u64,
    pub ttl_killed: u64,
    pub trimmed: u64,
    /// 開到隊尾、併入數字牌（畫不下的排隊車）的車數。
    pub absorbed: u64,
    /// 後端不再欠到達的車（在隊尾收掉）。
    pub orphaned: u64,
    /// 沒排隊、直接過的車數（綠燈中連接段來車，不在放行回報裡）。
    pub through: u64,
    /// 救護車卡住或後端早已沒有它、超過上限而淡出收掉的台數（正常為 0）。
    pub amb_faded: u64,
    /// 一般車在方框裡靜止超過上限而淡出收掉的台數（正常為 0）。
    pub stuck_faded: u64,
    /// 最後防線：車道群的車比車道放得下的多、或開過停止線後被卡住，淡出收掉的台數（正常為 0）。
    pub capped: u64,
    /// 救護車在方框裡靜止超過 `AMB_FORCE_S`、啟動「不再等側向車」的次數（正常為 0，不是 0 代表還有互等）。
    pub amb_pushed: u64,
    /// 後端已無救護車、畫面殘留超過 `RESID_FORCE_S`、啟動強制開走的次數（正常為 0）。
    pub resid_forced: u64,
    /// 因救護車規則（它在後面接近、或在方框裡）而擋住「後端已放行、燈也允許」的隊首車的累計車道·毫秒。
    pub amb_hold_ms: u64,
    /// 其中救護車不在方框裡（只是在這條車道後面接近）的部分。
    pub amb_hold_outside_ms: u64,
}

impl Stats {
    #[cfg(test)]
    /// 已回報但還沒演出來的放行數。
    pub fn backlog(&self) -> u64 {
        self.reported.saturating_sub(self.started + self.dropped)
    }
}

/// 救護車從路線起點開向停止線的接近階段（後端還沒把它排進車道，所以不在 `lanes` 裡）。
/// 位置完全由「還有幾秒到停止線」決定：兩筆推播之間依模擬時間內插，不會倒退、不會跳位。
#[derive(Debug, Clone)]
pub struct Approach {
    /// 畫面用的車（位置、朝向每幀更新）。
    pub car: Car,
    pub j: Junction,
    pub direction: Direction,
    /// 本地座標的來向與車道。
    arm: Arm,
    lane: usize,
    /// 沿路線走了多少（0 起點、1 停止線）；只增不減。
    pub prog: f64,
    /// 預計到停止線的場景時間（模擬秒）。
    arrive_t: f64,
    /// 到站了（後端已說它在停止線），動畫收尾到停止線，等到放行就交給路口的車流開過去。
    landing: bool,
    /// 後端已經說它通過了（或救護車不見了）：快點收尾到停止線就開過去，不可以直接消失。
    gone: bool,
    /// 路口自己的來向與去向（查放行用）。
    own_arm: Arm,
    own_dest: Dest,
    /// 已經擺過一次位置（之後每步才受速度與前車的限制）。
    placed: bool,
}

/// 接近階段靠近停止線時的減速曲線指數：大於 1 ＝ 起點快、到站慢下來。
const APPROACH_EASE: f64 = 1.35;
/// 每收到一筆推播，預計到站時間最多往後端的值挪這麼多秒（後端的剩餘秒數是整數，單筆可能差一秒，
/// 一次校正到位會讓車忽快忽慢或停下來；慢慢挪，速度變化不超過幾成）。
const APPROACH_SLEW_S: f64 = 0.3;
/// 後端說到了（或已通過）時，收尾到停止線用幾秒。
const APPROACH_LAND_S: f64 = 0.4;
/// 救護車跟前車時，中心距的下限（車長加一點）：比一般車的車位略大，因為救護車比較長。
const AMB_FOLLOW: f64 = CAR_L + 5.5;
/// 救護車走的 0 號車道上排隊的車，在救護車從後面接近時往路邊（外側車道線外或中央分隔島）讓出的橫向距離（px）；
/// 隊首車為了讓救護車而多等的上限（秒）。
const YIELD_HOLD_S: f64 = 6.0;
/// 救護車本身偏向另一側 [`AMB_SHIFT`]，兩者中心距離 ≥ 兩車半寬之和加餘裕。
const YIELD_PULL: f64 = 9.0;
/// 救護車在 0 號車道上偏離車道中心的距離（px），方向與讓路的車相反。
const AMB_SHIFT: f64 = 2.0;
/// 救護車離後方多遠（px）就開始讓路。
const YIELD_RANGE: f64 = 170.0;
/// 救護車已經開過去多遠（px）之後讓路的車才回到車道中心（要夠長，不然車回中心時救護車還在旁邊）。
const YIELD_PAST: f64 = 40.0;
/// 接近中的救護車被前車擋住時的煞車度（px/s²，約 6 m/s²）：用來算「離前車多遠就要開始減速」。
const AMB_BRAKE: f64 = 24.0;
/// 接近中的救護車每個模擬秒最多往停止線走多遠（px）。
const AMB_VMAX: f64 = 110.0;
/// 離開連接段的救護車（不受排隊限制、直直開過去）的巡航速度與離開畫面的邊界。
const AMB_TRANSIT_V: f64 = 62.0;
/// 救護車在路口方框裡連續靜止超過這麼久（模擬秒）：不再等任何側向的車，直接沿軌跡開走。
/// 正常通過時方框裡不會靜止（掃描實測最長 0 秒），3 秒夠分辨「卡住」與「讓前車起步」。
const AMB_FORCE_S: f64 = 3.0;
/// 救護車在方框裡靜止到這麼久還走不了（前面真的有東西擋死）：淡出。
const AMB_FADE_S: f64 = 10.0;
/// 後端已經沒有救護車、畫面上還留著救護車超過這麼久（模擬秒）：不再等側向的車與紅燈，直接開走。
/// 正常情況畫面比後端慢收尾（後端在停止線就算通過，畫面還要開過方框、開出畫面）：
/// 連續派車實測最長約 5 秒，後端隨機放救護車（下匝道路線開到畫面底）實測最長 12.3 秒，所以 20 秒才算異常。
const RESID_FORCE_S: f64 = 20.0;
/// 後端已經沒有救護車、畫面上還留著超過這麼久（約正常收尾最長值的 3 倍）：淡出，不讓畫面永久留著。
const RESID_FADE_S: f64 = 40.0;
/// 一般車在方框裡靜止超過這麼久（正常最長約 8–11 秒，見長跑測試）：淡出，不讓畫面永久僵住。
const BOX_STILL_FADE_S: f64 = 15.0;
/// 淡出需要的秒數。
const FADE_S: f64 = 1.2;
/// 線前的駛離車超出新車出生點（車道盡頭、畫面之外）多少 px 才收掉（兩個車位）。
const CAP_SLACK_S: f64 = 2.0 * PITCH;
/// 駛離車開過停止線後（不在方框裡、不往連接段）靜止超過這麼久：淡出。正常等行人、等前車最長約 15 秒。
const EXIT_STILL_FADE_S: f64 = 30.0;

pub struct Scene {
    pub lanes: Vec<Lane>,
    lane_base: [[usize; 4]; 2],
    pub movers: Vec<Car>,
    pub peds: Vec<Ped>,
    pub deco: Vec<DecoCar>,
    pub live: Option<LiveState>,
    /// 收到最近一筆狀態時的 `performance.now()`，用來讓倒數連續遞減。
    pub recv_ms: f64,
    pub time: f64,
    pub reduced_motion: bool,
    pub after: bool,
    /// 連接段行駛時間（秒），由 `/api/geometry` 取得。
    pub link_travel_s: f64,
    /// 救護車從路線起點開到停止線的總秒數（感知層健康資料的 `ambulance_approach_s`）。
    pub approach_total_s: f64,
    /// 正在接近停止線的救護車（沒有就是 `None`）。
    pub approach: Option<Approach>,
    /// 這台救護車已經在路口（接近或排隊）出現過：之後 `junction` 為空才是在連接段上。
    amb_seen: bool,
    /// 這台救護車的接近動畫已經交給路口車流（開過停止線了）：隊首不再標救護車、也不再補車。
    amb_handed: bool,
    /// 後端已經沒有救護車、畫面上卻還有救護車的累計秒數（沒有就是 0）；保險用。
    no_amb_s: f64,
    pub stats: Stats,
    /// 各路口各來向（路口自己的來向編號）綠燈放行開始的場景時間；沒在放行為 `None`。
    move_since: [[[Option<f64>; 4]; 4]; 2],
    /// 各路口的時相走到哪、哪些被跳過（時相列用）。
    pub phase_track: [PhaseTrack; 2],
    /// 各路口最近一次提早換燈（黃燈與全紅期間保留，下一個綠燈開始時清掉）。
    pub early: [Option<EarlyCut>; 2],
    /// 兩條連接段（東行、西行）是否滿載：滿載時通往連接段的隊首不預先起步（後端不會放行）。
    link_full: [bool; 2],
    paths: HashMap<(u8, u8, u8, bool), Rc<Path>>,
    last_seq: Option<u32>,
    next_id: u64,
    next_seq: u64,
    rng: Lcg,
    ped_timer: f64,
}

impl Default for Scene {
    fn default() -> Self {
        Self::new()
    }
}

impl Scene {
    pub fn new() -> Self {
        let mut lanes = Vec::new();
        let mut lane_base = [[0; 4]; 2];
        for j in Junction::ALL {
            let f = Frame::of(j);
            for arm in Arm::ALL {
                lane_base[j.index()][arm.index()] = lanes.len();
                for lane in 0..lane_count(j, arm) {
                    lanes.push(Lane {
                        j,
                        own_arm: arm,
                        arm: f.arm(arm),
                        lane,
                        cars: VecDeque::new(),
                        total: 0,
                        pending: VecDeque::new(),
                        owed: 0,
                        owed_age: 0.0,
                    });
                }
            }
        }
        let mut rng = Lcg::new(0x5167_4e41);
        let deco = (0..14)
            .map(|i| {
                let sb = i % 2 == 0;
                DecoCar {
                    x: if sb {
                        560.0 + 18.0 * rng.below(3) as f64
                    } else {
                        640.0 - 18.0 * rng.below(3) as f64
                    },
                    y: world::WORLD_TOP + rng.next_f64() * world::WORLD_H,
                    v: (if sb { 1.0 } else { -1.0 }) * (55.0 + rng.next_f64() * 35.0),
                    style: rng.below(CAR_STYLES),
                }
            })
            .collect();
        Self {
            lanes,
            lane_base,
            movers: Vec::new(),
            peds: Vec::new(),
            deco,
            live: None,
            recv_ms: 0.0,
            time: 0.0,
            reduced_motion: false,
            after: true,
            link_travel_s: 8.0,
            approach_total_s: 8.0,
            approach: None,
            amb_seen: false,
            amb_handed: false,
            no_amb_s: 0.0,
            stats: Stats::default(),
            move_since: [[[None; 4]; 4]; 2],
            phase_track: [PhaseTrack::default(), PhaseTrack::default()],
            early: [None; 2],
            link_full: [false; 2],
            paths: HashMap::new(),
            last_seq: None,
            next_id: 1,
            next_seq: 1,
            rng,
            ped_timer: 0.0,
        }
    }

    fn lane_ix(&self, j: Junction, arm: Arm, lane: usize) -> Option<usize> {
        (lane < lane_count(j, arm)).then(|| self.lane_base[j.index()][arm.index()] + lane)
    }

    fn path_for(&mut self, arm: Arm, lane: usize, dest: Dest) -> Rc<Path> {
        let key = (arm.index() as u8, lane as u8, dest.code(), self.after);
        let after = self.after;
        self.paths
            .entry(key)
            .or_insert_with(|| {
                let mut p = build_path(arm, lane, dest, after);
                p.key = u32::from(key.0) * 10_000
                    + u32::from(key.1) * 1000
                    + u32::from(key.2) * 10
                    + u32::from(after);
                Rc::new(p)
            })
            .clone()
    }

    fn new_car(&mut self, dest: Dest, arm: Arm) -> Car {
        let id = self.next_id;
        self.next_id += 1;
        Car {
            id,
            x: 0.0,
            y: 0.0,
            heading: 0.0,
            v: 0.0,
            style: random_style(&mut self.rng),
            amb: false,
            dest,
            turn: turn_of(arm, dest),
            s: 0.0,
            lat: 0.0,
            moving: false,
            acc: 0.0,
            acc_s: 0.0,
            brake: false,
            react: 0.0,
            seq: 0,
            eta: 0.0,
            slip: (0.0, 0.0),
            still_s: 0.0,
            fade: 0.0,
            push: false,
            mode: Mode::Queue,
        }
    }

    /// 這條車道隨機抽一個允許的去向（本地座標）。
    fn random_dest(&mut self, j: Junction, own_arm: Arm, lane: usize) -> Dest {
        let f = Frame::of(j);
        let ds = lane_dests(j, own_arm).get(lane).copied().unwrap_or(&[]);
        if ds.is_empty() {
            return Dest::Surface;
        }
        f.dest(ds[self.rng.below(ds.len())])
    }

    // ------------------------------------------------------------ 狀態進來

    /// 收到一筆新狀態。`settle`：直接就位不演動畫（第一筆、或從背景回來）。
    pub fn on_state(&mut self, st: &LiveState, now_ms: f64, settle: bool) {
        // 後端重置（任何人按「重置車輛」或後台完整重置）：兩種冷卻都是按下去才跳高，倒數時只會變小。
        // 畫面上所有的車、救護車、待放行與讓路狀態一律清掉，隊列直接依新的後端狀態就位
        let reset = self.live.as_ref().is_some_and(|p| {
            st.cooldown.reset_vehicles_s > p.cooldown.reset_vehicles_s
                || st.cooldown.reset_s > p.cooldown.reset_s
        });
        if reset {
            self.reset_vehicles();
        }
        let first = self.live.is_none() || settle || reset;
        let after = st.layout == Layout::After;
        if after != self.after {
            self.after = after;
            self.paths.clear();
        }
        let new_report = self.last_seq != Some(st.report_seq);
        self.last_seq = Some(st.report_seq);

        self.link_full = [
            st.link.eastbound.occupancy >= st.link.eastbound.capacity,
            st.link.westbound.occupancy >= st.link.westbound.capacity,
        ];
        for j in Junction::ALL {
            let inter = st.intersection(j);
            self.phase_track[j.index()].observe(inter.phase_index, inter.phases.len());
            let smart = st.mode == signalforge_shared::types::Mode::Smart;
            let cut = self.live.as_ref().and_then(|p| {
                let pi = p.intersection(j);
                early_cut(
                    (&pi.signal, p.tick, pi.total_s),
                    (&inter.signal, st.tick),
                    smart && p.mode == st.mode,
                )
            });
            self.early[j.index()] = match (cut, inter.signal) {
                (Some(c), _) => Some(c),
                (None, SignalState::Yellow { .. } | SignalState::AllRed { .. }) if smart => {
                    self.early[j.index()]
                }
                _ => None,
            };
            // 放行以「動線」為單位（release_moves），不是來向遮罩：改善後的左轉專用時相
            // 來向遮罩會同時含 Wb、平面側車道、下匝道，但只有左轉與兩個右轉箭頭能走
            let moves = release_moves(j, st.layout, &inter.signal);
            for arm in Arm::ALL {
                for dest in Dest::ALL {
                    let slot =
                        &mut self.move_since[j.index()][arm.index()][usize::from(dest.code())];
                    if moves.contains(arm, dest) {
                        slot.get_or_insert(self.time);
                    } else {
                        *slot = None;
                    }
                }
            }
            if new_report && !first {
                for a in &inter.arms {
                    for d in &a.departed {
                        self.push_pending(j, a.arm, usize::from(d.lane), d.dest);
                    }
                }
            }
            for a in &inter.arms {
                for (lane, ls) in a.lanes.iter().enumerate() {
                    self.reconcile(j, a.arm, lane, ls.queue, &ls.head, first);
                }
            }
        }
        self.apply_ambulance(st);
        self.live = Some(st.clone());
        self.recv_ms = now_ms;
    }

    /// 後端回報某車道放行了一台：先記成待放行，由 `update_queues` 依反應時間與前車讓出的空間起步。
    fn push_pending(&mut self, j: Junction, own_arm: Arm, lane: usize, own_dest: Dest) {
        let Some(ix) = self.lane_ix(j, own_arm, lane) else {
            return;
        };
        self.stats.reported += 1;
        let l = &mut self.lanes[ix];
        if l.pending.len() >= MAX_PENDING {
            // 畫面跟不上後端（通常是背景分頁剛回來）：最舊的直接算開走，不讓待放行無限累積
            l.pending.pop_front();
            self.stats.dropped += 1;
        }
        l.pending.push_back(Pending {
            dest: own_dest,
            age: 0.0,
        });
    }

    /// 讓這條車道還沒放行的車數等於「後端排隊數＋待放行數」（最多實體化 `lane_cap`），並把已知的去向設上去。
    fn reconcile(
        &mut self,
        j: Junction,
        own_arm: Arm,
        lane: usize,
        queue: u32,
        head: &[Dest],
        settle: bool,
    ) {
        let Some(ix) = self.lane_ix(j, own_arm, lane) else {
            return;
        };
        let f = Frame::of(j);
        let arm = f.arm(own_arm);
        let pending_n = self.lanes[ix].pending.len();
        let target = (queue as usize + pending_n).min(lane_cap(arm));
        self.lanes[ix].total = queue + pending_n as u32;
        // 目標變少：先取消還欠著的，再從隊尾拿掉
        while self.lanes[ix].cars.len() + self.lanes[ix].owed as usize > target {
            if self.lanes[ix].owed > 0 {
                self.lanes[ix].owed -= 1;
            } else {
                self.lanes[ix].cars.pop_back();
                self.stats.trimmed += 1;
            }
        }
        while self.lanes[ix].cars.len() + (self.lanes[ix].owed as usize) < target {
            let k = self.lanes[ix].cars.len();
            let link_fed = !settle && arm == Arm::Wb;
            // 連接段供車的來向：接手連接段上快到了的車，畫面上才連續；
            // 還沒有車可接就先記著，等連接段上的車開到（不從遠端憑空生車，那裡正是上游路口的出口）
            let adopted = if link_fed {
                let min_s = self.lanes[ix]
                    .cars
                    .back()
                    .map_or(f64::NEG_INFINITY, |c| c.s);
                self.adopt_transit(j, f.pt((0.0, lane_lat(arm, lane))).1, false, min_s)
            } else {
                None
            };
            if link_fed && adopted.is_none() {
                let l = &mut self.lanes[ix];
                if l.owed == 0 {
                    l.owed_age = 0.0;
                }
                l.owed += 1;
                continue;
            }
            let known = if k < pending_n {
                Some(f.dest(self.lanes[ix].pending[k].dest))
            } else {
                head.get(k - pending_n).map(|d| f.dest(*d))
            };
            let dest = match known {
                Some(d) => d,
                None => self.random_dest(j, own_arm, lane),
            };
            let Some(car) = self.make_queue_car(ix, dest, settle, k, adopted) else {
                break;
            };
            self.lanes[ix].cars.push_back(car);
        }
        // 已知去向（待放行的車用放行回報的去向，之後是隊首起最多 8 台）
        let lane_ref = &mut self.lanes[ix];
        for (k, c) in lane_ref.cars.iter_mut().enumerate() {
            let d = if k < pending_n {
                Some(lane_ref.pending[k].dest)
            } else {
                head.get(k - pending_n).copied()
            };
            if let Some(d) = d {
                let d = f.dest(d);
                c.dest = d;
                c.turn = turn_of(arm, d);
            }
        }
    }

    /// 在車道 `ix` 的隊尾造一台排隊車：有連接段上的車可接就接手它的位置與速度，否則從遠端開進來。
    fn make_queue_car(
        &mut self,
        ix: usize,
        dest: Dest,
        settle: bool,
        k: usize,
        adopted: Option<Car>,
    ) -> Option<Car> {
        let (j, arm, lane) = {
            let l = &self.lanes[ix];
            (l.j, l.arm, l.lane)
        };
        let f = Frame::of(j);
        let mut car = self.new_car(dest, arm);
        car.lat = lane_lat(arm, lane);
        let tail = self.lanes[ix].cars.back().map(|c| (c.s, c.v));
        car.s = if settle {
            slot_s(k)
        } else {
            // 從可見道路的邊緣（畫面外一小段）開進來；連接段來向（Wb）沒有車可接才從遠端生，
            // 那裡是上游路口的出口，維持原本的位置
            let far = spawn_s(arm);
            tail.map_or(far, |(t, _)| {
                let at = if arm == Arm::Wb {
                    far.min(slot_s(k) + 90.0)
                } else {
                    far
                };
                (t + HARD_PITCH + 2.0).max(at)
            })
        };
        let mut back_s = f64::NEG_INFINITY;
        {
            // 同車道已放行、還在車道上開的車（含被紅燈擋在停止線前的）後面才生新車（不然兩台疊在一起）
            let (ai, li) = (arm.index() as u32, lane as u32);
            let back = self
                .movers
                .iter()
                .filter_map(|m| match &m.mode {
                    Mode::Depart {
                        path, dist, rot, ..
                    } if *rot == f.rot
                        && path.key / 10_000 == ai
                        && (path.key / 1000) % 10 == li
                        && *dist < SLOT0 =>
                    {
                        Some(SLOT0 - *dist)
                    }
                    _ => None,
                })
                .fold(f64::NEG_INFINITY, f64::max);
            if back.is_finite() {
                car.s = car.s.max(back + HARD_PITCH + 2.0);
                back_s = back;
            }
            if settle {
                car.s = car
                    .s
                    .max(tail.map_or(f64::NEG_INFINITY, |(t, _)| t + HARD_PITCH));
            }
        }
        // 遠端已經沒有空位（前面還有車擠著）：先不生，等前面的車開走再補
        if !settle
            && adopted.is_none()
            && arm == Arm::Wb
            && back_s.is_finite()
            && car.s > arm_len(arm) + 30.0
        {
            return None;
        }
        // 連接段來向從遠端生車（沒有車可接）：生出點附近有連接段上的車在跑，就先不生，等它們過去。
        // 不然新車一出現就成了牠們的前車，間距瞬間不夠，後面的車只能在一幀內急停。
        if !settle && adopted.is_none() && arm == Arm::Wb {
            let busy = self.movers.iter().any(|m| {
                let (ms, ml) = to_queue_coords(Arm::Wb, f.pt((m.x, m.y)));
                (ml - car.lat).abs() < world::LW * 0.8 && (ms - car.s).abs() < SPAWN_CLEAR
            });
            if busy {
                return None;
            }
        }
        // 救護車正在這條車道上（接近中或剛開過去）：生出點附近不生新車，免得疊在它身上
        if !settle && adopted.is_none() {
            let near_amb = self.amb_bodies().iter().any(|a| {
                let (ms, ml) = to_queue_coords(arm, f.pt((a.x, a.y)));
                (ml - car.lat).abs() < world::LW * 0.8 && (ms - car.s).abs() < 2.0 * PITCH
            });
            if near_amb {
                return None;
            }
        }
        let lead_s = tail.map_or(SLOT0 - PITCH, |(t, _)| t).max(back_s);
        car.v = if settle {
            0.0
        } else {
            arrive_speed(car.s - lead_s - CAR_L)
        };
        if let Some(t) = adopted {
            let (s, lat) = to_queue_coords(arm, f.pt((t.x, t.y)));
            car.s = s.max(tail.map_or(PRESTART_FLOOR, |(ts, _)| ts + HARD_PITCH));
            car.lat = lat;
            car.v = t.v;
            car.style = t.style;
            car.amb = t.amb;
        }
        Some(car)
    }

    /// 後端讓車「到了就直接過」（綠燈、車道沒排隊，不會出現在放行回報裡）：
    /// 連接段上這台車開到隊尾、而它那條車道綠燈中沒人排隊，就當成一個欠著的抵達加一筆待放行，
    /// 讓它接著開進路口，不是停在連接段盡頭再被收掉。
    fn pass_through(&mut self) {
        let now = self.time;
        let mut todo: Vec<(usize, usize)> = Vec::new();
        for (mi, c) in self.movers.iter().enumerate() {
            let Mode::Transit { dir, .. } = c.mode else {
                continue;
            };
            if c.amb {
                continue; // 救護車不排進任何車道，直直開過路口
            }
            let wall = if dir > 0.0 {
                2.0 * world::CX - 391.0
            } else {
                391.0
            };
            if c.v >= 3.0 || now <= c.eta + 1.0 || (c.x - wall).abs() > 45.0 {
                continue;
            }
            let j = if dir > 0.0 { Junction::E } else { Junction::W };
            let f = Frame::of(j);
            let best = self
                .lanes
                .iter()
                .enumerate()
                .filter(|(_, l)| l.j == j && l.arm == Arm::Wb && l.lane < LINK_LANES)
                .min_by(|(_, a), (_, b)| {
                    let ya = (f.pt((0.0, lane_lat(a.arm, a.lane))).1 - c.y).abs();
                    let yb = (f.pt((0.0, lane_lat(b.arm, b.lane))).1 - c.y).abs();
                    ya.total_cmp(&yb)
                });
            if let Some((ix, l)) = best
                && l.cars.is_empty()
                && l.owed == 0
                && l.pending.is_empty()
                && self.move_since[j.index()][l.own_arm.index()]
                    .iter()
                    .any(Option::is_some)
            {
                todo.push((mi, ix));
            }
        }
        for (_, ix) in todo {
            let (j, own_arm, lane) = (
                self.lanes[ix].j,
                self.lanes[ix].own_arm,
                self.lanes[ix].lane,
            );
            if !self.lanes[ix].cars.is_empty() || self.lanes[ix].owed > 0 {
                continue;
            }
            let dest = self.random_dest(j, own_arm, lane);
            if self.move_since[j.index()][own_arm.index()][usize::from(dest.code())].is_none() {
                continue;
            }
            let l = &mut self.lanes[ix];
            l.pending.push_back(Pending { dest, age: 0.0 });
            l.owed += 1;
            l.owed_age = 0.0;
            self.stats.through += 1;
        }
    }

    /// 往下游路口 `down` 的連接段上，上游路口還有沒開出去的車（待放行的隊首、或放行了還沒進連接段的駛離車）。
    fn link_cars_upstream(&self, down: Junction) -> bool {
        let up = if down == Junction::W {
            Junction::E
        } else {
            Junction::W
        };
        let fr = Frame::of(up);
        self.lanes.iter().any(|l| {
            l.j == up
                && matches!(l.arm, Arm::Eb | Arm::OffRamp)
                && l.pending.iter().any(|p| enters_link(l.arm, fr.dest(p.dest)))
        }) || self.movers.iter().any(|m| {
            matches!(&m.mode, Mode::Depart { link: true, rot, .. } if *rot == (up == Junction::E))
        })
    }

    /// 欠著的抵達：連接段上的車開到了就接手；等超過 `OWED_MAX_S` 還沒有，才從遠端生一台。
    fn claim_owed(&mut self, dt: f64) {
        self.pass_through();
        // 上游路口還有進連接段的車停在線前等燈：後端早就當它在連接段上了，下游欠的到達要等它，
        // 不從遠端另生一台（不然它之後開到時沒人認領、被收掉）
        let upstream_busy = [Junction::W, Junction::E].map(|d| self.link_cars_upstream(d));
        for ix in 0..self.lanes.len() {
            if self.lanes[ix].owed == 0 {
                continue;
            }
            self.lanes[ix].owed_age += dt;
            let (j, arm, lane) = (self.lanes[ix].j, self.lanes[ix].arm, self.lanes[ix].lane);
            let target_y = Frame::of(j).pt((0.0, lane_lat(arm, lane))).1;
            let min_s = self.lanes[ix]
                .cars
                .back()
                .map_or(f64::NEG_INFINITY, |c| c.s);
            let adopted =
                self.adopt_transit(j, target_y, self.lanes[ix].owed_age > FORCE_ADOPT_S, min_s);
            let wait_s = if upstream_busy[self.lanes[ix].j.index()] {
                OWED_HELD_MAX_S
            } else {
                OWED_MAX_S
            };
            if adopted.is_none() && self.lanes[ix].owed_age < wait_s {
                continue;
            }
            let (own_arm, lane) = (self.lanes[ix].own_arm, self.lanes[ix].lane);
            let dest = self.random_dest(j, own_arm, lane);
            let k = self.lanes[ix].cars.len();
            let Some(car) = self.make_queue_car(ix, dest, false, k, adopted) else {
                continue;
            };
            let l = &mut self.lanes[ix];
            l.cars.push_back(car);
            l.owed -= 1;
            // 剛才是強制接手（隔壁車道的車換過來）：還欠著的話下一台不必再等一輪，
            // 不然這條車道一次只補得到 1 台、補不上後端的放行速度（隔壁車道接過來的車比較多時）
            l.owed_age = if l.owed_age > FORCE_ADOPT_S {
                FORCE_ADOPT_S
            } else {
                0.0
            };
        }
    }

    /// 取走一台正開往路口 `j` 的連接段上的車（最接近它的那台）。
    ///
    /// `min_s`：目標車道隊尾車離停止線的距離。只接「在隊尾後面」的車：已經開到隊尾前面（別條車道上、
    /// 與這條車道的排隊車並排）的車被接手，會被往後搬到隊尾後面，畫面上就是瞬間倒退、
    /// 憑空出現在別的車前面，後面的車來不及煞。
    fn adopt_transit(
        &mut self,
        j: Junction,
        target_y: f64,
        force: bool,
        min_s: f64,
    ) -> Option<Car> {
        let toward = if j == Junction::E { 1.0 } else { -1.0 };
        let cands: Vec<(usize, f64, f64)> = self
            .movers
            .iter()
            .enumerate()
            .filter_map(|(i, c)| match c.mode {
                Mode::Transit { dir, .. } if (dir - toward).abs() < 0.1 && !c.amb => {
                    Some((i, c.x * toward, c.y))
                }
                _ => None,
            })
            .collect();
        // 只接各車道的領頭車（前面還有車的不能越過它去接），再挑最接近目標車道的；差不多遠就挑開得最遠的
        let f = Frame::of(j);
        let mut best: Option<(usize, f64)> = None;
        for &(i, progress, y) in &cands {
            let me = &self.movers[i];
            let s_me = to_queue_coords(Arm::Wb, f.pt((me.x, me.y))).0;
            let s_land = s_me.max(min_s + HARD_PITCH);
            // 要被往後搬到隊尾後面（它已經開到隊尾前面了）：搬過去的位置前後有別的連接段車就先不接，
            // 不然它會一下子冒到那台車的前面，那台車來不及煞
            if s_land - s_me > 1.0
                && !force
                && self.movers.iter().enumerate().any(|(k, o)| {
                    k != i
                        && matches!(o.mode, Mode::Transit { .. })
                        && ((o.y - me.y).abs() < world::LW * 0.9
                            || (o.y - target_y).abs() < world::LW * 0.9)
                        && {
                            let os = to_queue_coords(Arm::Wb, f.pt((o.x, o.y))).0;
                            (os - s_land).abs() < 2.0 * CAR_L + 2.0 * HARD_GAP
                        }
                })
            {
                continue;
            }
            let led = cands
                .iter()
                .any(|&(k, p, yy)| k != i && (yy - y).abs() < world::LW * 0.5 && p > progress);
            if led {
                continue;
            }
            // 要換車道的話，中間與目標車道上不能有車貼在旁邊（不然換道會穿過它）
            if !force && (y - target_y).abs() > 1.5 {
                let (lo, hi) = (y.min(target_y) - 8.0, y.max(target_y) + 8.0);
                let c = &self.movers[i];
                let (s_me, _) = to_queue_coords(Arm::Wb, f.pt((c.x, c.y)));
                let near_queue = self.lanes.iter().any(|l| {
                    l.j == j
                        && l.arm == Arm::Wb
                        && l.cars.iter().any(|o| {
                            (o.s - s_me).abs() < CAR_L + 6.0 && {
                                let oy = f.pt((0.0, o.lat)).1;
                                oy > lo && oy < hi
                            }
                        })
                });
                let near_mover = self.movers.iter().enumerate().any(|(k, o)| {
                    k != i && {
                        let (os, _) = to_queue_coords(Arm::Wb, f.pt((o.x, o.y)));
                        // 在我後面的（離停止線更遠）要多留一點：它跑得比我快，我換過去就成了它的前車
                        let clear = if os > s_me { 2.0 * CAR_L } else { CAR_L + 6.0 };
                        (os - s_me).abs() < clear && o.y > lo && o.y < hi
                    }
                });
                let blocked = near_queue || near_mover;
                if blocked {
                    continue;
                }
            }
            // 等了很久的領頭車優先：不然靠分向帶那條車道（要換去直行車道的）的車會一直輸給比較近的車，
            // 在連接段上卡到逾時
            let waited = match self.movers[i].mode {
                Mode::Transit { age, .. } => age,
                _ => 0.0,
            };
            let score = (y - target_y).abs() * 100.0 - progress - waited * 150.0;
            if best.is_none_or(|(_, sc)| score < sc) {
                best = Some((i, score));
            }
        }
        self.stats.adopted += u64::from(best.is_some());
        best.map(|(i, _)| self.movers.swap_remove(i))
    }

    fn apply_ambulance(&mut self, st: &LiveState) {
        let target: Option<(Junction, Arm)> =
            st.ambulance.and_then(|a| match (a.direction, a.junction) {
                // 後端還沒把救護車排進車道（剛按下去、還沒出現）時 `junction` 是空的：不標隊首
                (Direction::NorthSouth, Some(j)) => Some((j, Arm::OffRamp)),
                (Direction::NorthSouth, None) => None,
                (Direction::EastWest, Some(Junction::E)) => Some((Junction::E, Arm::Eb)),
                (Direction::EastWest, Some(Junction::W)) => Some((Junction::W, Arm::Eb)),
                (Direction::EastWest, None) => None,
            });
        self.sync_approach(st);
        // 接近中（或剛到、動畫還在收尾）：隊首還是一般車，救護車由接近動畫畫；
        // 動畫收掉之後才把隊首換成救護車
        let animating = self.approach.is_some();
        for l in &mut self.lanes {
            let is_target = l.lane == 0 && target == Some((l.j, l.own_arm));
            for (k, c) in l.cars.iter_mut().enumerate() {
                c.amb = is_target && k == 0 && !animating && !self.amb_handed;
            }
        }
        // 救護車在連接段上：要先看過它在路口（接近或排隊），`junction` 是空的才是進了連接段；
        // 不然剛按下按鈕、後端還沒讓它出現的那一刻會誤補一台
        match st.ambulance {
            None => {
                self.amb_seen = false;
                self.amb_handed = false;
            }
            Some(a) if a.junction.is_some() => self.amb_seen = true,
            Some(_) => {}
        }
        if let Some(a) = st.ambulance
            && (self.amb_seen || a.waited_s > 0)
            && a.direction == Direction::EastWest
            && a.junction.is_none()
            && !self.movers.iter().any(|c| c.amb)
            && !self.amb_handed
            && self.approach.is_none()
        {
            let mut car = self.new_car(Dest::East, Arm::Eb);
            car.amb = true;
            car.x = LINK_START + 30.0;
            car.y = y_eb(0);
            car.v = world::LW * 3.5;
            car.mode = Mode::Transit { dir: 1.0, age: 0.0 };
            self.movers.push(car);
        }
    }

    /// 依後端的救護車狀態建立、校正或收掉接近動畫。
    fn sync_approach(&mut self, st: &LiveState) {
        let approaching = st
            .ambulance
            .and_then(|a| a.junction.filter(|_| a.approach_s > 0).map(|j| (a, j)));
        let total = self.approach_total_s.max(1.0);
        match (approaching, self.approach.as_mut()) {
            (Some((a, j)), Some(ap)) if ap.j == j && ap.direction == a.direction => {
                // 預計到站時間：慢慢往後端的值挪（見 APPROACH_SLEW_S），車速平順變化、不會停下來等
                let want = self.time + f64::from(a.approach_s);
                ap.arrive_t += (want - ap.arrive_t).clamp(-APPROACH_SLEW_S, APPROACH_SLEW_S);
                ap.landing = false;
            }
            (Some((a, j)), _) => {
                // 新的一台（或換了路線）：依剩餘秒數直接擺到該在的位置
                let own_arm = match a.direction {
                    Direction::NorthSouth => Arm::OffRamp,
                    Direction::EastWest => Arm::Eb,
                };
                let f = Frame::of(j);
                let arm = f.arm(own_arm);
                let dest = match a.direction {
                    Direction::NorthSouth => Dest::Surface,
                    Direction::EastWest => Dest::East,
                };
                let mut car = self.new_car(f.dest(dest), arm);
                car.amb = true;
                car.moving = true;
                let prog = (1.0 - f64::from(a.approach_s) / total).clamp(0.0, 1.0);
                let own_dest = match a.direction {
                    Direction::NorthSouth => Dest::Surface,
                    Direction::EastWest => Dest::East,
                };
                let mut ap = Approach {
                    car,
                    j,
                    direction: a.direction,
                    arm,
                    lane: 0,
                    prog,
                    arrive_t: self.time + f64::from(a.approach_s),
                    landing: false,
                    gone: false,
                    own_arm,
                    own_dest,
                    placed: false,
                };
                let limit = self.approach_limit(&ap);
                ap.place(limit, 0.0);
                // 中途才看到救護車（或它從隊伍中段出現）：它前方 [`YIELD_RANGE`] 內的排隊車直接讓在路邊，
                // 不然它一出現就疊在車上
                let dir = pull_dir(ap.arm, ap.lane);
                for l in &mut self.lanes {
                    if l.j == ap.j && l.arm == ap.arm && l.lane == ap.lane {
                        for c in &mut l.cars {
                            let d = ap.car.s - c.s;
                            if d > -YIELD_PAST && d < YIELD_RANGE {
                                c.lat = lane_lat(l.arm, l.lane) + dir * YIELD_PULL;
                            }
                        }
                    }
                }
                self.approach = Some(ap);
            }
            (None, Some(ap)) => {
                // 後端說它到了停止線：動畫收尾到停止線，等放行就開過去。
                // 後端說它已經通過（救護車不見了、或換到連接段）：快點收尾、直接開過去，不可以憑空消失
                let still = st
                    .ambulance
                    .is_some_and(|a| a.direction == ap.direction && a.junction == Some(ap.j));
                ap.landing = true;
                ap.gone = !still;
            }
            (None, None) => {}
        }
    }

    /// 接近中的救護車前方最近一台車的位置加跟車距離（本地座標離停止線的距離）：
    /// 同一條車道剛放行、還在停止線後面慢慢開的車（排隊中的車會往旁邊讓，不算）。沒有就是負無限大。
    fn approach_limit(&self, ap: &Approach) -> f64 {
        let me = if ap.placed { ap.car.s } else { ap.path_s() };
        let f = Frame::of(ap.j);
        let (ai, li) = (ap.arm.index() as u32, ap.lane as u32);
        let mut limit = f64::NEG_INFINITY;
        for m in &self.movers {
            if let Mode::Depart {
                path, dist, rot, ..
            } = &m.mode
                && *rot == f.rot
                && path.key / 10_000 == ai
                && (path.key / 1000) % 10 == li
                && !m.amb
            {
                let s = SLOT0 - *dist;
                if s < me - 1.0 {
                    limit = limit.max(s + AMB_FOLLOW);
                }
            }
        }
        limit
    }

    /// 每幀推進接近動畫的進度與位置；到了停止線而且放行（或後端已說通過）就交給路口的車流開過去。
    /// 前面有車擋著時救護車跟在後面（見 [`Approach::place`]），輪到它、放行了、而且真的到了停止線才開過去；
    /// 後端說它已經通過時不再等，從目前的位置接著開（跟在前車後面）。
    fn update_approach(&mut self, dt: f64) {
        let now = self.time;
        let Some(mut ap) = self.approach.take() else {
            return;
        };
        // 進度：剩下的路除以剩下的時間，等於以平順的速度在預計時刻到站；
        // 進度只增不減，後端說到了就用很短的時間收尾到停止線
        let remain_t = if ap.landing {
            APPROACH_LAND_S
        } else {
            (ap.arrive_t - now).max(APPROACH_LAND_S)
        };
        ap.prog = (ap.prog + (1.0 - ap.prog) / remain_t * dt).clamp(ap.prog, 1.0);
        if ap.prog > 1.0 - 1e-3 {
            ap.prog = 1.0;
        }
        // 後端早已沒有這台救護車：超過上限就當它已通過，快點收尾開過去；再拖下去就淡出收掉
        if self.no_amb_s > RESID_FORCE_S {
            ap.gone = true;
        }
        if self.no_amb_s > RESID_FADE_S {
            ap.car.fade += dt / FADE_S;
            if ap.car.fade >= 1.0 {
                self.stats.amb_faded += 1;
                return;
            }
        }
        let limit = self.approach_limit(&ap);
        ap.place(limit, dt);
        let at_line = ap.prog >= 1.0 - 1e-9;
        let released = self.move_since[ap.j.index()][ap.own_arm.index()]
            [usize::from(ap.own_dest.code())]
        .is_some();
        let on_line = ap.car.s <= SLOT0 + 1.0;
        // 路口方框裡還有別的來向的車在穿越（上一個時相放出來、還沒開完的）：救護車在停止線等它們清空
        let clear = ap.gone || !self.box_conflict(ap.j, ap.arm);
        if at_line && clear && (ap.gone || (ap.landing && released && on_line)) {
            self.hand_off(ap);
            return;
        }
        self.approach = Some(ap);
    }

    /// 正在路口方框裡（含外擴一個車位）的救護車：回傳（路口, 它走的來向編號，本地座標）。
    /// 駛離中的救護車用軌跡的來向；在連接段上開進東側路口的，來向是連接段供車的 `Wb`。
    fn amb_in_boxes(&self) -> Vec<(Junction, u32)> {
        self.movers
            .iter()
            .filter(|m| m.amb && m.fade == 0.0)
            .filter_map(|m| {
                let (j, arm) = match &m.mode {
                    Mode::Depart { path, rot, .. } => (
                        if *rot { Junction::E } else { Junction::W },
                        path.key / 10_000,
                    ),
                    Mode::Transit { .. } => (
                        if m.x > world::CX {
                            Junction::E
                        } else {
                            Junction::W
                        },
                        Arm::Wb.index() as u32,
                    ),
                    Mode::Queue => return None,
                };
                // 方框內才算（不外擴）：救護車還在停止線後等燈、等車時，別的來向的車照常走
                let (lx, ly) = Frame::of(j).pt((m.x, m.y));
                (lx > BOX_L && lx < BOX_R && ly > BOX_T && ly < BOX_B).then_some((j, arm))
            })
            .collect()
    }

    /// 救護車 `i` 要不要啟動「卡住的保險」：方框裡靜止超過 `AMB_FORCE_S`，
    /// 或後端已經沒有救護車、畫面上留著超過 `RESID_FORCE_S`。
    fn amb_forced(&self, i: usize) -> bool {
        let c = &self.movers[i];
        c.amb && (c.push || self.no_amb_s > RESID_FORCE_S)
    }

    /// 駛離中的救護車在方框外擴一個車位的範圍裡（含剛過停止線、還沒進方框）：卡住的保險用。
    fn in_push_zone(c: &Car) -> bool {
        matches!(c.mode, Mode::Depart { .. })
            && [false, true].into_iter().any(|rot| {
                let (lx, ly) = Frame { rot }.pt((c.x, c.y));
                lx > BOX_L - PITCH && lx < BOX_R + PITCH && ly > BOX_T - PITCH && ly < BOX_B + PITCH
            })
    }

    /// 這台車現在是不是在路口方框裡（任一個路口，排隊中的車不算）。
    fn in_any_box(c: &Car) -> bool {
        !matches!(c.mode, Mode::Queue)
            && [false, true].into_iter().any(|rot| {
                let (lx, ly) = Frame { rot }.pt((c.x, c.y));
                lx > BOX_L && lx < BOX_R && ly > BOX_T && ly < BOX_B
            })
    }

    /// 路口 `j` 的方框（外擴一個車位）裡有沒有會跟救護車的路線交叉的車：
    /// 救護車走中正一路（本地座標的 Eb、或連接段來向 Wb）時，交叉的是側向來向（平面側車道、下匝道）的車；
    /// 走下匝道時，其他來向的車都算。
    fn box_conflict(&self, j: Junction, amb_arm: Arm) -> bool {
        let f = Frame::of(j);
        let ai = amb_arm.index() as u32;
        self.movers.iter().any(|m| {
            let Mode::Depart {
                path, rot, dist, ..
            } = &m.mode
            else {
                return false;
            };
            // 還停在線前（紅燈擋著、或還沒過線）的車不算：它們不在方框裡，救護車開過去時它們會停在線前讓；
            // 只有車頭已經過線的車才要等它們開完
            if m.amb || *rot != f.rot || (SLOT0 - CAR_L / 2.0) - *dist > 0.0 {
                return false;
            }
            let arm = path.key / 10_000;
            let crossing = if matches!(amb_arm, Arm::Eb | Arm::Wb) {
                arm == Arm::Frontage.index() as u32 || arm == Arm::OffRamp.index() as u32
            } else {
                arm != ai
            };
            let (lx, ly) = f.pt((m.x, m.y));
            crossing
                && lx > BOX_L - PITCH
                && lx < BOX_R + PITCH
                && ly > BOX_T - PITCH
                && ly < BOX_B + PITCH
        })
    }

    /// 接近動畫的救護車開過停止線：變成一台沿軌跡通過路口的車（和排隊車放行後一樣），
    /// 一路開到離開路口（往東的還會開進連接段）才收掉。若它還在停止線後面（前車擋著），
    /// 軌跡距離從負數起算，照樣跟在前車後面。
    fn hand_off(&mut self, ap: Approach) {
        let f = Frame::of(ap.j);
        let dest = f.dest(ap.own_dest);
        let mut car = ap.car;
        car.amb = true;
        car.dest = dest;
        car.turn = turn_of(ap.arm, dest);
        car.react = 0.0;
        car.seq = self.next_seq;
        self.next_seq += 1;
        car.eta = self.time + self.link_travel_s.max(2.0);
        let (cx0, cy0) = (car.x, car.y);
        car.slip = (0.0, 0.0);
        car.mode = Mode::Depart {
            dist: SLOT0 - car.s,
            rot: f.rot,
            link: enters_link(ap.arm, dest),
            path: self.path_for(ap.arm, ap.lane, dest),
        };
        sync_pos(&mut car);
        car.slip = (cx0 - car.x, cy0 - car.y);
        sync_pos(&mut car);
        self.movers.push(car);
        self.amb_handed = true;
    }

    /// 後端重置：畫面上所有動態物件（含救護車、待放行、讓路中的車）一次清乾淨，
    /// 之後依後端的新狀態重新就位。
    fn reset_vehicles(&mut self) {
        self.settle();
        self.amb_seen = false;
        self.no_amb_s = 0.0;
        self.early = [None; 2];
        for l in &mut self.lanes {
            // 排隊的車回到車道中心（讓路時橫向偏掉的）、救護車標記也一併清掉
            let center = lane_lat(l.arm, l.lane);
            for c in &mut l.cars {
                c.amb = false;
                c.lat = center;
                c.still_s = 0.0;
                c.fade = 0.0;
            }
            l.owed_age = 0.0;
        }
    }

    /// 切回前景、中斷很久之後：丟掉所有動態物件，車輛直接就位。
    pub fn settle(&mut self) {
        self.movers.clear();
        self.approach = None;
        self.amb_handed = false;
        self.peds.clear();
        for l in &mut self.lanes {
            self.stats.dropped += l.pending.len() as u64;
            l.pending.clear();
            l.owed = 0;
            l.total = l.cars.len() as u32;
            for (k, c) in l.cars.iter_mut().enumerate() {
                c.s = slot_s(k);
                c.v = 0.0;
                c.react = 0.0;
            }
        }
    }

    /// 測試診斷：某台車目前的前車是誰、間距多少。
    #[cfg(test)]
    pub fn debug_lead(&self, id: u64) -> String {
        let Some(i) = self.movers.iter().position(|c| c.id == id) else {
            return "(不在 movers)".into();
        };
        let obs = self.link_obstacles();
        let bodies: Vec<Body> = self.movers.iter().map(Body::of).collect();
        match find_lead(i, &self.movers, &bodies, &obs, &[]) {
            None => "無前車".into(),
            Some(l) if l.fixed => format!("牆 gap={:.1}", l.gap),
            Some(l) => {
                let o = &self.movers[l.idx];
                format!(
                    "前車#{} ({:.0},{:.0}) v={:.1} gap={:.1} exact={}",
                    o.id, o.x, o.y, l.v, l.gap, l.exact
                )
            }
        }
    }

    // ------------------------------------------------------------ 每幀更新

    /// 以 1 倍速推進，只給測試用；畫面的每幀迴圈呼叫 [`Scene::advance`] 並帶入目前倍速。
    #[cfg(test)]
    pub fn update(&mut self, dt: f64) {
        self.advance(dt, 1.0);
    }

    /// 推進真實時間 `dt`（秒）。`time_scale` 是倍速（1／2／4／8）：場景裡所有以模擬秒計的東西
    /// （放行間隔、起步延遲、車速、補位、連接段抵達時刻）都跟著快 `time_scale` 倍。
    /// 單步仍切成不超過 `MAX_STEP` 的子步，高倍速一幀走很遠也不會穿過前車或跳過停止線。
    pub fn advance(&mut self, real_dt: f64, time_scale: f64) {
        let dt = real_dt * time_scale.max(0.0);
        self.time += dt;
        // 單步最多 1/30 秒，掉幀時積分仍然穩定、不重疊
        let n = (dt / MAX_STEP).ceil().max(1.0) as usize;
        let h = dt / n as f64;
        // 後端沒有救護車、畫面上卻還有：累計秒數，超過上限就強制開走、再淡出（見 RESID_FORCE_S）
        let amb_on_screen = self.approach.is_some() || self.movers.iter().any(|c| c.amb);
        if self.live.as_ref().is_some_and(|l| l.ambulance.is_none()) && amb_on_screen {
            if self.no_amb_s <= RESID_FORCE_S && self.no_amb_s + dt > RESID_FORCE_S {
                self.stats.resid_forced += 1;
            }
            self.no_amb_s += dt;
        } else {
            self.no_amb_s = 0.0;
        }
        for _ in 0..n {
            self.claim_owed(h);
            self.update_queues(h);
            self.update_movers(h);
        }
        self.update_approach(dt);
        self.update_peds(dt);
        for d in &mut self.deco {
            d.y += d.v * dt;
            if d.y > world::WORLD_BOTTOM + 20.0 {
                d.y = world::WORLD_TOP - 20.0;
            } else if d.y < world::WORLD_TOP - 20.0 {
                d.y = world::WORLD_BOTTOM + 20.0;
            }
        }
    }

    /// 排隊車：IDM 跟前一台；隊首面對停止線的「牆」，直到後端回報放行、反應時間到、
    /// 而且前一台已經離開起步位置一小段，才開出去（變成 `Mode::Depart`）。
    fn update_queues(&mut self, dt: f64) {
        let lat_ease = 1.0 - (-5.0 * dt).exp();
        let snap: Vec<Body> = self.movers.iter().map(Body::of).collect();
        // 駛離中的車從哪個來向的哪條車道出來：隊首車找前車時，同一來向「別條車道」的駛離車不算前車。
        // 下匝道的彎道上，鄰車道那排停著的車（紅燈停在線前）對隊首車的垂直距離會縮到小於車寬，
        // 被誤認成自己車道的前車，整條車道的隊首車就停在原地不往前補（前面空一大段，後端這條車道其實沒幾台）。
        // 同車道已放行還在車道上的車另有一段專門處理（用軌跡距離），不受影響
        let other_lane: Vec<Option<(bool, u32, u32)>> = self
            .movers
            .iter()
            .map(|m| match &m.mode {
                Mode::Depart { path, rot, .. } => {
                    Some((*rot, path.key / 10_000, (path.key / 1000) % 10))
                }
                _ => None,
            })
            .collect();
        let mut releases: Vec<usize> = Vec::new();
        let (move_since, link_full, now) = (self.move_since, self.link_full, self.time);
        let live = self.live.as_ref();
        // 對向直行車（本地座標的 Eb 往 East）還在路口方框裡：左轉車最多再讓牠 `LEFT_YIELD_S` 秒
        let through_in_box = self.through_in_box();
        // 畫面上所有的救護車（接近中的、開過停止線的）：排隊車與新到的車要跟在它後面，不穿過去
        let ambs = self.amb_bodies();
        let approach = self
            .approach
            .as_ref()
            .map(|a| (a.j, a.arm, a.car.s, a.car.lat));
        let mover_ambs: Vec<Body> = self.movers.iter().filter(|c| c.amb).map(Body::of).collect();
        // 救護車正在路口方框裡（含外擴一個車位）：它走的來向以外的隊首車先不放行，等它穿過去
        let amb_in_box = self.amb_in_boxes();
        for (li, l) in self.lanes.iter_mut().enumerate() {
            let f = Frame::of(l.j);
            let center = lane_lat(l.arm, l.lane);
            // 救護車在這條車道線上的位置（離停止線的距離）：從後面接近的車要讓路。
            // 接近中的救護車直接用它的排隊座標（下匝道的彎道上，世界座標換不回來）；
            // 已經開過停止線的在直線段，用世界座標換算
            let dir = pull_dir(l.arm, l.lane);
            let lane_h = f.heading(arm_heading(l.arm));
            // 只有真的在這條車道上的救護車才要讓（橫向差在半個車道寬以內）；隔壁車道的不用讓
            let mut amb_s: Vec<f64> = Vec::new();
            if dir != 0.0 {
                if let Some(ap) = &approach
                    && ap.0 == l.j
                    && ap.1 == l.arm
                    && (ap.3 - center).abs() < world::LW * 0.5
                {
                    amb_s.push(ap.2);
                }
                for a in &mover_ambs {
                    if (a.h - lane_h).cos() > 0.7 {
                        let (sa, lat) = to_queue_coords(l.arm, f.pt((a.x, a.y)));
                        if (lat - center).abs() < world::LW * 0.5 {
                            amb_s.push(sa);
                        }
                    }
                }
            }
            // 隊首的車來不及在黃燈結束前進方框就先不放行（停在線前等下一輪綠燈）；
            // 這段時間反應計時不走，號誌放行了才開始算
            let line_ok = match (l.pending.front(), l.cars.front()) {
                (Some(p), Some(c)) => line_gate(live, l.j, l.own_arm, p.dest, c),
                // 後端放行了，畫面上這條車道還沒有車可以放（欠著的連接段來車還在路上）：反應計時也先不走
                (Some(_), None) => false,
                _ => true,
            };
            for p in &mut l.pending {
                if line_ok {
                    p.age += dt;
                } else {
                    p.age = 0.0;
                }
            }
            let mut prev: Option<(f64, f64)> = None;
            for (k, c) in l.cars.iter_mut().enumerate() {
                let mut lead = prev.map(|(ps, pv)| (c.s - ps - CAR_L, c.v - pv));
                if let Some(g) = amb_ahead(c.x, c.y, c.heading, c.v, &ambs)
                    && lead.is_none_or(|(lg, _)| g.0 < lg)
                {
                    lead = Some(g);
                }
                let mut release = false;
                // 救護車正從後面接近或剛好在旁邊：這台車讓在路邊，救護車先過去再起步
                let yielding = amb_s
                    .iter()
                    .any(|&sa| sa - c.s > -YIELD_PAST && sa - c.s < YIELD_RANGE)
                    || amb_in_box
                        .iter()
                        .any(|&(j, arm)| j == l.j && arm != l.arm.index() as u32);
                // 預先起步：綠燈中、還沒有放行回報、而且去向不是滿載的連接段
                // 隊首的動線（本路口自己的去向）有放行才起步；混合車道隊首的動線沒放行時整條被擋
                let since = move_since[l.j.index()][l.own_arm.index()]
                    [usize::from(f.dest(c.dest).code())]
                .map(|t| (now - t).max(0.0));
                let pre = k == 0
                    && l.pending.is_empty()
                    && !c.amb
                    && !yielding
                    && since.is_some()
                    && !(enters_link(l.arm, c.dest) && link_full[usize::from(l.j == Junction::E)]);
                let floor = if pre { PRESTART_FLOOR } else { SLOT0.min(c.s) };
                if k == 0 {
                    // 路口裡剛開走的前車
                    let (hx, hy) = (c.heading.cos(), c.heading.sin());
                    let mut mover: Option<(f64, f64)> = None;
                    for (oi, o) in snap.iter().enumerate() {
                        // 同一來向別條車道的駛離車不算前車（見 `other_lane`）
                        if other_lane[oi].is_some_and(|(r, a, ln)| {
                            r == f.rot && a == l.arm.index() as u32 && ln != l.lane as u32
                        }) {
                            continue;
                        }
                        let (dx, dy) = (o.x - c.x, o.y - c.y);
                        let a = dx * hx + dy * hy;
                        let lat = (-dx * hy + dy * hx).abs();
                        let aligned = a > 0.0
                            && a < LEAD_RANGE
                            && lat < CAR_W + 1.0
                            && hx * o.h.cos() + hy * o.h.sin() > 0.7;
                        // 前車在彎道上轉了向：直線偵測看不到，改看它是不是還在前方一個車位內
                        let dist = dx.hypot(dy);
                        let close_ahead = a > 5.0 && dist < PITCH + START_TRIGGER;
                        if aligned || close_ahead {
                            let g = if aligned { a - CAR_L } else { dist - CAR_L };
                            if mover.is_none_or(|(g0, _)| g < g0) {
                                mover = Some((g, c.v - o.v));
                            }
                        }
                    }
                    // 同一條車道、已經放行卻還在停止位置後面開著（或被紅燈擋在線前）的駛離車：
                    // 在彎道上直線偵測看不到，改用軌跡距離算它在車道上的位置，新到的排隊車要停在它後面
                    for m in &self.movers {
                        if let Mode::Depart {
                            path, dist, rot, ..
                        } = &m.mode
                            && *rot == f.rot
                            && path.key / 10_000 == l.arm.index() as u32
                            && (path.key / 1000) % 10 == l.lane as u32
                            && *dist < 0.0
                            && !m.amb
                        {
                            let s_dep = SLOT0 - *dist;
                            if s_dep < c.s {
                                let g = c.s - s_dep - CAR_L;
                                if mover.is_none_or(|(g0, _)| g < g0) {
                                    mover = Some((g, c.v - m.v));
                                }
                            }
                        }
                    }
                    // 後端回報放行就起步：只等一小段反應時間，不再等前車讓出空間
                    // （之前等前車走出一個車位才放，每台要 3 秒以上，比後端的 2 秒放行間隔慢，
                    // 待放行越積越多，畫面就像卡住）。間距由 IDM 與硬性間距保證。
                    if let Some(p) = l.pending.front() {
                        // 已經預先起步（過了停車位）的車不必再等反應時間
                        // 讓救護車最多只讓 YIELD_HOLD_S 秒（從可以起步算起）：救護車在最後接近段爬得很慢時，
                        // 綠燈的車不能一直等它（後端早就放行了）
                        release = (p.age >= react_first(c.id) || c.s < SLOT0 - 1.0)
                            && !(yielding && p.age < react_first(c.id) + YIELD_HOLD_S)
                            // 來不及在黃燈結束前進方框就停在線前，等下一輪綠燈再走：
                            // 後端早一點回報放行的車，畫面上不能在紅燈時才越線
                            && line_ok;
                        // 左轉車（本地座標的 Wb 往 Surface）讓還在路口裡的對向直行車先走完，最多讓 LEFT_YIELD_S 秒
                        if release
                            && l.arm == Arm::Wb
                            && c.dest == Dest::Surface
                            && through_in_box[usize::from(l.j == Junction::E)]
                            && p.age < LEFT_YIELD_S
                        {
                            release = false;
                        }
                    }
                    if yielding && line_ok && !l.pending.is_empty() {
                        let ms = (dt * 1000.0) as u64;
                        self.stats.amb_hold_ms += ms;
                        let in_box_hold = amb_in_box
                            .iter()
                            .any(|&(j, arm)| j == l.j && arm != l.arm.index() as u32);
                        if !in_box_hold {
                            self.stats.amb_hold_outside_ms += ms;
                        }
                    }
                    c.react = 0.0;
                    if let Some(m) = mover
                        && lead.is_none_or(|(g, _)| m.0 < g)
                    {
                        lead = Some(m);
                    }
                    // 停止線的牆：等於停在 slot0 前面一個車位的靜止前車
                    let wall = (c.s - floor + CAR.s0, c.v);
                    if lead.is_none_or(|(g, _)| wall.0 < g) {
                        lead = Some(wall);
                    }
                }
                if release {
                    releases.push(li);
                } else {
                    let (p, mut v0) = if c.amb {
                        (&AMBULANCE, AMBULANCE.v0)
                    } else {
                        (&CAR, CAR.v0)
                    };
                    if pre {
                        // 慢慢爬：大約在綠燈後 PRESTART_ARRIVE_S 秒爬到定位
                        let left = (PRESTART_ARRIVE_S - since.unwrap_or(0.0)).max(0.4);
                        v0 = v0.min(((c.s - PRESTART_FLOOR) / left).clamp(6.0, 30.0));
                    }
                    // 靜止的後車：前車走開、間距夠了，還要等一小段反應時間才起步（起步波）
                    let a_idm = accel(p, c.v, v0, lead);
                    let hold = if k > 0 && c.v < 0.5 && a_idm > GO_FRAC * p.a {
                        c.react += dt;
                        c.react < react_follow(c.id)
                    } else {
                        if k > 0 {
                            c.react = 0.0;
                        }
                        false
                    };
                    let (nv, dx, acc) = if hold {
                        (0.0, 0.0, 0.0)
                    } else {
                        step_smooth(p, c.v, v0, lead, dt, c.acc)
                    };
                    c.note_acc(acc, dt);
                    c.v = nv;
                    let s_before = c.s;
                    c.s -= dx;
                    // 不變式：後車不得比「前車 − 車長 − 最小間距」更靠前；隊首不得越過停止線（未放行時）
                    if let Some((ps, pv)) = prev {
                        let min_s = ps + HARD_PITCH;
                        if c.s < min_s {
                            c.s = min_s;
                            c.v = c.v.min(pv);
                        }
                    } else if c.s < floor - 2.0 {
                        // 只擋住不讓再往前；不往回拉（接手進來時可能已經略過頭）
                        c.s = (floor - 2.0).min(s_before);
                        c.v = 0.0;
                    }
                }
                c.moving = c.v > 2.0;
                prev = Some((c.s, c.v));
                let target = if yielding {
                    center + dir * YIELD_PULL
                } else {
                    center
                };
                c.lat += (target - c.lat) * lat_ease;
                let (lx, ly, lh) = queue_xy(l.arm, c.lat, c.s);
                let (x, y) = f.pt((lx, ly));
                c.x = x;
                c.y = y;
                c.heading = f.heading(lh);
            }
        }
        for li in releases {
            self.release_head(li);
        }
    }

    /// 畫面上所有救護車的位置快照（接近中的與已經在路口、連接段上的）。
    fn amb_bodies(&self) -> Vec<Body> {
        self.approach
            .iter()
            .map(|a| Body::of(&a.car))
            .chain(self.movers.iter().filter(|c| c.amb).map(Body::of))
            .collect()
    }

    /// 各路口（W、E）對向直行車（本地座標的 Eb 往 East）是不是在路口方框裡或剛要進去。
    fn through_in_box(&self) -> [bool; 2] {
        [false, true].map(|rot| {
            let f = Frame { rot };
            self.movers.iter().any(|c| {
                let Mode::Depart {
                    path, rot: r, dist, ..
                } = &c.mode
                else {
                    return false;
                };
                let (lx, ly) = f.pt((c.x, c.y));
                *r == rot
                    && *dist > 0.0
                    && path.key / 10_000 == Arm::Eb.index() as u32
                    && c.dest == Dest::East
                    // 方框外側再算一個車位多：剛過停止線、馬上要進方框的也算
                    && lx > BOX_L - 30.0
                    && lx < BOX_R + 4.0
                    && ly > BOX_T - 4.0
                    && ly < BOX_B + 4.0
            })
        })
    }

    /// 隊首車開出去：改成沿軌跡駛離，軌跡距離從目前離停止位置的距離接續，速度不歸零。
    fn release_head(&mut self, li: usize) {
        let (j, own_arm, lane) = {
            let l = &self.lanes[li];
            (l.j, l.own_arm, l.lane)
        };
        let l = &mut self.lanes[li];
        let (Some(mut car), Some(own_dest)) =
            (l.cars.pop_front(), l.pending.pop_front().map(|p| p.dest))
        else {
            return;
        };
        self.stats.started += 1;
        l.total = l.total.saturating_sub(1);
        let f = Frame::of(j);
        let arm = f.arm(own_arm);
        let dest = f.dest(own_dest);
        car.dest = dest;
        car.turn = turn_of(arm, dest);
        car.react = 0.0;
        car.seq = self.next_seq;
        self.next_seq += 1;
        car.eta = self.time + self.link_travel_s.max(2.0);
        let path = self.path_for(arm, lane, dest);
        let (cx0, cy0) = (car.x, car.y);
        car.slip = (0.0, 0.0);
        car.mode = Mode::Depart {
            dist: SLOT0 - car.s,
            rot: f.rot,
            link: enters_link(arm, dest),
            path,
        };
        sync_pos(&mut car);
        car.slip = (cx0 - car.x, cy0 - car.y);
        sync_pos(&mut car);
        self.movers.push(car);
    }

    /// 路口裡與連接段上的車：IDM 跟前車（同軌跡用軌跡距離，其餘用幾何前方偵測，
    /// 另沿自己的軌跡往前看幾個點，匯入時會讓給目標車道上的車）。
    /// 駛離中的車 `i` 要不要被停止線擋住：回傳牆的距離（IDM 的 gap）；不用擋回 `None`。
    /// 條件：車頭還沒過線、現在的號誌來不及讓它在黃燈結束前進方框、而且煞得住。
    fn line_wall_gap(&self, i: usize, amb_box: &[(Junction, u32)]) -> Option<f64> {
        let c = &self.movers[i];
        let Mode::Depart {
            path, dist, rot, ..
        } = &c.mode
        else {
            return None;
        };
        if c.amb {
            return None;
        }
        let j = if *rot { Junction::E } else { Junction::W };
        let fr = Frame::of(j);
        let arm = fr.arm(Arm::from_index((path.key / 10_000) as usize)?);
        let dest = fr.dest(c.dest);
        let to_line = (SLOT0 - CAR_L / 2.0) - *dist;
        let v = c.v;
        // 救護車已經在這個路口的方框裡、走的是別的來向：還沒過線的車一律停在線前，等它穿過去
        // （已經過線進方框的車不受影響，先走完）
        let amb_inside = amb_box
            .iter()
            .any(|&(aj, aa)| aj == j && aa != path.key / 10_000);
        if to_line > -0.5
            && v * v / (2.0 * to_line.max(0.5)) <= B_MAX
            && (amb_inside
                || time_to_line(to_line + LINE_TO_BOX, v) + LINE_MARGIN_S
                    > line_time_left(self.live.as_ref(), j, arm, dest))
        {
            // IDM 停在牆前 s0（5 px）處：牆放在線後 4 px，車頭停在線前約 1 px
            Some(to_line + 4.0)
        } else {
            None
        }
    }

    /// 正被停止線擋著、停在線前等號誌的車：別的車併入同一條出口車道時不必等它。
    fn held_flags(&self, amb_box: &[(Junction, u32)]) -> Vec<bool> {
        (0..self.movers.len())
            .map(|i| {
                self.line_wall_gap(i, amb_box).is_some_and(|g| g < 12.0) && self.movers[i].v < 3.0
            })
            .collect()
    }

    /// 最後防線：已放行、還沒過停止線的駛離車，位置不能超出新車出生點（車道盡頭、畫面之外）再多兩個車位。
    /// 超出的（離停止線最遠的那幾台）淡出收掉：它們本來就在車道盡頭、畫面邊緣之外，不是在眼前憑空消失。
    ///
    /// 正常情況不會觸發（後端放行的台數畫面追得上）。觸發代表畫面的放行追不上後端、駛離車一路往後堆
    /// （不然會堆到畫面邊緣之外、越積越多、拖慢幀率）；次數記在 `Stats::capped`，矩陣與長跑測試要求有上限。
    /// 另外：駛離車開過停止線後（不在方框裡、也不是往連接段）靜止超過 `EXIT_STILL_FADE_S` 秒，
    /// 也淡出收掉（出口被卡住的保險，同樣記在 `capped`）。
    fn cap_waiting_departers(&mut self) {
        let mut kill: Vec<usize> = Vec::new();
        for (i, c) in self.movers.iter().enumerate() {
            if c.amb || c.fade > 0.0 {
                continue;
            }
            let Mode::Depart {
                path, dist, link, ..
            } = &c.mode
            else {
                continue;
            };
            let over_end = Arm::from_index((path.key / 10_000) as usize)
                .is_some_and(|arm| SLOT0 - *dist > world::spawn_s(arm) + CAP_SLACK_S);
            let stuck_exit = !*link
                && *dist > SLOT0 + CAR_L
                && c.still_s > EXIT_STILL_FADE_S
                && !Self::in_any_box(c);
            if over_end || stuck_exit {
                kill.push(i);
            }
        }
        for i in kill {
            self.movers[i].fade = 1e-6;
            self.stats.capped += 1;
        }
    }

    fn update_movers(&mut self, dt: f64) {
        let n = self.movers.len();
        if n == 0 {
            return;
        }
        let now = self.time;
        let obs = self.link_obstacles();
        let bodies: Vec<Body> = self.movers.iter().map(Body::of).collect();
        // 排隊中的車（救護車不能穿過去）：接在連接段隊尾的牆後面，編號從 obs.len() 起
        let mut obs_all = obs.clone();
        obs_all.extend(self.lanes.iter().flat_map(|l| l.cars.iter()).map(Body::of));
        let through = self.through_in_box();
        let release_ago = self.link_travel_s.max(2.0);
        // 接近中的救護車（還不在 movers 裡）也是別的車的前車：剛放行、還在它後面的車不能撞上去
        let ap_body = self.approach.as_ref().map(|a| Body::of(&a.car));
        let amb_idx = obs_all.len();
        let amb_all = self.amb_bodies();
        obs_all.extend(amb_all.iter().copied());
        let ap_idx = amb_idx;
        let amb_box = self.amb_in_boxes();
        let ped_bands = self.active_bands();
        let held = self.held_flags(&amb_box);
        // 被紅燈擋在停止線前的駛離車，後面有救護車開過來：像排隊車一樣讓在路邊，救護車才過得去
        let pull: Vec<Option<(f64, f64)>> = (0..n)
            .map(|i| {
                let c = &self.movers[i];
                let Mode::Depart {
                    path, rot, dist, ..
                } = &c.mode
                else {
                    return None;
                };
                if c.amb || !(held[i] || (c.v < 3.0 && *dist < 6.0 && *dist > -90.0)) {
                    return None;
                }
                let arm = Arm::from_index((path.key / 10_000) as usize)?;
                let lane = ((path.key / 1000) % 10) as usize;
                let dir = pull_dir(arm, lane);
                if dir == 0.0 {
                    return None;
                }
                let me = bodies[i];
                let (hx, hy) = (me.h.cos(), me.h.sin());
                let coming = amb_all.iter().any(|o| {
                    let (dx, dy) = (o.x - me.x, o.y - me.y);
                    let a = dx * hx + dy * hy;
                    let lat = (-dx * hy + dy * hx).abs();
                    a < YIELD_PAST
                        && -a < YIELD_RANGE
                        && lat < world::LW
                        && hx * o.h.cos() + hy * o.h.sin() > 0.7
                });
                if !coming {
                    return None;
                }
                let f = Frame { rot: *rot };
                let base = f.pt({
                    let (x, y, _) = queue_xy(arm, lane_lat(arm, lane), SLOT0);
                    (x, y)
                });
                let shifted = f.pt({
                    let (x, y, _) =
                        queue_xy(arm, lane_lat(arm, lane) + dir * (YIELD_PULL + 3.0), SLOT0);
                    (x, y)
                });
                Some((shifted.0 - base.0, shifted.1 - base.1))
            })
            .collect();
        let leads: Vec<Option<Lead>> = (0..n)
            .map(|i| {
                // 救護車不看連接段盡頭的牆（不等紅燈），但不穿過任何車：
                // 路口裡與連接段上的車、排隊中的車都算前車，跟在後面
                if self.movers[i].amb {
                    // 卡住的保險：方框裡靜止太久、或後端早已沒有它還留在畫面上：不再等側向的車與路口，
                    // 沿軌跡開走（只跟同向的前車保持距離）
                    let forced = self.amb_forced(i);
                    // 被紅燈擋在線前、已經讓到路邊（橫向錯開 6 px 以上）的車不算前車：救護車從旁邊開過去。
                    // 不然它跟在同一條軌跡上的待放行車後面（exact 前車不看橫向），被紅燈卡在線前
                    // 別的來向、車頭還沒過停止線的車也不算：它們被「方框裡有救護車」的牆擋在線前，
                    // 救護車再把它們當前車等，兩邊就互等（實測：左轉車停在線上，擋住救護車的軌跡）
                    let my_arm = match &self.movers[i].mode {
                        Mode::Depart { path, .. } => Some(path.key / 10_000),
                        _ => None,
                    };
                    let aside: Vec<bool> = self
                        .movers
                        .iter()
                        .map(|m| {
                            if m.amb {
                                return false;
                            }
                            let before_line_other_arm = match (&m.mode, my_arm) {
                                (Mode::Depart { path, dist, .. }, Some(a)) => {
                                    path.key / 10_000 != a && (SLOT0 - CAR_L / 2.0) - *dist > 0.0
                                }
                                _ => false,
                            };
                            m.slip.0.hypot(m.slip.1) > 6.0 || before_line_other_arm
                        })
                        .collect();
                    let mut best = if aside.iter().any(|&a| a) {
                        let mut m2 = self.movers.clone();
                        for (m, a) in m2.iter_mut().zip(&aside) {
                            if *a {
                                m.mode = Mode::Queue;
                            }
                        }
                        find_lead(i, &m2, &bodies, &[], &[])
                    } else {
                        find_lead(i, &self.movers, &bodies, &[], &[])
                    };
                    let me = bodies[i];
                    let (hx, hy) = (me.h.cos(), me.h.sin());
                    // 從側面穿過救護車前方的車（朝向差很多，上面的同向偵測看不到）：停在它後面等它過去
                    for (j, o) in bodies.iter().enumerate() {
                        if j == i || self.movers[j].amb {
                            continue;
                        }
                        let (dx, dy) = (o.x - me.x, o.y - me.y);
                        let a = dx * hx + dy * hy;
                        let lat = (-dx * hy + dy * hx).abs();
                        let cosd = hx * o.h.cos() + hy * o.h.sin();
                        let cross = cosd < 0.7 && !forced;
                        // 斜著的車身往旁邊伸出去的長度（半長乘斜角的正弦加半寬）一起算
                        let reach = CAR_L / 2.0 * (1.0 - cosd * cosd).max(0.0).sqrt()
                            + CAR_W / 2.0 * cosd.abs()
                            + CAR_W / 2.0
                            + 2.5;
                        if cross
                            && a > 0.0
                            && a < LEAD_RANGE
                            && lat < reach
                            && (o.v > 3.0 || a < 2.2 * CAR_L)
                        {
                            let gap = a - CAR_L - 1.5;
                            if best.is_none_or(|b| gap < b.gap) {
                                best = Some(Lead {
                                    gap,
                                    v: 0.0,
                                    idx: j,
                                    fixed: false,
                                    exact: false,
                                });
                            }
                        }
                    }
                    for (k, o) in obs_all.iter().enumerate().skip(obs.len()) {
                        let (dx, dy) = (o.x - me.x, o.y - me.y);
                        let a = dx * hx + dy * hy;
                        let lat = (-dx * hy + dy * hx).abs();
                        // 讓到路邊的排隊車橫向差 ≥ 7，不算前車；還在車道中心的才算
                        if a > 0.0
                            && a < LEAD_RANGE
                            && lat < 6.0
                            && hx * o.h.cos() + hy * o.h.sin() > 0.7
                        {
                            let gap = a - CAR_L - 1.5;
                            if best.is_none_or(|b| gap < b.gap) {
                                best = Some(Lead {
                                    gap,
                                    v: o.v,
                                    idx: k,
                                    fixed: true,
                                    exact: false,
                                });
                            }
                        }
                    }
                    // 連接段上的救護車開到下一個路口前：方框裡還有別的來向的車在穿越，就停在停止線前等
                    if let Mode::Transit { dir, .. } = self.movers[i].mode {
                        let j = if dir > 0.0 { Junction::E } else { Junction::W };
                        let f = Frame::of(j);
                        let stop_x = f.pt((world::WB_STOP, 0.0)).0;
                        let before = (stop_x - me.x) * dir;
                        if before > -2.0
                            && !forced
                            && self.live.as_ref().is_some_and(|l| l.ambulance.is_some())
                            && self.box_conflict(j, Arm::Wb)
                        {
                            let gap = before - CAR_L - 4.0;
                            if best.is_none_or(|b| gap < b.gap) {
                                best = Some(Lead {
                                    gap,
                                    v: 0.0,
                                    idx: i,
                                    fixed: false,
                                    exact: false,
                                });
                            }
                        }
                    }
                    return best;
                }
                let mut lead = find_lead(i, &self.movers, &bodies, &obs, &held);
                if let Some(ab) = ap_body
                    && let Some((gap, _)) = amb_ahead(
                        bodies[i].x,
                        bodies[i].y,
                        bodies[i].h,
                        bodies[i].v,
                        std::slice::from_ref(&ab),
                    )
                    && lead.is_none_or(|l| gap < l.gap)
                {
                    lead = Some(Lead {
                        gap,
                        v: ab.v,
                        idx: ap_idx,
                        fixed: true,
                        exact: false,
                    });
                }
                // 救護車從側面穿過來（朝向差很多）：擋在前進方向上就停下來讓它先過
                // 已經過了停止線（進方框了）的車不讓：救護車在方框裡等它們先走完，兩邊不會互等
                if let Mode::Depart { dist, .. } = &self.movers[i].mode
                    && (SLOT0 - CAR_L / 2.0) - *dist > 0.0
                {
                    let me = bodies[i];
                    let (hx, hy) = (me.h.cos(), me.h.sin());
                    for (k, ab) in amb_all.iter().enumerate() {
                        let (dx, dy) = (ab.x - me.x, ab.y - me.y);
                        let a = dx * hx + dy * hy;
                        let lat = (-dx * hy + dy * hx).abs();
                        let cross = (hx * ab.h.cos() + hy * ab.h.sin()).abs() < 0.7;
                        if cross
                            && a > 0.0
                            && a < 4.0 * CAR_L + me.v * me.v / 15.0
                            && lat < CAR_W + 4.0 + 1.5 * ab.v
                        {
                            let gap = a - CAR_L;
                            if lead.is_none_or(|l| gap < l.gap) {
                                lead = Some(Lead {
                                    gap,
                                    v: 0.0,
                                    idx: amb_idx + k,
                                    fixed: true,
                                    exact: false,
                                });
                            }
                        }
                    }
                }
                // 停止線不是裝飾品：已放行但車頭還沒過線的車，來不及在黃燈結束前進方框就停在線前，
                // 下一輪綠燈再走。煞不住（離線太近、速度太快）的才讓它過，那是黃燈的兩難區。
                if let Some(gap) = self.line_wall_gap(i, &amb_box) {
                    let wall = Lead {
                        gap,
                        v: 0.0,
                        idx: i,
                        fixed: false,
                        exact: false,
                    };
                    if lead.is_none_or(|l| wall.gap < l.gap) {
                        lead = Some(wall);
                    }
                }
                // 行人在斑馬線上：會穿過那條斑馬線的車停在線前（還沒過停止線）或斑馬線前（已經在方框裡），
                // 等人走完。煞不住的才讓它過（行人那一側另有「車快到了就不下去」的規則，兩邊不會碰上）
                if !ped_bands.is_empty()
                    && let Mode::Depart {
                        path,
                        dist,
                        rot: false,
                        ..
                    } = &self.movers[i].mode
                    && !self.movers[i].amb
                {
                    let line_d = SLOT0 - CAR_L / 2.0;
                    for b in &ped_bands {
                        let Some(d_b) = band_entry(path, b) else {
                            continue;
                        };
                        if *dist >= d_b {
                            continue;
                        }
                        let target = if *dist < line_d { d_b.min(line_d) } else { d_b };
                        let to = target - *dist;
                        let v = self.movers[i].v;
                        if to > -0.5 && v * v / (2.0 * to.max(0.5)) <= B_MAX {
                            let wall = Lead {
                                gap: to + 4.0,
                                v: 0.0,
                                idx: i,
                                fixed: false,
                                exact: false,
                            };
                            if lead.is_none_or(|l| wall.gap < l.gap) {
                                lead = Some(wall);
                            }
                        }
                    }
                }
                // 連接段開來、順著綠燈尾巴一路開過西側路口方框的車（後端讓它「到了就直接過」，畫面上還是行駛中，
                // 不是排隊車）：行人上了斑馬線就停在斑馬線東緣，等人走完。連接段容量加大後排在方框前的車變多，
                // 這種車在綠燈最後幾秒才進方框、行人時相開始時還在路口裡慢慢開，會從行人身上穿過去。
                if !ped_bands.is_empty()
                    && let Mode::Transit { dir, .. } = &self.movers[i].mode
                    && *dir < 0.0
                    && !self.movers[i].amb
                {
                    let m = &self.movers[i];
                    for b in &ped_bands {
                        // 只管橫跨車道的南北向斑馬線帶，而且車在帶子東側、y 落在帶子範圍內
                        if m.y < b.y0 - CAR_W || m.y > b.y1 + CAR_W {
                            continue;
                        }
                        let to = m.x - CAR_L / 2.0 - b.x1;
                        if to > -0.5 && m.v * m.v / (2.0 * to.max(0.5)) <= B_MAX {
                            let wall = Lead {
                                gap: to + 4.0,
                                v: 0.0,
                                idx: i,
                                fixed: false,
                                exact: false,
                            };
                            if lead.is_none_or(|l| wall.gap < l.gap) {
                                lead = Some(wall);
                            }
                        }
                    }
                }
                // 左轉車放行後還沒進方框：對向直行車還在方框裡就先停在方框外（虛擬的牆），
                // 不是開進去跟它同時在路口裡；放行後最多等 LEFT_HOLD_S 秒，不會卡死
                let c = &self.movers[i];
                if let Mode::Depart {
                    path, dist, rot, ..
                } = &c.mode
                    && path.key / 10_000 == Arm::Wb.index() as u32
                    && c.dest == Dest::Surface
                    && !c.amb
                    && *dist < LEFT_HOLD_DIST
                    && through[usize::from(*rot)]
                    && now - (c.eta - release_ago) < LEFT_HOLD_S
                {
                    let wall = Lead {
                        gap: LEFT_HOLD_DIST + CAR_L / 2.0 - CAR_L - *dist,
                        v: 0.0,
                        idx: i,
                        fixed: false,
                        exact: false,
                    };
                    if lead.is_none_or(|l| wall.gap < l.gap) {
                        return Some(wall);
                    }
                }
                lead
            })
            .collect();
        let old: Vec<f64> = self
            .movers
            .iter()
            .map(|c| match &c.mode {
                Mode::Depart { dist, .. } => *dist,
                _ => c.x,
            })
            .collect();
        // 連接段上的救護車：同方向、同在 0 號車道的前車往中央分隔島讓，救護車才開得過去
        let transit_ambs: Vec<(f64, f64)> = self
            .movers
            .iter()
            .filter_map(|c| match c.mode {
                Mode::Transit { dir, .. } if c.amb => Some((c.x, dir)),
                _ => None,
            })
            .collect();
        for (i, c) in self.movers.iter_mut().enumerate() {
            if !c.amb
                && let Mode::Transit { dir, .. } = c.mode
            {
                let lane0 = if dir > 0.0 { y_eb(0) } else { world::y_wb(0) };
                if (c.y - lane0).abs() < YIELD_PULL + 1.0 {
                    let yielding = transit_ambs.iter().any(|&(ax, ad)| {
                        let ahead = (c.x - ax) * dir;
                        (ad - dir).abs() < 0.1 && ahead > -YIELD_PAST && ahead < YIELD_RANGE
                    });
                    let toward_median = if dir > 0.0 { -1.0 } else { 1.0 };
                    let target = lane0
                        + if yielding {
                            toward_median * YIELD_PULL
                        } else {
                            0.0
                        };
                    c.y += (target - c.y) * (1.0 - (-5.0 * dt).exp());
                }
            }
            let lead = leads[i].map(|l| (l.gap, c.v - l.v));
            let mut got_acc = 0.0;
            match &mut c.mode {
                Mode::Queue => {}
                Mode::Depart { path, dist, .. } => {
                    let (p, vmax) = if c.amb {
                        (&AMBULANCE, AMBULANCE.v0)
                    } else if *dist < path.turn_end && c.turn != 0 {
                        (&CAR, V_TURN)
                    } else {
                        (&CAR, CAR.v0)
                    };
                    let (nv, dx, acc) = step_smooth(p, c.v, vmax, lead, dt, c.acc);
                    got_acc = acc;
                    c.v = nv;
                    *dist += dx;
                }
                Mode::Transit { dir, age } if c.amb => {
                    *age += dt;
                    let (nv, dx, acc) = step_smooth(
                        &AMBULANCE,
                        c.v,
                        AMB_TRANSIT_V.min(AMBULANCE.v0),
                        lead,
                        dt,
                        c.acc,
                    );
                    got_acc = acc;
                    c.v = nv;
                    c.x += *dir * dx;
                }
                Mode::Transit { dir, age } => {
                    *age += dt;
                    // 剩下的路程除以剩下的時間：依後端抵達時刻調整巡航速度
                    let wall = if *dir > 0.0 {
                        2.0 * world::CX - 391.0
                    } else {
                        391.0
                    };
                    let remain = ((wall - c.x) * *dir).max(0.0);
                    let v_des =
                        (remain / (c.eta - now).max(0.8)).clamp(V_TRANSIT_MIN, V_TRANSIT_MAX);
                    let (nv, dx, acc) = step_smooth(&CAR, c.v, v_des, lead, dt, c.acc);
                    got_acc = acc;
                    c.v = nv;
                    c.x += *dir * dx;
                }
            }
            c.note_acc(got_acc, dt);
            let k = (1.0 - 5.0 * dt).clamp(0.0, 1.0);
            let target = pull[i].unwrap_or((0.0, 0.0));
            c.slip = (
                target.0 + (c.slip.0 - target.0) * k,
                target.1 + (c.slip.1 - target.1) * k,
            );
            sync_pos(c);
        }
        // 卡住的保險：靜止秒數、淡出進度；方框裡靜止太久的車（一般車 `BOX_STILL_FADE_S`、
        // 救護車 `AMB_FADE_S`、後端早已沒有它的救護車 `RESID_FADE_S`）淡出收掉，畫面不會永久僵住
        let mut pushed = 0;
        for c in &mut self.movers {
            c.still_s = if c.v < 1.0 { c.still_s + dt } else { 0.0 };
            let in_box = Self::in_any_box(c);
            if c.amb {
                let np = (in_box || Self::in_push_zone(c)) && (c.push || c.still_s > AMB_FORCE_S);
                pushed += u64::from(np && !c.push);
                c.push = np;
            }
            if c.fade == 0.0 {
                let amb_stuck =
                    c.amb && ((c.still_s > AMB_FADE_S && in_box) || self.no_amb_s > RESID_FADE_S);
                let car_stuck = !c.amb && in_box && c.still_s > BOX_STILL_FADE_S;
                if amb_stuck {
                    c.fade = 1e-6;
                    self.stats.amb_faded += 1;
                } else if car_stuck {
                    c.fade = 1e-6;
                    self.stats.stuck_faded += 1;
                }
            } else {
                c.fade += dt / FADE_S;
            }
        }
        self.stats.amb_pushed += pushed;
        self.cap_waiting_departers();
        // 強制不變式（兩輪，讓連鎖的前車先被修正）：淨間距不得小於 HARD_GAP
        for _ in 0..2 {
            for (i, l) in leads.iter().enumerate() {
                let Some(l) = l else { continue };
                let me = Body::of(&self.movers[i]);
                let gap_now = if l.exact {
                    match (&self.movers[i].mode, &self.movers[l.idx].mode) {
                        (Mode::Depart { dist: d1, .. }, Mode::Depart { dist: d2, .. }) => {
                            let o = Body::of(&self.movers[l.idx]);
                            (d2 - d1 - CAR_L).min((o.x - me.x).hypot(o.y - me.y) - CAR_L)
                        }
                        _ => continue,
                    }
                } else {
                    let o = if l.fixed {
                        obs_all[l.idx]
                    } else {
                        Body::of(&self.movers[l.idx])
                    };
                    let a = (o.x - me.x) * me.h.cos() + (o.y - me.y) * me.h.sin();
                    let lat = ((o.y - me.y) * me.h.cos() - (o.x - me.x) * me.h.sin()).abs();
                    // 橫向已經錯開一個車寬以上的（併入前並排的兩股車流）車身不會重疊，不夾位置，
                    // 讓 IDM 用有限的減速度處理；只有真的會疊在一起才硬夾
                    if a <= 0.0 || lat >= CAR_W + 0.5 {
                        continue;
                    }
                    a - CAR_L
                };
                if gap_now >= HARD_GAP {
                    continue;
                }
                let deficit = HARD_GAP - gap_now;
                let lead_v = l.v;
                let c = &mut self.movers[i];
                match &mut c.mode {
                    Mode::Depart { dist, .. } => *dist = (*dist - deficit).max(old[i]),
                    Mode::Transit { dir, .. } => {
                        c.x = if *dir > 0.0 {
                            (c.x - deficit).max(old[i])
                        } else {
                            (c.x + deficit).min(old[i])
                        };
                    }
                    Mode::Queue => {}
                }
                c.v = c.v.min(lead_v.max(0.0));
                sync_pos(c);
            }
        }
        let mut done: Vec<usize> = Vec::new();
        let mut to_transit: Vec<(usize, f64)> = Vec::new();
        for (i, c) in self.movers.iter().enumerate() {
            if c.fade >= 1.0 {
                done.push(i);
                continue;
            }
            match &c.mode {
                Mode::Depart {
                    path,
                    dist,
                    link,
                    rot,
                    ..
                } if *dist >= path.len => {
                    if *link {
                        to_transit.push((i, if *rot { -1.0 } else { 1.0 }));
                    } else {
                        done.push(i);
                    }
                }
                // 救護車開到畫面外才收掉（不受下面幾條「卡在隊尾」的收掉規則影響）
                Mode::Transit { dir, .. }
                    if c.amb
                        && ((*dir > 0.0 && c.x > world::WORLD_W + 30.0)
                            || (*dir < 0.0 && c.x < -30.0)) =>
                {
                    done.push(i);
                }
                Mode::Transit { .. } if c.amb => {}
                // 開到隊尾、而下游車道排的車已經多到畫不下（數字牌在數）：併進數字牌，不是憑空消失
                Mode::Transit { dir, .. }
                    if c.v < 3.0
                        && now > c.eta + 1.0
                        && self.lanes.iter().any(|l| {
                            l.arm == Arm::Wb
                                && (l.j == Junction::E) == (*dir > 0.0)
                                && l.overflow() > 0
                        }) =>
                {
                    self.stats.absorbed += 1;
                    done.push(i);
                }
                // 後端已經沒有欠這台的到達（排隊數被後來的回報校正掉了）：在隊尾收掉，不讓它卡在連接段上
                Mode::Transit { dir, .. }
                    if c.v < 3.0
                        && now > c.eta + ORPHAN_S
                        && !self.lanes.iter().any(|l| {
                            l.arm == Arm::Wb && (l.j == Junction::E) == (*dir > 0.0) && l.owed > 0
                        }) =>
                {
                    self.stats.orphaned += 1;
                    done.push(i);
                }
                Mode::Transit { age, .. } if *age > TRANSIT_TTL_S => {
                    self.stats.ttl_killed += 1;
                    done.push(i)
                }
                _ => {}
            }
        }
        for (i, dir) in to_transit {
            self.stats.transit_in += 1;
            let c = &mut self.movers[i];
            c.mode = Mode::Transit { dir, age: 0.0 };
            sync_pos(c);
        }
        done.sort_unstable_by(|a, b| b.cmp(a));
        for i in done {
            self.movers.swap_remove(i);
        }
    }

    /// 連接段每條下游車道的隊尾：有排隊用隊尾車，沒有就用停止線前的靜止「牆」。
    fn link_obstacles(&self) -> Vec<Body> {
        let mut out = Vec::new();
        for l in &self.lanes {
            if l.arm != Arm::Wb || l.lane >= LINK_LANES {
                continue;
            }
            let f = Frame::of(l.j);
            let h = f.heading(arm_heading(Arm::Wb));
            out.push(match l.cars.back() {
                Some(c) => Body::plain(c.x, c.y, h, c.v),
                None => {
                    let (x, y) = f.pt((world::WB_STOP + SLOT0 - PITCH, lane_lat(l.arm, l.lane)));
                    Body::plain(x, y, h, 0.0)
                }
            });
        }
        out
    }

    /// 現在有行人在上面的斑馬線帶（西側路口本地座標）：車不可以開進這些帶子。
    fn active_bands(&self) -> Vec<Band> {
        let Some(st) = &self.live else {
            return Vec::new();
        };
        let ped_phase = matches!(
            st.intersection(Junction::W).signal,
            SignalState::Pedestrian { .. }
        );
        ped_bands(ped_phase)
            .into_iter()
            .filter(|b| {
                self.peds.iter().any(|p| {
                    let (x, y) = (
                        p.from.0 + (p.to.0 - p.from.0) * p.t,
                        p.from.1 + (p.to.1 - p.from.1) * p.t,
                    );
                    b.contains(x, y, 2.0)
                })
            })
            .collect()
    }

    fn update_peds(&mut self, dt: f64) {
        let Some(st) = &self.live else {
            self.peds.clear();
            return;
        };
        let w = st.intersection(Junction::W);
        let ped_phase = matches!(w.signal, SignalState::Pedestrian { .. });
        let hold = w.ped_hold_s > 0;
        let active = ped_phase || hold;
        // 通行還剩幾秒：行人時相看號誌的倒數；改善後的右轉暫停只擋右轉匯入，
        // 西側斑馬線的另一半還有中正一路的車在跑，所以只在「中正一路全紅」的時相（平面側車道、下匝道的綠燈）
        // 才放人，而且人要在那個綠燈結束前走完
        let left_s = if ped_phase {
            f64::from(w.signal.remaining())
        } else if west_crosswalk_clear(st.layout, &w.signal) {
            f64::from(w.ped_hold_s.min(w.signal.remaining()))
        } else {
            0.0
        };
        for p in &mut self.peds {
            p.t += p.speed * dt;
            p.phase += dt * 7.0;
        }
        self.peds.retain(|p| p.t < 1.0);
        if !active {
            self.ped_timer = 0.0;
            return;
        }
        self.ped_timer -= dt;
        if self.ped_timer > 0.0 || self.peds.len() >= MAX_PEDS {
            return;
        }
        let lines = ped_lines(ped_phase);
        let k = self.rng.below(lines.len());
        let (a, b) = lines[k];
        let len = (b.0 - a.0).hypot(b.1 - a.1).max(1.0);
        // 走完這一條要幾秒；通行剩下的時間不夠就不再放新的行人，
        // 不然綠燈亮了、車開了，人還在斑馬線上
        let walk_s = len / PED_SPEED;
        if left_s < walk_s + PED_MARGIN_S {
            self.ped_timer = 0.2;
            return;
        }
        // 這條斑馬線上有車、或車快開到了（還在動的話把前面 0.8 秒的路也算進去）：人先在路緣等
        let band = ped_bands(ped_phase)[k];
        if self.movers.iter().any(|m| {
            !m.amb
                && (matches!(m.mode, Mode::Depart { rot: false, .. })
                    || matches!(m.mode, Mode::Transit { dir, .. } if dir < 0.0))
                && band.contains(m.x, m.y, CAR_L / 2.0 + 3.0 + m.v * 0.8)
        }) {
            self.ped_timer = 0.2;
            return;
        }
        self.ped_timer = if ped_phase { 0.7 } else { 1.2 };
        let rev = self.rng.next_f64() < 0.5;
        let (from, to) = if rev { (b, a) } else { (a, b) };
        let jitter = (self.rng.next_f64() - 0.5) * 5.0;
        let off = |p: (f64, f64)| {
            if (a.0 - b.0).abs() < 0.1 {
                (p.0 + jitter, p.1)
            } else {
                (p.0, p.1 + jitter)
            }
        };
        let tone = self.rng.below(4);
        self.peds.push(Ped {
            from: off(from),
            to: off(to),
            t: 0.0,
            speed: PED_SPEED / len,
            tone,
            phase: self.rng.next_f64() * 6.0,
        });
    }
}

/// 控制器預設的黃燈秒數：畫面只拿它估「綠燈結束後還有幾秒可以過線」，不影響號誌本身。
const YELLOW_S: f64 = 3.0;
/// 預估過線時間的安全餘裕（秒）：估到的過線時刻要比黃燈結束早這麼多才放行或繼續開。
const LINE_MARGIN_S: f64 = 1.0;
/// 停止線到路口方框邊緣（px）：車頭進方框才算「進了路口」，黃燈結束前要進得去。
const LINE_TO_BOX: f64 = 14.0;

/// 路口 `j` 的動線 `(arm, dest)`（路口自己的來向與去向）現在還有幾秒可以通過停止線（模擬秒）：
/// 綠燈（含救護車優先）還剩的秒數加一段黃燈；黃燈只剩黃燈的秒數；紅燈、全紅、行人時相是 0。
/// 綠燈的剩餘秒數對智慧配時只是上限（會提早結束），所以號誌一變，這個值會立刻掉下來，車再依它停或走。
/// 還沒收到狀態當成不限制，避免開機瞬間全場卡住。
pub fn line_time_left(live: Option<&LiveState>, j: Junction, arm: Arm, dest: Dest) -> f64 {
    let Some(st) = live else {
        return f64::INFINITY;
    };
    let sig = st.intersection(j).signal;
    match sig {
        SignalState::Green { remaining, .. } | SignalState::Ambulance { remaining, .. } => {
            if release_moves(j, st.layout, &sig).contains(arm, dest) {
                f64::from(remaining) + YELLOW_S
            } else {
                0.0
            }
        }
        SignalState::Yellow { phase, remaining } => {
            if signalforge_shared::geo::phases(j, st.layout)
                .get(usize::from(phase))
                .is_some_and(|p| p.moves.contains(arm, dest))
            {
                f64::from(remaining)
            } else {
                0.0
            }
        }
        SignalState::AllRed { .. } | SignalState::Pedestrian { .. } => {
            // 真的控制器全紅與行人時相的放行遮罩一定是空的；遮罩有放行卻沒有倒數資訊
            // （狀態不一致，例如只餵放行遮罩的單元測試）就信任遮罩
            if st.intersection(j).release.contains(arm) {
                f64::INFINITY
            } else {
                0.0
            }
        }
    }
}

/// 隊首車 `c`（動線 `(arm, dest)`）現在可不可以放行：來得及在黃燈結束前車頭進方框（含起步反應時間與安全餘裕）。
fn line_gate(live: Option<&LiveState>, j: Junction, arm: Arm, dest: Dest, c: &Car) -> bool {
    let react = if c.s >= SLOT0 - 1.0 {
        react_first(c.id)
    } else {
        0.0
    };
    time_to_line((c.s - CAR_L / 2.0).max(0.0) + LINE_TO_BOX, c.v) + react + LINE_MARGIN_S
        <= line_time_left(live, j, arm, dest)
}

/// 車頭離停止線 `d`（px）、速度 `v`，照一般車輛的加速度加速到期望速度，多久會過線（秒）。
pub fn time_to_line(d: f64, v: f64) -> f64 {
    let d = d.max(0.0);
    let (a, v0) = (CAR.a, CAR.v0);
    let v = v.clamp(0.0, v0);
    let d_acc = (v0 * v0 - v * v) / (2.0 * a);
    if d <= d_acc {
        ((v * v + 2.0 * a * d).sqrt() - v) / a
    } else {
        (v0 - v) / a + (d - d_acc) / v0
    }
}

/// 行人的步行速度（世界座標 px／模擬秒）：走完一整條斑馬線（人行道到人行道）約 6–8 秒。
const PED_SPEED: f64 = 16.0;
/// 通行剩下的秒數要比走完一條線多出這麼多，才放新的行人（號誌倒數是整數秒，留一秒的餘裕）。
const PED_MARGIN_S: f64 = 1.0;
/// 斑馬線兩端伸進人行道多少（px）：行人從人行道出發、走到對面的人行道。
const PED_CURB: f64 = 4.0;

/// 西側斑馬線現在走得過去嗎：中正一路的車（東行進路口、往西駛離）都不放行的時候。
/// 改善後只有側向來向（平面側車道、下匝道）的綠燈符合；黃燈與全紅沒有把握，一律不放。
pub fn west_crosswalk_clear(layout: Layout, signal: &SignalState) -> bool {
    let (SignalState::Green { phase, .. } | SignalState::Ambulance { phase, .. }) = *signal else {
        return false;
    };
    let ps = signalforge_shared::geo::phases(Junction::W, layout);
    ps.get(usize::from(phase)).is_some_and(|p| {
        !p.moves
            .moves()
            .iter()
            .any(|&(arm, dest)| arm == Arm::Eb || (arm == Arm::Wb && dest == Dest::West))
    })
}

/// 行人過街的路線（本地座標的線段，起點與終點都在人行道上）：行人時相走路口四邊的斑馬線；
/// 改善後的右轉暫停走西側那一條，從北邊人行道走到南邊人行道，走完整條（不在中間消失）。
pub fn ped_lines(ped_phase: bool) -> Vec<((f64, f64), (f64, f64))> {
    let (x0, x1, y0, y1) = (world::BOX_L, world::BOX_R, world::BOX_T, world::BOX_B);
    // 北、南斑馬線橫跨兩組匝道車道（平面側車道外緣到下匝道外緣）；東、西斑馬線橫跨整條中正一路
    let xl = world::XW - world::GAP / 2.0 - 3.0 * world::LW - PED_CURB;
    let xr = world::XW + world::GAP / 2.0 + 3.0 * world::LW + PED_CURB;
    let west = (
        (x0 - world::XWALK / 2.0 - 1.0, y0 - PED_CURB),
        (x0 - world::XWALK / 2.0 - 1.0, y1 + PED_CURB),
    );
    if ped_phase {
        let east_x = x1 + world::XWALK / 2.0 + 1.0;
        vec![
            (
                (xl, y0 - world::XWALK / 2.0 - 1.0),
                (xr, y0 - world::XWALK / 2.0 - 1.0),
            ),
            (
                (xl, y1 + world::XWALK / 2.0 + 1.0),
                (xr, y1 + world::XWALK / 2.0 + 1.0),
            ),
            west,
            ((east_x, y0 - PED_CURB), (east_x, y1 + PED_CURB)),
        ]
    } else {
        vec![west]
    }
}

/// 斑馬線帶（本地座標，西側路口）：行人路線兩側各半個斑馬線寬，含兩端的路緣。
#[derive(Debug, Clone, Copy)]
pub struct Band {
    pub x0: f64,
    pub x1: f64,
    pub y0: f64,
    pub y1: f64,
}

impl Band {
    pub fn contains(&self, x: f64, y: f64, pad: f64) -> bool {
        x > self.x0 - pad && x < self.x1 + pad && y > self.y0 - pad && y < self.y1 + pad
    }
}

/// 行人時相（`ped_phase`）或改善後右轉暫停時走的斑馬線帶，順序與 [`ped_lines`] 一致。
pub fn ped_bands(ped_phase: bool) -> Vec<Band> {
    let h = world::XWALK / 2.0 + 1.0;
    ped_lines(ped_phase)
        .into_iter()
        .map(|(a, b)| {
            if (a.0 - b.0).abs() < 0.1 {
                Band {
                    x0: a.0 - h,
                    x1: a.0 + h,
                    y0: a.1.min(b.1) - 1.0,
                    y1: a.1.max(b.1) + 1.0,
                }
            } else {
                Band {
                    x0: a.0.min(b.0) - 1.0,
                    x1: a.0.max(b.0) + 1.0,
                    y0: a.1 - h,
                    y1: a.1 + h,
                }
            }
        })
        .collect()
}

/// 這條軌跡的車頭第一次碰到斑馬線帶時的軌跡距離（車中心的距離）；軌跡不經過就是 `None`。
fn band_entry(path: &Path, b: &Band) -> Option<f64> {
    let mut d = -90.0;
    while d <= path.len {
        let (x, y, h) = path.at_ext(d);
        if b.contains(x + h.cos() * CAR_L / 2.0, y + h.sin() * CAR_L / 2.0, 0.0) {
            return Some(d);
        }
        d += 3.0;
    }
    None
}

/// 救護車走的車道（0 號）讓路的方向（本地座標的橫向正負號）；其他車道回 0。
/// 下匝道 0 號在最外側（往外讓），中正一路東行 0 號貼中央分隔島（往島的方向讓，本地座標 y 變小），
/// 西行（東側路口的連接段來向）0 號也貼中央分隔島（y 變大）。
fn pull_dir(arm: Arm, lane: usize) -> f64 {
    if lane != 0 {
        return 0.0;
    }
    match arm {
        Arm::OffRamp | Arm::Wb => 1.0,
        Arm::Eb => -1.0,
        Arm::Frontage => 0.0,
    }
}

/// 前方有沒有救護車擋在同一條車道線上：回傳 (淨間距, 速度差)，沒有回 `None`。
/// 救護車比一般車長 3 px，淨間距多扣 1.5。
fn amb_ahead(x: f64, y: f64, h: f64, v: f64, ambs: &[Body]) -> Option<(f64, f64)> {
    let (hx, hy) = (h.cos(), h.sin());
    let mut best: Option<(f64, f64)> = None;
    for o in ambs {
        let (dx, dy) = (o.x - x, o.y - y);
        let a = dx * hx + dy * hy;
        let lat = (-dx * hy + dy * hx).abs();
        if a > 0.0 && a < LEAD_RANGE && lat < CAR_W + 1.5 && hx * o.h.cos() + hy * o.h.sin() > 0.7 {
            let g = a - CAR_L - 1.5;
            if best.is_none_or(|(bg, _)| g < bg) {
                best = Some((g, v - o.v));
            }
        }
    }
    best
}

/// 一台車的位置、朝向、速度（找前車用的快照）。
#[derive(Debug, Clone, Copy)]
struct Body {
    x: f64,
    y: f64,
    h: f64,
    v: f64,
}

impl Body {
    fn plain(x: f64, y: f64, h: f64, v: f64) -> Self {
        Self { x, y, h, v }
    }

    fn of(c: &Car) -> Self {
        Self::plain(c.x, c.y, c.heading, c.v)
    }
}

/// 前車：淨間距、速度、是哪一台（`fixed`＝連接段下游隊尾，否則是 `movers` 的索引）、
/// `exact`＝同一條軌跡，間距用軌跡距離算。
#[derive(Debug, Clone, Copy)]
struct Lead {
    gap: f64,
    v: f64,
    idx: usize,
    fixed: bool,
    exact: bool,
}

thread_local! {
    static MERGE_CACHE: std::cell::RefCell<HashMap<(u32, u32), (f64, f64)>> =
        std::cell::RefCell::new(HashMap::new());
}

/// 兩條終點相同的軌跡「真正併在一起」的起點：沿 `a` 找第一個點，它離 `b` 上最近點的橫向距離小於
/// 0.7 個車道寬、而且兩邊朝向差不多（夾角餘弦 > 0.9），回傳 (在 `a` 上的距離, 在 `b` 上對應的距離)。
/// 結果依軌跡編號快取（軌跡編號在 `Scene::path_for` 指定，同編號同形狀）。
fn merge_start(a: &Path, b: &Path) -> (f64, f64) {
    let key = (a.key, b.key);
    if let Some(v) = MERGE_CACHE.with(|c| c.borrow().get(&key).copied()) {
        return v;
    }
    const STEP: f64 = 3.0;
    let mut found = (a.len, b.len);
    let mut d = 0.0;
    'outer: while d <= a.len {
        let (ax, ay, ah) = a.at(d);
        let mut e = 0.0;
        while e <= b.len {
            let (bx, by, bh) = b.at(e);
            if (ax - bx).hypot(ay - by) < world::LW * 0.7 && (ah - bh).cos() > 0.9 {
                found = (d, e);
                break 'outer;
            }
            e += STEP;
        }
        d += STEP;
    }
    MERGE_CACHE.with(|c| c.borrow_mut().insert(key, found));
    found
}

/// 找前車。**只有單向依賴**：
/// - 同一路口、同一條軌跡上、軌跡距離比我大的車（前車一定會先走到出口，不會繞成圈）；
/// - 同朝向、同一條車道線上、在我正前方的車（沿著行進方向的全序，同樣不會成圈）；
/// - 連接段下游隊尾（固定的牆）。
///
/// 不同軌跡的車在路口中間交會時互不讓行：那是後端在算的交織衝突，畫面只負責演出，
/// 不能因為「等別條路的車」而停在路口裡。
fn find_lead(
    i: usize,
    movers: &[Car],
    bodies: &[Body],
    obs: &[Body],
    held: &[bool],
) -> Option<Lead> {
    let c = &movers[i];
    let me = bodies[i];
    let (hx, hy) = (me.h.cos(), me.h.sin());
    let mut best: Option<Lead> = None;
    let mut consider = |gap: f64, o: &Body, idx: usize, fixed: bool, exact: bool| {
        if best.is_none_or(|b| gap < b.gap) {
            best = Some(Lead {
                gap,
                v: o.v,
                idx,
                fixed,
                exact,
            });
        }
    };
    for (j, o) in bodies.iter().enumerate() {
        if j == i {
            continue;
        }
        if let (
            Mode::Depart {
                path: p1,
                dist: d1,
                rot: r1,
                ..
            },
            Mode::Depart {
                path: p2,
                dist: d2,
                rot: r2,
                ..
            },
        ) = (&c.mode, &movers[j].mode)
            && Rc::ptr_eq(p1, p2)
            && r1 == r2
            && d2 > d1
        {
            // 彎道上弧長比直線距離長，兩者取小：轉彎時前車切內側，車身才不會互相蓋到
            let euclid = (o.x - me.x).hypot(o.y - me.y);
            consider((d2 - d1 - CAR_L).min(euclid - CAR_L), o, j, false, true);
            continue;
        }
        // 匯入：兩條不同的軌跡終點是同一個點（併進同一條出口車道）。
        // 離終點比較近的是前車——以「剩下的路程」排序，是全序，不會繞成圈。
        if let (
            Mode::Depart {
                path: p1,
                dist: d1,
                rot: r1,
                ..
            },
            Mode::Depart {
                path: p2,
                dist: d2,
                rot: r2,
                ..
            },
        ) = (&c.mode, &movers[j].mode)
            && r1 == r2
        {
            // 終點就是折線的最後一個點（`at(len)` 要二分搜尋，這個迴圈是 O(車數²)，不能每對車都算一次）
            let (e1, e2) = (
                p1.pts.last().copied().unwrap_or_default(),
                p2.pts.last().copied().unwrap_or_default(),
            );
            if (e1.0 - e2.0).hypot(e1.1 - e2.1) < 1.5 {
                let (rem1, rem2) = (p1.len - d1, p2.len - d2);
                let euclid = (o.x - me.x).hypot(o.y - me.y);
                // 只有兩台車都接近「兩條軌跡真正併在一起」的起點時才排先後；離併入點還遠的
                // （例如直行車在方框中間、右轉車還在停止線前）互不相干，不然直行車會被擋在路口裡
                let (m1, m2) = merge_start(p1, p2);
                let near = *d1 > m1 - MERGE_ZONE && *d2 > m2 - MERGE_ZONE;
                if near
                    && euclid < MERGE_RANGE
                    && !held.get(j).copied().unwrap_or(false)
                    && (rem2 < rem1 || (rem2 == rem1 && movers[j].seq < c.seq))
                {
                    consider(
                        (rem1 - rem2 - CAR_L).min(euclid - CAR_L),
                        o,
                        j,
                        false,
                        false,
                    );
                }
                continue;
            }
        }
        // 同一個來向、同一條車道、還在停止線前面接近中的兩台駛離車（去向不同所以軌跡不同，
        // 但停止線前那一段是同一條路）：依軌跡距離排先後，不看朝向（下匝道的彎道上朝向差很多）
        if let (
            Mode::Depart {
                path: p1,
                dist: d1,
                rot: r1,
                ..
            },
            Mode::Depart {
                path: p2,
                dist: d2,
                rot: r2,
                ..
            },
        ) = (&c.mode, &movers[j].mode)
            && r1 == r2
            && p1.key / 1000 == p2.key / 1000
            && !Rc::ptr_eq(p1, p2)
            && *d1 < SLOT0 + CAR_L
            && d2 > d1
        {
            let euclid = (o.x - me.x).hypot(o.y - me.y);
            consider((d2 - d1 - CAR_L).min(euclid - CAR_L), o, j, false, true);
            continue;
        }
        let (dx, dy) = (o.x - me.x, o.y - me.y);
        let a = dx * hx + dy * hy;
        let lat = (-dx * hy + dy * hx).abs();
        if a > 0.0 && a < LEAD_RANGE && lat < CAR_W && hx * o.h.cos() + hy * o.h.sin() > 0.97 {
            consider(a - CAR_L, o, j, false, false);
        }
    }
    if matches!(c.mode, Mode::Transit { .. }) {
        for (k, o) in obs.iter().enumerate() {
            let (dx, dy) = (o.x - me.x, o.y - me.y);
            let a = dx * hx + dy * hy;
            let lat = (-dx * hy + dy * hx).abs();
            if a > 0.0 && a < LEAD_RANGE && lat < CAR_W + 1.0 {
                consider(a - CAR_L, o, k, true, false);
            }
        }
    }
    best
}

/// 依 `mode` 把位置與朝向同步到 `x`、`y`、`heading`。
fn sync_pos(c: &mut Car) {
    match &c.mode {
        Mode::Depart {
            path, dist, rot, ..
        } => {
            let f = Frame { rot: *rot };
            let (x, y, h) = path.at_ext(*dist);
            let (wx, wy) = f.pt((x, y));
            c.x = wx + c.slip.0;
            c.y = wy + c.slip.1;
            c.heading = f.heading(h);
        }
        Mode::Transit { dir, .. } => {
            c.heading = if *dir > 0.0 {
                0.0
            } else {
                std::f64::consts::PI
            };
        }
        Mode::Queue => {}
    }
}

#[cfg(test)]
#[path = "scene_tests.rs"]
mod scene_tests;

#[cfg(test)]
pub mod tests_support {
    pub use super::tests::live;
}

#[cfg(test)]
pub mod tests {
    #[test]
    fn 時相追蹤_跳過的時相標出來_新一輪重來() {
        let mut t = PhaseTrack::default();
        t.observe(Some(0), 4);
        t.observe(None, 4);
        t.observe(Some(2), 4); // 跳過 left
        assert_eq!(t.skipped, [false, true, false, false]);
        assert_eq!(t.visited, [true, false, true, false]);
        t.observe(Some(3), 4);
        t.observe(Some(0), 4); // 新一輪
        assert_eq!(t.skipped, [false; 4]);
        assert_eq!(t.visited, [true, false, false, false]);
        t.observe(Some(1), 4); // 這一輪有走左轉
        assert_eq!(t.skipped, [false; 4]);
        assert_eq!(t.visited, [true, true, false, false]);
    }

    use super::*;
    use signalforge_shared::api::*;
    use signalforge_shared::geo::{ArmSet, Link, phases};
    use signalforge_shared::traffic::{TimingSetting, TrafficSettings};
    use signalforge_shared::types::{Mode as SMode, Scenario};

    fn arm_state(
        j: Junction,
        arm: Arm,
        queue_per_lane: u32,
        departed: Vec<ArmDeparture>,
    ) -> ArmState {
        let n = lane_count(j, arm);
        ArmState {
            arm,
            queue: queue_per_lane * n as u32,
            lanes: (0..n)
                .map(|_| LaneState {
                    queue: queue_per_lane,
                    head: vec![Dest::Surface; queue_per_lane.min(8) as usize],
                })
                .collect(),
            departed,
        }
    }

    pub fn live(seq: u32, q: u32, dep: Vec<ArmDeparture>) -> LiveState {
        let inter = |j: Junction| IntersectionState {
            junction: j,
            phases: phases(j, Layout::After)
                .iter()
                .map(|p| signalforge_shared::geo::PhaseView {
                    key: p.key.to_owned(),
                    label: p.label.to_owned(),
                    arms: p.arms.arms(),
                    moves: signalforge_shared::geo::MoveView::list(p.moves),
                    primary: signalforge_shared::geo::MoveView::list(p.primary),
                })
                .collect(),
            phase_index: Some(0),
            signal: SignalState::AllRed { remaining: 5 },
            total_s: 30,
            arms: Arm::ALL.map(|a| {
                let d = if a == Arm::OffRamp && j == Junction::W {
                    dep.clone()
                } else {
                    vec![]
                };
                arm_state(j, a, q, d)
            }),
            arrived: 0,
            passed: 0,
            total_wait_s: 0,
            max_queue: 0,
            // 單元測試只餵放行回報，不管號誌：放行遮罩全開，停止線的閘門就不擋
            release: ArmSet::from_arms(&Arm::ALL),
            ped_hold_s: 0,
            ramp_capacity_per_lane: 18,
            ramp_overflow: 0,
            ramp_overflow_s: 0,
        };
        let dir = |l| LinkDirState {
            link: l,
            in_transit: 0,
            occupancy: 0,
            capacity: l.capacity(signalforge_shared::geo::LINK_STORAGE_PER_LANE),
            full_s: 0,
        };
        LiveState {
            tick: u64::from(seq),
            server_ms: 0,
            mode: SMode::Smart,
            layout: Layout::After,
            scenario_desired: Scenario::PeakAsymmetric,
            sensor: SensorView {
                online: true,
                last_report_age_ms: None,
                scenario_applied: None,
                surge_left_s: 0,
            },
            intersections: [inter(Junction::W), inter(Junction::E)],
            link: LinkState {
                eastbound: dir(Link::Eastbound),
                westbound: dir(Link::Westbound),
            },
            weaving_conflicts: 0,
            pedestrian_pending: false,
            ambulance: None,
            last_ambulance_transit_s: None,
            cooldown: Cooldowns::default(),
            report_seq: seq,
            traffic_desired: TrafficSettings::default(),
            traffic_applied: None,
            timing: TimingSetting::default(),
            outage_left_s: 0,
            controls_locked: false,
            lab_open: true,
            speed: 1,
        }
    }

    #[test]
    fn 排隊車數等於回報的排隊數_上限內() {
        let mut s = Scene::new();
        s.on_state(&live(1, 3, vec![]), 0.0, true);
        for l in &s.lanes {
            assert_eq!(l.cars.len(), 3, "{:?}.{:?} L{}", l.j, l.arm, l.lane);
            assert_eq!(l.overflow(), 0);
        }
        // 超過上限：實體化到上限，其餘算在 +N
        s.on_state(&live(2, 40, vec![]), 1000.0, false);
        let l = &s.lanes[0];
        assert_eq!(l.cars.len(), lane_cap(l.arm));
        assert_eq!(l.overflow(), 40 - lane_cap(l.arm) as u32);
    }

    #[test]
    fn 駛離先記成待放行_反應時間後才起步_隊列補回排隊數() {
        let mut s = Scene::new();
        s.on_state(&live(1, 4, vec![]), 0.0, true);
        let dep = || {
            vec![ArmDeparture {
                lane: 0,
                dest: Dest::Surface,
            }]
        };
        s.on_state(&live(2, 4, dep()), 1000.0, false);
        let ix = s.lane_ix(Junction::W, Arm::OffRamp, 0).unwrap();
        assert_eq!(s.movers.len(), 0, "還沒過反應時間，不會瞬間開走");
        assert_eq!(s.lanes[ix].cars.len(), 5, "多一台待放行的車實體還在車道上");
        let mut t = 0.0;
        while s.movers.is_empty() && t < 3.0 {
            s.update(0.016);
            t += 0.016;
        }
        assert!(t >= 0.1, "第一台要有一點反應時間，實際 {t}");
        assert!(t < 0.6, "收到放行後起步不該拖，實際 {t}");
        assert_eq!(s.movers.len(), 1);
        assert_eq!(s.lanes[ix].cars.len(), 4, "放行後排隊數回到後端回報的數字");
        // 同一筆（序號相同）不重複播放
        s.on_state(&live(2, 4, dep()), 1500.0, false);
        assert!(s.lanes[ix].pending.is_empty());
    }

    #[test]
    fn 開進連接段的車變成連接段上的車_抵達下游後被接手() {
        let mut s = Scene::new();
        s.on_state(&live(1, 2, vec![]), 0.0, true);
        // 直接造一台往東的連接段上的車
        let mut c = s.new_car(Dest::East, Arm::Eb);
        c.x = 700.0;
        c.y = y_eb(1);
        c.mode = Mode::Transit { dir: 1.0, age: 1.0 };
        s.movers.push(c);
        let ix = s.lane_ix(Junction::E, Arm::Eb, 1).unwrap();
        // E.Eb 第 1 車道排隊 2 → 3：接手連接段上的車而不是從遠端生新車
        let mut st = live(2, 2, vec![]);
        st.intersections[1].arms[Arm::Eb.index()].lanes[1].queue = 3;
        s.on_state(&st, 1000.0, false);
        assert!(s.movers.is_empty(), "連接段上的車被接手");
        assert_eq!(s.lanes[ix].cars.len(), 3);
    }

    #[test]
    fn 每幀更新後車輛靠近車位_沒有重疊() {
        let mut s = Scene::new();
        s.on_state(&live(1, 6, vec![]), 0.0, false);
        for _ in 0..1500 {
            s.update(0.016);
        }
        for l in &s.lanes {
            let mut prev: Option<f64> = None;
            for (k, c) in l.cars.iter().enumerate() {
                assert!((c.s - slot_s(k)).abs() < 2.0, "{} {}", c.s, slot_s(k));
                if let Some(p) = prev {
                    assert!(c.s - p >= HARD_PITCH - 1e-6);
                }
                prev = Some(c.s);
            }
        }
    }

    #[test]
    fn 救護車標在指定車道的隊首() {
        let mut s = Scene::new();
        let mut st = live(1, 3, vec![]);
        st.ambulance = Some(AmbulanceView {
            direction: Direction::NorthSouth,
            prioritized: true,
            waited_s: 2,
            junction: Some(Junction::W),
            approach_s: 0,
        });
        s.on_state(&st, 0.0, true);
        let ix = s.lane_ix(Junction::W, Arm::OffRamp, 0).unwrap();
        assert!(s.lanes[ix].cars[0].amb);
        assert!(!s.lanes[ix].cars[1].amb);
        assert_eq!(
            s.lanes
                .iter()
                .flat_map(|l| l.cars.iter())
                .filter(|c| c.amb)
                .count(),
            1
        );
    }

    /// 接近階段的救護車：每個模擬秒給一筆推播（approach_s 遞減），回報每幀離停止線的距離。
    fn run_approach(direction: Direction, total: u32) -> (Scene, Vec<f64>) {
        let mut s = Scene::new();
        s.approach_total_s = f64::from(total);
        let mut st = live(1, 3, vec![]);
        let mut dists = Vec::new();
        for sec in 0..=total {
            st.ambulance = Some(AmbulanceView {
                direction,
                prioritized: true,
                waited_s: 0,
                junction: Some(Junction::W),
                approach_s: total - sec,
            });
            s.on_state(&st, f64::from(sec) * 1000.0, sec == 0);
            if sec == total {
                break;
            }
            for _ in 0..60 {
                s.update(1.0 / 60.0);
                if let Some(ap) = &s.approach {
                    dists.push(ap.car.s);
                }
            }
        }
        (s, dists)
    }

    #[test]
    fn 救護車剛按下去路口還是空的_不標隊首也不補連接段的車() {
        for direction in [Direction::NorthSouth, Direction::EastWest] {
            let mut s = Scene::new();
            let mut st = live(1, 3, vec![]);
            st.ambulance = Some(AmbulanceView {
                direction,
                prioritized: true,
                waited_s: 0,
                junction: None,
                approach_s: 0,
            });
            s.on_state(&st, 0.0, true);
            for _ in 0..30 {
                s.update(1.0 / 60.0);
            }
            assert!(s.approach.is_none());
            assert!(!s.movers.iter().any(|c| c.amb), "不該先冒出救護車");
            assert!(
                !s.lanes.iter().flat_map(|l| l.cars.iter()).any(|c| c.amb),
                "不該先標隊首"
            );
        }
    }

    #[test]
    fn 救護車從路線起點開向停止線_下匝道() {
        let (mut s, dists) = run_approach(Direction::NorthSouth, 8);
        // 起點在畫面外（橋面底下），之後離停止線的距離只減不增，沒有跳位
        let first = dists[0];
        assert!(first > 300.0, "起點太近 {first}");
        for w in dists.windows(2) {
            assert!(w[1] <= w[0] + 1e-9, "倒退 {} → {}", w[0], w[1]);
            assert!(w[0] - w[1] < 6.0, "一幀跳太遠 {} → {}", w[0], w[1]);
        }
        let ix = s.lane_ix(Junction::W, Arm::OffRamp, 0).unwrap();
        // 後端說到了：動畫收尾後隊首才換成救護車
        let mut st = live(1, 3, vec![]);
        st.ambulance = Some(AmbulanceView {
            direction: Direction::NorthSouth,
            prioritized: true,
            waited_s: 0,
            junction: Some(Junction::W),
            approach_s: 0,
        });
        s.on_state(&st, 9000.0, false);
        assert!(!s.lanes[ix].cars[0].amb, "動畫還沒收尾，隊首先不標救護車");
        for _ in 0..120 {
            s.update(1.0 / 60.0);
        }
        // 到了停止線但還沒放行（測試的號誌沒有放行）：停在停止線等，不消失、隊首也不重複標
        let ap = s.approach.as_ref().expect("等放行時還在停止線");
        assert!((ap.prog - 1.0).abs() < 1e-6);
        assert!(!s.lanes[ix].cars[0].amb);
        // 後端說通過了（救護車不見）：交給路口車流開過去，不是直接消失
        let mut gone = live(1, 3, vec![]);
        gone.ambulance = None;
        s.on_state(&gone, 11000.0, false);
        s.update(1.0 / 60.0);
        assert!(s.approach.is_none());
        assert!(
            s.movers.iter().any(|c| c.amb),
            "開過停止線的救護車要還在畫面上"
        );
        assert!(!s.lanes[ix].cars[0].amb);
    }

    #[test]
    fn 救護車從路線起點開向停止線_中正一路() {
        let (s, dists) = run_approach(Direction::EastWest, 8);
        let ap = s.approach.as_ref().expect("還在接近中");
        assert_eq!(ap.arm, Arm::Eb);
        assert!(dists[0] > 250.0, "起點太近 {}", dists[0]);
        // 起點在畫面左緣之外
        for w in dists.windows(2) {
            assert!(
                w[1] <= w[0] + 1e-9 && w[0] - w[1] < 6.0,
                "{} → {}",
                w[0],
                w[1]
            );
        }
        // 最後一刻在停止線前的隊首位置附近
        assert!(ap.car.s < SLOT0 + 40.0, "{}", ap.car.s);
    }

    #[test]
    fn 救護車接近時中途進來也直接擺在該在的位置() {
        // 開頁時救護車已經接近了一半：直接出現在路線中段，不是從起點重來
        let mut s = Scene::new();
        s.approach_total_s = 8.0;
        let mut st = live(1, 3, vec![]);
        st.ambulance = Some(AmbulanceView {
            direction: Direction::EastWest,
            prioritized: true,
            waited_s: 4,
            junction: Some(Junction::W),
            approach_s: 4,
        });
        s.on_state(&st, 0.0, true);
        let mid = s.approach.as_ref().unwrap().car.s;
        let from = spawn_s(Arm::Eb);
        assert!(mid < from - 50.0 && mid > SLOT0 + 20.0, "{mid}");
    }

    #[test]
    fn 救護車接近中後端說沒了_開走而不是消失() {
        let (mut s, _) = run_approach(Direction::NorthSouth, 8);
        let mut st = live(1, 3, vec![]);
        st.ambulance = None;
        s.on_state(&st, 20000.0, false);
        // 不憑空消失：快速收尾到停止線後開走，開完路口才收掉
        for _ in 0..60 * 30 {
            s.update(1.0 / 60.0);
        }
        assert!(s.approach.is_none());
        assert!(!s.movers.iter().any(|c| c.amb), "開走之後收掉");
    }

    #[test]
    fn 行人時相有行人_結束後走完消失() {
        let mut s = Scene::new();
        let mut st = live(1, 1, vec![]);
        st.intersections[0].signal = SignalState::Pedestrian { remaining: 10 };
        s.on_state(&st, 0.0, true);
        for _ in 0..120 {
            s.update(0.05);
        }
        assert!(!s.peds.is_empty());
        let st2 = live(2, 1, vec![]);
        s.on_state(&st2, 1000.0, false);
        for _ in 0..600 {
            s.update(0.05);
        }
        assert!(s.peds.is_empty());
    }

    /// 兩個旋轉矩形（車身）是否重疊（分離軸），容許 0.3 px。
    fn overlap(a: &Car, b: &Car) -> bool {
        let half = |c: &Car| {
            if c.amb {
                ((CAR_L + 3.0) / 2.0, (CAR_W + 1.5) / 2.0)
            } else {
                (CAR_L / 2.0, CAR_W / 2.0)
            }
        };
        let (ha, hb) = (half(a), half(b));
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        for (c, hw) in [(a.heading, ha), (b.heading, hb)] {
            for ang in [c, c + std::f64::consts::FRAC_PI_2] {
                let (ux, uy) = (ang.cos(), ang.sin());
                let proj = |c: &Car, h: (f64, f64)| {
                    let (cx, cy) = (c.heading.cos(), c.heading.sin());
                    (cx * ux + cy * uy).abs() * h.0 + (-cy * ux + cx * uy).abs() * h.1
                };
                let sep = (dx * ux + dy * uy).abs();
                let _ = hw;
                if sep > proj(a, ha) + proj(b, hb) - 1.0 {
                    return false;
                }
            }
        }
        true
    }

    fn assert_no_overlap(s: &Scene, ctx: &str) {
        let all: Vec<&Car> = s
            .lanes
            .iter()
            .flat_map(|l| l.cars.iter())
            .chain(s.movers.iter())
            .collect();
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                assert!(
                    !overlap(a, b),
                    "{ctx}: 車重疊 ({:.1},{:.1}) 與 ({:.1},{:.1}) {:?} / {:?} v={:.1},{:.1}",
                    a.x,
                    a.y,
                    b.x,
                    b.y,
                    match &a.mode {
                        Mode::Depart { dist, link, .. } => format!("D{dist:.1}{link}"),
                        m => format!("{:?}", std::mem::discriminant(m)),
                    },
                    match &b.mode {
                        Mode::Depart { dist, link, .. } => format!("D{dist:.1}{link}"),
                        m => format!("{:?}", std::mem::discriminant(m)),
                    },
                    a.v,
                    b.v
                );
            }
        }
    }

    fn assert_lane_spacing(s: &Scene, ctx: &str) {
        for l in &s.lanes {
            for w in l.cars.iter().collect::<Vec<_>>().windows(2) {
                assert!(
                    w[1].s - w[0].s >= HARD_PITCH - 1e-6,
                    "{ctx}: {:?}.{:?} L{} 間距 {:.2}",
                    l.j,
                    l.arm,
                    l.lane,
                    w[1].s - w[0].s
                );
            }
        }
        // 同一條軌跡上的車，軌跡距離也要保持間距
        for (i, a) in s.movers.iter().enumerate() {
            for b in &s.movers[i + 1..] {
                if let (
                    Mode::Depart {
                        path: p1,
                        dist: d1,
                        rot: r1,
                        ..
                    },
                    Mode::Depart {
                        path: p2,
                        dist: d2,
                        rot: r2,
                        ..
                    },
                ) = (&a.mode, &b.mode)
                    && Rc::ptr_eq(p1, p2)
                    && r1 == r2
                {
                    assert!(
                        (d1 - d2).abs() >= HARD_PITCH - 1.0,
                        "{ctx}: 軌跡間距 {}",
                        (d1 - d2).abs()
                    );
                }
            }
        }
    }

    #[test]
    fn 綠燈起步一台接一台_不重疊_起步間隔拉開() {
        let mut s = Scene::new();
        s.on_state(&live(1, 8, vec![]), 0.0, true);
        let mut starts: Vec<f64> = Vec::new();
        let mut seen = 0usize;
        let mut t = 0.0;
        for sec in 2..=40u32 {
            // 每 2 秒放行一台（後端最小放行間隔）
            let dep = if sec % 2 == 0 {
                vec![ArmDeparture {
                    lane: 0,
                    dest: Dest::Surface,
                }]
            } else {
                vec![]
            };
            s.on_state(&live(sec, 8, dep), f64::from(sec) * 1000.0, false);
            for _ in 0..62 {
                s.update(0.016);
                t += 0.016;
                assert_lane_spacing(&s, "起步");
                assert_no_overlap(&s, "起步");
                if s.movers.len() + usize::from(false) > seen {
                    starts.push(t);
                }
                seen = s.movers.len();
            }
        }
        assert!(starts.len() >= 10, "{}", starts.len());
        for w in starts.windows(2) {
            assert!(w[1] - w[0] > 0.3, "起步太擠：{:?}", w);
        }
    }

    #[test]
    fn 同時放行的整排車_依序起步_不重疊() {
        // 一個回報裡同一車道放行三台（背景回來、或最小放行間隔被調小）
        let mut s = Scene::new();
        s.on_state(&live(1, 10, vec![]), 0.0, true);
        let dep: Vec<ArmDeparture> = (0..3)
            .map(|_| ArmDeparture {
                lane: 1,
                dest: Dest::Surface,
            })
            .collect();
        s.on_state(&live(2, 10, dep), 1000.0, false);
        // 三台依序起步：用「速度超過 1 px/s 的第一刻」當起步時間（車號小的在前面）
        let mut first_move: HashMap<u64, f64> = HashMap::new();
        let mut t = 0.0;
        for _ in 0..1500 {
            s.update(0.016);
            t += 0.016;
            assert_lane_spacing(&s, "整排");
            assert_no_overlap(&s, "整排");
            for c in &s.movers {
                if c.v > 1.0 {
                    first_move.entry(c.id).or_insert(t);
                }
            }
        }
        let mut ids: Vec<u64> = s
            .movers
            .iter()
            .map(|c| c.id)
            .chain(first_move.keys().copied())
            .collect();
        ids.sort_unstable();
        ids.dedup();
        // 該車道隊首起的三台（車道 1 的前三台）
        let ix = s.lane_ix(Junction::W, Arm::OffRamp, 1).unwrap();
        let _ = ix;
        let mut starts: Vec<f64> = first_move.values().copied().collect();
        starts.sort_by(f64::total_cmp);
        assert!(starts.len() >= 3, "{starts:?}");
        assert!(starts[0] < 1.5, "頭車該在 1.5 秒內起步 {starts:?}");
        assert!(starts[2] < 6.0, "第三台該在 6 秒內起步 {starts:?}");
    }

    #[test]
    fn 四條右轉車道同時放行_各走各的接收車道_不重疊() {
        // 原本檢查：下匝道兩條右轉車道（L2、L1）與平面側一條右轉車道（L2）同時放行，
        // 三股在匯入段併成一列，全程車身不重疊、同一條軌跡上間距夠。
        // 現在檢查：四條右轉車道（平面側 L3、L2，下匝道 L2、L1）全部同時放行，各自開進自己的接收車道，
        // 全程車身不重疊、間距夠，而且四股車流在出口段的橫向位置真的分在四條不同的車道上。
        let mut s = Scene::new();
        s.on_state(&live(1, 8, vec![]), 0.0, true);
        let mut lanes_seen = std::collections::BTreeSet::new();
        for sec in 2..=50u32 {
            let mut st = live(sec, 8, vec![]);
            if sec % 2 == 0 {
                st.intersections[0].arms[Arm::OffRamp.index()].departed = vec![
                    ArmDeparture {
                        lane: 2,
                        dest: Dest::West,
                    },
                    ArmDeparture {
                        lane: 1,
                        dest: Dest::West,
                    },
                ];
                st.intersections[0].arms[Arm::Frontage.index()].departed = vec![
                    ArmDeparture {
                        lane: 2,
                        dest: Dest::West,
                    },
                    ArmDeparture {
                        lane: 3,
                        dest: Dest::West,
                    },
                ];
            }
            s.on_state(&st, f64::from(sec) * 1000.0, false);
            for _ in 0..62 {
                s.update(0.016);
                assert_lane_spacing(&s, "右轉");
                assert_no_overlap(&s, "右轉");
                // 方框西緣到匯入段尾端之間（x 在 215～250）：記下車所在的西行車道
                for m in &s.movers {
                    if m.x > 215.0 && m.x < 250.0 && m.v > 1.0 {
                        for k in 0..4 {
                            if (m.y - world::y_wb(k)).abs() < 1.0 {
                                lanes_seen.insert(k);
                            }
                        }
                    }
                }
            }
        }
        assert_eq!(
            lanes_seen.into_iter().collect::<Vec<_>>(),
            vec![0, 1, 2, 3],
            "四股右轉車流要分在西行四條車道上"
        );
    }

    #[test]
    fn 連接段上的車排在下游隊尾後面_不重疊() {
        let mut s = Scene::new();
        s.on_state(&live(1, 3, vec![]), 0.0, true);
        for sec in 2..=60u32 {
            // W.Eb 每秒放行東行直行的車，進連接段；E.Eb 排隊不減（塞住）
            let mut st = live(sec, 3, vec![]);
            let dep: Vec<ArmDeparture> = (0..3)
                .map(|lane| ArmDeparture {
                    lane,
                    dest: Dest::East,
                })
                .collect();
            if sec % 2 == 0 {
                st.intersections[0].arms[Arm::Eb.index()].departed = dep;
            }
            s.on_state(&st, f64::from(sec) * 1000.0, false);
            for _ in 0..62 {
                s.update(0.016);
                assert_lane_spacing(&s, "連接段");
                assert_no_overlap(&s, "連接段");
            }
        }
    }

    #[test]
    fn 掉幀時分步積分_一大步與多小步都不重疊() {
        let mut s = Scene::new();
        s.on_state(&live(1, 6, vec![]), 0.0, true);
        s.on_state(
            &live(
                2,
                6,
                vec![ArmDeparture {
                    lane: 0,
                    dest: Dest::Surface,
                }],
            ),
            1000.0,
            false,
        );
        for _ in 0..30 {
            s.update(0.05);
            assert_lane_spacing(&s, "大步");
            assert_no_overlap(&s, "大步");
        }
    }
}
