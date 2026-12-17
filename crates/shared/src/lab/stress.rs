//! 壓力測試用的檢查：把一個路網放進指定流量跑一段時間，逐步檢查「有沒有被餓死或卡住」。
//!
//! 檢查的是掃描（`scan.rs`）看不到的事：左轉被餓死時，重疊、全場死結都是 0，但某個動線一小時只通過幾輛。
//! 所以這裡對每條動線記「前面有車在等的時候，距離上一輛通過隔了多久」。
//! 題目的自動測試（`dashboard/src/lab/pairs.rs`）對每個預設組、每個流量檔呼叫 [`stress`]。

use std::collections::{HashMap, HashSet};

use super::control::Aspect;
use super::map::{Demand, LabMap, Timing};
use super::micro::LabSim;
use super::net::SegKind;

#[derive(Debug, Clone, Default)]
pub struct StressReport {
    /// 同車道（同一類）前後車重疊的輛數。
    pub overlaps: u32,
    /// 紅燈亮超過 1 秒之後才進入路口的次數。
    pub red_entries: u32,
    /// 路口內（動線上）有車連續停住的最長秒數。
    pub max_in_cross_s: f64,
    /// 各動線「有車在等、卻沒人通過」的最長秒數。
    pub max_stall_s: Vec<f64>,
    /// 各動線「有車在等、而且這個動線一直是紅燈」的最長秒數（有號誌時才有意義）：放行機會的間隔，不受前面排隊車數影響。
    pub max_red_wait_s: Vec<f64>,
    pub passes: Vec<u32>,
    pub finished: f64,
    pub forced: u32,
    /// 號誌路口排頭車等太久被放行的次數。
    pub stuck: u32,
    /// 號誌路口最壞情況的一個完整週期（秒）：固定配時＝各時相綠燈＋黃燈＋全紅；感應式＝綠燈用最大綠燈計。沒有號誌時 0。
    pub worst_cycle_s: f64,
}

impl StressReport {
    /// 最長的「有車在等卻沒人通過」秒數與它是哪條動線。
    pub fn worst_stall(&self) -> (usize, f64) {
        self.max_stall_s
            .iter()
            .copied()
            .enumerate()
            .fold((0, 0.0), |a, (i, x)| if x > a.1 { (i, x) } else { a })
    }
}

pub fn stress(map: &LabMap, demand: &Demand, seed: u64, dur: f64) -> StressReport {
    let mut s = LabSim::new(map, demand, seed).expect("路網可用");
    let nm = s.net.moves.len();
    let mut out = StressReport {
        max_stall_s: vec![0.0; nm],
        max_red_wait_s: vec![0.0; nm],
        ..StressReport::default()
    };
    for c in s.ctl.iter().flatten() {
        let actuated = c.timing == Timing::Actuated;
        let cycle: f64 = c
            .phases
            .iter()
            .map(|p| {
                let g = if actuated { p.max_green } else { p.fixed_green };
                g + p.yellow + p.all_red
            })
            .sum();
        out.worst_cycle_s = out.worst_cycle_s.max(cycle);
    }
    let mut last_pass = vec![0.0f64; nm];
    let mut passes = vec![0u32; nm];
    let mut red_since = vec![0.0f64; nm];
    let mut was_red = vec![false; nm];
    let mut was_waiting = vec![false; nm];
    let mut wait_since = vec![0.0f64; nm];
    let mut in_cross: HashMap<u32, f64> = HashMap::new();
    let mut seen_cross: HashMap<u32, usize> = HashMap::new();
    let mut reported_overlap = HashSet::new();
    let steps = (dur / 0.1).round() as usize;
    for _ in 0..steps {
        s.step(0.1);
        s.bucket();
        let t = s.time();
        for ni in 0..s.net.nodes.len() {
            if let Some(c) = &s.ctl[ni] {
                for &m in &s.net.nodes[ni].moves {
                    let red = c.aspect(m) == Aspect::Red;
                    if red && !was_red[m] {
                        red_since[m] = t;
                    }
                    was_red[m] = red;
                }
            }
        }
        for l in &s.by_seg {
            for c in 0..2 {
                let list: Vec<usize> = l
                    .iter()
                    .copied()
                    .filter(|&i| usize::from(s.veh[i].lateral()) == c)
                    .collect();
                for w in list.windows(2) {
                    let (a, b) = (&s.veh[w[0]], &s.veh[w[1]]);
                    if a.pos - a.len - b.pos < -0.05 && reported_overlap.insert(b.id) {
                        out.overlaps += 1;
                    }
                }
            }
        }
        let mut waiting = vec![false; nm];
        let mut now_cross: HashSet<u32> = HashSet::new();
        for v in &s.veh {
            let (seg, _) = v.route[v.ri];
            if matches!(s.net.segs[seg].kind, SegKind::Approach { .. })
                && v.v < 1.0
                && let Some(&(ns, _)) = v.route.get(v.ri + 1)
                && let mv = s.net.seg_move[ns]
                && mv != usize::MAX
            {
                waiting[mv] = true;
            }
            if let SegKind::Cross { mv } = s.net.segs[seg].kind {
                if seen_cross.get(&v.id) != Some(&mv) {
                    seen_cross.insert(v.id, mv);
                    passes[mv] += 1;
                    last_pass[mv] = t;
                    let ni = s.net.moves[mv].node;
                    if let Some(c) = &s.ctl[ni]
                        && c.aspect(mv) == Aspect::Red
                        && t - red_since[mv] > 1.0
                    {
                        out.red_entries += 1;
                    }
                }
                if v.v < 0.1 {
                    now_cross.insert(v.id);
                    let e = in_cross.entry(v.id).or_insert(t);
                    out.max_in_cross_s = out.max_in_cross_s.max(t - *e);
                }
            }
        }
        in_cross.retain(|id, _| now_cross.contains(id));
        for m in 0..nm {
            let was_w = was_waiting[m];
            was_waiting[m] = waiting[m];
            if waiting[m] {
                out.max_stall_s[m] = out.max_stall_s[m].max(t - last_pass[m]);
                if !was_w {
                    wait_since[m] = t;
                }
                if was_red[m] {
                    // 從「紅燈開始」與「有車開始等」較晚的那個算起
                    out.max_red_wait_s[m] =
                        out.max_red_wait_s[m].max(t - red_since[m].max(wait_since[m]));
                }
            } else {
                last_pass[m] = t;
            }
        }
    }
    out.passes = passes;
    out.finished = s.metrics().finished;
    out.forced = s.forced_released();
    out.stuck = s.stuck_released();
    out
}
