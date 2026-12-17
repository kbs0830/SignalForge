//! 微觀模擬：IDM 跟車、一台接一台起步、黃燈兩難區、許可式左轉空檔接受、
//! 停車再開、兩向停車／讓路、圓環讓行，以及衝突區重疊偵測。
//!
//! 一台車走一串路段（進口 → 路口內動線 → 出口／下一個路口的進口…），位置是路段上的弧長。
//! 模型假設與參數出處見 `docs/LAB-MODEL.md`。

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

use super::control::{Aspect, Presence, SigCtl, Stage, move_flows, out_probs};
use super::map::{Control, Demand, LabError, LabMap, LeftMode, Turn, VehicleKind, classify_turn};
use super::metrics::{RunMetrics, VehRecord};
use super::net::{NONE, Net, Rel, SegKind, Special};
use super::params::*;
use crate::rng::SimRng;

const INF: f64 = f64::INFINITY;

fn hash01(seed: u64, a: u64, b: u64) -> f64 {
    let mut z =
        seed ^ a.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ b.wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z >> 11) as f64 / (1u64 << 53) as f64
}

/// 以固定加速度 `a` 加速到 `vmax` 後等速，走完 `d` 公尺需要的時間。
fn time_to_cover(d: f64, v: f64, vmax: f64, a: f64) -> f64 {
    let d = d.max(0.0);
    let v = v.clamp(0.0, vmax);
    let d_acc = (vmax * vmax - v * v) / (2.0 * a);
    if d <= d_acc {
        (libm::sqrt(v * v + 2.0 * a * d) - v) / a
    } else {
        (vmax - v) / a + (d - d_acc) / vmax.max(0.1)
    }
}

fn normal(rng: &mut SimRng) -> f64 {
    let u1 = rng.next_f64().max(1e-12);
    let u2 = rng.next_f64();
    libm::sqrt(-2.0 * libm::log(u1)) * libm::cos(2.0 * std::f64::consts::PI * u2)
}

#[derive(Debug, Clone)]
struct Pending {
    t0: f64,
    hops: Vec<usize>,
    v0f: f64,
    tcf: f64,
    lane_rand: f64,
    kind: VehicleKind,
}

#[derive(Debug, Clone)]
struct Entry {
    node: usize,
    arm: usize,
    rate: f64,
    next_t: f64,
    rng: SimRng,
    /// 抽車種專用的亂數串流（只有設了機車／自行車比例才會用到，不影響汽車的串流）。
    kind_rng: SimRng,
    pending: VecDeque<Pending>,
}

#[derive(Debug, Clone)]
pub(crate) struct Veh {
    pub(crate) id: u32,
    pub(crate) route: Vec<(usize, f64)>,
    pub(crate) ri: usize,
    pub(crate) pos: f64,
    pub(crate) v: f64,
    pub(crate) a: f64,
    pub(crate) v0f: f64,
    pub(crate) tcf: f64,
    pub(crate) t0: f64,
    pub(crate) ff_total: f64,
    pub(crate) turn: Turn,
    pub(crate) stops: u32,
    pub(crate) moving: bool,
    pub(crate) hold_until: f64,
    pub(crate) prev_blocked: bool,
    pub(crate) prev_gate_closed: bool,
    pub(crate) committed: bool,
    pub(crate) t_front: f64,
    pub(crate) stopped_ok: bool,
    pub(crate) wait_s: f64,
    pub(crate) last_closed: bool,
    pub(crate) last_gap: f64,
    pub(crate) kind: VehicleKind,
    /// 汽車停止線後退的路口：已經檢查過越過（自己的）停止線時的燈號。
    pub(crate) line_checked: bool,
    /// 車長、最大加速度、靜止間距、期望速度上限（汽車為 VEH_LEN／IDM_A／IDM_S0／無限）。
    pub(crate) len: f64,
    pub(crate) a_max: f64,
    pub(crate) s0: f64,
    pub(crate) v_cap: f64,
    /// 死結時被放行的車：通過停止線之前，不再把停著不動的來車當成會衝過來的車（見 `LabSim::break_gridlock`）。
    pub(crate) forced: bool,
    /// 路邊臨停的車（避車灣題目）：在路段中途停下來一段時間。其他車與沒有臨停的路網為 `None`。
    pub(crate) dwell: Option<Dwell>,
    /// 正在避車灣裡（不占車道，與輕型車一樣算「車道旁」那一類，後車看不到它）。
    pub(crate) bay: bool,
    /// 畫面用：往右偏離車道中心的距離（m），換車道或從避車灣匯回時從大慢慢收到 0。
    pub(crate) shift: f64,
    /// 已經被臨停車擋住過（只用來計「被擋住的車數」，每輛只算一次）。
    pub(crate) blocked_flag: bool,
}

/// 路邊臨停的進行階段。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum DwellPhase {
    /// 往停位開，要在 `stop_pos` 停下。
    Approach,
    /// 已停好，到 `until` 才走（避車灣還要等得到空檔）。
    Dwelling { until: f64 },
    /// 臨停結束，照一般車輛行駛。
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Dwell {
    /// 停位在進口路段上的位置（車頭，m）。避車灣有好幾格時，這是最前面那一格。
    pub(crate) stop_pos: f64,
    /// 這輛車實際要停的位置：直接停在車道上＝`stop_pos`；避車灣＝挑到的那一格（開始往旁邊移以後就固定）。
    pub(crate) target: f64,
    pub(crate) dwell_s: f64,
    pub(crate) phase: DwellPhase,
}

/// 路邊臨停的模擬狀態（整個路網最多一處）。
struct CurbState {
    node: usize,
    arm: usize,
    from_line_m: f64,
    per_hour: f64,
    dwell_s: f64,
    bay: bool,
    rng: SimRng,
    next_t: f64,
    /// 已經發生、還沒有車去停的臨停事件數：下一輛進外側車道的汽車去停。
    pending: u32,
    stops_done: u32,
    blocked: u32,
    finished_arm: u32,
    max_queue_arm: u32,
    /// 臨停那個來向、非臨停車的車：已通過的延滯總和與台數。
    delay_sum_arm: f64,
    delay_n_arm: u32,
    bypass: u32,
    /// 避車灣的格數；臨停那條外側車道的路段編號。
    slots: u32,
    seg: usize,
    /// 灣內已停留結束、等不到空檔超過 `BAY_YIELD_AFTER_S` 的車：它的車尾位置（每步重算），車道上的後車要在它後面停下來禮讓。
    yields: Vec<f64>,
    /// 灣滿了、沒停成而照常往前開的車數。
    skipped: u32,
    /// 被擋住的車在連鎖裡停滯的車輛秒數（每步連鎖長度 × `DT` 的總和；紅燈本來就要等的部分也在內，是上限）。
    blocked_wait_s: f64,
}

impl Veh {
    /// 輕型車與避車灣裡的車在車道旁的次車道並行：跟車與排隊只看同一類。
    pub(crate) fn lateral(&self) -> bool {
        self.kind != VehicleKind::Car || self.bay
    }
}

/// 各車種的車輛參數：(車長, 最大加速度, 靜止間距, 速度上限 m/s)。
fn kind_params(kind: VehicleKind, moto_vmax_kmh: Option<f64>) -> (f64, f64, f64, f64) {
    match kind {
        VehicleKind::Car => (VEH_LEN, IDM_A, IDM_S0, INF),
        VehicleKind::Motorcycle => (
            MOTO_LEN,
            MOTO_A,
            MOTO_S0,
            moto_vmax_kmh.map_or(INF, |v| v / 3.6),
        ),
        VehicleKind::Bicycle => (BIKE_LEN, BIKE_A, BIKE_S0, BIKE_VMAX),
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Gate {
    pub(crate) open: bool,
    pub(crate) commit: bool,
    pub(crate) cap: f64,
    pub(crate) min_gap: f64,
    /// 關閉的原因是號誌或停車標誌（不是找空檔）。
    pub(crate) hard: bool,
}

impl Gate {
    const OPEN: Gate = Gate {
        open: true,
        commit: false,
        cap: INF,
        min_gap: INF,
        hard: false,
    };
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Dec {
    pub(crate) a: f64,
    pub(crate) gate_closed: bool,
    pub(crate) gate_hard: bool,
    pub(crate) commit: bool,
    pub(crate) blocked: bool,
    pub(crate) min_gap: f64,
    pub(crate) leader_gap: f64,
    pub(crate) leader_v: f64,
}

/// 車輛畫面資料。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VehFrame {
    pub id: u32,
    pub x: f64,
    pub y: f64,
    /// 方向（度，0＝東，逆時針）。
    pub heading_deg: f64,
    pub speed: f64,
    pub accel: f64,
    pub len: f64,
    pub turn: Turn,
    /// 車種（汽車、機車、自行車）。
    #[serde(default)]
    pub kind: VehicleKind,
}

/// 單一車道的燈號。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LaneLight {
    pub arm: usize,
    pub lane: usize,
    pub aspect: Aspect,
    /// 這條車道目前只有許可式（要讓行）的動線在綠燈。
    pub permissive: bool,
}

/// 單一號誌路口的狀態。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SignalFrame {
    pub node: usize,
    pub phase: usize,
    pub stage: Stage,
    pub t_in_stage: f64,
    pub lanes: Vec<LaneLight>,
}

/// 一個畫面快照。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LabFrame {
    pub t: f64,
    pub vehicles: Vec<VehFrame>,
    pub signals: Vec<SignalFrame>,
    pub conflicts: u32,
    pub red_entries: u32,
    pub risky_gaps: u32,
    pub finished: u32,
    /// 衝突依車種拆開：[汽車之間, 涉及機車（不含自行車）, 涉及自行車]。
    #[serde(default)]
    pub conflicts_by_kind: [u32; 3],
}

pub use super::layout::{LabLayout, LayoutKind, LayoutNode, LayoutSeg};

/// 路段的繪圖分類：(種類, 路口, 來向, 車道)。
pub(crate) fn seg_layout_kind(net: &Net, s: &super::net::Seg) -> (LayoutKind, usize, usize, usize) {
    match s.kind {
        SegKind::Approach { node, arm, lane } => (LayoutKind::Approach, node, arm, lane),
        SegKind::Exit => (LayoutKind::Exit, 0, 0, 0),
        SegKind::Cross { mv } => {
            let m = &net.moves[mv];
            (LayoutKind::Cross, m.node, m.in_arm, m.in_lane)
        }
        SegKind::Ring { node, k, lane } => (LayoutKind::Ring, node, k, lane),
    }
}

/// 微觀模擬。
pub struct LabSim {
    map: LabMap,
    demand: Demand,
    pub(crate) net: Net,
    seed: u64,
    t: f64,
    acc: f64,
    pub(crate) veh: Vec<Veh>,
    next_id: u32,
    entries: Vec<Entry>,
    pub(crate) ctl: Vec<Option<SigCtl>>,
    // 每步重建的暫存
    pub(crate) by_seg: Vec<Vec<usize>>,
    rank: Vec<usize>,
    vmove: Vec<usize>,
    pub(crate) on_move: Vec<Vec<usize>>,
    // 指標
    done: Vec<VehRecord>,
    max_queue: u32,
    conflicts: u32,
    conflicts_by_kind: [u32; 3],
    red_entries: u32,
    risky_gaps: u32,
    /// 圓環環道內換車道的次數，與換進去時目標車道上有車太近的次數（只量不管，見 `note_ring_change`）。
    ring_changes: u32,
    ring_changes_risky: u32,
    overlap_active: Vec<(u32, u32)>,
    /// 同車種的前一台（同一路段、同一類車；沒有為 NONE）。
    ahead: Vec<usize>,
    arm_offset: Vec<usize>,
    /// 各來向本週期已用掉的黃燈清出名額（見 `SNEAK_PER_CYCLE`）。
    sneak_used: Vec<u8>,
    /// 除錯／測試用：記錄每次通過停止線的 (時間, 路口, 來向, 速度)。
    /// 停車標誌路口：沒完全停下就通過停止線的次數（應為 0）。
    pub(crate) stop_violations: u32,
    /// 最近一次有車通過整條路網（結束）的時間，偵測全場死結用。
    last_finish_t: f64,
    /// 死結時放行的車數（正常運作時為 0；測試用）。
    pub(crate) forced_total: u32,
    /// 號誌路口排頭車等太久被放行的次數（見 `break_signal_stuck`）。
    pub(crate) stuck_total: u32,
    pub(crate) log_conflicts: Option<Vec<String>>,
    pub(crate) log_crossings: Option<Vec<(f64, usize, usize, f64, u8, f64)>>,
    curb: Option<CurbState>,
}

