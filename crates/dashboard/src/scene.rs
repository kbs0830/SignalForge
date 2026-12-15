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

use crate::world::{
    self, CAR_L, Frame, LINK_START, Path, arm_heading, arm_len, build_path, enters_link, lane_cap,
    lane_lat, slot_s, to_queue_coords, turn_of, y_eb,
};

/// 外觀用的車色數。
pub const CAR_STYLES: usize = 8;

const V_MAX: f64 = 95.0;
const V_TURN: f64 = 60.0;
const ACC: f64 = 70.0;
const V_AMB: f64 = 140.0;
const ACC_AMB: f64 = 130.0;
const V_QUEUE_MAX: f64 = 120.0;
/// 排隊車前後最小中心距。
const MIN_GAP: f64 = CAR_L + 3.0;
/// 連接段上的車最久停留（秒，超過就丟掉：後端若沒有對應的到達，不讓它一直掛著）。
const TRANSIT_TTL_S: f64 = 22.0;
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
        delay: f64,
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
    /// 後端回報的排隊總數。
    pub total: u32,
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
                        self.depart(j, a.arm, usize::from(d.lane), d.dest);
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

    fn depart(&mut self, j: Junction, own_arm: Arm, lane: usize, own_dest: Dest) {
        let Some(ix) = self.lane_ix(j, own_arm, lane) else {
            return;
        };
        let f = Frame::of(j);
        let arm = f.arm(own_arm);
        let dest = f.dest(own_dest);
        let mut car = match self.lanes[ix].cars.pop_front() {
            Some(c) => c,
            None => self.new_car(dest, arm),
        };
        car.dest = dest;
        car.turn = turn_of(arm, dest);
        let path = self.path_for(arm, lane, dest);
        let (x, y, h) = path.at(0.0);
        let (wx, wy) = f.pt((x, y));
        car.x = wx;
        car.y = wy;
        car.heading = f.heading(h);
        car.v = 6.0;
        car.mode = Mode::Depart {
            path,
            dist: 0.0,
            delay: self.rng.next_f64() * 0.35,
            rot: f.rot,
            link: enters_link(arm, dest),
        };
        self.movers.push(car);
    }

    /// 讓這條車道的車數等於後端回報的排隊數（最多實體化 `lane_cap`），並把已知的去向設上去。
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
        let target = (queue as usize).min(lane_cap(arm));
        self.lanes[ix].total = queue;
        while self.lanes[ix].cars.len() > target {
            self.lanes[ix].cars.pop_back();
        }
        while self.lanes[ix].cars.len() < target {
            let k = self.lanes[ix].cars.len();
            let known = head.get(k).map(|d| f.dest(*d));
            let dest = match known {
                Some(d) => d,
                None => self.random_dest(j, own_arm, lane),
            };
            let mut car = self.new_car(dest, arm);
            car.lat = lane_lat(arm, lane);
            let tail_s = self.lanes[ix].cars.back().map(|c| c.s);
            car.s = if settle {
                slot_s(k)
            } else {
                // 新到的車從車道遠端開進來接隊尾
                let far = arm_len(arm) + 28.0;
                tail_s.map_or(far, |t| (t + world::PITCH).max(far.min(slot_s(k) + 90.0)))
            };
            // 連接段供車的來向：接手連接段上快到了的車，畫面上才連續
            if !settle
                && arm == Arm::Wb
                && let Some(t) = self.adopt_transit(j)
            {
                car.s = to_queue_coords(arm, f.pt((t.x, t.y)))
                    .0
                    .max(tail_s.map_or(0.0, |s| s + MIN_GAP));
                car.lat = to_queue_coords(arm, f.pt((t.x, t.y))).1;
                car.style = t.style;
                car.amb = t.amb;
            }
            self.lanes[ix].cars.push_back(car);
        }
        // 已知去向（隊首起最多 8 台）
        for (k, c) in self.lanes[ix].cars.iter_mut().enumerate() {
            if let Some(d) = head.get(k) {
                let d = f.dest(*d);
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
            for (k, c) in l.cars.iter_mut().enumerate() {
                c.s = slot_s(k);
            }
        }
    }

    // ------------------------------------------------------------ 每幀更新

    pub fn update(&mut self, dt: f64) {
        self.time += dt;
        self.update_queues(dt);
        self.update_movers(dt);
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

    fn update_queues(&mut self, dt: f64) {
        let ease = 1.0 - (-6.0 * dt).exp();
        let lat_ease = 1.0 - (-5.0 * dt).exp();
        for l in &mut self.lanes {
            let f = Frame::of(l.j);
            let center = lane_lat(l.arm, l.lane);
            let mut prev_s: Option<f64> = None;
            for (k, c) in l.cars.iter_mut().enumerate() {
                let target = slot_s(k);
                let ds = (target - c.s) * ease;
                let step = ds.clamp(-V_QUEUE_MAX * dt, V_QUEUE_MAX * dt);
                c.moving = (target - c.s).abs() > 1.5;
                c.s += step;
                if let Some(p) = prev_s {
                    c.s = c.s.max(p + MIN_GAP);
                }
                prev_s = Some(c.s);
                c.lat += (center - c.lat) * lat_ease;
                let p = match l.arm {
                    Arm::Frontage | Arm::OffRamp => (c.lat, world::N_STOP - c.s),
                    Arm::Eb => (world::EB_STOP - c.s, c.lat),
                    Arm::Wb => (world::WB_STOP + c.s, c.lat),
                };
                let (x, y) = f.pt(p);
                c.x = x;
                c.y = y;
                c.heading = f.heading(arm_heading(l.arm));
            }
        }
    }

    fn update_movers(&mut self, dt: f64) {
        let v_link =
            (world::BOX_R + 12.0 - LINK_START).abs().max(400.0) / self.link_travel_s.max(2.0);
        let mut done: Vec<usize> = Vec::new();
        let mut to_transit: Vec<(usize, f64)> = Vec::new();
        // 連接段上每條車道的隊尾位置，車不要開進排隊裡（依本地座標：離下游停止線的距離）
        let tails = self.link_tails();
        for (i, c) in self.movers.iter_mut().enumerate() {
            match &mut c.mode {
                Mode::Queue => {}
                Mode::Depart {
                    path,
                    dist,
                    delay,
                    rot,
                    link,
                } => {
                    if *delay > 0.0 {
                        *delay -= dt;
                        continue;
                    }
                    let (vmax, acc) = if c.amb {
                        (V_AMB, ACC_AMB)
                    } else {
                        (V_MAX, ACC)
                    };
                    let vcap = if *dist < path.turn_end && c.turn != 0 {
                        V_TURN
                    } else {
                        vmax
                    };
                    c.v = (c.v + acc * dt).min(vcap);
                    *dist += c.v * dt;
                    let f = Frame { rot: *rot };
                    let (x, y, h) = path.at(*dist);
                    let (wx, wy) = f.pt((x, y));
                    c.x = wx;
                    c.y = wy;
                    c.heading = f.heading(h);
                    if *dist >= path.len {
                        if *link {
                            to_transit.push((i, if *rot { -1.0 } else { 1.0 }));
                        } else {
                            done.push(i);
                        }
                    }
                }
                Mode::Transit { dir, age } => {
                    *age += dt;
                    c.v += (v_link - c.v) * (1.0 - (-3.0 * dt).exp());
                    let mut nx = c.x + *dir * c.v * dt;
                    // 不要開進下游排隊裡：停在隊尾後面
                    if let Some(limit) = tails.limit(*dir, c.y) {
                        nx = if *dir > 0.0 {
                            nx.min(limit)
                        } else {
                            nx.max(limit)
                        };
                    }
                    c.x = nx;
                    c.heading = if *dir > 0.0 {
                        0.0
                    } else {
                        std::f64::consts::PI
                    };
                    if *age > TRANSIT_TTL_S {
                        done.push(i);
                    }
                }
            }
        }
        for (i, dir) in to_transit {
            let c = &mut self.movers[i];
            c.mode = Mode::Transit { dir, age: 0.0 };
            c.v = v_link;
        }
        done.sort_unstable_by(|a, b| b.cmp(a));
        for i in done {
            self.movers.swap_remove(i);
        }
    }

    /// 兩條連接段每條車道的隊尾世界座標 x（沒有排隊時用下游停止線）。
    fn link_tails(&self) -> LinkTails {
        let mut t = LinkTails::default();
        for l in &self.lanes {
            if l.arm != Arm::Wb || l.lane >= LINK_LANES {
                continue;
            }
            let f = Frame::of(l.j);
            let s_tail = l.cars.back().map_or(0.0, |c| c.s);
            let (x, y) = f.pt((
                world::WB_STOP + s_tail + CAR_L + 6.0,
                lane_lat(l.arm, l.lane),
            ));
            // 世界 y 用來辨識是哪一條車道
            t.items.push((y, x, l.j == Junction::E));
        }
        t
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
        let (x0, x1, y0, y1) = (world::BOX_L, world::BOX_R, world::BOX_T, world::BOX_B);
        let lines: Vec<((f64, f64), (f64, f64))> = if ped_phase {
            vec![
                ((x0 + 10.0, y0 - 6.0), (x1 - 10.0, y0 - 6.0)),
                ((x0 + 10.0, y1 + 6.0), (x1 - 10.0, y1 + 6.0)),
                ((x0 - 6.0, y0 + 8.0), (x0 - 6.0, y1 - 8.0)),
                ((x1 + 6.0, y0 + 8.0), (x1 + 6.0, y1 - 8.0)),
            ]
        } else {
            // 改善後：只過右轉車道那一段（從行人庇護島過去）
            vec![((x0 - 6.0, y0 - 18.0), (x0 - 6.0, y0 + 22.0))]
        };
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

/// 連接段每條車道的隊尾資訊：`(世界 y, 隊尾 x 的界線, 是不是開往 E)`。
#[derive(Default)]
struct LinkTails {
    items: Vec<(f64, f64, bool)>,
}

impl LinkTails {
    /// 往 `dir` 方向行駛、世界 y 的車，不得越過的 x；找不到對應車道回傳 `None`。
    fn limit(&self, dir: f64, y: f64) -> Option<f64> {
        let to_e = dir > 0.0;
        self.items
            .iter()
            .find(|(ly, _, e)| *e == to_e && (ly - y).abs() < 5.0)
            .map(|(_, x, _)| *x)
    }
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
    fn 駛離讓隊首開走_且隊列補回排隊數() {
        let mut s = Scene::new();
        s.on_state(&live(1, 4, vec![]), 0.0, true);
        let dep = vec![ArmDeparture {
            lane: 0,
            dest: Dest::Surface,
        }];
        s.on_state(&live(2, 4, dep), 1000.0, false);
        assert_eq!(s.movers.len(), 1, "一台車開走");
        let ix = s.lane_ix(Junction::W, Arm::OffRamp, 0).unwrap();
        assert_eq!(s.lanes[ix].cars.len(), 4, "排隊數不變就補一台新到的");
        // 同一筆（序號相同）不重複播放
        s.on_state(
            &live(
                2,
                4,
                vec![ArmDeparture {
                    lane: 0,
                    dest: Dest::Surface,
                }],
            ),
            1500.0,
            false,
        );
        assert_eq!(s.movers.len(), 1);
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
        for _ in 0..300 {
            s.update(0.016);
        }
        for l in &s.lanes {
            let mut prev: Option<f64> = None;
            for (k, c) in l.cars.iter().enumerate() {
                assert!((c.s - slot_s(k)).abs() < 2.0, "{} {}", c.s, slot_s(k));
                if let Some(p) = prev {
                    assert!(c.s - p >= MIN_GAP - 1e-6);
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
}
