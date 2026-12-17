//! 號誌控制：依地圖自動產生時相計畫，固定配時（Webster）與感應式智慧配時。

use serde::{Deserialize, Serialize};

use super::map::{Demand, LabMap, LeftPhasing, SignalCfg, Timing, Turn, classify_turn};
use super::net::Net;
use super::params::*;

/// 燈號外觀。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Aspect {
    Green,
    Yellow,
    Red,
}

/// 號誌階段。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Green,
    Yellow,
    AllRed,
}

/// 一個時相。
#[derive(Debug, Clone)]
pub(crate) struct Phase {
    /// 依全域動線索引：這個時相綠燈放行哪些動線。
    pub green: Vec<bool>,
    /// 放行的來向。
    pub arms: Vec<usize>,
    pub label: String,
    pub yellow: f64,
    pub all_red: f64,
    /// 固定配時的綠燈秒數（感應式不用）。
    pub fixed_green: f64,
    /// 行人專用時相：沒有任何車輛動線綠燈。
    pub ped: bool,
    /// 左轉專用時相：綠燈只放行左轉動線（保護式左轉的左轉時相）。
    pub left_only: bool,
    /// 感應式：這個時相的最大綠燈（秒）。
    pub max_green: f64,
}

/// 路口一個時相的對外描述（畫面用）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PhaseInfo {
    pub label: String,
    pub arms: Vec<usize>,
    pub yellow_s: f64,
    pub all_red_s: f64,
    pub green_s: f64,
}

/// 號誌控制器（每個號誌路口一台）。
#[derive(Debug, Clone)]
pub(crate) struct SigCtl {
    pub phases: Vec<Phase>,
    pub cur: usize,
    pub stage: Stage,
    pub t_in: f64,
    pub gap_timer: f64,
    pub timing: Timing,
    pub min_green: f64,
    pub gap_s: f64,
    /// 時相 0 綠燈開始的時間，用來量實際週期。
    pub cycle_starts: Vec<f64>,
    /// 左轉專用時相的統計（智慧左轉號誌）：被跳過的次數、比固定配時的綠燈秒數省下的秒數與多給的秒數、實際放的綠燈秒數。
    pub left_skips: u32,
    pub left_saved_s: f64,
    pub left_extra_s: f64,
}

/// 各時相目前是否有需求（呼叫）、偵測器是否有車（延長）。
#[derive(Debug, Clone, Default)]
pub(crate) struct Presence {
    pub call: Vec<bool>,
    pub det: Vec<bool>,
}

fn ceil_half(x: f64) -> f64 {
    (x * 2.0).ceil() / 2.0
}

/// 黃燈秒數：《道路交通標誌標線號誌設置規則》第 231 條，依速限查表。
/// 速限 ≤ 50 km/h → 3 s；51–60 km/h → 4 s；≥ 61 km/h → 5 s。
pub(crate) fn yellow_by_speed_limit(kmh: f64) -> f64 {
    if kmh <= 50.0 {
        3.0
    } else if kmh <= 60.0 {
        4.0
    } else {
        5.0
    }
}

/// 某來向轉出各去向的機率（依需求；沒有設定用 15／70／15）。
pub(crate) fn out_probs(map: &LabMap, dem: &Demand, node: usize, arm: usize) -> Vec<(usize, f64)> {
    let n = &map.nodes[node];
    let a = &n.arms[arm];
    let mut outs: Vec<usize> = a
        .in_lanes
        .iter()
        .flat_map(|l| l.to.iter().copied())
        .collect();
    outs.sort_unstable();
    outs.dedup();
    if outs.is_empty() {
        return vec![];
    }
    let f = dem.find(node, arm);
    let mut w: Vec<(usize, f64)> = Vec::new();
    if let Some(f) = f.filter(|f| !f.to.is_empty()) {
        w =
            f.to.iter()
                .filter(|(o, p)| outs.contains(o) && *p > 0.0)
                .copied()
                .collect();
    } else {
        let (sl, st, sr) = f.map_or((0.15, 0.70, 0.15), |f| (f.left, f.through, f.right));
        for t in [Turn::Left, Turn::Through, Turn::Right] {
            let set: Vec<usize> = outs
                .iter()
                .copied()
                .filter(|&o| super::map::classify_turn(a.angle_deg, n.arms[o].angle_deg) == t)
                .collect();
            let share = match t {
                Turn::Left => sl,
                Turn::Through => st,
                Turn::Right => sr,
            };
            if set.is_empty() || share <= 0.0 {
                continue;
            }
            for o in &set {
                w.push((*o, share / set.len() as f64));
            }
        }
    }
    let sum: f64 = w.iter().map(|x| x.1).sum();
    if sum <= 0.0 {
        let p = 1.0 / outs.len() as f64;
        return outs.into_iter().map(|o| (o, p)).collect();
    }
    w.into_iter().map(|(o, p)| (o, p / sum)).collect()
}