impl LabSim {
    /// 建立模擬。地圖與車流會先驗證。
    pub fn new(map: &LabMap, demand: &Demand, seed: u64) -> Result<LabSim, LabError> {
        demand.validate(map)?;
        let net = Net::compile(map)?;
        let mflow = move_flows(map, &net, demand);
        let ctl = (0..map.nodes.len())
            .map(|ni| match &map.nodes[ni].control {
                Control::Signal(cfg) => Some(SigCtl::build(map, &net, ni, cfg, &mflow)),
                _ => None,
            })
            .collect();
        let mut entries = Vec::new();
        for (ei, f) in demand.flows.iter().enumerate() {
            if f.veh_per_hour <= 0.0 || map.link_of(f.node, f.arm).is_some() {
                continue;
            }
            let mut rng = SimRng::new(seed, 1000 + ei as u64);
            let rate = f.veh_per_hour / 3600.0;
            let first = -libm::log(1.0 - rng.next_f64()) / rate;
            entries.push(Entry {
                node: f.node,
                arm: f.arm,
                rate,
                next_t: first,
                rng,
                kind_rng: SimRng::new(seed, 5000 + ei as u64),
                pending: VecDeque::new(),
            });
        }
        let mut arm_offset = Vec::new();
        let mut total = 0;
        for n in &map.nodes {
            arm_offset.push(total);
            total += n.arms.len();
        }
        let nseg = net.segs.len();
        let nmv = net.moves.len();
        let curb = map.nodes.iter().enumerate().find_map(|(ni, n)| {
            n.facility.curb_stop.as_ref().map(|c| {
                let mut rng = SimRng::new(seed, 9000);
                let first = if c.per_hour > 0.0 {
                    -libm::log(1.0 - rng.next_f64()) * 3600.0 / c.per_hour
                } else {
                    INF
                };
                CurbState {
                    node: ni,
                    arm: c.arm,
                    from_line_m: c.from_line_m,
                    per_hour: c.per_hour,
                    dwell_s: c.dwell_s,
                    bay: c.bay,
                    slots: c.bay_slots,
                    seg: net.nodes[ni].in_seg[c.arm][map.nodes[ni].arms[c.arm].in_lanes.len() - 1],
                    yields: Vec::new(),
                    skipped: 0,
                    blocked_wait_s: 0.0,
                    rng,
                    next_t: first,
                    pending: 0,
                    stops_done: 0,
                    blocked: 0,
                    finished_arm: 0,
                    max_queue_arm: 0,
                    delay_sum_arm: 0.0,
                    delay_n_arm: 0,
                    bypass: 0,
                }
            })
        });
        Ok(LabSim {
            map: map.clone(),
            demand: demand.clone(),
            net,
            seed,
            t: 0.0,
            acc: 0.0,
            veh: Vec::new(),
            next_id: 1,
            entries,
            ctl,
            by_seg: vec![Vec::new(); nseg],
            rank: Vec::new(),
            vmove: Vec::new(),
            on_move: vec![Vec::new(); nmv],
            done: Vec::new(),
            max_queue: 0,
            conflicts: 0,
            conflicts_by_kind: [0; 3],
            ahead: Vec::new(),
            red_entries: 0,
            risky_gaps: 0,
            ring_changes: 0,
            ring_changes_risky: 0,
            overlap_active: Vec::new(),
            sneak_used: vec![0; total + 16],
            arm_offset,
            log_crossings: None,
            log_conflicts: None,
            stop_violations: 0,
            last_finish_t: 0.0,
            forced_total: 0,
            stuck_total: 0,
            curb,
        })
    }

    /// 死結時放行的車數（見 `break_gridlock`）。正常流量下為 0；大於 0 表示這一趟模擬曾經塞死過。
    /// 號誌路口排頭車在自己的綠燈裡等超過 `SIGNAL_STUCK_S` 而被放行的次數。
    pub fn stuck_released(&self) -> u32 {
        self.stuck_total
    }

    pub fn forced_released(&self) -> u32 {
        self.forced_total
    }

    pub fn time(&self) -> f64 {
        self.t
    }

    /// 前進 `dt` 秒（內部固定 0.1 秒步長，不足一步的餘數留到下次）。
    pub fn step(&mut self, dt: f64) {
        self.acc += dt;
        while self.acc >= DT - 1e-9 {
            self.tick();
            self.acc -= DT;
        }
    }

    /// 一次跑完 `duration_s` 秒。
    pub fn run(&mut self, duration_s: f64) {
        let steps = (duration_s / DT).round() as usize;
        for _ in 0..steps {
            self.tick();
        }
    }

    // ------------------------------------------------------------------
    // 路線
    // ------------------------------------------------------------------

    fn find_move(&self, node: usize, arm: usize, lane: usize, out: usize) -> Option<usize> {
        self.net.nodes[node].moves.iter().copied().find(|&m| {
            let mv = &self.net.moves[m];
            mv.in_arm == arm && mv.in_lane == lane && mv.out_arm == out
        })
    }

    fn build_route(
        &self,
        mut node: usize,
        mut arm: usize,
        mut lane: usize,
        hops: &[usize],
        kind: VehicleKind,
    ) -> Option<Vec<(usize, f64)>> {
        let mut route = vec![(self.net.nodes[node].in_seg[arm][lane], 0.0)];
        for (hi, &o) in hops.iter().enumerate() {
            let nn = &self.net.nodes[node];
            let turn = classify_turn(
                self.map.nodes[node].arms[arm].angle_deg,
                self.map.nodes[node].arms[o].angle_deg,
            );
            // 輕型車的特殊動線：機車二段式左轉、自行車專用道直行
            let special = match (kind, turn) {
                (VehicleKind::Motorcycle, Turn::Left) => nn.two_stage[arm],
                (VehicleKind::Bicycle, Turn::Through) => nn.bike_mv[arm],
                _ => None,
            };
            if special.is_none()
                && !self.map.nodes[node].arms[arm].in_lanes[lane]
                    .to
                    .contains(&o)
            {
                return None;
            }
            let (out_seg, out_lane);
            if let Some(sm) = special {
                let m = &self.net.moves[sm];
                if m.in_lane != lane {
                    return None;
                }
                route.push((m.seg_cross, 0.0));
                if let Special::TwoStage { b_move, box_s, .. } = m.special {
                    let b = &self.net.moves[b_move];
                    route.push((b.seg_cross, box_s));
                    out_seg = b.seg_out;
                    out_lane = b.out_lane;
                } else {
                    out_seg = m.seg_out;
                    out_lane = m.out_lane;
                }
            } else if let Some(ring) = &nn.ring {
                let n = ring.order.len();
                let pi = ring.pos_in_order[arm];
                let po = ring.pos_in_order[o];
                let nseg = (po + n - pi) % n;
                if nseg == 0 {
                    return None;
                }
                let turbo = matches!(nn.control, Control::Roundabout { turbo: true, .. });
                // 環道內不換車道：渦輪式依進口車道；一般雙車道依經過幾段（1 段走外側，多段走內側）
                let rl_fixed = if ring.lanes == 1 {
                    0
                } else if turbo {
                    lane.min(ring.lanes - 1)
                } else {
                    ring.lanes - 1
                };
                for h in 0..nseg {
                    let rl = if turbo || ring.lanes == 1 || h + 1 == nseg {
                        rl_fixed
                    } else {
                        0
                    };
                    let start = if h == 0 { ring.entry_pos[arm][rl] } else { 0.0 };
                    route.push((ring.segs[(pi + h) % n][rl], start));
                }
                let n_out = usize::from(self.map.nodes[node].arms[o].out_lanes);
                let last_rl = rl_fixed;
                out_lane = last_rl.min(n_out.saturating_sub(1));
                out_seg = nn.out_seg[o][out_lane];
            } else {
                let m = self.find_move(node, arm, lane, o)?;
                let mv = &self.net.moves[m];
                route.push((mv.seg_cross, 0.0));
                out_seg = mv.seg_out;
                out_lane = mv.out_lane;
            }
            route.push((out_seg, 0.0));
            let link = self.map.link_of(node, o);
            if hi + 1 == hops.len() {
                return link.is_none().then_some(route);
            }
            let (pn, pa) = link?;
            node = pn;
            arm = pa;
            lane = out_lane;
        }
        None
    }

    /// 從進入點抽出一串去向（每個路口一個出口來向）。
    fn draw_hops(&self, e: &mut Entry) -> Vec<usize> {
        let (mut node, mut arm) = (e.node, e.arm);
        let mut hops = Vec::new();
        for _ in 0..4 {
            let probs = out_probs(&self.map, &self.demand, node, arm);
            let u = e.rng.next_f64();
            let mut acc = 0.0;
            let mut pick = probs.last().map_or(0, |p| p.0);
            for &(o, p) in &probs {
                acc += p;
                if u < acc {
                    pick = o;
                    break;
                }
            }
            hops.push(pick);
            match self.map.link_of(node, pick) {
                Some((pn, pa)) => {
                    node = pn;
                    arm = pa;
                }
                None => break,
            }
        }
        hops
    }

    // ------------------------------------------------------------------
    // 到達與生成
    // ------------------------------------------------------------------

