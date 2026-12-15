//! 路口視覺模型。
//!
//! 模擬核心每個方向只有一個排隊數（南北合計、東西合計），狀態一秒才來一次。
//! 這裡把它「對帳」成逐台車輛：
//!
//! - 用 `arrived`／`passed` 累計值的差分判斷這一秒新到幾台、駛離幾台；
//! - 新車從畫面邊緣開進來接到隊尾，駛離的車從隊首加速開出畫面，後車依序補位；
//! - 每一幀依 `dt` 把車輛位置緩動到目標位置（tick 之間內插，不一秒跳一格）；
//! - 最後用 `queues` 校正：可見的排隊車數永遠等於真實排隊數，不會因為累積誤差而漂掉。
//!
//! 座標：世界是 1000×1000，路口中心在 (500, 500)。每個進口用「進口座標」表示：
//! `lat` 是橫向偏移（駕駛右手邊為正），`s` 是離路口中心的距離（往外為正）。
//! 以「南進口」（車往北開）為基準，其他進口繞中心順時針轉 90°、180°、270°：
//! 進口 0＝南、1＝西、2＝北、3＝東。台灣靠右行駛，所以車一律走自己右手邊的車道。

use std::f64::consts::FRAC_PI_2;

use signalforge_shared::{
    Direction, Lamp, SignalState,
    api::{AmbulanceView, LiveState},
};

pub const WORLD: f64 = 1000.0;
pub const CENTER: f64 = 500.0;
/// 路寬的一半（雙向各兩車道＋中央分隔帶）。
pub const HALF_ROAD: f64 = 80.0;
/// 中央分隔帶的一半寬。救護車走這條帶子插到隊首。
pub const HALF_MEDIAN: f64 = 12.0;
/// 兩條進口車道中心的橫向偏移（內側、外側）。
pub const LANE_LAT: [f64; 2] = [29.0, 63.0];
/// 斑馬線的內緣、外緣（離中心的距離）。
pub const CROSS_NEAR: f64 = 82.0;
pub const CROSS_FAR: f64 = 108.0;
pub const CROSS_MID: f64 = (CROSS_NEAR + CROSS_FAR) / 2.0;
pub const STOP_LINE: f64 = 116.0;
pub const CAR_LEN: f64 = 34.0;
pub const CAR_W: f64 = 20.0;
pub const AMB_LEN: f64 = 42.0;
pub const AMB_W: f64 = 24.0;
/// 隊首車輛中心的位置（前保險桿剛好在停止線後方）。
pub const SLOT0: f64 = STOP_LINE + 5.0 + CAR_LEN / 2.0;
/// 隊列中相鄰兩台車的中心距。
pub const PITCH: f64 = 44.0;
/// 同車道前後車最小中心距（避免緩動時疊在一起）。
const MIN_GAP: f64 = 40.0;
/// 新車出現的位置（剛好在畫面外）。
pub const SPAWN: f64 = 535.0;
/// 駛離的車開到這裡就移除（對向畫面外）。
const EXIT: f64 = -545.0;
/// 目標位置超過這裡的車在畫面外，改用「+N」表示。
pub const VISIBLE_EDGE: f64 = 515.0;
/// 行人過街時的橫向範圍（斑馬線兩端的人行道）。
pub const PED_END: f64 = 94.0;
const PED_FADE: f64 = 24.0;

const V_IN: f64 = 230.0;
const K_IN: f64 = 3.2;
const V_MIN: f64 = 22.0;
const V_OUT: f64 = 340.0;
const ACC_OUT: f64 = 280.0;
const AMB_V_IN: f64 = 430.0;
const AMB_V_OUT: f64 = 520.0;
const AMB_ACC: f64 = 460.0;
/// 救護車停在停止線前的位置。
pub const AMB_STOP: f64 = STOP_LINE + 5.0 + AMB_LEN / 2.0;
const PED_SPEED: f64 = 46.0;
/// 差分太大（例如分頁切到背景很久、斷線很久）就不演動畫，直接重建。
const MAX_ANIMATED_DELTA: u64 = 14;

pub const CAR_STYLES: usize = 8;

/// 進口索引 → 該進口所屬方向（南、北＝南北向；西、東＝東西向）。
pub const fn approach_dir(ap: usize) -> Direction {
    if ap.is_multiple_of(2) {
        Direction::NorthSouth
    } else {
        Direction::EastWest
    }
}

pub const fn dir_index(d: Direction) -> usize {
    match d {
        Direction::NorthSouth => 0,
        Direction::EastWest => 1,
    }
}

/// 某方向包含的兩個進口。
pub const fn approaches_of(d: usize) -> [usize; 2] {
    if d == 0 { [0, 2] } else { [1, 3] }
}

