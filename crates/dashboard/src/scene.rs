//! 交流道的視覺模型：把每秒一筆的 `LiveState` 對帳成逐台車輛，每一幀用 `dt` 內插。
//!
//! - 排隊車：每條車道一個佇列，數量永遠等於後端回報的排隊數（超過可見長度的只顯示「+N」）。
//! - 駛離：上報裡的 `departed`（車道、去向）讓隊首車沿著軌跡開走；開進連接段的變成「連接段上的車」，
//!   到另一個路口時被下游的排隊接手，所以連接段上看到的車數與後端的行駛中台數一致。
//! - 救護車、行人、交織衝突閃光都由狀態推出來。
//!
//! 外觀（車色、行人位置）用簡單的亂數決定，不影響任何統計；所有數字都來自後端。

use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use signalforge_shared::api::LiveState;
use signalforge_shared::geo::{Arm, Dest, Junction, LINK_LANES, Layout, lane_count, lane_dests};
use signalforge_shared::types::{Direction, SignalState};

use crate::follow::{
    AMBULANCE, CAR, HARD_GAP, HARD_PITCH, START_TRIGGER, V_TURN, arrive_speed, react_first,
    react_next, step,
};
use crate::world::{
    self, CAR_L, CAR_W, Frame, LINK_START, PITCH, Path, SLOT0, arm_heading, arm_len, build_path,
    enters_link, lane_cap, lane_lat, slot_s, to_queue_coords, turn_of, y_eb,
};

/// 外觀用的車色數。
pub const CAR_STYLES: usize = 8;

/// 連接段上的車最久停留（秒，超過就丟掉：後端若沒有對應的到達，不讓它一直掛著）。
const TRANSIT_TTL_S: f64 = 22.0;
/// 積分單步上限（秒）。
const MAX_STEP: f64 = 1.0 / 30.0;
/// 每條車道最多記幾台待放行（背景分頁回來時不讓它無限累積）。
const MAX_PENDING: usize = 6;
/// 找前車的最遠距離（px）。
const LEAD_RANGE: f64 = 90.0;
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
    /// 後端已回報放行、畫面上還沒起步的車的去向（本路口自己的去向）。
    pub pending: VecDeque<Dest>,
}