    fn spawn(&mut self) -> bool {
        let t = self.t;
        let mut spawned = false;
        if let Some(c) = &mut self.curb {
            while c.next_t <= t {
                c.pending = (c.pending + 1).min(3);
                c.next_t += -libm::log(1.0 - c.rng.next_f64()) * 3600.0 / c.per_hour;
            }
        }
        let mut entries = std::mem::take(&mut self.entries);
        for e in &mut entries {
            while e.next_t <= t {
                let hops = self.draw_hops(e);
                let v0f = (1.0 + V0_SD * normal(&mut e.rng)).clamp(0.8, 1.2);
                let tcf = (1.0 + TC_SD * normal(&mut e.rng)).clamp(0.7, 1.4);
                let lane_rand = e.rng.next_f64();
                let mut hops = hops;
                let kind = if self.demand.moto_share + self.demand.bike_share > 0.0 {
                    let u = e.kind_rng.next_f64();
                    if u < self.demand.moto_share {
                        VehicleKind::Motorcycle
                    } else if u < self.demand.moto_share + self.demand.bike_share {
                        VehicleKind::Bicycle
                    } else {
                        VehicleKind::Car
                    }
                } else {
                    VehicleKind::Car
                };
                // 自行車專用道只有直行：有對向來向就改走直行（沒有額外亂數）
                if kind == VehicleKind::Bicycle
                    && self.net.nodes[e.node].bike_mv[e.arm].is_some()
                    && self.map.link_of(e.node, e.arm).is_none()
                    && let Some(t) = self.net.nodes[e.node].opposite[e.arm]
                    && self.map.link_of(e.node, t).is_none()
                {
                    hops = vec![t];
                }
                e.pending.push_back(Pending {
                    t0: e.next_t,
                    hops,
                    v0f,
                    tcf,
                    lane_rand,
                    kind,
                });
                e.next_t += -libm::log(1.0 - e.rng.next_f64()) / e.rate;
            }
            // 入口一次最多放一台
            let Some(p) = e.pending.front() else { continue };
            let n_lanes = self.map.nodes[e.node].arms[e.arm].in_lanes.len();
            let mut cands: Vec<(usize, usize, Vec<(usize, f64)>)> = Vec::new();
            for l in 0..n_lanes {
                if let Some(r) = self.build_route(e.node, e.arm, l, &p.hops, p.kind) {
                    let seg = r[0].0;
                    cands.push((self.by_seg[seg].len(), l, r));
                }
            }
            let Some(best) = cands.iter().map(|c| c.0).min() else {
                // 這串去向沒有任何車道走得通：丟掉這台
                e.pending.pop_front();
                continue;
            };
            let tied: Vec<usize> = (0..cands.len()).filter(|&i| cands[i].0 == best).collect();
            let pick = tied[((p.lane_rand * tied.len() as f64) as usize).min(tied.len() - 1)];
            let route = cands.swap_remove(pick).2;
            let seg0 = route[0].0;
            let limit = self.net.segs[seg0].limit;
            let (k_len, k_a, k_s0, k_cap) = kind_params(p.kind, self.demand.moto_vmax_kmh);
            let v_des = (limit * p.v0f).min(k_cap);
            // 與入口前最後一台車的間距（同一類車）
            let (gap, lv) =
                self.last_of(seg0, p.kind != VehicleKind::Car)
                    .map_or((INF, 0.0), |u| {
                        let u = &self.veh[u];
                        (u.pos - u.len, u.v)
                    });
            if gap < IDM_S0 + 2.0 {
                continue;
            }
            let v_safe = libm::sqrt(2.0 * IDM_B * (gap - IDM_S0).max(0.0) + lv * lv);
            let v_spawn = v_des.min(v_safe);
            let p = e.pending.pop_front().unwrap_or_else(|| unreachable!());
            let first_node = e.node;
            let first_arm = e.arm;
            let out0 = p.hops[0];
            let turn = classify_turn(
                self.map.nodes[first_node].arms[first_arm].angle_deg,
                self.map.nodes[first_node].arms[out0].angle_deg,
            );
            let mut ff = 0.0;
            for &(s, start) in &route {
                let sg = &self.net.segs[s];
                ff += (sg.len - start) / (sg.vref * p.v0f).min(k_cap);
            }
            let id = self.next_id;
            self.next_id += 1;
            self.veh.push(Veh {
                id,
                route,
                ri: 0,
                pos: 0.0,
                v: v_spawn,
                a: 0.0,
                v0f: p.v0f,
                tcf: p.tcf,
                t0: p.t0,
                ff_total: ff,
                turn,
                stops: 0,
                moving: true,
                hold_until: 0.0,
                prev_blocked: false,
                prev_gate_closed: false,
                committed: false,
                t_front: INF,
                stopped_ok: false,
                wait_s: 0.0,
                last_closed: false,
                last_gap: INF,
                kind: p.kind,
                line_checked: false,
                len: k_len,
                a_max: k_a,
                s0: k_s0,
                v_cap: k_cap,
                forced: false,
                dwell: None,
                bay: false,
                shift: 0.0,
                blocked_flag: false,
            });
            // 路邊臨停：下一輛進外側車道的汽車去停（臨停事件由獨立的亂數串流產生，沒有設臨停的路網完全不經過這裡）
            if let Some(c) = &mut self.curb
                && c.pending > 0
                && p.kind == VehicleKind::Car
                && let Some(&(s0, _)) = self.veh.last().map(|v| &v.route[0])
                && let SegKind::Approach { node, arm, lane } = self.net.segs[s0].kind
                && node == c.node
                && arm == c.arm
                && lane + 1 == self.map.nodes[node].arms[arm].in_lanes.len()
            {
                c.pending -= 1;
                let stop_pos = self.net.segs[s0].len - c.from_line_m;
                if let Some(v) = self.veh.last_mut() {
                    v.dwell = Some(Dwell {
                        stop_pos,
                        target: stop_pos,
                        dwell_s: c.dwell_s,
                        phase: DwellPhase::Approach,
                    });
                }
            }
            spawned = true;
        }
        self.entries = entries;
        spawned
    }

    // ------------------------------------------------------------------
    // 每步的資料整理
    // ------------------------------------------------------------------

    /// 某路段上最後面（最靠上游）的同類車。
    fn last_of(&self, seg: usize, lateral: bool) -> Option<usize> {
        self.by_seg[seg]
            .iter()
            .rev()
            .copied()
            .find(|&u| self.veh[u].lateral() == lateral)
    }

    pub(crate) fn bucket(&mut self) {
        for l in &mut self.by_seg {
            l.clear();
        }
        for l in &mut self.on_move {
            l.clear();
        }
        let n = self.veh.len();
        self.rank.clear();
        self.rank.resize(n, 0);
        self.vmove.clear();
        self.vmove.resize(n, NONE);
        for (i, v) in self.veh.iter().enumerate() {
            let (s, _) = v.route[v.ri];
            self.by_seg[s].push(i);
            let mv = match self.net.segs[s].kind {
                SegKind::Cross { mv } => mv,
                SegKind::Approach { .. } => v
                    .route
                    .get(v.ri + 1)
                    .map_or(NONE, |&(s2, _)| self.net.seg_move[s2]),
                _ => NONE,
            };
            self.vmove[i] = mv;
            if mv != NONE {
                self.on_move[mv].push(i);
            }
        }
        let veh = &self.veh;
        for l in &mut self.by_seg {
            l.sort_by(|&a, &b| {
                veh[b]
                    .pos
                    .total_cmp(&veh[a].pos)
                    .then(veh[a].id.cmp(&veh[b].id))
            });
        }
        self.ahead.clear();
        self.ahead.resize(n, NONE);
        for l in &self.by_seg {
            let mut cnt = [0usize; 2];
            let mut last = [NONE; 2];
            for &i in l {
                let c = usize::from(self.veh[i].lateral());
                self.rank[i] = cnt[c];
                self.ahead[i] = last[c];
                cnt[c] += 1;
                last[c] = i;
            }
        }
    }

    fn presence(&self, ni: usize, ctl: &SigCtl) -> Presence {
        let np = ctl.phases.len();
        let mut p = Presence {
            call: vec![false; np],
            det: vec![false; np],
        };
        for (i, v) in self.veh.iter().enumerate() {
            let (s, _) = v.route[v.ri];
            let SegKind::Approach { node, .. } = self.net.segs[s].kind else {
                continue;
            };
            if node != ni {
                continue;
            }
            let mv = self.vmove[i];
            if mv == NONE {
                continue;
            }
            let d = self.net.segs[s].len - v.pos;
            for (pi, ph) in ctl.phases.iter().enumerate() {
                if ph.green[mv] {
                    if d <= CALL_LEN {
                        p.call[pi] = true;
                    }
                    if d <= DET_LEN {
                        p.det[pi] = true;
                    }
                }
            }
        }
        p
    }

    // ------------------------------------------------------------------
    // 一步
    // ------------------------------------------------------------------

    fn tick(&mut self) {
        let t = self.t;
        self.bucket();
        if self.spawn() {
            self.bucket();
        }
        self.break_gridlock();
        if (self.t * 10.0).round() as i64 % 10 == 0 {
            self.break_signal_stuck();
        }
        if self.curb.is_some() && self.curb_update() {
            self.bucket();
        }
        // 號誌
        for ni in 0..self.ctl.len() {
            if let Some(c) = &self.ctl[ni] {
                let pres = if c.timing == super::map::Timing::Actuated {
                    self.presence(ni, c)
                } else {
                    Presence {
                        call: vec![false; c.phases.len()],
                        det: vec![false; c.phases.len()],
                    }
                };
                if let Some(c) = &mut self.ctl[ni] {
                    c.update(DT, t + DT, &pres);
                }
            }
        }
        for ni in 0..self.ctl.len() {
            if let Some(c) = &self.ctl[ni] {
                for &m in &self.net.nodes[ni].moves {
                    if c.aspect(m) == Aspect::Green {
                        let k = self.arm_offset[ni] + self.net.moves[m].in_arm;
                        self.sneak_used[k] = 0;
                    }
                }
            }
        }
        let n = self.veh.len();
        let decs: Vec<Dec> = (0..n).map(|i| self.decide(i)).collect();
        self.apply(decs);
        self.detect_overlaps();
        self.sample_queues();
        self.t += DT;
    }