/// 每條動線的流量（veh/h）：由外部進入流量沿連接段傳遞，同來向同去向的車平均分給可服務的車道。
pub(crate) fn move_flows(map: &LabMap, net: &Net, dem: &Demand) -> Vec<f64> {
    let mut mf = vec![0.0; net.moves.len()];
    let mut stack: Vec<(usize, usize, f64, u8)> = dem
        .flows
        .iter()
        .filter(|f| f.veh_per_hour > 0.0 && map.link_of(f.node, f.arm).is_none())
        .map(|f| (f.node, f.arm, f.veh_per_hour, 0))
        .collect();
    while let Some((node, arm, flow, depth)) = stack.pop() {
        for (o, p) in out_probs(map, dem, node, arm) {
            let q = flow * p;
            let ms: Vec<usize> = net.nodes[node]
                .moves
                .iter()
                .copied()
                .filter(|&m| net.moves[m].in_arm == arm && net.moves[m].out_arm == o)
                .collect();
            for &m in &ms {
                mf[m] += q / ms.len() as f64;
            }
            if depth < 4
                && let Some((pn, pa)) = map.link_of(node, o)
            {
                stack.push((pn, pa, q, depth + 1));
            }
        }
    }
    mf
}

fn groups(net: &Net, node: usize) -> Vec<Vec<usize>> {
    let mut arms: Vec<usize> = net.nodes[node]
        .moves
        .iter()
        .map(|&m| net.moves[m].in_arm)
        .collect();
    arms.sort_unstable();
    arms.dedup();
    let mut seen = vec![];
    let mut out = vec![];
    for &a in &arms {
        if seen.contains(&a) {
            continue;
        }
        seen.push(a);
        let mut g = vec![a];
        if let Some(b) = net.nodes[node].opposite[a]
            && arms.contains(&b)
            && !seen.contains(&b)
        {
            seen.push(b);
            g.push(b);
        }
        out.push(g);
    }
    out
}

