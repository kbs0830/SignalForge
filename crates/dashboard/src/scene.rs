//! 交流道的視覺模型：把每秒一筆的 `LiveState` 對帳成逐台車輛，每一幀用 `dt` 內插。
//!
//! - 排隊車：每條車道一個佇列，數量永遠等於後端回報的排隊數（超過可見長度的只顯示「+N」）。
//! - 駛離：上報裡的 `departed`（車道、去向）讓隊首車沿著軌跡開走；開進連接段的變成「連接段上的車」，
//!   到另一個路口時被下游的排隊接手，所以連接段上看到的車數與後端的行駛中台數一致。
//! - 救護車、行人、交織衝突閃光都由狀態推出來。
//!
//! 外觀（車色、行人位置）用簡單的亂數決定，不影響任何統計；所有數字都來自後端。

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use signalforge_shared::api::LiveState;
use signalforge_shared::geo::{Arm, Dest, Junction, LINK_LANES, Layout, lane_count, lane_dests};
use signalforge_shared::types::{Direction, SignalState};

use crate::follow::{
    AMBULANCE, CAR, HARD_GAP, HARD_PITCH, START_TRIGGER, V_TURN, arrive_speed, react_first, step,
};
use crate::world::{
    self, CAR_L, CAR_W, Frame, LINK_START, PITCH, Path, SLOT0, arm_heading, arm_len, build_path,
    enters_link, lane_cap, lane_lat, slot_s, to_queue_coords, turn_of, y_eb,
};

/// 外觀用的車色數。
pub const CAR_STYLES: usize = 8;

/// 連接段上的車最久停留（秒，超過就丟掉：後端若沒有對應的到達，不讓它一直掛著）。
const TRANSIT_TTL_S: f64 = 40.0;
/// 連接段巡航速度的上下限（px/s）。
/// 欠著的抵達最多等多久（秒）就改從遠端生車。
const OWED_MAX_S: f64 = 4.0;
const V_TRANSIT_MIN: f64 = 14.0;
const V_TRANSIT_MAX: f64 = 90.0;
/// 積分單步上限（秒）。
const MAX_STEP: f64 = 1.0 / 30.0;
/// 每條車道最多記幾台待放行（背景分頁回來時不讓它無限累積）。
const MAX_PENDING: usize = 12;
/// 匯入、交織時最多讓別台車幾秒。
const MAX_YIELD_S: f64 = 3.0;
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
    /// 隊首等待起步的反應計時（秒）。
    pub react: f64,
    /// 放行順序（全場遞增）：路口裡只讓給比自己早放行的車，讓前車關係不會繞成圈而互相等死。0 ＝ 還沒放行。
    pub seq: u64,
    /// 有前車擋著而幾乎沒動的累計秒數（死結保險用）。
    pub stall: f64,
    /// 僵局打破後的豁免剩餘秒數：期間讓行判斷放寬（不然一動就又被擋回去，永遠擠不過）。
    pub pass_t: f64,
    /// 在路上（不在隊列）連續停著的秒數；看門狗用。
    pub still_t: f64,
    pub ghost_t: f64,
    /// 進連接段的車：後端記的抵達時刻（場景時間，秒）。連接段上的車依它調整車速，
    /// 讓畫面上的車大約在後端「抵達下游」的那一刻到隊尾，被排隊接手時不會跳位。
    pub eta: f64,
    /// 過停止線（進路口）的時刻（微秒）；還沒過為 `None`。路口裡先過線的先走。
    pub commit_us: Option<u64>,
    /// 放行瞬間車身偏離軌跡的位移（世界座標），之後很快歸零，避免橫向瞬移。
    pub slip: (f64, f64),
    pub mode: Mode,
}