    /// 路邊臨停的每步處理（避車灣題目）。回傳 `true` 表示有車的種類（車道旁／車道上）或路段變了，要重新整理 `bucket`。
    ///
    /// 1. 臨停車：開到停位停好 → 停 `dwell_s` 秒 → 走（避車灣還要等車道上有夠大的空檔才能匯回）。
    ///    停留的秒數不算延滯（加進自由流時間）；停好之後等空檔匯回的時間算延滯。
    /// 2. 避車灣：臨停車在停位上游 `BAY_TAPER_M` 起離開車道，之後後車看不到它。
    /// 3. 被臨停車擋住的車：排在停著的臨停車後面的連鎖（慢速、間距近）算「被擋住」，每輛只計一次。
    /// 4. 繞過：被擋住、還在外側車道、速度低的車，如果旁邊車道可去它的目的地、而且有空檔，就換過去（每步最多一輛）。
    fn curb_update(&mut self) -> bool {
        let t = self.t;
        let Some(cs) = &self.curb else { return false };
        let (c_node, c_arm, c_bay) = (cs.node, cs.arm, cs.bay);
        let mut changed = false;
        // 1、2：臨停車的階段
        let mut done = 0u32;
        let mut skipped = 0u32;
        let c_slots = self.curb.as_ref().map_or(1, |c| c.slots);
        let mut yields: Vec<f64> = Vec::new();
        for i in 0..self.veh.len() {
            let Some(dw) = self.veh[i].dwell else {
                continue;
            };
            let v = &self.veh[i];
            match dw.phase {
                DwellPhase::Approach => {
                    let mut target = dw.target;
                    if c_bay && !v.bay && v.shift <= 0.0 {
                        // 還沒開始往旁邊移：挑格子（停在灣內最後面那台車的後面；灣滿了就不停，照常往前開）
                        let rear = dw.stop_pos - f64::from(c_slots - 1) * BAY_SLOT_M;
                        match self.bay_next_slot(i, dw.stop_pos, c_slots) {
                            Some(k) => target = dw.stop_pos - f64::from(k) * BAY_SLOT_M,
                            None if v.pos >= rear - BAY_TAPER_M => {
                                self.veh[i].dwell = None;
                                skipped += 1;
                                continue;
                            }
                            None => {}
                        }
                        self.veh[i].dwell = Some(Dwell { target, ..dw });
                    }
                    let v = &self.veh[i];
                    // 避車灣：走到入口、而且前方車道上的車都已經開過這一格，才開始往旁邊移；完全移出車道才算進灣（後車看不到它）
                    if c_bay
                        && !v.bay
                        && v.pos >= target - BAY_TAPER_M
                        && (v.shift > 0.0 || self.bay_entry_clear(i, target))
                    {
                        let v = &mut self.veh[i];
                        v.shift = (v.shift + LANE_SHIFT_MPS * DT).min(BAY_W);
                        if v.shift >= BAY_W {
                            v.bay = true;
                            changed = true;
                        }
                    }
                    let v = &self.veh[i];
                    if target - v.pos < 3.0 && v.v < 0.3 && (!c_bay || v.bay) {
                        self.veh[i].dwell = Some(Dwell {
                            phase: DwellPhase::Dwelling {
                                until: t + dw.dwell_s,
                            },
                            ..self.veh[i].dwell.unwrap_or(dw)
                        });
                    }
                }
                DwellPhase::Dwelling { until } => {
                    if t < until {
                        continue;
                    }
                    // 避車灣：只有灣內最前面那台能匯回（後面的車等它走）；而且車道上要有夠大的空檔
                    if c_bay && !self.bay_can_merge(i) {
                        if t >= until + BAY_YIELD_AFTER_S && self.bay_front_most(i) {
                            yields.push(v.pos - v.len);
                        }
                        continue;
                    }
                    let v = &mut self.veh[i];
                    v.ff_total += dw.dwell_s;
                    v.dwell = Some(Dwell {
                        phase: DwellPhase::Done,
                        ..dw
                    });
                    if v.bay {
                        v.bay = false;
                        v.shift = BAY_W;
                        changed = true;
                    }
                    done += 1;
                }
                DwellPhase::Done => {}
            }
        }
        if let Some(cs) = &mut self.curb {
            cs.stops_done += done;
            cs.skipped += skipped;
            cs.yields = yields;
        }
        for v in &mut self.veh {
            let settled = v.dwell.is_none_or(|d| d.phase == DwellPhase::Done);
            if v.shift > 0.0 && !v.bay && settled {
                v.shift = (v.shift - LANE_SHIFT_MPS * DT).max(0.0);
            }
        }
        // 3：被擋住的連鎖（只看臨停那個來向的外側車道，每條路段由前往後）
        let n_lanes = self.map.nodes[c_node].arms[c_arm].in_lanes.len();
        let seg = self.net.nodes[c_node].in_seg[c_arm][n_lanes - 1];
        let mut chain: Vec<usize> = Vec::new();
        let mut in_chain = vec![false; self.veh.len()];
        for &i in &self.by_seg[seg] {
            let v = &self.veh[i];
            if v.lateral() {
                continue;
            }
            let a = self.ahead[i];
            if a == NONE {
                continue;
            }
            let u = &self.veh[a];
            let gap = u.pos - u.len - v.pos;
            // 停著的臨停車：已經停好在計時的，或已經停在停位上、或在入口上游等避車灣空出來的
            let stopper = u.dwell.is_some_and(|d| match d.phase {
                DwellPhase::Dwelling { .. } => true,
                DwellPhase::Approach => u.v < 0.3 && d.target - u.pos < 3.0,
                DwellPhase::Done => false,
            });
            if (stopper || (in_chain[a] && u.v < STOP_CHAIN_V))
                && gap < STOP_CHAIN_GAP_M
                && v.v < STOP_CHAIN_V
            {
                in_chain[i] = true;
                chain.push(i);
            }
        }
        let mut newly = 0u32;
        let mut bypassed = 0u32;
        for &i in &chain {
            if !self.veh[i].blocked_flag {
                self.veh[i].blocked_flag = true;
                newly += 1;
            }
        }
        if let Some(cs) = &mut self.curb {
            cs.blocked += newly;
            cs.blocked_wait_s += DT * chain.len() as f64;
        }
        // 4：繞過（直接停在車道上的情況才會有被擋住的車；每步最多一輛）
        if n_lanes >= 2 {
            let target = n_lanes - 2;
            let tseg = self.net.nodes[c_node].in_seg[c_arm][target];
            for &i in &chain {
                let v = &self.veh[i];
                if v.ri != 0 || v.route.len() != 3 || v.dwell.is_some() {
                    continue;
                }
                let (_, _) = v.route[0];
                let SegKind::Cross { mv } = self.net.segs[v.route[1].0].kind else {
                    continue;
                };
                let out = self.net.moves[mv].out_arm;
                let Some(nm) = self.find_move(c_node, c_arm, target, out) else {
                    continue;
                };
                // 旁邊車道的空檔：前方最近的車與後方最近的車
                let (mut ahead_ok, mut behind_ok) = (true, true);
                for &u in &self.by_seg[tseg] {
                    let o = &self.veh[u];
                    if o.lateral() {
                        continue;
                    }
                    if o.pos >= v.pos {
                        let g = o.pos - o.len - v.pos;
                        if g < LANE_CHANGE_AHEAD_M + (v.v - o.v).max(0.0) {
                            ahead_ok = false;
                        }
                    } else {
                        let g = (v.pos - v.len) - o.pos;
                        if g < LANE_CHANGE_BEHIND_M + o.v {
                            behind_ok = false;
                        }
                    }
                }
                if !(ahead_ok && behind_ok) {
                    continue;
                }
                let m = &self.net.moves[nm];
                let (new_cross, new_out) = (m.seg_cross, m.seg_out);
                let v = &mut self.veh[i];
                v.route[0].0 = tseg;
                v.route[1] = (new_cross, 0.0);
                v.route[2] = (new_out, 0.0);
                v.shift = LANE_W * (n_lanes - 1 - target) as f64;
                bypassed += 1;
                changed = true;
                break;
            }
        }
        if let Some(cs) = &mut self.curb {
            cs.bypass += bypassed;
        }
        changed
    }

    /// 圓環環道內換車道（出環前從內側切到外側車道）：車剛從環道的上一段 `prev_seg` 換到下一段，兩段車道不同就算一次。
    /// 只量不管：模型裡這個換道不用等空檔（見 LAB-MODEL.md §14），這裡另外數「換進去的當下，目標車道上有沒有車太近」——
    /// 上游來車（不是要離開環道的）依 `ring_guard` 同樣的算法，到達時間小於 `SAFE_GAP_S` 秒，或目標路段上有車的車身（含 3 公尺餘裕）蓋住我的位置。
    /// 進環（進口車道接到環道）不算環內換道。
    fn note_ring_change(&mut self, i: usize, prev_seg: usize) {
        let v = &self.veh[i];
        let (cur, _) = v.route[v.ri];
        let (SegKind::Ring { lane: l0, .. }, SegKind::Ring { node, k, lane: l1 }) =
            (self.net.segs[prev_seg].kind, self.net.segs[cur].kind)
        else {
            return;
        };
        if l0 == l1 {
            return;
        }
        let ring = self.net.nodes[node]
            .ring
            .as_ref()
            .unwrap_or_else(|| unreachable!());
        let n = ring.order.len();
        let upstream_seg = ring.segs[(k + n - 1) % n][l1];
        let on_seg = |u: &Veh, s: usize| u.route[u.ri].0 == s;
        let mut risky = false;
        for (s, upstream) in [(upstream_seg, true), (cur, false)] {
            for &ui in &self.by_seg[s] {
                if ui == i {
                    continue;
                }
                let u = &self.veh[ui];
                if !on_seg(u, s) {
                    continue;
                }
                if upstream {
                    let leaves = u.route.get(u.ri + 1).is_some_and(|&(ns, _)| {
                        !matches!(self.net.segs[ns].kind, SegKind::Ring { .. })
                    });
                    if leaves {
                        continue;
                    }
                    let dist = self.net.segs[s].len - u.pos + v.pos;
                    if dist / u.v.max(V_MIN_ARRIVE) < SAFE_GAP_S {
                        risky = true;
                    }
                } else if u.pos > v.pos - v.len && u.pos - u.len < v.pos + 3.0 {
                    risky = true;
                }
            }
        }
        self.ring_changes += 1;
        if risky {
            self.ring_changes_risky += 1;
        }
    }

    /// 避車灣下一台車該停哪一格（0＝最前面那一格）：停在灣內（或正在進灣）最後面那台車的後面；灣滿了回傳 `None`。
    fn bay_next_slot(&self, i: usize, stop_pos: f64, slots: u32) -> Option<u32> {
        let v = &self.veh[i];
        let (seg, _) = v.route[v.ri];
        let mut next = 0u32;
        for &u in &self.by_seg[seg] {
            let o = &self.veh[u];
            if u == i {
                continue;
            }
            let Some(d) = o.dwell else { continue };
            if d.phase == DwellPhase::Done || !(o.bay || o.shift > 0.0) {
                continue;
            }
            let k = libm::round((stop_pos - d.target) / BAY_SLOT_M).max(0.0) as u32;
            next = next.max(k + 1);
        }
        (next < slots).then_some(next)
    }

    /// 灣內（或正在進灣）沒有別的臨停車在這輛車的前面。
    fn bay_front_most(&self, i: usize) -> bool {
        let v = &self.veh[i];
        let (seg, _) = v.route[v.ri];
        !self.by_seg[seg].iter().any(|&u| {
            let o = &self.veh[u];
            u != i && o.bay && o.pos > v.pos
        })
    }

    /// 臨停車要進避車灣：車道上、在它前面的車（還在車道上的）都已經開過這一格（車尾過了停位），灣前才是空的。
    fn bay_entry_clear(&self, i: usize, target: f64) -> bool {
        let v = &self.veh[i];
        let (seg, _) = v.route[v.ri];
        self.by_seg[seg].iter().all(|&u| {
            let o = &self.veh[u];
            u == i || o.pos <= v.pos || o.bay || (!o.lateral() && o.pos - o.len >= target + 0.5)
        })
    }

    /// 避車灣裡的臨停車能不能匯回車道：車道上最近的後車離車尾夠遠、前方車長範圍內沒有車。
    fn bay_can_merge(&self, i: usize) -> bool {
        if !self.bay_front_most(i) {
            return false;
        }
        let v = &self.veh[i];
        let (seg, _) = v.route[v.ri];
        for &u in &self.by_seg[seg] {
            let o = &self.veh[u];
            if o.lateral() {
                continue;
            }
            if o.pos <= v.pos - v.len {
                // 後車
                let g = (v.pos - v.len) - o.pos;
                if g < BAY_MERGE_MIN_M + o.v * BAY_MERGE_T_S {
                    return false;
                }
            } else if o.pos - o.len < v.pos + 3.0 {
                // 前方或並排的車占到我要進入的位置
                return false;
            }
        }
        true
    }

    /// 全場死結的處理：車流量調得很大時，停車再開的路口可能四個來向的排頭車都在等對向的空檔，
    /// 而對向的直行車又排在對向的左轉排頭車後面，沒有人能走。模型原本沒有「強行通過」，會永遠停住。
    /// 這裡偵測「場內有車、已經 `GRIDLOCK_S` 秒沒有任何車通過整條路網」，把非號誌路口裡已經等了
    /// `GRIDLOCK_WAIT_S` 秒以上的排頭車中等最久的一輛放行（強行左轉）；放行後它不再把停著不動的來車算進空檔，
    /// 還在動的來車照常要讓；衝突照樣由 `detect_overlaps` 計數。正常流量下不會觸發（`forced_total` 為 0，有測試鎖住）。
    fn break_gridlock(&mut self) {
        let again = self.forced_total > 0;
        let (idle_s, wait_s) = if again {
            (GRIDLOCK_S_AGAIN, GRIDLOCK_WAIT_S_AGAIN)
        } else {
            (GRIDLOCK_S, GRIDLOCK_WAIT_S)
        };
        if self.veh.len() < GRIDLOCK_MIN_VEH || self.t - self.last_finish_t < idle_s {
            return;
        }
        let mut best: Option<(f64, usize)> = None;
        for i in 0..self.veh.len() {
            let v = &self.veh[i];
            if self.rank[i] != 0 || v.forced || v.wait_s < wait_s {
                continue;
            }
            let (seg, _) = v.route[v.ri];
            let SegKind::Approach { node, .. } = self.net.segs[seg].kind else {
                continue;
            };
            if matches!(
                self.net.nodes[node].control,
                Control::Signal(_) | Control::Roundabout { .. }
            ) {
                continue;
            }
            if best.is_none_or(|(w, _)| v.wait_s > w) {
                best = Some((v.wait_s, i));
            }
        }
        if let Some((_, i)) = best {
            self.veh[i].forced = true;
            self.forced_total += 1;
        }
        // 放行一輛之後等 `GRIDLOCK_RETRY_S` 秒，還是沒有車通過再放下一輛
        self.last_finish_t = self.t - idle_s + GRIDLOCK_RETRY_S;
    }