pub const fn approach_name(ap: usize) -> &'static str {
    match ap {
        0 => "南",
        1 => "西",
        2 => "北",
        _ => "東",
    }
}

/// 進口座標 → 世界座標。
pub fn to_world(ap: usize, lat: f64, s: f64) -> (f64, f64) {
    let (sn, cs) = (ap as f64 * FRAC_PI_2).sin_cos();
    (CENTER + lat * cs - s * sn, CENTER + lat * sn + s * cs)
}

/// 進口座標系相對世界座標系的旋轉角。
pub fn approach_angle(ap: usize) -> f64 {
    ap as f64 * FRAC_PI_2
}

/// 極簡 LCG：只拿來決定車色、行人位置這類外觀，不影響任何統計。
#[derive(Debug, Clone)]
pub struct Lcg(u64);

impl Lcg {
    pub const fn new(seed: u64) -> Self {
        Self(seed)
    }

    /// 0.0..1.0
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CarMode {
    /// 在隊列裡（含正在開進來接隊尾）。
    Queued,
    /// 已放行，正在通過路口。
    Leaving,
}

#[derive(Debug, Clone)]
pub struct Car {
    /// 遞增編號，同時代表到達順序（小的在前面）。
    pub id: u64,
    pub ap: usize,
    pub lane: usize,
    /// 離路口中心的距離；通過路口後變負數。
    pub pos: f64,
    /// 排隊時的目標位置。
    pub target: f64,
    pub v: f64,
    pub mode: CarMode,
    /// 放行前的等待秒數（同一秒放行多台時錯開起步）。
    pub delay: f64,
    pub style: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AmbMode {
    Approaching,
    Waiting,
    Leaving,
}

#[derive(Debug, Clone)]
pub struct Ambulance {
    pub ap: usize,
    pub pos: f64,
    pub v: f64,
    pub mode: AmbMode,
}

#[derive(Debug, Clone)]
pub struct Ped {
    /// 走哪一條斑馬線（用進口索引表示）。
    pub cw: usize,
    pub lat: f64,
    /// +1 或 -1：往 lat 變大／變小的方向走。
    pub dir: f64,
    /// 在斑馬線寬度內的偏移。
    pub off: f64,
    pub phase: f64,
    pub tone: usize,
}

impl Ped {
    /// 淡出程度：走出斑馬線兩端後漸漸消失（1＝不透明）。
    pub fn alpha(&self) -> f64 {
        let over = self.lat.abs() - PED_END;
        if over <= 0.0 {
            1.0
        } else {
            (1.0 - over / PED_FADE).clamp(0.0, 1.0)
        }
    }
}

/// 行人按鈕被按下、尚未開始過街時，站在斑馬線兩端等待的人：`(斑馬線, lat, off)`。
pub const fn waiting_spots() -> [(usize, f64, f64); 8] {
    [
        (0, PED_END, -5.0),
        (0, -PED_END, 4.0),
        (1, PED_END, 3.0),
        (1, -PED_END, -4.0),
        (2, PED_END, -4.0),
        (2, -PED_END, 5.0),
        (3, PED_END, 4.0),
        (3, -PED_END, -3.0),
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Counters {
    tick: u64,
    arrived: [u64; 2],
    passed: [u64; 2],
}

#[derive(Debug)]
pub struct Scene {
    pub cars: Vec<Car>,
    pub ambulances: Vec<Ambulance>,
    pub peds: Vec<Ped>,
    /// 每個進口 `[紅, 黃, 綠]` 的亮度（0..1），往目標燈色緩動，燈號切換才有過渡。
    pub lamps: [[f64; 3]; 4],
    pub signal: Option<SignalState>,
    pub online: bool,
    pub last_report_age_ms: Option<u64>,
    pub pedestrian_pending: bool,
    pub ped_phase: bool,
    /// 目前時相離結束還有幾秒（隨幀遞減，用來決定行人還要不要再放）。
    pub phase_left_s: f64,
    /// 場景累計時間（秒），給閃爍、擺動用。
    pub time: f64,
    /// 使用者要求減少動態：救護車不閃爍、燈號不漸變。
    pub reduced_motion: bool,
    prev: Option<Counters>,
    next_id: u64,
    rng: Lcg,
    flip_ap: [bool; 2],
    flip_lane: [bool; 4],
    ped_timers: [f64; 4],
}

impl Default for Scene {
    fn default() -> Self {
        Self::new()
    }
}

impl Scene {
    pub fn new() -> Self {
        Self {
            cars: Vec::new(),
            ambulances: Vec::new(),
            peds: Vec::new(),
            lamps: [[0.0; 3]; 4],
            signal: None,
            online: true,
            last_report_age_ms: None,
            pedestrian_pending: false,
            ped_phase: false,
            phase_left_s: 0.0,
            time: 0.0,
            reduced_motion: false,
            prev: None,
            next_id: 1,
            rng: Lcg::new(0x5167_4e41),
            flip_ap: [false; 2],
            flip_lane: [false; 4],
            ped_timers: [0.5; 4],
        }
    }

    // ---------------------------------------------------------------- 對帳

    /// 收到一筆新的 `LiveState`。可以重複呼叫同一個 tick（操作後會多推一筆）。
    pub fn on_state(&mut self, st: &LiveState) {
        let counters = Counters {
            tick: st.tick,
            arrived: [st.arrived.ns, st.arrived.ew],
            passed: [st.passed.ns, st.passed.ew],
        };
        let queues = [st.queues.ns as usize, st.queues.ew as usize];

        self.online = st.sensor.online;
        self.last_report_age_ms = st.sensor.last_report_age_ms;
        self.pedestrian_pending = st.pedestrian_pending;
        self.signal = Some(st.signal);
        self.phase_left_s = f64::from(st.signal.remaining());

        let first = self.prev.is_none();
        let ped_now = matches!(st.signal, SignalState::PedestrianPhase { .. });
        if ped_now && !self.ped_phase && !first {
            self.start_ped_phase();
        }
        self.ped_phase = ped_now;
        self.sync_ambulance(st.ambulance, first);

        match self.prev {
            None => self.rebuild(queues),
            Some(p) => {
                if self.needs_rebuild(&p, &counters) {
                    self.rebuild(queues);
                } else {
                    self.apply_deltas(&p, &counters, queues);
                }
            }
        }
        self.prev = Some(counters);
        self.retarget();
    }

    fn needs_rebuild(&self, p: &Counters, c: &Counters) -> bool {
        // 累計值倒退＝重置或 controller 重啟；差太多＝很久沒收到，不演動畫
        (0..2).any(|d| {
            c.arrived[d] < p.arrived[d]
                || c.passed[d] < p.passed[d]
                || c.arrived[d] - p.arrived[d] > MAX_ANIMATED_DELTA
                || c.passed[d] - p.passed[d] > MAX_ANIMATED_DELTA
        })
    }

    /// 清掉所有車，依真實排隊數直接擺好（沒有動畫）。
    fn rebuild(&mut self, queues: [usize; 2]) {
        self.cars.clear();
        self.peds.clear();
        for (d, &q) in queues.iter().enumerate() {
            for _ in 0..q {
                let ap = self.pick_arrival_approach(d);
                let lane = self.pick_lane(ap);
                self.spawn(ap, lane, CarMode::Queued, f64::INFINITY, 0.0);
            }
        }
        self.retarget();
        for c in &mut self.cars {
            c.pos = c.target;
            c.v = 0.0;
        }
    }

    fn apply_deltas(&mut self, p: &Counters, c: &Counters, queues: [usize; 2]) {
        for d in 0..2 {
            let da = (c.arrived[d] - p.arrived[d]) as usize;
            let dp = (c.passed[d] - p.passed[d]) as usize;
            let mut arrivals = da;

            // 先放行：從隊首出發。隊裡沒車但同一秒剛好有新車到達，就演成一台直接開過去的車。
            for k in 0..dp {
                let delay = k as f64 * 0.8;
                if let Some(i) = self.pick_departure(d) {
                    let car = &mut self.cars[i];
                    car.mode = CarMode::Leaving;
                    car.delay = delay;
                } else if arrivals > 0 {
                    arrivals -= 1;
                    let ap = self.pick_arrival_approach(d);
                    let lane = self.pick_lane(ap);
                    let i = self.spawn(ap, lane, CarMode::Leaving, SPAWN, V_IN);
                    self.cars[i].delay = delay;
                }
            }
            for _ in 0..arrivals {
                let ap = self.pick_arrival_approach(d);
                let lane = self.pick_lane(ap);
                self.spawn(ap, lane, CarMode::Queued, SPAWN, V_IN);
            }

            // 校正：可見排隊車數必須等於真實排隊數
            let mut have = self.queued_in_dir(d);
            while have < queues[d] {
                let ap = self.pick_arrival_approach(d);
                let lane = self.pick_lane(ap);
                self.spawn(ap, lane, CarMode::Queued, SPAWN, V_IN);
                have += 1;
            }
            while have > queues[d] {
                // 多的從隊尾拿掉
                let tail = self
                    .cars
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| {
                        c.mode == CarMode::Queued && dir_index(approach_dir(c.ap)) == d
                    })
                    .max_by_key(|(_, c)| c.id)
                    .map(|(i, _)| i);
                match tail {
                    Some(i) => {
                        self.cars.swap_remove(i);
                    }
                    None => break,
                }
                have -= 1;
            }
        }
    }

    fn spawn(&mut self, ap: usize, lane: usize, mode: CarMode, pos: f64, v: f64) -> usize {
        let id = self.next_id;
        self.next_id += 1;
        let style = self.rng.below(CAR_STYLES);
        self.cars.push(Car {
            id,
            ap,
            lane,
            pos,
            target: pos,
            v,
            mode,
            delay: 0.0,
            style,
        });
        self.cars.len() - 1
    }

    pub fn queued_in(&self, ap: usize) -> usize {
        self.cars
            .iter()
            .filter(|c| c.ap == ap && c.mode == CarMode::Queued)
            .count()
    }

    fn queued_in_lane(&self, ap: usize, lane: usize) -> usize {
        self.cars
            .iter()
            .filter(|c| c.ap == ap && c.lane == lane && c.mode == CarMode::Queued)
            .count()
    }

    pub fn queued_in_dir(&self, d: usize) -> usize {
        approaches_of(d).iter().map(|&ap| self.queued_in(ap)).sum()
    }

    /// 該進口超出畫面、改用「+N」表示的台數。
    pub fn overflow(&self, ap: usize) -> usize {
        self.cars
            .iter()
            .filter(|c| c.ap == ap && c.mode == CarMode::Queued && c.target > VISIBLE_EDGE)
            .count()
    }

    /// 新到的車去哪個進口：較短的那邊；一樣長就輪流。
    fn pick_arrival_approach(&mut self, d: usize) -> usize {
        let [a, b] = approaches_of(d);
        let (ca, cb) = (self.queued_in(a), self.queued_in(b));
        if ca != cb {
            return if ca < cb { a } else { b };
        }
        self.flip_ap[d] = !self.flip_ap[d];
        if self.flip_ap[d] { a } else { b }
    }

    fn pick_lane(&mut self, ap: usize) -> usize {
        let (c0, c1) = (self.queued_in_lane(ap, 0), self.queued_in_lane(ap, 1));
        if c0 != c1 {
            return usize::from(c0 > c1);
        }
        self.flip_lane[ap] = !self.flip_lane[ap];
        usize::from(self.flip_lane[ap])
    }

    /// 放行哪一台：排隊較長的進口，隊首（編號最小）那台。
    fn pick_departure(&self, d: usize) -> Option<usize> {
        let [a, b] = approaches_of(d);
        let head = |ap: usize| {
            self.cars
                .iter()
                .enumerate()
                .filter(|(_, c)| c.ap == ap && c.mode == CarMode::Queued)
                .min_by_key(|(_, c)| c.id)
                .map(|(i, c)| (i, c.id))
        };
        match (head(a), head(b)) {
            (None, None) => None,
            (Some((i, _)), None) | (None, Some((i, _))) => Some(i),
            (Some((ia, ida)), Some((ib, idb))) => {
                let (na, nb) = (self.queued_in(a), self.queued_in(b));
                if na != nb {
                    Some(if na > nb { ia } else { ib })
                } else {
                    Some(if ida < idb { ia } else { ib })
                }
            }
        }
    }

    /// 重新計算每台排隊車在車道上的目標位置（依到達順序）。
    fn retarget(&mut self) {
        for ap in 0..4 {
            for lane in 0..2 {
                let mut idx: Vec<usize> = self
                    .cars
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| c.ap == ap && c.lane == lane && c.mode == CarMode::Queued)
                    .map(|(i, _)| i)
                    .collect();
                idx.sort_by_key(|&i| self.cars[i].id);
                for (rank, &i) in idx.iter().enumerate() {
                    self.cars[i].target = SLOT0 + rank as f64 * PITCH;
                }
            }
        }
    }

    fn sync_ambulance(&mut self, a: Option<AmbulanceView>, first: bool) {
        match a {
            Some(v) => {
                let ap = usize::from(v.direction == Direction::EastWest);
                let active = self
                    .ambulances
                    .iter()
                    .any(|x| x.ap == ap && x.mode != AmbMode::Leaving);
                if !active {
                    for x in &mut self.ambulances {
                        if x.mode != AmbMode::Leaving {
                            x.mode = AmbMode::Leaving;
                        }
                    }
                    // 開頁時救護車已經在等，就直接停在隊首，不演開進來
                    let (pos, mode) = if first {
                        (AMB_STOP, AmbMode::Waiting)
                    } else {
                        (SPAWN + 20.0, AmbMode::Approaching)
                    };
                    self.ambulances.push(Ambulance {
                        ap,
                        pos,
                        v: AMB_V_IN,
                        mode,
                    });
                }
            }
            None => {
                for x in &mut self.ambulances {
                    if x.mode != AmbMode::Leaving {
                        x.mode = AmbMode::Leaving;
                    }
                }
            }
        }
    }

    fn start_ped_phase(&mut self) {
        for cw in 0..4 {
            for dir in [1.0, -1.0] {
                let off = (self.rng.next_f64() - 0.5) * 12.0;
                let tone = self.rng.below(4);
                self.peds.push(Ped {
                    cw,
                    lat: -dir * PED_END,
                    dir,
                    off,
                    phase: self.rng.next_f64() * 6.0,
                    tone,
                });
            }
            self.ped_timers[cw] = 0.9 + self.rng.next_f64();
        }
    }

    // ---------------------------------------------------------------- 每幀更新

    /// 依 `dt`（秒）推進一幀。
    pub fn update(&mut self, dt: f64) {
        self.time += dt;
        self.phase_left_s = (self.phase_left_s - dt).max(0.0);
        self.update_cars(dt);
        self.update_ambulances(dt);
        self.update_peds(dt);
        self.update_lamps(dt);
    }

    fn update_cars(&mut self, dt: f64) {
        for c in &mut self.cars {
            match c.mode {
                CarMode::Queued => {
                    if c.pos <= c.target {
                        // 目標在更後面（超出畫面的深隊列）或已到位
                        c.pos = c.target;
                        c.v = 0.0;
                    } else {
                        let gap = c.pos - c.target;
                        let v = (K_IN * gap).clamp(V_MIN, V_IN);
                        let step = v * dt;
                        if gap <= step {
                            c.pos = c.target;
                            c.v = 0.0;
                        } else {
                            c.pos -= step;
                            c.v = v;
                        }
                    }
                }
                CarMode::Leaving => {
                    if c.delay > 0.0 {
                        c.delay -= dt;
                        c.v = 0.0;
                    } else {
                        c.v = (c.v + ACC_OUT * dt).min(V_OUT);
                        c.pos -= c.v * dt;
                    }
                }
            }
        }
        self.cars.retain(|c| c.pos > EXIT);

        // 同車道前後車保持最小車距
        for ap in 0..4 {
            for lane in 0..2 {
                let mut idx: Vec<usize> = self
                    .cars
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| c.ap == ap && c.lane == lane)
                    .map(|(i, _)| i)
                    .collect();
                idx.sort_by(|&a, &b| self.cars[a].pos.total_cmp(&self.cars[b].pos));
                for w in idx.windows(2) {
                    let ahead = self.cars[w[0]].pos;
                    let behind = &mut self.cars[w[1]];
                    if behind.mode == CarMode::Queued && behind.pos < ahead + MIN_GAP {
                        behind.pos = ahead + MIN_GAP;
                    }
                }
            }
        }
    }