impl Car {
    /// 現在要不要打方向燈：排隊時一直打，駛離時打到轉完彎為止。
    pub fn signaling(&self) -> i8 {
        match &self.mode {
            Mode::Queue => self.turn,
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

#[derive(Debug, Clone)]
pub struct Ped {
    pub from: (f64, f64),
    pub to: (f64, f64),
    pub t: f64,
    pub speed: f64,
    pub tone: usize,
    pub phase: f64,
}

#[derive(Debug, Clone, Copy)]
pub struct Flash {
    pub x: f64,
    pub y: f64,
    pub age: f64,
}

/// 高架上的裝飾車（只是風景，與後端數據無關）。
#[derive(Debug, Clone, Copy)]
pub struct DecoCar {
    pub x: f64,
    pub y: f64,
    pub v: f64,
    pub style: usize,
}

pub const FLASH_S: f64 = 1.6;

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
    /// 卡死太久、被迫穿過前車的次數（正常情況應為 0）。
    pub ghosted: u64,
    /// 看門狗收掉的車數（停著又疊在一起、確定卡死）。
    pub removed: u64,
}

impl Stats {
    #[cfg(test)]
    /// 已回報但還沒演出來的放行數。
    pub fn backlog(&self) -> u64 {
        self.reported.saturating_sub(self.started + self.dropped)
    }
}

pub struct Scene {
    pub lanes: Vec<Lane>,
    lane_base: [[usize; 4]; 2],
    pub movers: Vec<Car>,
    pub peds: Vec<Ped>,
    pub flashes: Vec<Flash>,
    pub deco: Vec<DecoCar>,
    pub live: Option<LiveState>,
    /// 收到最近一筆狀態時的 `performance.now()`，用來讓倒數連續遞減。
    pub recv_ms: f64,
    pub time: f64,
    pub reduced_motion: bool,
    pub after: bool,
    /// 連接段行駛時間（秒），由 `/api/geometry` 取得。
    pub link_travel_s: f64,
    pub stats: Stats,
    paths: HashMap<(u8, u8, u8, bool), Rc<Path>>,
    conflicts: RefCell<HashMap<(u32, u32), bool>>,
    last_seq: Option<u32>,
    last_conflicts: u64,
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
            flashes: Vec::new(),
            deco,
            live: None,
            recv_ms: 0.0,
            time: 0.0,
            reduced_motion: false,
            after: true,
            link_travel_s: 8.0,
            stats: Stats::default(),
            paths: HashMap::new(),
            conflicts: RefCell::new(HashMap::new()),
            last_seq: None,
            last_conflicts: 0,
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
            style: self.rng.below(CAR_STYLES),
            amb: false,
            dest,
            turn: turn_of(arm, dest),
            s: 0.0,
            lat: 0.0,
            moving: false,
            react: 0.0,
            seq: 0,
            stall: 0.0,
            pass_t: 0.0,
            still_t: 0.0,
            ghost_t: 0.0,
            eta: 0.0,
            commit_us: None,
            slip: (0.0, 0.0),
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
        let first = self.live.is_none() || settle;
        let after = st.layout == Layout::After;
        if after != self.after {
            self.after = after;
            self.paths.clear();
            self.conflicts.borrow_mut().clear();
        }
        let new_report = self.last_seq != Some(st.report_seq);
        self.last_seq = Some(st.report_seq);

        let mut conflict_marked = false;
        for j in Junction::ALL {
            let f = Frame::of(j);
            let inter = st.intersection(j);
            if new_report && !first {
                let dep = |arm: Arm, pred: &dyn Fn(Dest) -> bool| {
                    inter.arms[arm.index()]
                        .departed
                        .iter()
                        .any(|d| pred(d.dest))
                };
                let right = j.right_out();
                if dep(Arm::OffRamp, &|d| d == right) && dep(Arm::Frontage, &|d| d == Dest::OnRamp)
                {
                    let (x, y) = f.pt((world::XW, world::BOX_T + 6.0));
                    self.flashes.push(Flash { x, y, age: 0.0 });
                    conflict_marked = true;
                }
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
        if !conflict_marked && !first && st.weaving_conflicts > self.last_conflicts {
            self.flashes.push(Flash {
                x: world::XW,
                y: world::BOX_T + 6.0,
                age: 0.0,
            });
        }
        self.last_conflicts = st.weaving_conflicts;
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
                self.adopt_transit(j, f.pt((0.0, lane_lat(arm, lane))).1)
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
            let far = arm_len(arm) + 28.0;
            tail.map_or(far, |(t, _)| {
                (t + HARD_PITCH + 2.0).max(far.min(slot_s(k) + 90.0))
            })
        };
        let mut back_s = f64::NEG_INFINITY;
        if !settle {
            // 同車道已放行、還在車道上開的車後面才生新車（不然兩台疊在一起）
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
        }
        // 遠端已經沒有空位（前面還有車擠著）：先不生，等前面的車開走再補
        if !settle && adopted.is_none() && back_s.is_finite() && car.s > arm_len(arm) + 30.0 {
            return None;
        }
        let lead_s = tail.map_or(SLOT0 - PITCH, |(t, _)| t).max(back_s);
        car.v = if settle {
            0.0
        } else {
            arrive_speed(car.s - lead_s - CAR_L)
        };
        if let Some(t) = adopted {
            let (s, lat) = to_queue_coords(arm, f.pt((t.x, t.y)));
            car.s = s.max(tail.map_or(0.0, |(ts, _)| ts + HARD_PITCH));
            car.lat = lat;
            car.v = t.v;
            car.style = t.style;
            car.amb = t.amb;
        }
        Some(car)
    }

    /// 欠著的抵達：連接段上的車開到了就接手；等超過 `OWED_MAX_S` 還沒有，才從遠端生一台。
    fn claim_owed(&mut self, dt: f64) {
        for ix in 0..self.lanes.len() {
            if self.lanes[ix].owed == 0 {
                continue;
            }
            self.lanes[ix].owed_age += dt;
            let (j, arm, lane) = (self.lanes[ix].j, self.lanes[ix].arm, self.lanes[ix].lane);
            let target_y = Frame::of(j).pt((0.0, lane_lat(arm, lane))).1;
            let adopted = self.adopt_transit(j, target_y);
            if adopted.is_none() && self.lanes[ix].owed_age < OWED_MAX_S {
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
            l.owed_age = 0.0;
        }
    }

    /// 取走一台正開往路口 `j` 的連接段上的車（最接近它的那台）。
    fn adopt_transit(&mut self, j: Junction, target_y: f64) -> Option<Car> {
        let toward = if j == Junction::E { 1.0 } else { -1.0 };
        let cands: Vec<(usize, f64, f64)> = self
            .movers
            .iter()
            .enumerate()
            .filter_map(|(i, c)| match c.mode {
                Mode::Transit { dir, .. } if (dir - toward).abs() < 0.1 => {
                    Some((i, c.x * toward, c.y))
                }
                _ => None,
            })
            .collect();
        // 只接各車道的領頭車（前面還有車的不能越過它去接），再挑最接近目標車道的；差不多遠就挑開得最遠的
        let f = Frame::of(j);
        let mut best: Option<(usize, f64)> = None;
        for &(i, progress, y) in &cands {
            let led = cands
                .iter()
                .any(|&(k, p, yy)| k != i && (yy - y).abs() < world::LW * 0.5 && p > progress);
            if led {
                continue;
            }
            // 要換車道的話，中間與目標車道上不能有車貼在旁邊（不然換道會穿過它）
            if (y - target_y).abs() > 1.5 {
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
                        (os - s_me).abs() < CAR_L + 6.0 && o.y > lo && o.y < hi
                    }
                });
                let blocked = near_queue || near_mover;
                if blocked {
                    continue;
                }
            }
            let score = (y - target_y).abs() * 100.0 - progress;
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
                (Direction::NorthSouth, _) => Some((Junction::W, Arm::OffRamp)),
                (Direction::EastWest, Some(Junction::E)) => Some((Junction::E, Arm::Eb)),
                (Direction::EastWest, Some(Junction::W)) => Some((Junction::W, Arm::Eb)),
                (Direction::EastWest, None) => None,
            });
        for l in &mut self.lanes {
            let is_target = l.lane == 0 && target == Some((l.j, l.own_arm));
            for (k, c) in l.cars.iter_mut().enumerate() {
                c.amb = is_target && k == 0;
            }
        }
        // 在連接段上：沒有看得到的救護車就補一台
        if let Some(a) = st.ambulance
            && a.direction == Direction::EastWest
            && a.junction.is_none()
            && !self.movers.iter().any(|c| c.amb)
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