    /// 號誌路口的互等死結：排頭車在自己的綠燈裡連續等超過 `SIGNAL_STUCK_S`（約兩個以上週期）就放行最久的那一輛
    /// （每個路口同時最多一輛）。放行的車不把停著的來車算進空檔（`guard` 的 `forced` 規則），還在動的來車照常要讓。
    fn relief(&self, node: usize) -> bool {
        matches!(&self.net.nodes[node].control, Control::Signal(c) if c.relief)
    }

    fn break_signal_stuck(&mut self) {
        let mut busy = vec![false; self.net.nodes.len()];
        let mut best: Vec<Option<(f64, usize)>> = vec![None; self.net.nodes.len()];
        for i in 0..self.veh.len() {
            let v = &self.veh[i];
            let (seg, _) = v.route[v.ri];
            let SegKind::Approach { node, .. } = self.net.segs[seg].kind else {
                continue;
            };
            if v.forced {
                busy[node] = true;
                continue;
            }
            let Some(ctl) = self.ctl[node].as_ref() else {
                continue;
            };
            if !self.relief(node) {
                continue;
            }
            let mv = self.vmove[i];
            if self.rank[i] != 0
                || mv == NONE
                || v.wait_s < SIGNAL_STUCK_S
                || ctl.aspect(mv) != Aspect::Green
            {
                continue;
            }
            if best[node].is_none_or(|(w, _)| v.wait_s > w) {
                best[node] = Some((v.wait_s, i));
            }
        }
        for node in 0..best.len() {
            if !busy[node]
                && let Some((_, i)) = best[node]
            {
                self.veh[i].forced = true;
                self.stuck_total += 1;
            }
        }
    }

    fn arm_of_seg(&self, seg: usize) -> usize {
        match self.net.segs[seg].kind {
            SegKind::Approach { arm, .. } => arm,
            _ => NONE,
        }
    }

    fn need_stop(&self, node: usize, arm: usize) -> bool {
        if arm == NONE {
            return false;
        }
        match self.net.nodes[node].control {
            Control::AllWayStop => true,
            Control::TwoWayStop => self.net.nodes[node].minor[arm],
            _ => false,
        }
    }

    /// 找前車：回傳 (車頭到前車車尾的距離, 前車速度)。
    pub(crate) fn leader(&self, vi: usize) -> (f64, f64) {
        let v = &self.veh[vi];
        let (seg, _) = v.route[v.ri];
        let a = self.ahead[vi];
        if a != NONE {
            let u = &self.veh[a];
            return (u.pos - u.len - v.pos, u.v);
        }
        let lat = v.lateral();
        let mut dist = self.net.segs[seg].len - v.pos;
        let mut prev = seg;
        let mut k = v.ri + 1;
        while k < v.route.len() && dist < LOOKAHEAD {
            let (s2, start2) = v.route[k];
            let mut best = (INF, 0.0);
            let cross_all = &self.net.lane_crosses[prev];
            let cands: &[usize] = if matches!(self.net.segs[s2].kind, SegKind::Cross { .. })
                && !cross_all.is_empty()
            {
                cross_all
            } else {
                std::slice::from_ref(&s2)
            };
            for &c in cands {
                if let Some(ui) = self.last_of(c, lat) {
                    let u = &self.veh[ui];
                    let st = if c == s2 { start2 } else { 0.0 };
                    let g = dist + (u.pos - u.len - st);
                    if g < best.0 {
                        best = (g, u.v);
                    }
                }
            }
            if best.0 < INF {
                return best;
            }
            dist += self.net.segs[s2].len - start2;
            prev = s2;
            k += 1;
        }
        (INF, 0.0)
    }

    fn desired(&self, seg: usize, v0f: f64, cap: f64) -> f64 {
        let s = &self.net.segs[seg];
        match s.kind {
            SegKind::Approach { .. } | SegKind::Exit => s.limit * v0f,
            _ => s.limit * v0f.min(1.0),
        }
        .min(cap)
    }

    /// 這台車到「自己的停止線」還有多遠（汽車的停止線在輕型車之後 `stop_off` 公尺）。
    pub(crate) fn d_line(&self, vi: usize) -> f64 {
        let v = &self.veh[vi];
        let (seg, _) = v.route[v.ri];
        let off = if v.lateral() {
            0.0
        } else {
            self.net.stop_off[seg]
        };
        self.net.segs[seg].len - v.pos - off
    }

    /// 前方各路段速限（含閘門限速）決定的目前容許速度。
    fn v_allowed(&self, vi: usize, cap: f64) -> f64 {
        let v = &self.veh[vi];
        let (seg, _) = v.route[v.ri];
        let mut va = self.desired(seg, v.v0f, v.v_cap);
        let mut dist = self.net.segs[seg].len - v.pos;
        if cap < INF {
            va = va.min(libm::sqrt(cap * cap + 2.0 * IDM_B * dist.max(0.0)));
        }
        let mut k = v.ri + 1;
        // 黃燈已承諾通過的車（煞不住）不再為了後面動線的速度上限提早減速，否則會在紅燈初期才到停止線；
        // 進路口後仍受路口內動線的速度上限約束（見下一段的 `desired`）
        let skip_ahead = v.committed && matches!(self.net.segs[seg].kind, SegKind::Approach { .. });
        while !skip_ahead && k < v.route.len() && dist < 150.0 {
            let (s2, start2) = v.route[k];
            let lim = self.desired(s2, v.v0f, v.v_cap);
            va = va.min(libm::sqrt(lim * lim + 2.0 * IDM_B * dist.max(0.0)));
            dist += self.net.segs[s2].len - start2;
            k += 1;
        }
        va
    }

    fn at_line(&self, ui: usize) -> bool {
        let u = &self.veh[ui];
        let (s, _) = u.route[u.ri];
        matches!(self.net.segs[s].kind, SegKind::Approach { .. })
            && self.d_line(ui) < 3.5
            && u.v < 2.0
    }

    /// 對向左轉車是否擋住視線：對向來向有停著、等著左轉的車。
    fn view_blocked(&self, node: usize, arm: usize) -> bool {
        let Some(opp) = self.net.nodes[node].opposite[arm] else {
            return false;
        };
        for &s in &self.net.nodes[node].in_seg[opp] {
            if let Some(&ui) = self.by_seg[s].iter().find(|&&u| !self.veh[u].lateral()) {
                let u = &self.veh[ui];
                let mv = self.vmove[ui];
                if mv != NONE
                    && self.net.moves[mv].turn == Turn::Left
                    && u.v < 1.0
                    && self.net.segs[s].len - u.pos < 15.0
                {
                    return true;
                }
            }
        }
        false
    }

    /// 讓行檢查（空檔接受／先到先走）。回傳 (可以走, 實際最小空檔)。
    fn guard(&self, vi: usize, mv: usize, d: f64, sneak: bool) -> (bool, f64) {
        let relief = self.relief(self.net.moves[mv].node);
        let tc_cap = if sneak { SNEAK_TC } else { INF };
        let v = &self.veh[vi];
        let m = &self.net.moves[mv];
        let node = m.node;
        let sig = self.ctl[node].as_ref();
        let t_v = if d <= 0.5 || v.v < 0.1 {
            0.0
        } else {
            d / v.v.max(1.0)
        };
        let impat = 1.0 - (IMPATIENCE_PER_S * v.wait_s).min(IMPATIENCE_MAX);
        let offset = m.turn == Turn::Left
            && self.map.nodes[node].arms[m.in_arm].left_mode == LeftMode::Offset;
        let blind = m.turn == Turn::Left && !offset && self.view_blocked(node, m.in_arm);
        let mut ok = true;
        let mut min_gap = INF;
        let v_cross = self.net.segs[m.seg_cross].limit;
        // 號誌路口的飢餓救濟：對方（我有優先、它要等我的空檔）的排頭車已經在綠燈裡等超過 STARVE_S、而且比我等得久，我先讓它。
        // 飽和時對向直行車流不間斷，許可式左轉永遠等不到空檔（過飽和一小時 0 輛通過），整條車道與前方連接段跟著塞死。
        // 只對「還在接近、還沒排到停止線」的車生效：兩邊的排頭車都在停止線時，仍照先到先走（t_front）排序，不會互相讓。
        if let Some(s) = sig
            && !self.at_line(vi)
            && relief
        {
            for c in &m.confs {
                if c.rel != Rel::Free || s.aspect(c.other) != Aspect::Green {
                    continue;
                }
                let yields_to_me = self.net.moves[c.other]
                    .confs
                    .iter()
                    .any(|x| x.other == mv && matches!(x.rel, Rel::Gap(_)));
                if yields_to_me
                    && self.on_move[c.other].iter().any(|&ui| {
                        let u = &self.veh[ui];
                        self.at_line(ui) && u.wait_s > STARVE_S && u.wait_s > v.wait_s
                    })
                {
                    ok = false;
                }
            }
        }
        for c in &m.confs {
            if c.rel == Rel::Free {
                continue;
            }
            if let Some(s) = sig
                && s.aspect(c.other) == Aspect::Red
            {
                continue;
            }
            // 自己從目前位置通過衝突點（含車長）需要的時間，再加安全餘裕
            let t_clear = time_to_cover(c.s_self + v.len, v.v, v_cross, v.a_max) + CLEAR_MARGIN_S;
            for &ui in &self.on_move[c.other] {
                if ui == vi {
                    continue;
                }
                let u = &self.veh[ui];
                let (us, _) = u.route[u.ri];
                let in_zone = matches!(self.net.segs[us].kind, SegKind::Cross { .. });
                let t_u;
                if in_zone {
                    if u.pos - u.len > c.s_other + 1.0 {
                        continue;
                    }
                    t_u = if u.pos >= c.s_other {
                        0.0
                    } else {
                        time_to_cover(c.s_other - u.pos, u.v, self.net.segs[us].limit, u.a_max)
                    };
                } else {
                    let du = self.net.segs[us].len - u.pos;
                    if du > LOOKAHEAD {
                        continue;
                    }
                    // 合流的先到先走：對方排頭車已經等超過 STARVE_S、而且比我等得久，我先讓它（來車不能永遠擋住合流的排頭車）
                    if matches!(c.rel, Rel::Fcfs)
                        && relief
                        && !self.at_line(vi)
                        && self.at_line(ui)
                        && u.wait_s > STARVE_S
                        && u.wait_s > v.wait_s
                    {
                        ok = false;
                        continue;
                    }
                    // 停著的車：排在別人後面、或自己的閘門也關著，短時間不會到達（避免兩邊互等）
                    let stop_follower = self.rank[ui] > 0
                        && self.need_stop(self.net.moves[mv].node, self.arm_of_seg(us));
                    if u.v < 0.5 && ((u.last_closed && sig.is_none()) || stop_follower) {
                        continue;
                    }
                    // 號誌路口：停著、而且排在別人後面的車，不會比排頭車更早到衝突點；排頭車自己會被檢查。
                    // 不這樣算的話，過飽和時兩個進口道的排隊互相當成來車，全部卡在綠燈前（2026-12-17 中正路 200% 重現）
                    if u.v < 0.5 && sig.is_some() && relief && self.rank[ui] > 0 {
                        continue;
                    }
                    // 死結時被放行的車：停著不動的來車不算（它們也在等別人，不會真的衝過來）；
                    // 還在動的來車與已經進到路口裡的車照常要讓
                    // 號誌路口等超過 STARVE_S 的排頭車也一樣，但只對「穿越」的空檔衝突（Gap）：
                    // 合流（先到先走）的兩邊若同時起步，會在同一條出口車道重疊
                    if (v.forced
                        || (sig.is_some()
                            && v.wait_s > STARVE_S
                            && matches!(c.rel, Rel::Gap(_))
                            && relief))
                        && u.v < 0.5
                    {
                        continue;
                    }
                    // 搶尾：對向車若看到黃燈／紅燈而會停下（未承諾通過），就不算來車
                    if sneak && !u.committed {
                        continue;
                    }
                    let vmax = (self.net.segs[us].limit * u.v0f.min(1.0)).min(u.v_cap);
                    t_u = time_to_cover(du + c.s_other, u.v, vmax, u.a_max);
                }
                match c.rel {
                    Rel::Gap(tc) => {
                        let g = t_u - t_v;
                        min_gap = min_gap.min(g);
                        let hidden = (blind
                            && self.net.moves[c.other].turn == Turn::Through
                            && hash01(self.seed, u64::from(v.id), u64::from(u.id)) < P_HIDDEN)
                            // 一般路口的右轉死角：沒看到直行自行車（護島路口看得到）
                            || (self.net.moves[c.other].special == Special::Bike
                                && !self.map.nodes[node].facility.protected_corner
                                && hash01(
                                    self.seed ^ 0xB1C7_0000,
                                    u64::from(v.id),
                                    u64::from(u.id),
                                ) < P_BIKE_BLIND);
                        let tc_eff = ((tc * v.tcf - if offset { OFFSET_TC_REDUCE } else { 0.0 })
                            * impat)
                            .min(tc_cap)
                            .max(t_clear);
                        if !hidden && g < tc_eff {
                            ok = false;
                        }
                    }
                    Rel::Fcfs => {
                        if in_zone {
                            ok = false;
                        } else if v.forced && u.v < 0.5 {
                            // 被放行的車：停著不動的來車不算（它們也在互等）
                        } else if self.at_line(ui) {
                            if (u.t_front, u.id) < (v.t_front, v.id) {
                                ok = false;
                            }
                        } else if t_u - t_v < TC_MERGE {
                            ok = false;
                        }
                    }
                    Rel::MergeYield(tc) => {
                        // 對方已在路口裡就等；還在進口道上，只有「正在動」且比我早到合流點才等，
                        // 停著等對向空檔的不算（它自己都還走不了，不能讓它擋住後面的車）
                        if in_zone || (u.v >= 0.5 && t_u - t_v < tc) {
                            ok = false;
                        }
                    }
                    Rel::MergeFirst => {
                        if in_zone {
                            ok = false;
                        }
                    }
                    Rel::Free => {}
                }
            }
        }
        (ok, min_gap)
    }