    fn update_ambulances(&mut self, dt: f64) {
        for a in &mut self.ambulances {
            match a.mode {
                AmbMode::Approaching => {
                    a.v = (3.0 * (a.pos - AMB_STOP)).clamp(40.0, AMB_V_IN);
                    a.pos -= a.v * dt;
                    if a.pos <= AMB_STOP {
                        a.pos = AMB_STOP;
                        a.v = 0.0;
                        a.mode = AmbMode::Waiting;
                    }
                }
                AmbMode::Waiting => {
                    a.pos = AMB_STOP;
                    a.v = 0.0;
                }
                AmbMode::Leaving => {
                    a.v = (a.v + AMB_ACC * dt).min(AMB_V_OUT);
                    a.pos -= a.v * dt;
                }
            }
        }
        self.ambulances.retain(|a| a.pos > EXIT - 40.0);
    }

    fn update_peds(&mut self, dt: f64) {
        for p in &mut self.peds {
            p.lat += p.dir * PED_SPEED * dt;
            p.phase += dt;
        }
        self.peds
            .retain(|p| p.lat.abs() <= PED_END + PED_FADE + 1.0 || p.lat * p.dir < 0.0);

        // 行人時相中持續有人過街，快結束前不再放新的，讓人在變燈前走完
        if self.ped_phase && self.phase_left_s > 4.5 {
            for cw in 0..4 {
                self.ped_timers[cw] -= dt;
                if self.ped_timers[cw] <= 0.0 {
                    let dir = if self.rng.next_f64() < 0.5 { 1.0 } else { -1.0 };
                    let off = (self.rng.next_f64() - 0.5) * 12.0;
                    let tone = self.rng.below(4);
                    let phase = self.rng.next_f64() * 6.0;
                    self.peds.push(Ped {
                        cw,
                        lat: -dir * PED_END,
                        dir,
                        off,
                        phase,
                        tone,
                    });
                    self.ped_timers[cw] = 0.8 + self.rng.next_f64() * 1.1;
                }
            }
        }
    }