impl SigCtl {
    pub fn build(map: &LabMap, net: &Net, node: usize, cfg: &SignalCfg, mflow: &[f64]) -> SigCtl {
        let nn = &net.nodes[node];
        let n_moves = net.moves.len();
        // ---- 時相（動線集合） ----
        let mut sets: Vec<(String, Vec<usize>)> = Vec::new();
        let label_of = |g: &[usize]| -> String {
            g.iter()
                .map(|&a| map.nodes[node].arms[a].label.clone())
                .collect::<Vec<_>>()
                .join("＋")
        };
        if let Some(custom) = &cfg.phases {
            for p in custom {
                let ms: Vec<usize> = nn
                    .moves
                    .iter()
                    .copied()
                    .filter(|&m| p.contains(&net.moves[m].in_arm))
                    .collect();
                if !ms.is_empty() {
                    sets.push((label_of(p), ms));
                }
            }
        } else {
            for g in groups(net, node) {
                let all: Vec<usize> = nn
                    .moves
                    .iter()
                    .copied()
                    .filter(|&m| g.contains(&net.moves[m].in_arm))
                    .collect();
                let thru: Vec<usize> = all
                    .iter()
                    .copied()
                    .filter(|&m| net.moves[m].turn != Turn::Left)
                    .collect();
                let left: Vec<usize> = all
                    .iter()
                    .copied()
                    .filter(|&m| net.moves[m].turn == Turn::Left)
                    .collect();
                let split = !left.is_empty() && !thru.is_empty();
                let name = label_of(&g);
                // 有左轉動線、但進口沒有左轉專用道（直左共用車道）：保護式的做法是各進口輪流放行，
                // 左轉車不必穿越對向直行車流，也不會在共用車道前頭擋住同時放行的直行車。
                let shared_left = g.iter().any(|&a| {
                    let arm = &map.nodes[node].arms[a];
                    let has_left = all
                        .iter()
                        .any(|&m| net.moves[m].in_arm == a && net.moves[m].turn == Turn::Left);
                    has_left
                        && !arm.in_lanes.iter().any(|l| {
                            !l.to.is_empty()
                                && l.to.iter().all(|&o| {
                                    classify_turn(arm.angle_deg, map.nodes[node].arms[o].angle_deg)
                                        == Turn::Left
                                })
                        })
                });
                match cfg.left {
                    LeftPhasing::Permissive => sets.push((name, all)),
                    LeftPhasing::Protected if split && g.len() == 2 && shared_left => {
                        for &a in &g {
                            let ms: Vec<usize> = all
                                .iter()
                                .copied()
                                .filter(|&m| net.moves[m].in_arm == a)
                                .collect();
                            if !ms.is_empty() {
                                sets.push((label_of(&[a]), ms));
                            }
                        }
                    }
                    LeftPhasing::Protected if split && g.len() == 2 => {
                        sets.push((format!("{name}直行右轉"), thru));
                        sets.push((format!("{name}左轉"), left));
                    }
                    LeftPhasing::ProtectedPermissive if split && g.len() == 2 => {
                        sets.push((format!("{name}左轉（保護）"), left));
                        sets.push((format!("{name}直行＋許可左轉"), all));
                    }
                    _ => sets.push((name, all)),
                }
            }
        }
        // ---- 黃燈、全紅 ----
        let mut phases: Vec<Phase> = Vec::new();
        for (label, ms) in &sets {
            let mut green = vec![false; n_moves];
            for &m in ms {
                green[m] = true;
            }
            let mut arms: Vec<usize> = ms.iter().map(|&m| net.moves[m].in_arm).collect();
            arms.sort_unstable();
            arms.dedup();
            let v = arms
                .iter()
                .map(|&a| map.nodes[node].arms[a].speed_kmh / 3.6)
                .fold(0.0, f64::max)
                .max(5.0);
            let limit_kmh = arms
                .iter()
                .map(|&a| map.nodes[node].arms[a].speed_kmh)
                .fold(0.0, f64::max);
            let yellow = cfg
                .yellow_s
                .unwrap_or_else(|| yellow_by_speed_limit(limit_kmh));
            // 汽車的停止線在輕型車之後 `advance` 公尺：清空距離要算上這一段
            let max_len = ms.iter().map(|&m| net.moves[m].len).fold(0.0, f64::max) + nn.advance;
            let all_red = cfg.all_red_s.unwrap_or_else(|| {
                ceil_half((max_len + ALL_RED_CLEAR_LEN) / v.min(SPEED_THROUGH_CAP + 3.0))
                    .clamp(1.0, 4.0)
            });
            let left_only = green.iter().any(|&g| g)
                && green
                    .iter()
                    .enumerate()
                    .all(|(m, &g)| !g || net.moves[m].turn == Turn::Left);
            phases.push(Phase {
                green,
                arms,
                label: label.clone(),
                yellow,
                all_red,
                fixed_green: 0.0,
                ped: false,
                left_only,
                max_green: cfg.max_green_s,
            });
        }
        // ---- 固定配時：Webster ----
        let ys: Vec<f64> = phases
            .iter()
            .map(|p| {
                let mut y = 0.0f64;
                for &a in &p.arms {
                    let ms: Vec<usize> = nn
                        .moves
                        .iter()
                        .copied()
                        .filter(|&m| net.moves[m].in_arm == a && p.green[m])
                        .collect();
                    let q: f64 = ms.iter().map(|&m| mflow[m]).sum();
                    let mut lanes: Vec<usize> = ms.iter().map(|&m| net.moves[m].in_lane).collect();
                    lanes.sort_unstable();
                    lanes.dedup();
                    if !lanes.is_empty() {
                        y = y.max(q / (lanes.len() as f64 * SAT_FLOW));
                    }
                }
                y
            })
            .collect();
        let lost: f64 = phases.iter().map(|p| p.yellow + p.all_red).sum();
        let y_total: f64 = ys.iter().sum::<f64>().min(0.9);
        let cycle = cfg
            .cycle_s
            .unwrap_or_else(|| ((1.5 * lost + 5.0) / (1.0 - y_total)).clamp(40.0, 120.0));
        let g_total = (cycle - lost).max(MIN_GREEN_FIXED * phases.len() as f64);
        let y_sum: f64 = ys.iter().sum();
        let n = phases.len() as f64;
        for (p, y) in phases.iter_mut().zip(&ys) {
            let share = if y_sum > 1e-9 { y / y_sum } else { 1.0 / n };
            p.fixed_green = (g_total * share).max(MIN_GREEN_FIXED);
        }
        if let Some(k) = cfg.max_green_factor {
            let floor = cfg.min_green_s + cfg.gap_s;
            for p in &mut phases {
                p.max_green = (p.fixed_green * k).max(floor);
            }
        }
        if let Some(ped) = cfg.pedestrian_s {
            phases.push(Phase {
                green: vec![false; n_moves],
                arms: vec![],
                label: "行人專用時相".into(),
                yellow: 0.0,
                all_red: 0.0,
                fixed_green: ped,
                ped: true,
                left_only: false,
                max_green: ped,
            });
        }
        SigCtl {
            phases,
            cur: 0,
            stage: Stage::Green,
            t_in: 0.0,
            gap_timer: 0.0,
            timing: cfg.timing,
            min_green: cfg.min_green_s,
            gap_s: cfg.gap_s,
            cycle_starts: vec![0.0],
            left_skips: 0,
            left_saved_s: 0.0,
            left_extra_s: 0.0,
        }
    }