    fn ring_guard(&self, vi: usize, d: f64) -> (bool, f64) {
        let v = &self.veh[vi];
        let (seg, _) = v.route[v.ri];
        let SegKind::Approach { node, .. } = self.net.segs[seg].kind else {
            return (true, INF);
        };
        let (s_next, s_e) = v.route[v.ri + 1];
        let SegKind::Ring { k, lane, .. } = self.net.segs[s_next].kind else {
            return (true, INF);
        };
        let ring = self.net.nodes[node]
            .ring
            .as_ref()
            .unwrap_or_else(|| unreachable!());
        let n = ring.order.len();
        let prev = ring.segs[(k + n - 1) % n][lane];
        let t_v = if d <= 0.5 || v.v < 0.1 {
            0.0
        } else {
            d / v.v.max(1.0)
        };
        let impat = 1.0 - (IMPATIENCE_PER_S * v.wait_s).min(IMPATIENCE_MAX);
        let tc = TC_ROUNDABOUT * v.tcf * impat;
        let mut ok = true;
        let mut min_gap = INF;
        for (s, upstream) in [(prev, true), (s_next, false)] {
            for &ui in &self.by_seg[s] {
                let u = &self.veh[ui];
                // 上游車若在這個來向的駛離點就離開環道，不會經過我的進入點，不必讓
                if upstream
                    && u.route.get(u.ri + 1).is_some_and(|&(ns, _)| {
                        !matches!(self.net.segs[ns].kind, SegKind::Ring { .. })
                    })
                {
                    continue;
                }
                let dist = if upstream {
                    self.net.segs[s].len - u.pos + s_e
                } else if u.pos < s_e {
                    s_e - u.pos
                } else if u.pos - u.len < s_e + 3.0 {
                    // 前車剛通過進入點、車尾還在進入區：實體上佔著，不能進
                    ok = false;
                    continue;
                } else {
                    continue;
                };
                let g = dist / u.v.max(V_MIN_ARRIVE) - t_v;
                min_gap = min_gap.min(g);
                if g < tc {
                    ok = false;
                }
            }
        }
        // 同一個進入點的並排進口車道：先到停止線的先進，後到的等（避免兩車同時併入同一環道位置）
        for (oi, o) in self.veh.iter().enumerate() {
            if oi == vi || o.ri + 1 >= o.route.len() || o.route[o.ri + 1].0 != s_next {
                continue;
            }
            let d_o = self.net.segs[o.route[o.ri].0].len - o.pos;
            if d_o < 15.0 && (d_o < d - 0.01 || ((d_o - d).abs() <= 0.01 && oi < vi)) {
                ok = false;
            }
        }
        (ok, min_gap)
    }

    pub(crate) fn gate(&self, vi: usize) -> Gate {
        let v = &self.veh[vi];
        let (seg, _) = v.route[v.ri];
        // 機車二段式左轉：在待轉區（第一段終點）等橫向直行綠燈
        if let SegKind::Cross { mv } = self.net.segs[seg].kind
            && let Special::TwoStage { b_move, .. } = self.net.moves[mv].special
            && v.ri + 1 < v.route.len()
        {
            let node = self.net.moves[mv].node;
            let green = self.ctl[node]
                .as_ref()
                .is_some_and(|c| c.aspect(b_move) == Aspect::Green);
            return if green {
                Gate::OPEN
            } else {
                Gate {
                    open: false,
                    commit: false,
                    cap: INF,
                    min_gap: INF,
                    hard: true,
                }
            };
        }
        let SegKind::Approach { node, arm, .. } = self.net.segs[seg].kind else {
            return Gate::OPEN;
        };
        if v.ri + 1 >= v.route.len() {
            return Gate::OPEN;
        }
        let front = self.rank[vi] == 0;
        if !front && !matches!(self.net.nodes[node].control, Control::Signal(_)) {
            return Gate::OPEN;
        }
        let d = self.d_line(vi);
        let nn = &self.net.nodes[node];
        let (next, _) = v.route[v.ri + 1];
        let mv = self.net.seg_move[next];
        let can_stop = v.v < 0.5 || v.v * v.v / (2.0 * d.max(0.01)) <= B_STOP;
        // 已接受空檔、正在起步的車（上一步閘門是開的、已經在動、離停止線很近）不再因為對向又來一輛車而半路煞停：
        // 真實駕駛接受空檔後會繼續走完，不會在停止線前反悔（否則許可式左轉車會一直卡在共用車道頭）
        let rolling = !v.last_closed
            && v.v > 0.2
            && v.v < 4.0
            && d < 6.0
            && mv != NONE
            && self.net.moves[mv].turn == Turn::Left;
        // 不堵路口：出口段入口處沒有空間就不進去
        // 路口淨空（號誌路口、飢餓救濟開著時）：已經在路口方框裡、要去同一條出口車道的車也要算進去，
        // 出口段（含連接段）剩下的空間容不下它們加上我，綠燈也不進方框，停在停止線後
        let relief_node = matches!(nn.control, Control::Signal(_)) && self.relief(node);
        let box_full = v.route.get(v.ri + 2).is_some_and(|&(es, _)| {
            self.by_seg[es].last().is_some_and(|&ui| {
                let reserved = if matches!(nn.control, Control::Signal(_)) && self.relief(node) {
                    nn.moves
                        .iter()
                        .filter(|&&m| self.net.moves[m].seg_out == es)
                        .map(|&m| self.on_move[m].len())
                        .sum::<usize>() as f64
                } else {
                    0.0
                };
                // 出口段有排隊（任何一輛停著）時，最後一輛還在動也不算有空間：它很快就會停在排隊尾端
                let queued = self.by_seg[es].iter().any(|&u| self.veh[u].v < 2.0);
                self.veh[ui].pos - self.veh[ui].len < v.len + 1.0 + reserved * (v.len + 1.5)
                    && (self.veh[ui].v < 2.0 || (reserved > 0.0 || relief_node) && queued)
            })
        });
        let closed = |min_gap: f64| Gate {
            open: false,
            commit: false,
            cap: INF,
            min_gap,
            hard: true,
        };
        match &nn.control {
            Control::Signal(_) => {
                let ctl = self.ctl[node].as_ref().unwrap_or_else(|| unreachable!());
                let asp = ctl.aspect(mv);
                if v.committed {
                    return Gate::OPEN;
                }
                if asp == Aspect::Yellow && front && v.v < 1.0 && d < 3.0 {
                    // 許可式左轉的「搶尾」：已在停止線等候的左轉車，黃燈初期可用較短空檔通過
                    let permissive = self.net.moves[mv].turn == Turn::Left
                        && self.net.moves[mv]
                            .confs
                            .iter()
                            .any(|c| matches!(c.rel, Rel::Gap(_)));
                    // 從停止線起步要在黃燈結束前越線（否則變成紅燈闖入）
                    let t_reach = libm::sqrt(2.0 * d.max(0.0) / IDM_A) + REACT_FOLLOW;
                    if permissive
                        && ctl.t_in + t_reach <= ctl.yellow_of_current()
                        && self.sneak_used[self.arm_offset[node] + arm] < SNEAK_PER_CYCLE
                    {
                        let (ok, g) = self.guard(vi, mv, d, true);
                        if ok {
                            return Gate {
                                min_gap: g,
                                ..Gate::OPEN
                            };
                        }
                    }
                }
                if asp != Aspect::Green {
                    if can_stop {
                        return closed(INF);
                    }
                    return Gate {
                        commit: true,
                        ..Gate::OPEN
                    };
                }
                if !front {
                    return Gate::OPEN;
                }
                if box_full {
                    return closed(INF);
                }
                if d < 40.0 {
                    let (ok, g) = self.guard(vi, mv, d, false);
                    return Gate {
                        open: ok || (rolling && g > ROLLING_MIN_GAP_S),
                        min_gap: g,
                        ..Gate::OPEN
                    };
                }
                Gate::OPEN
            }
            Control::AllWayStop | Control::TwoWayStop => {
                if self.need_stop(node, arm) && !v.stopped_ok {
                    return closed(INF);
                }
                if box_full {
                    return closed(INF);
                }
                if d < 40.0 {
                    let (ok, g) = self.guard(vi, mv, d, false);
                    return Gate {
                        open: ok,
                        min_gap: g,
                        ..Gate::OPEN
                    };
                }
                Gate::OPEN
            }
            Control::TwoWayYield => {
                if box_full {
                    return closed(INF);
                }
                let cap = if nn.minor[arm] { SPEED_YIELD } else { INF };
                if d < 40.0 {
                    let (ok, g) = self.guard(vi, mv, d, false);
                    return Gate {
                        open: ok,
                        cap,
                        min_gap: g,
                        commit: false,
                        hard: false,
                    };
                }
                Gate { cap, ..Gate::OPEN }
            }
            Control::Uncontrolled => {
                if box_full {
                    return closed(INF);
                }
                Gate {
                    cap: SPEED_CAUTION,
                    ..Gate::OPEN
                }
            }
            Control::Roundabout { .. } => {
                if d < 40.0 {
                    let (ok, g) = self.ring_guard(vi, d);
                    return Gate {
                        open: ok,
                        min_gap: g,
                        ..Gate::OPEN
                    };
                }
                Gate::OPEN
            }
        }
    }