    fn update_lamps(&mut self, dt: f64) {
        let k = if self.reduced_motion {
            1.0
        } else {
            1.0 - (-14.0 * dt).exp()
        };
        for ap in 0..4 {
            let want = match self.signal {
                Some(s) => match s.lamp(approach_dir(ap)) {
                    Lamp::Red => [1.0, 0.0, 0.0],
                    Lamp::Yellow => [0.0, 1.0, 0.0],
                    Lamp::Green => [0.0, 0.0, 1.0],
                },
                None => [0.0; 3],
            };
            for (cur, w) in self.lamps[ap].iter_mut().zip(want) {
                *cur += (w - *cur) * k;
            }
        }
    }

    /// 切回分頁等長時間中斷後：直接把車放到最終位置，丟掉駛離中的車與行人。
    pub fn settle(&mut self) {
        self.cars.retain(|c| c.mode == CarMode::Queued);
        for c in &mut self.cars {
            c.pos = c.target;
            c.v = 0.0;
        }
        self.peds.clear();
        self.ambulances.retain(|a| a.mode != AmbMode::Leaving);
        for a in &mut self.ambulances {
            a.pos = AMB_STOP;
            a.mode = AmbMode::Waiting;
        }
    }

    /// 某進口燈號旁要顯示的倒數秒數：只有綠燈、黃燈有意義（紅燈要等多久取決於配時決策，不猜）。
    pub fn head_countdown(&self, ap: usize) -> Option<(u8, Lamp)> {
        let s = self.signal?;
        match s.lamp(approach_dir(ap)) {
            Lamp::Red => None,
            lamp => Some((s.remaining(), lamp)),
        }
    }