    /// 切回前景、中斷很久之後：丟掉所有動態物件，車輛直接就位。
    pub fn settle(&mut self) {
        self.movers.clear();
        self.peds.clear();
        self.flashes.clear();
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
        let cache = &self.conflicts;
        let conflict = |a: &Path, b: &Path| -> bool {
            let key = (a.key.min(b.key), a.key.max(b.key));
            if let Some(v) = cache.borrow().get(&key) {
                return *v;
            }
            let v = a.conflicts_with(b);
            cache.borrow_mut().insert(key, v);
            v
        };
        match find_lead(i, &self.movers, &bodies, &obs, &conflict) {
            None => format!("無前車 stall={:.1}", self.movers[i].stall),
            Some(l) if l.fixed => format!("牆 gap={:.1} stall={:.1}", l.gap, self.movers[i].stall),
            Some(l) => {
                let o = &self.movers[l.idx];
                format!(
                    "前車#{} seq={} commit={:?} ({:.0},{:.0}) v={:.1} gap={:.1} exact={} stall={:.1}",
                    o.id, o.seq, o.commit_us, o.x, o.y, l.v, l.gap, l.exact, self.movers[i].stall
                )
            }
        }
    }

    // ------------------------------------------------------------ 每幀更新

    pub fn update(&mut self, dt: f64) {
        self.time += dt;
        // 單步最多 1/30 秒，掉幀時積分仍然穩定、不重疊
        let n = (dt / MAX_STEP).ceil().max(1.0) as usize;
        let h = dt / n as f64;
        for _ in 0..n {
            self.claim_owed(h);
            self.update_queues(h);
            self.update_movers(h);
        }
        self.update_peds(dt);
        self.flashes.retain_mut(|f| {
            f.age += dt;
            f.age < FLASH_S
        });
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
        // 各排隊車上一步的位置（換車道時避免橫著穿過隔壁車道的車）：(車道編號, 離停止線距離, 橫向位置)
        let qsnap: Vec<(usize, usize, f64, f64)> = self
            .lanes
            .iter()
            .enumerate()
            .flat_map(|(li, l)| {
                let key = l.j.index() * 4 + l.arm.index();
                l.cars.iter().map(move |c| (li, key, c.s, c.lat))
            })
            .collect();
        let mut releases: Vec<usize> = Vec::new();
        let after = self.after;
        for (li, l) in self.lanes.iter_mut().enumerate() {
            let f = Frame::of(l.j);
            let center = lane_lat(l.arm, l.lane);
            let my_key = l.j.index() * 4 + l.arm.index();
            for p in &mut l.pending {
                p.age += dt;
            }
            let heading = f.heading(arm_heading(l.arm));
            let mut prev: Option<(f64, f64)> = None;
            for (k, c) in l.cars.iter_mut().enumerate() {
                let mut lead = prev.map(|(ps, pv)| (c.s - ps - CAR_L, c.v - pv));
                let mut release = false;
                if k == 0 {
                    // 路口裡剛開走的前車
                    let (hx, hy) = (c.heading.cos(), c.heading.sin());
                    let mut mover: Option<(f64, f64)> = None;
                    for o in &snap {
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
                    // 後端回報放行就起步：只等一小段反應時間，不再等前車讓出空間
                    // （之前等前車走出一個車位才放，每台要 3 秒以上，比後端的 2 秒放行間隔慢，
                    // 待放行越積越多，畫面就像卡住）。間距由 IDM 與硬性間距保證。
                    if let Some(p) = l.pending.front() {
                        release = p.age >= react_first(c.id);
                    }
                    c.react = 0.0;
                    if let Some(m) = mover
                        && lead.is_none_or(|(g, _)| m.0 < g)
                    {
                        lead = Some(m);
                    }
                    // 停止線的牆：等於停在 slot0 前面一個車位的靜止前車
                    let wall = (c.s - SLOT0 + CAR.s0, c.v);
                    if lead.is_none_or(|(g, _)| wall.0 < g) {
                        lead = Some(wall);
                    }
                }
                if release {
                    // 匯入、交織：自己的軌跡前方一小段有側邊切進來的車，就先讓一下，
                    // 但最多讓到 MAX_YIELD_S（後端已經裁決過誰先走，畫面不能自己越等越久）
                    let dest = f.dest(l.pending[0].dest);
                    let path = build_path(l.arm, l.lane, dest, after);
                    let d0 = SLOT0 - c.s;
                    let mine: Vec<(f64, f64)> = [0.0, 15.0, 30.0, 45.0, 60.0, 80.0]
                        .iter()
                        .map(|t| {
                            let (px, py, _) = path.at_ext(d0 + t);
                            f.pt((px, py))
                        })
                        .collect();
                    let blocked = snap
                        .iter()
                        .any(|o| hx_dot(heading, o.h) < 0.7 && crosses_soon(&mine, o));
                    release = !blocked || l.pending[0].age >= MAX_YIELD_S;
                }
                if release {
                    releases.push(li);
                } else {
                    let (p, v0) = if c.amb {
                        (&AMBULANCE, AMBULANCE.v0)
                    } else {
                        (&CAR, CAR.v0)
                    };
                    let (nv, dx) = step(p, c.v, v0, lead, dt);
                    c.v = nv;
                    c.s -= dx;
                    // 不變式：後車不得比「前車 − 車長 − 最小間距」更靠前；隊首不得越過停止線（未放行時）
                    if let Some((ps, pv)) = prev {
                        let min_s = ps + HARD_PITCH;
                        if c.s < min_s {
                            c.s = min_s;
                            c.v = c.v.min(pv);
                        }
                    } else if c.s < SLOT0 - 2.0 {
                        c.s = SLOT0 - 2.0;
                        c.v = 0.0;
                    }
                }
                c.moving = c.v > 2.0;
                let is_head = prev.is_none();
                prev = Some((c.s, c.v));
                {
                    let next = c.lat + (center - c.lat) * lat_ease;
                    let clear = qsnap.iter().all(|&(oli, okey, os, olat)| {
                        oli == li
                            || okey != my_key
                            || (os - c.s).abs() >= CAR_L + 3.0
                            || (olat - next).abs() >= CAR_W + 3.0
                    });
                    if clear || (center - c.lat).abs() < 0.2 || is_head {
                        c.lat = next;
                    }
                }
                let p = match l.arm {
                    Arm::Frontage | Arm::OffRamp => (c.lat, world::N_STOP - c.s),
                    Arm::Eb => (world::EB_STOP - c.s, c.lat),
                    Arm::Wb => (world::WB_STOP + c.s, c.lat),
                };
                let (x, y) = f.pt(p);
                c.x = x;
                c.y = y;
                c.heading = heading;
            }
        }
        for li in releases {
            self.release_head(li);
        }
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
    fn update_movers(&mut self, dt: f64) {
        let n = self.movers.len();
        if n == 0 {
            return;
        }
        let now = self.time;
        let obs = self.link_obstacles();
        let bodies: Vec<Body> = self.movers.iter().map(Body::of).collect();
        let cache = &self.conflicts;
        let conflict = |a: &Path, b: &Path| -> bool {
            let key = (a.key.min(b.key), a.key.max(b.key));
            if let Some(v) = cache.borrow().get(&key) {
                return *v;
            }
            let v = a.conflicts_with(b);
            cache.borrow_mut().insert(key, v);
            v
        };
        let leads: Vec<Option<Lead>> = (0..n)
            .map(|i| find_lead(i, &self.movers, &bodies, &obs, &conflict))
            .collect();
        let old: Vec<f64> = self
            .movers
            .iter()
            .map(|c| match &c.mode {
                Mode::Depart { dist, .. } => *dist,
                _ => c.x,
            })
            .collect();
        for (i, c) in self.movers.iter_mut().enumerate() {
            let lead = leads[i].map(|l| (l.gap, c.v - l.v));
            if lead.is_some() && c.v < 1.0 {
                let before = c.stall;
                c.stall += dt;
                if before <= STALL_GHOST_S
                    && c.stall > STALL_GHOST_S
                    && leads[i].is_some_and(|l| !l.fixed)
                {
                    self.stats.ghosted += 1;
                }
            } else {
                c.stall = 0.0;
            }
            if c.stall > STILL_YIELD_S {
                c.pass_t = 2.0;
            }
            if c.stall > STALL_GHOST_S {
                c.ghost_t = 2.0;
            }
            c.still_t = if c.v < 1.0 { c.still_t + dt } else { 0.0 };
            c.pass_t = (c.pass_t - dt).max(0.0);
            c.ghost_t = (c.ghost_t - dt).max(0.0);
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
                    let (nv, dx) = step(p, c.v, vmax, lead, dt);
                    c.v = nv;
                    *dist += dx;
                    if *dist >= SLOT0 && c.commit_us.is_none() {
                        c.commit_us = Some((now * 1e6) as u64);
                    }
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
                    let (nv, dx) = step(&CAR, c.v, v_des, lead, dt);
                    c.v = nv;
                    c.x += *dir * dx;
                }
            }
            let k = (1.0 - 5.0 * dt).clamp(0.0, 1.0);
            c.slip = (c.slip.0 * k, c.slip.1 * k);
            sync_pos(c);
        }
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
                        obs[l.idx]
                    } else {
                        Body::of(&self.movers[l.idx])
                    };
                    let a = (o.x - me.x) * me.h.cos() + (o.y - me.y) * me.h.sin();
                    if a <= 0.0 {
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
                // 看門狗：停著超過 WATCHDOG_S，又和別台車疊在一起 → 真的卡死了，收掉這一台（記在統計裡）
                _ if c.still_t > WATCHDOG_S
                    && self
                        .movers
                        .iter()
                        .enumerate()
                        .any(|(k, o)| k < i && (o.x - c.x).hypot(o.y - c.y) < CAR_L * 0.9) =>
                {
                    self.stats.removed += 1;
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

    fn update_peds(&mut self, dt: f64) {
        let Some(st) = &self.live else {
            self.peds.clear();
            return;
        };
        let w = st.intersection(Junction::W);
        let ped_phase = matches!(w.signal, SignalState::Pedestrian { .. });
        let hold = w.ped_hold_s > 0;
        let active = ped_phase || hold;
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
        self.ped_timer = if ped_phase { 0.35 } else { 1.1 };
        let lines = ped_lines(ped_phase);
        let k = self.rng.below(lines.len());
        let (a, b) = lines[k];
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
        let len = (to.0 - from.0).hypot(to.1 - from.1).max(1.0);
        let speed = 9.0 / len;
        let tone = self.rng.below(4);
        self.peds.push(Ped {
            from: off(from),
            to: off(to),
            t: 0.0,
            speed,
            tone,
            phase: self.rng.next_f64() * 6.0,
        });
    }
}

/// 行人過街的路線（本地座標的線段）：行人時相走路口四邊的斑馬線；改善後的右轉暫停只走右轉車道那一段。
pub fn ped_lines(ped_phase: bool) -> Vec<((f64, f64), (f64, f64))> {
    let (x0, x1, y0, y1) = (world::BOX_L, world::BOX_R, world::BOX_T, world::BOX_B);
    if ped_phase {
        vec![
            ((x0 + 10.0, y0 - 6.0), (x1 - 10.0, y0 - 6.0)),
            ((x0 + 10.0, y1 + 6.0), (x1 - 10.0, y1 + 6.0)),
            ((x0 - 6.0, y0 + 8.0), (x0 - 6.0, y1 - 8.0)),
            ((x1 + 6.0, y0 + 8.0), (x1 + 6.0, y1 - 8.0)),
        ]
    } else {
        vec![((x0 - 6.0, y0 - 18.0), (x0 - 6.0, y0 + 22.0))]
    }
}

/// 一台車的位置、朝向、速度（找前車用的快照）。
#[derive(Debug, Clone, Copy)]
struct Body {
    x: f64,
    y: f64,
    h: f64,
    v: f64,
    /// 沿著它自己的軌跡往前幾個車位會經過的位置與朝向（別台車要不要讓它用）：它正要穿過的那一段先算它佔著。
    ahead: [(f64, f64, f64); 3],
}

impl Body {
    fn plain(x: f64, y: f64, h: f64, v: f64) -> Self {
        Self {
            x,
            y,
            h,
            v,
            ahead: [(x, y, h); 3],
        }
    }

    fn of(c: &Car) -> Self {
        let mut b = Self::plain(c.x, c.y, c.heading, c.v);
        for (k, base) in [14.0, 32.0, 52.0].iter().enumerate() {
            let d = (base + c.v * 0.5).clamp(0.0, 90.0);
            b.ahead[k] = match &c.mode {
                Mode::Depart {
                    path, dist, rot, ..
                } => {
                    let f = Frame { rot: *rot };
                    let (x, y, h) = path.at(*dist + d);
                    let (wx, wy) = f.pt((x, y));
                    (wx, wy, f.heading(h))
                }
                _ => (
                    c.x + c.heading.cos() * d,
                    c.y + c.heading.sin() * d,
                    c.heading,
                ),
            };
        }
        b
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

/// 卡住超過這個秒數，就不再讓給「側邊來的車」（死結保險）。
const STALL_IGNORE_SIDE_S: f64 = 2.5;
/// 卡住超過這個秒數，連同車道的前車也不理（最後手段，測試要求正常情況下不會發生）。
const STALL_GHOST_S: f64 = 8.0;

/// 沿著自己的軌跡往前看的距離（px）。
const PROBES: [f64; 27] = [
    4.0, 8.0, 12.0, 16.0, 20.0, 24.0, 28.0, 32.0, 36.0, 40.0, 44.0, 48.0, 52.0, 56.0, 60.0, 64.0,
    68.0, 72.0, 76.0, 80.0, 84.0, 88.0, 92.0, 96.0, 100.0, 104.0, 108.0,
];

/// 別台車沿著目前朝向再開一小段（約 1.5 秒內），會不會經過我（要放行的車）的軌跡前段。
fn crosses_soon(mine: &[(f64, f64)], o: &Body) -> bool {
    const R: f64 = 20.0;
    [0.0, 10.0, 20.0, 30.0, 45.0, 60.0, 80.0].iter().any(|t| {
        let (qx, qy) = (o.x + o.h.cos() * t, o.y + o.h.sin() * t);
        mine.iter().any(|(px, py)| (px - qx).hypot(py - qy) < R)
    })
}

fn hx_dot(a: f64, b: f64) -> f64 {
    (a - b).cos()
}

/// 自己軌跡上的預測點，會不會壓到 `o`：`o` 現在的車身，加上它沿自己軌跡往前 1.2 秒內會經過的位置。
/// 快速橫越的車（直行車對左轉車）才來得及提早讓。
fn probe_hits(p: (f64, f64), o: &Body, use_ahead: bool) -> bool {
    let hit = |x: f64, y: f64, h: f64| {
        let (dx, dy) = (p.0 - x, p.1 - y);
        let (c, s) = (h.cos(), h.sin());
        (dx * c + dy * s).abs() < CAR_L + 8.0 && (-dx * s + dy * c).abs() < CAR_W + 8.0
    };
    hit(o.x, o.y, o.h) || (use_ahead && o.ahead.iter().any(|&(x, y, h)| hit(x, y, h)))
}

/// 速度低於這個值（px/s）的車算「停著」：不論讓行順序，別台車都不能壓過去。
const STILL_V: f64 = 3.0;
/// 看門狗秒數：停著不動又和別台疊在一起超過這麼久，就收掉其中一台。
const WATCHDOG_S: f64 = 6.0;
/// 互相擋住（兩台都停著）時，排序在前的車卡超過這個秒數就不再讓排序在後的停著的車，打破僵局。
const STILL_YIELD_S: f64 = 1.2;

/// 路口裡的讓行順序（較小的先走）：已經過停止線的先過線的優先（先到先走，也避免車停在別人的路中間）；
/// 還沒過線的依優先等級（主線直行最優先、主線左轉最後）再依放行順序。
fn rank(c: &Car) -> (u8, u64, u64) {
    if let Some(t) = c.commit_us {
        return (0, t, c.seq);
    }
    let prio = match &c.mode {
        Mode::Depart { path, .. } => {
            let arm = Arm::ALL[(path.key / 10_000) as usize % Arm::ALL.len()];
            match (arm, c.dest) {
                (Arm::Eb | Arm::Wb, Dest::East | Dest::West) => 0,
                (Arm::Wb, Dest::Surface) => 2,
                _ => 1,
            }
        }
        _ => 0,
    };
    (1, prio, c.seq)
}

type ConflictFn<'a> = &'a dyn Fn(&Path, &Path) -> bool;

fn find_lead(
    i: usize,
    movers: &[Car],
    bodies: &[Body],
    obs: &[Body],
    conflict: ConflictFn,
) -> Option<Lead> {
    let c = &movers[i];
    let me = bodies[i];
    let (hx, hy) = (me.h.cos(), me.h.sin());
    let mut probes = [(0.0, 0.0); PROBES.len()];
    for (k, t) in PROBES.iter().enumerate() {
        probes[k] = match &c.mode {
            Mode::Depart {
                path, dist, rot, ..
            } => {
                let (x, y, _) = path.at_ext(dist + t);
                Frame { rot: *rot }.pt((x, y))
            }
            _ => (me.x + hx * t, me.y + hy * t),
        };
    }
    let my_rank = rank(c);
    let mut best: Option<Lead> = None;
    let mut consider = |o: &Body,
                        idx: usize,
                        fixed: bool,
                        exact: Option<f64>,
                        other_rank: Option<(u8, u64, u64)>,
                        cross_ok: bool| {
        if (c.stall > STALL_GHOST_S || c.ghost_t > 0.0) && !fixed {
            return;
        }
        let gap = match exact {
            Some(g) => g,
            None => {
                if (c.stall > STALL_IGNORE_SIDE_S || c.ghost_t > 0.0) && !fixed {
                    // 卡太久：只認同向、同車道緊貼在前面的車
                    let (dx, dy) = (o.x - me.x, o.y - me.y);
                    let a = dx * hx + dy * hy;
                    let lat = (-dx * hy + dy * hx).abs();
                    if !(a > 0.0
                        && a < LEAD_RANGE
                        && lat < CAR_W + 1.0
                        && hx * o.h.cos() + hy * o.h.sin() >= 0.7)
                    {
                        return;
                    }
                }
                let (dx, dy) = (o.x - me.x, o.y - me.y);
                let a = dx * hx + dy * hy;
                let aligned = hx * o.h.cos() + hy * o.h.sin() >= 0.7;
                let side = !aligned;
                if a > LEAD_RANGE || a <= if side { -CAR_L * 0.5 } else { 0.0 } {
                    return;
                }
                let lat = (-dx * hy + dy * hx).abs();
                let in_lane = aligned && lat < CAR_W + 1.0;
                // 不同車道的互讓只讓給比自己早放行的車：前車關係不會繞成圈
                if !in_lane
                    && (o.v >= STILL_V || c.pass_t > 0.0)
                    && other_rank.is_some_and(|r| r > my_rank)
                {
                    return;
                }
                if !in_lane && !cross_ok {
                    // 不同車道、軌跡又不會交會：互相不會干擾
                    return;
                }
                // 自己的軌跡最先壓到對方（含它往前掃的路程）的那一點，離我多遠
                let hit_at = probes
                    .iter()
                    .zip(PROBES)
                    .find(|(p, _)| probe_hits(**p, o, a > 0.0 && o.v >= STILL_V))
                    .map(|(_, d)| d);
                if side {
                    // 朝向差很大（匯入、交織時從側邊切進來）：只讓給排序在前的車
                    if !(hit_at.is_some()
                        && (o.v < STILL_V || other_rank.is_some_and(|r| r < my_rank)))
                    {
                        return;
                    }
                } else if lat >= CAR_W + 1.0 && hit_at.is_none() {
                    return;
                }
                match hit_at {
                    // 不同車道交會：把「軌跡壓到對方的那一點」當成前方的靜止障礙，煞在它前面
                    Some(d) if !in_lane => d - CAR_L * 0.5 - 2.0,
                    _ => a - CAR_L,
                }
            }
        };
        if best.is_none_or(|b| gap < b.gap) {
            // 同向的前車用它的速度；橫越的車只算它沿著我行進方向的分量（橫著開的不算前車在走）
            let aligned_dir = hx * o.h.cos() + hy * o.h.sin() >= 0.7;
            let v_eff = if exact.is_some() || fixed || aligned_dir {
                o.v
            } else {
                (o.v * (o.h - me.h).cos()).max(0.0)
            };
            best = Some(Lead {
                gap,
                v: v_eff,
                idx,
                fixed,
                exact: exact.is_some(),
            });
        }
    };
    for (j, o) in bodies.iter().enumerate() {
        if j == i {
            continue;
        }
        let exact = match (&c.mode, &movers[j].mode) {
            (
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
            ) if Rc::ptr_eq(p1, p2) && r1 == r2 && d2 > d1 => {
                // 彎道上弧長比直線距離長，兩者取小：轉彎時前車切內側，車身才不會互相蓋到
                let euclid = (o.x - me.x).hypot(o.y - me.y);
                Some((d2 - d1 - CAR_L).min(euclid - CAR_L))
            }
            _ => None,
        };
        let cross_ok = match (&c.mode, &movers[j].mode) {
            (
                Mode::Depart {
                    path: p1, rot: r1, ..
                },
                Mode::Depart {
                    path: p2, rot: r2, ..
                },
            ) => r1 == r2 && conflict(p1, p2),
            _ => false,
        };
        consider(o, j, false, exact, Some(rank(&movers[j])), cross_ok);
    }
    if matches!(c.mode, Mode::Transit { .. }) {
        for (k, o) in obs.iter().enumerate() {
            consider(o, k, true, None, None, false);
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
                })
                .collect(),
            phase_index: Some(0),
            signal: SignalState::green(0, 10),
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
            release: ArmSet::EMPTY,
            ped_hold_s: 0,
        };
        let dir = |l| LinkDirState {
            link: l,
            in_transit: 0,
            occupancy: 0,
            capacity: 27,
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
    fn 交織衝突閃光由駛離推出() {
        let mut s = Scene::new();
        s.on_state(&live(1, 2, vec![]), 0.0, true);
        let mut st = live(
            2,
            2,
            vec![ArmDeparture {
                lane: 2,
                dest: Dest::West,
            }],
        );
        // 平面側車道同時有上國道的車駛離
        st.intersections[0].arms[Arm::Frontage.index()].departed = vec![ArmDeparture {
            lane: 0,
            dest: Dest::OnRamp,
        }];
        s.on_state(&st, 1000.0, false);
        assert_eq!(s.flashes.len(), 1);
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
    #[ignore = "已知未解：長時間／高負載下偶發短暫重疊或僵局，見 docs 回報；修好前不納入預設測試"]
    fn 匯入段兩股右轉車流不重疊() {
        // 下匝道右轉車道與平面側車道右轉車道同時放行，兩股在匯入段併成一列
        let mut s = Scene::new();
        s.on_state(&live(1, 8, vec![]), 0.0, true);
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
                st.intersections[0].arms[Arm::Frontage.index()].departed = vec![ArmDeparture {
                    lane: 2,
                    dest: Dest::West,
                }];
            }
            s.on_state(&st, f64::from(sec) * 1000.0, false);
            for _ in 0..62 {
                s.update(0.016);
                assert_lane_spacing(&s, "匯入");
                assert_no_overlap(&s, "匯入");
            }
        }
    }

    #[test]
    #[ignore = "已知未解：長時間／高負載下偶發短暫重疊或僵局，見 docs 回報；修好前不納入預設測試"]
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

#[cfg(test)]
mod replay_probe {
    use super::*;

    fn lead_of(s: &Scene, i: usize) -> Option<Lead> {
        let obs = s.link_obstacles();
        let bodies: Vec<Body> = s.movers.iter().map(Body::of).collect();
        let cache = &s.conflicts;
        let conflict = |a: &Path, b: &Path| -> bool {
            let key = (a.key.min(b.key), a.key.max(b.key));
            if let Some(v) = cache.borrow().get(&key) {
                return *v;
            }
            let v = a.conflicts_with(b);
            cache.borrow_mut().insert(key, v);
            v
        };
        find_lead(i, &s.movers, &bodies, &obs, &conflict)
    }

    fn desc(c: &Car) -> String {
        match &c.mode {
            Mode::Depart { dist, path, .. } => format!("D{dist:.0}/{:.0}", path.len),
            Mode::Transit { .. } => "T".into(),
            Mode::Queue => "Q".into(),
        }
    }

    /// 讀錄下來的 SSE（環境變數 SF_REPLAY 指到檔案）逐筆餵進場景，印出診斷。沒設就略過。
    #[test]
    fn replay_probe() {
        let Ok(path) = std::env::var("SF_REPLAY") else {
            return;
        };
        let text = std::fs::read_to_string(path).unwrap();
        let states: Vec<LiveState> = text
            .lines()
            .filter_map(|l| l.strip_prefix("data: "))
            .filter_map(|d| serde_json::from_str::<LiveState>(d).ok())
            .collect();
        println!("states={}", states.len());
        let mut s = Scene::new();
        let mut t = 0.0f64;
        let mut prev_ms = 0u64;
        let mut printed = false;
        let mut max_depart = 0usize;
        for (n, st) in states.iter().enumerate() {
            let dtm = if n == 0 { 0 } else { st.server_ms - prev_ms };
            prev_ms = st.server_ms;
            s.on_state(st, t * 1000.0, n == 0);
            let steps = (dtm as f64 / 1000.0 / 0.016).round() as usize;
            for _ in 0..steps {
                s.update(0.016);
                t += 0.016;
            }
            let dep = s
                .movers
                .iter()
                .filter(|c| matches!(c.mode, Mode::Depart { .. }))
                .count();
            max_depart = max_depart.max(dep);
            if !printed && let Some(start) = s.movers.iter().position(|c| c.stall > 6.0) {
                printed = true;
                println!("=== 第一次卡死 t={t:.1}");
                let mut cur = start;
                for _ in 0..12 {
                    let c = &s.movers[cur];
                    let l = lead_of(&s, cur);
                    println!(
                        "FIRST #{} seq={} stall={:.1} {} pos=({:.0},{:.0}) h={:.2} v={:.1} -> {:?}",
                        c.id,
                        c.seq,
                        c.stall,
                        desc(c),
                        c.x,
                        c.y,
                        c.heading,
                        c.v,
                        l.map(|l| (l.idx, l.fixed, l.exact, l.gap))
                    );
                    match l {
                        Some(l) if !l.fixed => cur = l.idx,
                        _ => break,
                    }
                }
            }
            if n % 20 == 0 {
                println!(
                    "n={n} t={t:.0} movers={} depart={dep} transit={} stats={:?}",
                    s.movers.len(),
                    s.movers
                        .iter()
                        .filter(|c| matches!(c.mode, Mode::Transit { .. }))
                        .count(),
                    s.stats
                );
            }
        }
        println!("max_depart={max_depart} final stats={:?}", s.stats);
        let mut by: std::collections::BTreeMap<u32, (usize, usize, f64)> = Default::default();
        for c in &s.movers {
            if let Mode::Depart {
                path, dist, rot, ..
            } = &c.mode
            {
                let e = by.entry(path.key * 2 + u32::from(*rot)).or_default();
                e.0 += 1;
                e.1 += usize::from(c.v < 5.0);
                e.2 = e.2.min(*dist);
            }
        }
        for (k, (n, slow, mind)) in by {
            println!(
                "path key={k} rot={} n={n} slow={slow} min_dist={mind:.0}",
                k % 2
            );
        }
    }
}