    pub(crate) fn decide(&self, vi: usize) -> Dec {
        let v = &self.veh[vi];
        let g = self.gate(vi);
        let (gap, lv) = self.leader(vi);
        let d = self.d_line(vi);
        let v0 = self.v_allowed(vi, g.cap).max(0.1);
        let idm = |gap: f64, lv: f64| -> f64 {
            let r = v.v / v0;
            let free = 1.0 - r * r * r * r;
            if gap < INF {
                let s_star = v.s0
                    + (v.v * IDM_T + v.v * (v.v - lv) / (2.0 * libm::sqrt(v.a_max * IDM_B)))
                        .max(0.0);
                v.a_max * (free - (s_star / gap.max(0.1)).powi(2))
            } else {
                v.a_max * free
            }
        };
        let mut a = idm(gap, lv);
        // 閘門關著：停止線是一個靜止的障礙物，與前車各算一次，取較保守的
        if !g.open {
            a = a.min(idm(d + v.s0 - 0.5, 0.0));
        }
        // 路邊臨停：停位是一個靜止的障礙物；停好之後保持不動
        let mut dwelling = false;
        if let Some(dw) = &v.dwell {
            match dw.phase {
                DwellPhase::Approach => {
                    // 避車灣被前一輛臨停車占著時，後來的車在入口上游等（不開到停位旁邊，否則前一輛匯不回車道）
                    a = a.min(idm((dw.target - v.pos).max(0.0) + v.s0 - 0.5, 0.0));
                }
                DwellPhase::Dwelling { .. } => {
                    a = if v.v > 0.0 { -A_BRAKE_MAX } else { 0.0 };
                    dwelling = true;
                }
                DwellPhase::Done => {}
            }
        }
        // 避車灣：灣內有車停留結束、等不到空檔時，車道上來不及錯過的後車在它車尾後面停下來禮讓
        if let Some(cs) = &self.curb
            && !cs.yields.is_empty()
            && !v.lateral()
            && v.route[v.ri].0 == cs.seg
        {
            for &y in &cs.yields {
                let d = y - BAY_MERGE_MIN_M - v.pos;
                if d > 0.0 && d > v.v * v.v / 7.0 {
                    a = a.min(idm(d + v.s0 - 0.5, 0.0));
                }
            }
        }
        let a = a.clamp(-A_BRAKE_MAX, v.a_max);
        let blocked = !g.open || dwelling || (gap < v.s0 + 1.0 && lv <= 0.5);
        Dec {
            a,
            gate_closed: !g.open,
            gate_hard: !g.open && g.hard,
            commit: g.commit,
            blocked,
            min_gap: g.min_gap,
            leader_gap: gap,
            leader_v: lv,
        }
    }

    fn apply(&mut self, decs: Vec<Dec>) {
        let t = self.t;
        let mut finished: Vec<usize> = Vec::new();
        for (i, dec) in decs.iter().enumerate() {
            let rank0 = self.rank[i];
            let (seg0, _) = self.veh[i].route[self.veh[i].ri];
            let d0 = self.d_line(i);
            let on_approach = matches!(self.net.segs[seg0].kind, SegKind::Approach { .. });
            let (node0, arm0) = match self.net.segs[seg0].kind {
                SegKind::Approach { node, arm, .. } => (node, arm),
                _ => (NONE, NONE),
            };
            let need_stop = on_approach && self.need_stop(node0, arm0);
            let v = &mut self.veh[i];
            // 前線狀態
            if on_approach && rank0 == 0 {
                if d0 < 3.5 && v.v < 2.0 && v.t_front == INF {
                    v.t_front = t;
                }
                if need_stop && d0 < 3.0 && v.v < 0.3 {
                    v.stopped_ok = true;
                }
                if dec.gate_closed && d0 < 5.0 && v.v < 0.5 {
                    v.wait_s += DT;
                }
                if dec.min_gap < INF {
                    v.last_gap = dec.min_gap;
                }
            }
            if on_approach && dec.commit {
                v.committed = true;
            }
            // 起步反應
            if v.v < 0.1 && v.prev_blocked && !dec.blocked {
                v.hold_until = t + if v.prev_gate_closed {
                    REACT_GREEN
                } else {
                    REACT_FOLLOW
                };
            }
            v.prev_blocked = dec.blocked;
            v.prev_gate_closed = dec.gate_hard;
            v.last_closed = dec.gate_closed;
            let a = if v.v < 0.1 && t < v.hold_until {
                0.0
            } else {
                dec.a
            };
            let v_new = (v.v + a * DT).max(0.0);
            let mut adv = if v_new == 0.0 && a < 0.0 {
                v.v * v.v / (2.0 * -a)
            } else {
                (v.v + v_new) / 2.0 * DT
            };
            let mut v_new = v_new;
            if dec.leader_gap < INF {
                let cap = (dec.leader_gap + dec.leader_v * DT - 0.1).max(0.0);
                if adv > cap {
                    adv = cap;
                    v_new = v_new.min(adv / DT);
                }
            }
            v.a = (v_new - v.v) / DT;
            v.v = v_new;
            v.pos += adv;
            // 停車次數
            if v.moving && v.v < 0.3 {
                v.moving = false;
                v.stops += 1;
            } else if !v.moving && v.v > 1.5 {
                v.moving = true;
            }
            // 停止線後退的路口：汽車越過「自己的」停止線就檢查燈號（輕型車與其他路口在進口終點檢查）
            let off0 = self.net.stop_off[seg0];
            if on_approach && off0 > 0.0 && !self.veh[i].lateral() && !self.veh[i].line_checked {
                let rem = self.net.segs[seg0].len - self.veh[i].pos - off0;
                if rem <= 0.0 {
                    self.veh[i].line_checked = true;
                    let mv = self.vmove[i];
                    if let (Some(c), true) = (&self.ctl[node0], mv != NONE)
                        && c.aspect(mv) == Aspect::Red
                    {
                        self.red_entries += 1;
                    }
                }
            }
            // 換路段
            loop {
                let (s, _) = self.veh[i].route[self.veh[i].ri];
                let len = self.net.segs[s].len;
                if self.veh[i].pos < len {
                    break;
                }
                if self.veh[i].ri + 1 >= self.veh[i].route.len() {
                    finished.push(i);
                    break;
                }
                // 通過停止線
                if let SegKind::Approach { node, arm, .. } = self.net.segs[s].kind {
                    let mv = self.vmove[i];
                    if let Some(l) = &mut self.log_crossings {
                        let (code, tin) = match (&self.ctl[node], mv) {
                            (Some(c), m) if m != NONE => (
                                match c.aspect(m) {
                                    Aspect::Green => 0,
                                    Aspect::Yellow => 1,
                                    Aspect::Red => 2,
                                },
                                c.t_in,
                            ),
                            _ => (3, 0.0),
                        };
                        l.push((t, node, arm, self.veh[i].v, code, tin));
                    }
                    if let (Some(c), true) = (&self.ctl[node], mv != NONE)
                        && c.aspect(mv) == Aspect::Red
                        && !(self.net.stop_off[s] > 0.0 && !self.veh[i].lateral())
                    {
                        self.red_entries += 1;
                    }
                    if let (Some(c), true) = (&self.ctl[node], mv != NONE)
                        && c.aspect(mv) == Aspect::Yellow
                        && self.net.moves[mv].turn == Turn::Left
                        && self.veh[i].wait_s > 0.0
                    {
                        let k = self.arm_offset[node] + arm;
                        self.sneak_used[k] = self.sneak_used[k].saturating_add(1);
                    }
                    if self.need_stop(node, self.arm_of_seg(s)) && !self.veh[i].stopped_ok {
                        self.stop_violations += 1;
                    }
                    if self.veh[i].last_gap < SAFE_GAP_S {
                        self.risky_gaps += 1;
                    }
                    let v = &mut self.veh[i];
                    v.committed = false;
                    v.forced = false;
                    v.line_checked = false;
                    v.stopped_ok = false;
                    v.t_front = INF;
                    v.wait_s = 0.0;
                    v.last_gap = INF;
                }
                let v = &mut self.veh[i];
                v.pos -= len;
                v.ri += 1;
                v.pos += v.route[v.ri].1;
                self.note_ring_change(i, s);
            }
        }
        if !finished.is_empty() {
            self.last_finish_t = t;
        }
        // 移除已完成的車（由後往前）
        finished.sort_unstable();
        for &i in finished.iter().rev() {
            let v = self.veh.swap_remove(i);
            if let Some(c) = &mut self.curb
                && let SegKind::Approach { node, arm, .. } = self.net.segs[v.route[0].0].kind
                && node == c.node
                && arm == c.arm
            {
                c.finished_arm += 1;
                if v.dwell.is_none() {
                    c.delay_sum_arm += ((t + DT - v.t0) - v.ff_total).max(0.0);
                    c.delay_n_arm += 1;
                }
            }
            let delay = ((t + DT - v.t0) - v.ff_total).max(0.0);
            self.done.push(VehRecord {
                delay,
                stops: v.stops,
                turn: v.turn,
                finished: true,
                kind: v.kind,
                arm: entry_arm(&self.net, &v),
            });
        }
    }

    fn detect_overlaps(&mut self) {
        let mut now: Vec<(u32, u32)> = Vec::new();
        let mut now_cls: Vec<usize> = Vec::new();
        for (mi, m) in self.net.moves.iter().enumerate() {
            let vs = &self.by_seg[m.seg_cross];
            if vs.is_empty() {
                continue;
            }
            for c in &m.confs {
                if c.other < mi {
                    continue;
                }
                let us = &self.by_seg[self.net.moves[c.other].seg_cross];
                for &vi in vs {
                    let Some(v) = self.veh.get(vi) else { continue };
                    if (v.pos - v.len / 2.0 - c.s_self).abs() >= OVERLAP_R {
                        continue;
                    }
                    for &ui in us {
                        let Some(u) = self.veh.get(ui) else { continue };
                        if (u.pos - u.len / 2.0 - c.s_other).abs() < OVERLAP_R {
                            let pair = (v.id.min(u.id), v.id.max(u.id));
                            if !now.contains(&pair) {
                                now.push(pair);
                                let rk = |k: VehicleKind| match k {
                                    VehicleKind::Car => 0,
                                    VehicleKind::Motorcycle => 1,
                                    VehicleKind::Bicycle => 2,
                                };
                                now_cls.push(rk(v.kind).max(rk(u.kind)));
                                if !self.overlap_active.contains(&pair)
                                    && let Some(l) = &mut self.log_conflicts
                                {
                                    let ma = &self.net.moves[mi];
                                    let mb = &self.net.moves[c.other];
                                    let asp = |m: usize| {
                                        self.ctl[ma.node]
                                            .as_ref()
                                            .map(|c| format!("{:?}", c.aspect(m)))
                                            .unwrap_or_default()
                                    };
                                    l.push(format!(
                                        "t={:.1} n{} arm{}{:?}->{} (v{:.1}) x arm{}{:?}->{} (v{:.1}) rel {:?} {} / {}",
                                        self.t, ma.node, ma.in_arm, ma.turn, ma.out_arm, v.v,
                                        mb.in_arm, mb.turn, mb.out_arm, u.v, c.rel, asp(mi), asp(c.other)
                                    ));
                                }
                            }
                        }
                    }
                }
            }
        }
        for (p, &cls) in now.iter().zip(&now_cls) {
            if !self.overlap_active.contains(p) {
                self.conflicts += 1;
                self.conflicts_by_kind[cls] += 1;
            }
        }
        self.overlap_active = now;
    }