    /// 目前時相的黃燈長度（秒）。
    pub fn yellow_of_current(&self) -> f64 {
        self.phases[self.cur].yellow
    }

    pub fn aspect(&self, mv: usize) -> Aspect {
        if !self.phases[self.cur].green[mv] {
            return Aspect::Red;
        }
        match self.stage {
            Stage::Green => Aspect::Green,
            Stage::Yellow => Aspect::Yellow,
            Stage::AllRed => Aspect::Red,
        }
    }

    pub fn info(&self) -> Vec<PhaseInfo> {
        self.phases
            .iter()
            .map(|p| PhaseInfo {
                label: p.label.clone(),
                arms: p.arms.clone(),
                yellow_s: p.yellow,
                all_red_s: p.all_red,
                green_s: p.fixed_green,
            })
            .collect()
    }

    /// 前進 `dt` 秒。`t` 是步進後的模擬時間。
    pub fn update(&mut self, dt: f64, t: f64, pres: &Presence) {
        self.t_in += dt;
        let n = self.phases.len();
        match self.stage {
            Stage::Green => {
                let ph = &self.phases[self.cur];
                let end = match self.timing {
                    _ if ph.ped => self.t_in >= ph.fixed_green,
                    Timing::Fixed => self.t_in >= ph.fixed_green,
                    Timing::Actuated => {
                        if pres.det.get(self.cur).copied().unwrap_or(false) {
                            self.gap_timer = 0.0;
                        } else {
                            self.gap_timer += dt;
                        }
                        let others =
                            (0..n).any(|p| p != self.cur && (pres.call[p] || self.phases[p].ped));
                        others
                            && self.t_in >= self.min_green
                            && (self.gap_timer >= self.gap_s || self.t_in >= ph.max_green)
                    }
                };
                if end && n > 1 {
                    if ph.left_only && self.timing == Timing::Actuated {
                        let nominal = ph.fixed_green;
                        self.left_saved_s += (nominal - self.t_in).max(0.0);
                        self.left_extra_s += (self.t_in - nominal).max(0.0);
                    }
                    self.stage = Stage::Yellow;
                    self.t_in = 0.0;
                }
            }
            Stage::Yellow => {
                if self.t_in >= self.phases[self.cur].yellow {
                    self.stage = Stage::AllRed;
                    self.t_in = 0.0;
                }
            }
            Stage::AllRed => {}
        }
        if self.stage == Stage::AllRed && self.t_in >= self.phases[self.cur].all_red {
            let next = match self.timing {
                Timing::Fixed => (self.cur + 1) % n,
                Timing::Actuated => {
                    let called = (1..=n)
                        .map(|k| (self.cur + k) % n)
                        .find(|&p| pres.call[p] || self.phases[p].ped);
                    // 被跳過的左轉時相（沒有車呼叫）：記次數與省下的固定配時綠燈秒數
                    if let Some(c) = called {
                        let mut p = (self.cur + 1) % n;
                        while p != c {
                            if self.phases[p].left_only {
                                self.left_skips += 1;
                                self.left_saved_s += self.phases[p].fixed_green;
                            }
                            p = (p + 1) % n;
                        }
                    }
                    called.unwrap_or((self.cur + 1) % n)
                }
            };
            self.cur = next;
            self.stage = Stage::Green;
            self.t_in = 0.0;
            self.gap_timer = 0.0;
            if next == 0 {
                self.cycle_starts.push(t);
            }
        }
    }

    /// 實際量到的平均週期（至少跑完兩次時相 0 才有值）。
    pub fn observed_cycle(&self) -> Option<f64> {
        let n = self.cycle_starts.len();
        (n >= 2).then(|| (self.cycle_starts[n - 1] - self.cycle_starts[0]) / (n - 1) as f64)
    }
}