    /// 救護車閃燈相位：交替亮紅、亮藍（約 4 Hz）。減少動態時固定亮兩色。
    pub fn amb_flash(&self) -> (f64, f64) {
        if self.reduced_motion {
            return (0.8, 0.8);
        }
        let on = (self.time * 4.0).floor() as i64 % 2 == 0;
        // 在兩色之間用短暫的淡入淡出，避免硬切
        let f = (self.time * 4.0).fract();
        let ramp = (f * 4.0).min(1.0);
        if on {
            (ramp, 1.0 - ramp)
        } else {
            (1.0 - ramp, ramp)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use signalforge_shared::{
        Mode, PerDir, Scenario,
        api::{Cooldowns, SensorView},
    };

    fn state(tick: u64, q: (u32, u32), arrived: (u64, u64), passed: (u64, u64)) -> LiveState {
        LiveState {
            tick,
            server_ms: 0,
            signal: SignalState::NorthSouthGreen { remaining: 10 },
            phase_total_s: 30,
            mode: Mode::Smart,
            scenario_desired: Scenario::PeakAsymmetric,
            sensor: SensorView {
                online: true,
                last_report_age_ms: Some(100),
                scenario_applied: Some(Scenario::PeakAsymmetric),
                surge_left_s: 0,
            },
            queues: PerDir::new(q.0, q.1),
            arrived: PerDir::new(arrived.0, arrived.1),
            passed: PerDir::new(passed.0, passed.1),
            total_wait_s: PerDir::new(0, 0),
            max_queue: PerDir::new(0, 0),
            pedestrian_pending: false,
            ambulance: None,
            last_ambulance_transit_s: None,
            cooldown: Cooldowns::default(),
            lanes_per_approach: 0,
            lanes: Vec::new(),
            critical_queues: PerDir::new(0, 0),
            departed: Vec::new(),
            report_seq: 0,
        }
    }

    fn queued(s: &Scene, d: usize) -> usize {
        s.queued_in_dir(d)
    }

    #[test]
    fn 第一筆狀態直接擺好不演動畫() {
        let mut s = Scene::new();
        s.on_state(&state(1, (7, 3), (7, 3), (0, 0)));
        assert_eq!(queued(&s, 0), 7);
        assert_eq!(queued(&s, 1), 3);
        for c in &s.cars {
            assert_eq!(c.pos, c.target);
        }
        // 南北 7 台分給南、北兩個進口：4 + 3
        let (a, b) = (s.queued_in(0), s.queued_in(2));
        assert_eq!(a + b, 7);
        assert!(a.abs_diff(b) <= 1);
    }

    #[test]
    fn 新到的車從畫面外開進來接隊尾() {
        let mut s = Scene::new();
        s.on_state(&state(1, (2, 0), (2, 0), (0, 0)));
        s.on_state(&state(2, (3, 0), (3, 0), (0, 0)));
        assert_eq!(queued(&s, 0), 3);
        let newest = s.cars.iter().max_by_key(|c| c.id).unwrap();
        assert_eq!(newest.pos, SPAWN);
        assert!(newest.target < newest.pos);

        // 一幀一幀走：位置單調遞減、不會跳到目標
        let mut last = newest.pos;
        let id = newest.id;
        let mut frames = 0;
        loop {
            s.update(1.0 / 60.0);
            frames += 1;
            let c = s.cars.iter().find(|c| c.id == id).unwrap();
            assert!(c.pos <= last + 1e-9);
            assert!(last - c.pos < 6.0, "單幀位移過大：{}", last - c.pos);
            last = c.pos;
            if c.pos == c.target || frames > 600 {
                break;
            }
        }
        assert!(frames > 60, "動畫應該持續超過一秒：{frames}");
        assert!(frames <= 600);
    }

    #[test]
    fn 駛離的車是隊首且後車補位() {
        let mut s = Scene::new();
        s.on_state(&state(1, (6, 0), (6, 0), (0, 0)));
        let head = s
            .cars
            .iter()
            .filter(|c| c.mode == CarMode::Queued)
            .min_by_key(|c| c.id)
            .unwrap()
            .id;
        s.on_state(&state(2, (5, 0), (6, 0), (1, 0)));
        let leaving: Vec<_> = s
            .cars
            .iter()
            .filter(|c| c.mode == CarMode::Leaving)
            .collect();
        assert_eq!(leaving.len(), 1);
        assert_eq!(leaving[0].id, head);
        assert_eq!(queued(&s, 0), 5);

        // 駛離的車一路開出畫面後被移除
        for _ in 0..(60 * 8) {
            s.update(1.0 / 60.0);
        }
        assert!(s.cars.iter().all(|c| c.mode == CarMode::Queued));
        // 後車補位到隊首
        let min_target = s
            .cars
            .iter()
            .filter(|c| c.ap == s.cars[0].ap)
            .map(|c| c.target)
            .fold(f64::INFINITY, f64::min);
        assert_eq!(min_target, SLOT0);
    }

    #[test]
    fn 隊裡沒車但同秒到達就演成直接開過() {
        let mut s = Scene::new();
        s.on_state(&state(1, (0, 0), (0, 0), (0, 0)));
        s.on_state(&state(2, (0, 0), (1, 0), (1, 0)));
        assert_eq!(queued(&s, 0), 0);
        assert_eq!(s.cars.len(), 1);
        assert_eq!(s.cars[0].mode, CarMode::Leaving);
    }

    #[test]
    fn 排隊數永遠對得上真實值() {
        let mut s = Scene::new();
        s.on_state(&state(1, (4, 4), (4, 4), (0, 0)));
        // arrived／passed 沒動，但 queues 變了（例如漏了差分）：靠校正補上
        s.on_state(&state(2, (9, 1), (4, 4), (0, 0)));
        assert_eq!(queued(&s, 0), 9);
        assert_eq!(queued(&s, 1), 1);
    }

    #[test]
    fn 同一個tick重複推送不會多生車() {
        let mut s = Scene::new();
        s.on_state(&state(5, (3, 2), (10, 8), (7, 6)));
        let n = s.cars.len();
        s.on_state(&state(5, (3, 2), (10, 8), (7, 6)));
        assert_eq!(s.cars.len(), n);
    }

    #[test]
    fn 累計值倒退視為重置() {
        let mut s = Scene::new();
        s.on_state(&state(50, (6, 6), (100, 100), (94, 94)));
        s.on_state(&state(1, (1, 0), (1, 0), (0, 0)));
        assert_eq!(queued(&s, 0), 1);
        assert_eq!(queued(&s, 1), 0);
        assert_eq!(s.cars.len(), 1);
        assert_eq!(s.cars[0].pos, s.cars[0].target);
    }

    #[test]
    fn 差分太大直接重建() {
        let mut s = Scene::new();
        s.on_state(&state(1, (2, 2), (2, 2), (0, 0)));
        s.on_state(&state(90, (30, 2), (200, 2), (172, 0)));
        assert_eq!(queued(&s, 0), 30);
        assert!(s.cars.iter().all(|c| c.mode == CarMode::Queued));
        assert!(s.cars.iter().all(|c| c.pos == c.target));
    }

    #[test]
    fn 超出畫面的車改用加號表示() {
        let mut s = Scene::new();
        s.on_state(&state(1, (60, 0), (60, 0), (0, 0)));
        let total: usize = (0..4).map(|ap| s.overflow(ap)).sum();
        assert!(total > 0 && total < 60);
        for ap in [0, 2] {
            let visible = s
                .cars
                .iter()
                .filter(|c| c.ap == ap && c.target <= VISIBLE_EDGE)
                .count();
            assert_eq!(visible + s.overflow(ap), s.queued_in(ap));
            assert!(visible <= 18 + 2);
        }
    }

    #[test]
    fn 同車道不重疊() {
        let mut s = Scene::new();
        s.on_state(&state(1, (10, 0), (10, 0), (0, 0)));
        s.on_state(&state(2, (14, 0), (14, 0), (0, 0)));
        for _ in 0..240 {
            s.update(1.0 / 60.0);
            for ap in 0..4 {
                for lane in 0..2 {
                    let mut p: Vec<f64> = s
                        .cars
                        .iter()
                        .filter(|c| c.ap == ap && c.lane == lane)
                        .map(|c| c.pos)
                        .collect();
                    p.sort_by(f64::total_cmp);
                    for w in p.windows(2) {
                        assert!(w[1] - w[0] >= MIN_GAP - 1e-6, "{w:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn 救護車開進來等待再開走() {
        let mut s = Scene::new();
        s.on_state(&state(1, (2, 2), (2, 2), (0, 0)));
        let mut st = state(2, (2, 2), (2, 2), (0, 0));
        st.ambulance = Some(AmbulanceView {
            direction: Direction::EastWest,
            prioritized: true,
            waited_s: 0,
        });
        s.on_state(&st);
        assert_eq!(s.ambulances.len(), 1);
        assert_eq!(s.ambulances[0].ap, 1);
        assert_eq!(s.ambulances[0].mode, AmbMode::Approaching);
        for _ in 0..(60 * 5) {
            s.update(1.0 / 60.0);
        }
        assert_eq!(s.ambulances[0].mode, AmbMode::Waiting);
        assert_eq!(s.ambulances[0].pos, AMB_STOP);

        // 救護車事件結束 → 開過路口
        s.on_state(&state(3, (2, 2), (2, 2), (0, 0)));
        assert_eq!(s.ambulances[0].mode, AmbMode::Leaving);
        for _ in 0..(60 * 6) {
            s.update(1.0 / 60.0);
        }
        assert!(s.ambulances.is_empty());
    }

    #[test]
    fn 開頁時救護車已在等就直接停在隊首() {
        let mut s = Scene::new();
        let mut st = state(1, (1, 1), (1, 1), (0, 0));
        st.ambulance = Some(AmbulanceView {
            direction: Direction::NorthSouth,
            prioritized: false,
            waited_s: 7,
        });
        s.on_state(&st);
        assert_eq!(s.ambulances[0].mode, AmbMode::Waiting);
    }

    #[test]
    fn 行人時相開始時有人過街並在結束前停止補人() {
        let mut s = Scene::new();
        s.on_state(&state(1, (1, 1), (1, 1), (0, 0)));
        let mut st = state(2, (1, 1), (1, 1), (0, 0));
        st.signal = SignalState::PedestrianPhase { remaining: 15 };
        s.on_state(&st);
        assert_eq!(s.peds.len(), 8);
        for _ in 0..(60 * 8) {
            s.update(1.0 / 60.0);
        }
        assert!(s.peds.len() >= 4, "過街途中應該持續有人：{}", s.peds.len());
        // 剩 4 秒以內不再補人，走完的人會消失
        s.phase_left_s = 4.0;
        for _ in 0..(60 * 6) {
            s.update(1.0 / 60.0);
        }
        assert!(s.peds.is_empty());
    }

    #[test]
    fn 燈號倒數只在綠黃燈顯示() {
        let mut s = Scene::new();
        s.on_state(&state(1, (0, 0), (0, 0), (0, 0)));
        assert_eq!(s.head_countdown(0), Some((10, Lamp::Green)));
        assert_eq!(s.head_countdown(1), None);
    }

    #[test]
    fn 座標轉換靠右行駛() {
        // 南進口（往北開）：右手邊是東（x 較大）
        let (x, y) = to_world(0, 29.0, 200.0);
        assert!((x - 529.0).abs() < 1e-9 && (y - 700.0).abs() < 1e-9);
        // 西進口（往東開）：右手邊是南（y 較大），車在路口西側
        let (x, y) = to_world(1, 29.0, 200.0);
        assert!((x - 300.0).abs() < 1e-9 && (y - 529.0).abs() < 1e-9);
        // 北進口（往南開）：右手邊是西
        let (x, y) = to_world(2, 29.0, 200.0);
        assert!((x - 471.0).abs() < 1e-9 && (y - 300.0).abs() < 1e-9);
        // 東進口（往西開）：右手邊是北
        let (x, y) = to_world(3, 29.0, 200.0);
        assert!((x - 700.0).abs() < 1e-9 && (y - 471.0).abs() < 1e-9);
    }

    #[test]
    fn 燈號亮度會漸變() {
        let mut s = Scene::new();
        s.on_state(&state(1, (0, 0), (0, 0), (0, 0)));
        s.update(1.0 / 60.0);
        let g = s.lamps[0][2];
        assert!(g > 0.0 && g < 1.0, "{g}");
        for _ in 0..60 {
            s.update(1.0 / 60.0);
        }
        assert!(s.lamps[0][2] > 0.99);
        assert!(s.lamps[1][0] > 0.99);
    }
}