    fn sample_queues(&mut self) {
        let mut q = vec![0u32; self.arm_offset.last().copied().unwrap_or(0) + 16];
        for v in &self.veh {
            let (s, _) = v.route[v.ri];
            if let SegKind::Approach { node, arm, .. } = self.net.segs[s].kind
                && v.v < 1.0
            {
                let i = self.arm_offset[node] + arm;
                if i < q.len() {
                    q[i] += 1;
                }
            }
        }
        if let Some(&m) = q.iter().max() {
            self.max_queue = self.max_queue.max(m);
        }
        if let Some(c) = &mut self.curb {
            let i = self.arm_offset[c.node] + c.arm;
            c.max_queue_arm = c.max_queue_arm.max(q[i]);
        }
    }

    // ------------------------------------------------------------------
    // 對外
    // ------------------------------------------------------------------

    /// 目前累積的指標。
    pub fn metrics(&self) -> RunMetrics {
        let mut pending: Vec<f64> = Vec::new();
        let mut recs = self.done.clone();
        for v in &self.veh {
            let mut ff = 0.0;
            for (k, &(s, start)) in v.route.iter().enumerate().take(v.ri + 1) {
                let sg = &self.net.segs[s];
                let upto = if k < v.ri { sg.len } else { v.pos };
                ff += (upto - start).max(0.0) / (sg.vref * v.v0f).min(v.v_cap);
            }
            recs.push(VehRecord {
                delay: ((self.t - v.t0) - ff).max(0.0),
                stops: v.stops,
                turn: v.turn,
                finished: false,
                kind: v.kind,
                arm: entry_arm(&self.net, v),
            });
        }
        for e in &self.entries {
            for p in &e.pending {
                pending.push((self.t - p.t0).max(0.0));
            }
        }
        let cycles: Vec<f64> = self
            .ctl
            .iter()
            .flatten()
            .filter_map(SigCtl::observed_cycle)
            .collect();
        let avg_cycle = if cycles.is_empty() {
            0.0
        } else {
            cycles.iter().sum::<f64>() / cycles.len() as f64
        };
        let mut m = RunMetrics::from_records(
            self.t,
            &recs,
            &pending,
            self.max_queue,
            self.conflicts,
            self.red_entries,
            self.risky_gaps,
            avg_cycle,
            self.conflicts_by_kind,
        );
        m.ring_changes = f64::from(self.ring_changes);
        m.ring_changes_risky = f64::from(self.ring_changes_risky);
        for c in self.ctl.iter().flatten() {
            m.left_skips += f64::from(c.left_skips);
            m.left_saved_s += c.left_saved_s;
            m.left_extra_s += c.left_extra_s;
        }
        if let Some(c) = &self.curb {
            m.curb_stops = f64::from(c.stops_done);
            m.blocked_by_stop = f64::from(c.blocked);
            m.finished_curb_arm = f64::from(c.finished_arm);
            m.max_queue_curb_arm = f64::from(c.max_queue_arm);
            m.delay_curb_arm_s = if c.delay_n_arm > 0 {
                c.delay_sum_arm / f64::from(c.delay_n_arm)
            } else {
                0.0
            };
            m.bypass_changes = f64::from(c.bypass);
            m.curb_skipped = f64::from(c.skipped);
            m.blocked_wait_s = c.blocked_wait_s;
        }
        m
    }

    /// 畫面快照：每台車的座標、方向、速度，與各號誌路口的燈號。
    pub fn snapshot(&self) -> LabFrame {
        let bike_lane_map = self
            .map
            .nodes
            .iter()
            .any(|n| n.facility.bike_lane && matches!(n.control, Control::Signal(_)));
        let vehicles = self
            .veh
            .iter()
            .map(|v| {
                let (s, _) = v.route[v.ri];
                let (mut x, mut y, mut h) = self.net.segs[s].at(v.pos);
                // 避車灣裡的汽車不是輕型車：不套輕型車的車道右緣偏移，位置由下面的臨停偏移決定
                if v.lateral() && v.kind != VehicleKind::Car {
                    // 輕型車在車道右緣並行（純顯示）：往行進方向的右手邊偏移。
                    // 有自行車專用道的路網，自行車在進口、出口與路口內都畫在專用道中心線上（橫向位置連續）：
                    // 路口內的專用動線本身已經在那條線上（不再偏移），進出口與其他動線偏移 半個車道＋BIKE_LANE_EXTRA。
                    let on_bike_seg = matches!(
                        self.net.segs[s].kind,
                        SegKind::Cross { mv } if self.net.moves[mv].special == Special::Bike
                    );
                    let (_, start_pos) = v.route[v.ri];
                    let two_stage_first = matches!(
                        self.net.segs[s].kind,
                        SegKind::Cross { mv } if matches!(self.net.moves[mv].special, Special::TwoStage { .. })
                    );
                    let off = if v.kind == VehicleKind::Motorcycle && two_stage_first {
                        // 二段式第一段：從進口的偏移平順收回車道中心，到待轉區不橫跳
                        LATERAL_DRAW_M * (1.0 - (v.pos / self.net.segs[s].len.max(1e-9)).min(1.0))
                    } else if v.kind == VehicleKind::Motorcycle && start_pos > 0.0 {
                        // 從待轉區接續橫向直行：偏移再平順長回來
                        LATERAL_DRAW_M * ((v.pos - start_pos) / 4.0).clamp(0.0, 1.0)
                    } else if v.kind == VehicleKind::Bicycle && bike_lane_map {
                        if on_bike_seg {
                            0.0
                        } else {
                            LANE_W / 2.0 + BIKE_LANE_EXTRA
                        }
                    } else {
                        LATERAL_DRAW_M
                    };
                    x += off * libm::sin(h);
                    y -= off * libm::cos(h);
                }
                // 路邊臨停：進避車灣時往右平順移出去；換車道或從避車灣匯回時，從舊位置平順收回車道中心（純顯示）
                if v.kind == VehicleKind::Car && v.shift > 0.0 {
                    x += v.shift * libm::sin(h);
                    y -= v.shift * libm::cos(h);
                }
                // 圓環：進環與換環道時，上一段的車道半徑不同，畫面上用 8 公尺平順換過去（不橫跳）
                if let SegKind::Ring { node, lane, .. } = self.net.segs[s].kind
                    && v.ri > 0
                    && let Control::Roundabout {
                        radius_m,
                        ring_lanes,
                        ..
                    } = self.map.nodes[node].control
                {
                    let (ps, _) = v.route[v.ri - 1];
                    let (_, st) = v.route[v.ri];
                    let prev_lane = match self.net.segs[ps].kind {
                        SegKind::Ring { lane: pl, .. } => Some(pl),
                        SegKind::Approach { lane: pl, .. } => Some(pl.min(usize::from(ring_lanes) - 1)),
                        _ => None,
                    };
                    if let Some(pl) = prev_lane
                        && pl != lane
                    {
                        let rl = |l: usize| {
                            radius_m - (f64::from(ring_lanes) - l as f64) * LANE_W + LANE_W / 2.0
                        };
                        let f = 1.0 - ((v.pos - st) / RING_BLEND_M).clamp(0.0, 1.0);
                        let c = self.net.nodes[node].center;
                        let (dx, dy) = (x - c[0], y - c[1]);
                        let d = dx.hypot(dy).max(1e-9);
                        let dr = (rl(pl) - rl(lane)) * f;
                        x += dx / d * dr;
                        y += dy / d * dr;
                    }
                }
                if self.map.drive_left {
                    x = -x;
                    h = std::f64::consts::PI - h;
                }
                VehFrame {
                    id: v.id,
                    x,
                    y,
                    heading_deg: (h * 180.0 / std::f64::consts::PI).rem_euclid(360.0),
                    speed: v.v,
                    accel: v.a,
                    len: v.len,
                    turn: v.turn,
                    kind: v.kind,
                }
            })
            .collect();
        let mut signals = Vec::new();
        for (ni, c) in self.ctl.iter().enumerate() {
            let Some(c) = c else { continue };
            let mut lanes = Vec::new();
            for (ai, arm) in self.map.nodes[ni].arms.iter().enumerate() {
                for l in 0..arm.in_lanes.len() {
                    let ms: Vec<usize> = self.net.nodes[ni]
                        .moves
                        .iter()
                        .copied()
                        .filter(|&m| {
                            self.net.moves[m].in_arm == ai && self.net.moves[m].in_lane == l
                        })
                        .collect();
                    let asp: Vec<Aspect> = ms.iter().map(|&m| c.aspect(m)).collect();
                    let aspect = if asp.contains(&Aspect::Green) {
                        Aspect::Green
                    } else if asp.contains(&Aspect::Yellow) {
                        Aspect::Yellow
                    } else {
                        Aspect::Red
                    };
                    let permissive = aspect == Aspect::Green
                        && ms.iter().zip(&asp).all(|(&m, a)| {
                            *a != Aspect::Green
                                || self.net.moves[m].confs.iter().any(|cf| {
                                    matches!(cf.rel, Rel::Gap(_))
                                        && c.aspect(cf.other) != Aspect::Red
                                })
                        });
                    lanes.push(LaneLight {
                        arm: ai,
                        lane: l,
                        aspect,
                        permissive,
                    });
                }
            }
            signals.push(SignalFrame {
                node: ni,
                phase: c.cur,
                stage: c.stage,
                t_in_stage: c.t_in,
                lanes,
            });
        }
        LabFrame {
            t: self.t,
            vehicles,
            signals,
            conflicts: self.conflicts,
            red_entries: self.red_entries,
            risky_gaps: self.risky_gaps,
            finished: self.done.len() as u32,
            conflicts_by_kind: self.conflicts_by_kind,
        }
    }

    /// 路網的繪圖幾何與各號誌路口的時相資訊。
    pub fn layout(&self) -> LabLayout {
        let phases = self
            .ctl
            .iter()
            .map(|c| c.as_ref().map(SigCtl::info).unwrap_or_default())
            .collect();
        super::layout::build(&self.map, &self.net, phases)
    }
}

#[cfg(test)]
#[allow(dead_code)]
impl LabSim {
    pub(crate) fn rank_of(&self, i: usize) -> usize {
        self.rank[i]
    }
    pub(crate) fn arm_of(&self, i: usize) -> Option<usize> {
        let v = &self.veh[i];
        match self.net.segs[v.route[v.ri].0].kind {
            SegKind::Approach { arm, .. } => Some(arm),
            _ => None,
        }
    }
}

/// 車進來的來向（路線第一段的進口來向）。
fn entry_arm(net: &super::net::Net, v: &Veh) -> u8 {
    match net.segs[v.route[0].0].kind {
        SegKind::Approach { arm, .. } => arm as u8,
        _ => 0,
    }
}