impl Lane {
    pub fn overflow(&self) -> u32 {
        self.total.saturating_sub(self.cars.len() as u32)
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
    paths: HashMap<(u8, u8, u8, bool), Rc<Path>>,
    last_seq: Option<u32>,
    last_conflicts: u64,
    next_id: u64,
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
            paths: HashMap::new(),
            last_seq: None,
            last_conflicts: 0,
            next_id: 1,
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
            .or_insert_with(|| Rc::new(build_path(arm, lane, dest, after)))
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
        let l = &mut self.lanes[ix];
        if l.pending.len() >= MAX_PENDING {
            l.pending.pop_front();
        }
        l.pending.push_back(own_dest);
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
        while self.lanes[ix].cars.len() > target {
            self.lanes[ix].cars.pop_back();
        }
        while self.lanes[ix].cars.len() < target {
            let k = self.lanes[ix].cars.len();
            let known = if k < pending_n {
                Some(f.dest(self.lanes[ix].pending[k]))
            } else {
                head.get(k - pending_n).map(|d| f.dest(*d))
            };
            let dest = match known {
                Some(d) => d,
                None => self.random_dest(j, own_arm, lane),
            };
            let mut car = self.new_car(dest, arm);
            car.lat = lane_lat(arm, lane);
            let tail = self.lanes[ix].cars.back().map(|c| (c.s, c.v));
            car.s = if settle {
                slot_s(k)
            } else {
                // 新到的車從車道遠端開進來接隊尾
                let far = arm_len(arm) + 28.0;
                tail.map_or(far, |(t, _)| {
                    (t + HARD_PITCH + 2.0).max(far.min(slot_s(k) + 90.0))
                })
            };
            let lead_s = tail.map_or(SLOT0 - PITCH, |(t, _)| t);
            car.v = if settle {
                0.0
            } else {
                arrive_speed(car.s - lead_s - CAR_L)
            };
            // 連接段供車的來向：接手連接段上快到了的車，畫面上才連續
            if !settle
                && arm == Arm::Wb
                && let Some(t) = self.adopt_transit(j)
            {
                let (s, lat) = to_queue_coords(arm, f.pt((t.x, t.y)));
                car.s = s.max(tail.map_or(0.0, |(ts, _)| ts + HARD_PITCH));
                car.lat = lat;
                car.v = t.v;
                car.style = t.style;
                car.amb = t.amb;
            }
            self.lanes[ix].cars.push_back(car);
        }
        // 已知去向（待放行的車用放行回報的去向，之後是隊首起最多 8 台）
        let lane_ref = &mut self.lanes[ix];
        for (k, c) in lane_ref.cars.iter_mut().enumerate() {
            let d = if k < pending_n {
                Some(lane_ref.pending[k])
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

    /// 取走一台正開往路口 `j` 的連接段上的車（最接近它的那台）。
    fn adopt_transit(&mut self, j: Junction) -> Option<Car> {
        let toward = if j == Junction::E { 1.0 } else { -1.0 };
        let mut best: Option<(usize, f64)> = None;
        for (i, c) in self.movers.iter().enumerate() {
            if let Mode::Transit { dir, .. } = c.mode
                && (dir - toward).abs() < 0.1
            {
                let progress = c.x * toward;
                if best.is_none_or(|(_, p)| progress > p) {
                    best = Some((i, progress));
                }
            }
        }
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
            l.pending.clear();
            l.total = l.cars.len() as u32;
            for (k, c) in l.cars.iter_mut().enumerate() {
                c.s = slot_s(k);
                c.v = 0.0;
                c.react = 0.0;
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
        let mut releases: Vec<usize> = Vec::new();
        let after = self.after;
        for (li, l) in self.lanes.iter_mut().enumerate() {
            let f = Frame::of(l.j);
            let center = lane_lat(l.arm, l.lane);
            let pending_n = l.pending.len();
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
                    if pending_n > 0 {
                        let clear = mover.is_none_or(|(g, _)| g + CAR_L >= PITCH + START_TRIGGER);
                        let need = if mover.is_some() {
                            react_next(c.id)
                        } else {
                            react_first(c.id)
                        };
                        if clear {
                            c.react += dt;
                            release = c.react >= need;
                        } else {
                            c.react = 0.0;
                        }
                    } else {
                        c.react = 0.0;
                    }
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
                    // 匯入、交織：自己的軌跡前方一小段有側邊切進來的車，就先等（找不到空間就等）
                    let dest = f.dest(l.pending[0]);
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
                    release = !blocked;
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
                prev = Some((c.s, c.v));
                c.lat += (center - c.lat) * lat_ease;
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
        let (Some(mut car), Some(own_dest)) = (l.cars.pop_front(), l.pending.pop_front()) else {
            return;
        };
        l.total = l.total.saturating_sub(1);
        let f = Frame::of(j);
        let arm = f.arm(own_arm);
        let dest = f.dest(own_dest);
        car.dest = dest;
        car.turn = turn_of(arm, dest);
        car.react = 0.0;
        let path = self.path_for(arm, lane, dest);
        car.mode = Mode::Depart {
            dist: SLOT0 - car.s,
            rot: f.rot,
            link: enters_link(arm, dest),
            path,
        };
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
        let v_link = 400.0 / self.link_travel_s.max(2.0);
        let obs = self.link_obstacles();
        let bodies: Vec<Body> = self.movers.iter().map(Body::of).collect();
        let leads: Vec<Option<Lead>> = (0..n)
            .map(|i| find_lead(i, &self.movers, &bodies, &obs))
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
                }
                Mode::Transit { dir, age } => {
                    *age += dt;
                    let (nv, dx) = step(&CAR, c.v, v_link, lead, dt);
                    c.v = nv;
                    c.x += *dir * dx;
                }
            }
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
                let lead_v = if l.fixed {
                    obs[l.idx].v
                } else {
                    self.movers[l.idx].v
                };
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
                Mode::Transit { age, .. } if *age > TRANSIT_TTL_S => done.push(i),
                _ => {}
            }
        }
        for (i, dir) in to_transit {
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
                Some(c) => Body {
                    x: c.x,
                    y: c.y,
                    h,
                    v: c.v,
                },
                None => {
                    let (x, y) = f.pt((world::WB_STOP + SLOT0 - PITCH, lane_lat(l.arm, l.lane)));
                    Body { x, y, h, v: 0.0 }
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
}

impl Body {
    fn of(c: &Car) -> Self {
        Self {
            x: c.x,
            y: c.y,
            h: c.heading,
            v: c.v,
        }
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

/// 沿著自己的軌跡往前看的距離（px）。
const PROBES: [f64; 5] = [8.0, 18.0, 30.0, 44.0, 60.0];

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

/// 自己軌跡上的預測點，會不會壓到 `o`。
fn probe_hits(p: (f64, f64), o: &Body) -> bool {
    let (dx, dy) = (p.0 - o.x, p.1 - o.y);
    let (c, s) = (o.h.cos(), o.h.sin());
    (dx * c + dy * s).abs() < CAR_L + 8.0 && (-dx * s + dy * c).abs() < CAR_W + 8.0
}

fn find_lead(i: usize, movers: &[Car], bodies: &[Body], obs: &[Body]) -> Option<Lead> {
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
    let mut best: Option<Lead> = None;
    let mut consider =
        |o: &Body, idx: usize, fixed: bool, exact: Option<f64>, other_id: Option<u64>| {
            let gap = match exact {
                Some(g) => g,
                None => {
                    let (dx, dy) = (o.x - me.x, o.y - me.y);
                    let a = dx * hx + dy * hy;
                    let side = hx * o.h.cos() + hy * o.h.sin() < 0.7;
                    if a > LEAD_RANGE || a <= if side { -CAR_L * 0.5 } else { 0.0 } {
                        return;
                    }
                    let lat = (-dx * hy + dy * hx).abs();
                    let hit = probes.iter().any(|p| probe_hits(*p, o));
                    if side {
                        // 朝向差很大（匯入、交織時從側邊切進來）：只讓給車號較小（先到）的車，避免互相等死
                        if !(hit && other_id.is_some_and(|id| id < c.id)) {
                            return;
                        }
                    } else if lat >= CAR_W + 1.0 && !hit {
                        return;
                    }
                    a - CAR_L
                }
            };
            if best.is_none_or(|b| gap < b.gap) {
                best = Some(Lead {
                    gap,
                    v: o.v,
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
                    path: p1, dist: d1, ..
                },
                Mode::Depart {
                    path: p2, dist: d2, ..
                },
            ) if Rc::ptr_eq(p1, p2) && d2 > d1 => {
                // 彎道上弧長比直線距離長，兩者取小：轉彎時前車切內側，車身才不會互相蓋到
                let euclid = (o.x - me.x).hypot(o.y - me.y);
                Some((d2 - d1 - CAR_L).min(euclid - CAR_L))
            }
            _ => None,
        };
        consider(o, j, false, exact, Some(movers[j].id));
    }
    if matches!(c.mode, Mode::Transit { .. }) {
        for (k, o) in obs.iter().enumerate() {
            consider(o, k, true, None, None);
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
            c.x = wx;
            c.y = wy;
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
pub mod tests_support {
    pub use super::tests::live;
}

#[cfg(test)]
mod tests {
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
        assert!(t >= 0.5 - 1e-9, "第一台要有反應時間，實際 {t}");
        assert!(t < 1.5, "反應時間不該太久，實際 {t}");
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
                if sep > proj(a, ha) + proj(b, hb) - 0.3 {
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
                        path: p1, dist: d1, ..
                    },
                    Mode::Depart {
                        path: p2, dist: d2, ..
                    },
                ) = (&a.mode, &b.mode)
                    && Rc::ptr_eq(p1, p2)
                {
                    assert!(
                        (d1 - d2).abs() >= HARD_PITCH - 1e-6,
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
        let mut first_move = [f64::NAN; 3];
        let mut t = 0.0;
        for _ in 0..1500 {
            s.update(0.016);
            t += 0.016;
            assert_lane_spacing(&s, "整排");
            assert_no_overlap(&s, "整排");
            for (k, f) in first_move.iter_mut().enumerate() {
                if f.is_nan() && s.movers.len() > k {
                    *f = t;
                }
            }
        }
        assert!(first_move.iter().all(|f| !f.is_nan()), "{first_move:?}");
        assert!(first_move[1] - first_move[0] > 0.3);
        assert!(first_move[2] - first_move[1] > 0.3);
    }

    #[test]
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
        for _ in 0..400 {
            s.update(0.05);
            assert_lane_spacing(&s, "大步");
            assert_no_overlap(&s, "大步");
        }
    }
}
