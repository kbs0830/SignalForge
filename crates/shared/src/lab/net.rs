//! 把 [`LabMap`] 編譯成模擬用的內部路網：路段（approach／cross／ring／exit）、動線、衝突表。

use std::collections::HashMap;

use super::geom::{self, NodeGeo, rad, taper_len, unit};
use super::map::{Control, LabError, LabMap, Turn, classify_turn};
use super::params::*;

pub(crate) type P = [f64; 2];
/// 漸變段的取樣段數。
const TAPER_STEPS: i32 = 16;
pub(crate) const NONE: usize = usize::MAX;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SegKind {
    /// 進口路段（含連接段：連接段同時是上游的出口、下游的進口，記為下游的 Approach）。
    Approach {
        node: usize,
        arm: usize,
        lane: usize,
    },
    /// 外部出口。
    Exit,
    /// 路口內的動線。
    Cross { mv: usize },
    /// 圓環環道。
    Ring { node: usize, k: usize, lane: usize },
}

#[derive(Debug, Clone)]
pub(crate) struct Seg {
    pub kind: SegKind,
    pub len: f64,
    /// 路段速度上限（m/s）。
    pub limit: f64,
    /// 計算自由流旅行時間用的參考速度（來向速限）。
    pub vref: f64,
    pub pts: Vec<P>,
    pub cum: Vec<f64>,
}

impl Seg {
    fn new(kind: SegKind, pts: Vec<P>, limit: f64, vref: f64) -> Self {
        let mut cum = vec![0.0];
        for w in pts.windows(2) {
            let d = ((w[1][0] - w[0][0]).powi(2) + (w[1][1] - w[0][1]).powi(2)).sqrt();
            cum.push(cum.last().copied().unwrap_or(0.0) + d);
        }
        let len = cum.last().copied().unwrap_or(0.0);
        Self {
            kind,
            len,
            limit,
            vref,
            pts,
            cum,
        }
    }

    /// 路段上 `pos` 公尺處的座標與方向（弧度，0＝東）。
    pub fn at(&self, pos: f64) -> (f64, f64, f64) {
        let pos = pos.clamp(0.0, self.len);
        let mut i = 0;
        while i + 2 < self.cum.len() && self.cum[i + 1] < pos {
            i += 1;
        }
        let (a, b) = (self.pts[i], self.pts[i + 1]);
        let seg = (self.cum[i + 1] - self.cum[i]).max(1e-9);
        let f = ((pos - self.cum[i]) / seg).clamp(0.0, 1.0);
        let heading = libm::atan2(b[1] - a[1], b[0] - a[0]);
        (a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f, heading)
    }
}

/// 兩條動線衝突時，我（self）對對方（other）的讓行關係。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Rel {
    /// 我有優先權，不必檢查。
    Free,
    /// 我要讓：需要至少這麼大的臨界空檔（秒）。
    Gap(f64),
    /// 先到先走。
    Fcfs,
    /// 合流到同一車道、我要讓已駛入的車（道安規則第 102 條第 1 項第 8 款的右轉車讓左轉車）：
    /// 對方已在路口裡、或正在動且比我先到合流點（空檔不到這個秒數）才讓；對方還停著等空檔，不算。
    MergeYield(f64),
    /// 合流到同一車道、我有先行權：只有對方已經在路口裡（駛入合流點之前）才等，其餘照走。
    MergeFirst,
}

#[derive(Debug, Clone)]
pub(crate) struct Conf {
    pub other: usize,
    pub s_self: f64,
    pub s_other: f64,
    pub rel: Rel,
}

/// 特殊動線：只有輕型車（機車、自行車）會走。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Special {
    None,
    /// 機車二段式左轉的第一段：直行到待轉區並停等。
    /// `b_move` 是第二段借用的橫向直行動線，機車從它的 `box_s` 公尺處接續；
    /// `skip_arm` 是待轉區所在的橫向來向。
    TwoStage {
        b_move: usize,
        box_s: f64,
        skip_arm: usize,
    },
    /// 自行車專用道的直行動線。
    Bike,
}

#[derive(Debug, Clone)]
pub(crate) struct Move {
    pub node: usize,
    pub in_arm: usize,
    pub in_lane: usize,
    pub out_arm: usize,
    pub out_lane: usize,
    pub turn: Turn,
    pub seg_in: usize,
    pub seg_cross: usize,
    pub seg_out: usize,
    pub len: f64,
    pub confs: Vec<Conf>,
    pub special: Special,
}

#[derive(Debug, Clone)]
pub(crate) struct Ring {
    pub lanes: usize,
    /// 逆時針排序的來向索引。
    pub order: Vec<usize>,
    pub pos_in_order: Vec<usize>,
    /// segs[k][lane]：環道第 k 段（從 order[k] 的出口點到 order[k+1] 的出口點）。
    pub segs: Vec<Vec<usize>>,
    /// entry_pos[arm][lane]：該來向進入環道時，在 `segs[pos_in_order[arm]][lane]` 上的起點位置。
    pub entry_pos: Vec<Vec<f64>>,
}

#[derive(Debug, Clone)]
pub(crate) struct NodeNet {
    pub center: P,
    #[allow(dead_code)]
    pub radius: f64,
    pub control: Control,
    pub minor: Vec<bool>,
    pub in_seg: Vec<Vec<usize>>,
    pub out_seg: Vec<Vec<usize>>,
    pub moves: Vec<usize>,
    pub opposite: Vec<Option<usize>>,
    pub ring: Option<Ring>,
    /// 各來向的機車二段式左轉第一段動線。
    pub two_stage: Vec<Option<usize>>,
    /// 各來向的自行車專用道動線。
    pub bike_mv: Vec<Option<usize>>,
    /// 汽車停止線後退距離（機車停等區／自行車前置停止線）。
    pub advance: f64,
    /// 合流處依道安規則第 102 條（見 `Facility::merge_rule_tw102`）。
    pub merge_tw102: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct Net {
    pub segs: Vec<Seg>,
    pub nodes: Vec<NodeNet>,
    pub moves: Vec<Move>,
    /// 某進口路段通往的所有 Cross 路段。
    pub lane_crosses: Vec<Vec<usize>>,
    /// Cross 路段 → 動線；其他為 NONE。
    pub seg_move: Vec<usize>,
    /// 各路段上汽車停止線在路段終點之前多遠（輕型車停在終點）。
    pub stop_off: Vec<f64>,
    /// 路口與各來向的幾何（車道位置、停止線、鋪面多邊形）。
    pub geo: Vec<NodeGeo>,
}

fn add(a: P, b: P, k: f64) -> P {
    [a[0] + b[0] * k, a[1] + b[1] * k]
}

/// 三次貝茲曲線取樣。
fn bezier(p0: P, p1: P, p2: P, p3: P, n: usize) -> Vec<P> {
    (0..=n)
        .map(|i| {
            let t = i as f64 / n as f64;
            let u = 1.0 - t;
            let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
            [
                a * p0[0] + b * p1[0] + c * p2[0] + d * p3[0],
                a * p0[1] + b * p1[1] + c * p2[1] + d * p3[1],
            ]
        })
        .collect()
}

fn seg_intersect(a: P, b: P, c: P, d: P) -> Option<f64> {
    // 回傳交點在 a→b 上的比例
    let r = [b[0] - a[0], b[1] - a[1]];
    let s = [d[0] - c[0], d[1] - c[1]];
    let den = r[0] * s[1] - r[1] * s[0];
    if den.abs() < 1e-12 {
        return None;
    }
    let qp = [c[0] - a[0], c[1] - a[1]];
    let t = (qp[0] * s[1] - qp[1] * s[0]) / den;
    let u = (qp[0] * r[1] - qp[1] * r[0]) / den;
    ((0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u)).then_some(t)
}

/// 兩條折線第一個交點：回傳 (在 a 上的弧長, 在 b 上的弧長)。
fn poly_intersect(a: &Seg, b: &Seg) -> Option<(f64, f64)> {
    for i in 0..a.pts.len() - 1 {
        for j in 0..b.pts.len() - 1 {
            if let Some(t) = seg_intersect(a.pts[i], a.pts[i + 1], b.pts[j], b.pts[j + 1]) {
                let p = [
                    a.pts[i][0] + (a.pts[i + 1][0] - a.pts[i][0]) * t,
                    a.pts[i][1] + (a.pts[i + 1][1] - a.pts[i][1]) * t,
                ];
                let sa = a.cum[i] + (a.cum[i + 1] - a.cum[i]) * t;
                let dj = ((p[0] - b.pts[j][0]).powi(2) + (p[1] - b.pts[j][1]).powi(2)).sqrt();
                return Some((sa, b.cum[j] + dj));
            }
        }
    }
    None
}

/// 支道臨界間距（秒）。「停」管制（`stop`）依表 14.5 附註調整，讓路標誌不調。
fn tc_minor(turn: Turn, stop: bool) -> f64 {
    let (base, adj) = match turn {
        Turn::Left => (TC_MINOR_LEFT, STOP_ADJ_LEFT),
        Turn::Through => (TC_MINOR_THROUGH, STOP_ADJ_THROUGH),
        Turn::Right => (TC_MINOR_RIGHT, 1.0),
    };
    if stop { base * adj } else { base }
}

fn prio(t: Turn) -> u8 {
    match t {
        Turn::Through => 0,
        Turn::Right => 1,
        Turn::Left => 2,
    }
}

impl Net {
    pub fn compile(map: &LabMap) -> Result<Net, LabError> {
        map.validate()?;
        let mut net = Net {
            segs: vec![],
            nodes: vec![],
            moves: vec![],
            lane_crosses: vec![],
            seg_move: vec![],
            stop_off: vec![],
            geo: geom::compute(map),
        };
        for (ni, n) in map.nodes.iter().enumerate() {
            net.nodes.push(NodeNet {
                center: [n.x, n.y],
                radius: net.geo[ni].radius,
                control: n.control.clone(),
                minor: n.arms.iter().map(|a| a.minor).collect(),
                in_seg: n
                    .arms
                    .iter()
                    .map(|a| vec![NONE; a.in_lanes.len()])
                    .collect(),
                out_seg: n
                    .arms
                    .iter()
                    .map(|a| vec![NONE; usize::from(a.out_lanes)])
                    .collect(),
                moves: vec![],
                opposite: vec![None; n.arms.len()],
                ring: None,
                two_stage: vec![None; n.arms.len()],
                bike_mv: vec![None; n.arms.len()],
                advance: if matches!(n.control, Control::Signal(_)) {
                    n.facility.advance_stop_m
                } else {
                    0.0
                },
                merge_tw102: n.facility.merge_rule_tw102,
            });
            let _ = ni;
        }
        // 對向來向
        for (ni, n) in map.nodes.iter().enumerate() {
            for a in 0..n.arms.len() {
                net.nodes[ni].opposite[a] = (0..n.arms.len()).find(|&b| {
                    b != a && {
                        let d = (n.arms[b].angle_deg - n.arms[a].angle_deg).rem_euclid(360.0);
                        (d - 180.0).abs() <= 25.0
                    }
                });
            }
        }
        net.build_edge_segs(map)?;
        for ni in 0..map.nodes.len() {
            if matches!(map.nodes[ni].control, Control::Roundabout { .. }) {
                net.build_ring(map, ni);
                net.join_ring_ends(map, ni);
            } else {
                net.build_moves(map, ni);
                net.build_special(map, ni);
            }
        }
        net.stop_off = net
            .segs
            .iter()
            .map(|sg| match sg.kind {
                SegKind::Approach { node, .. } => net.nodes[node].advance,
                _ => 0.0,
            })
            .collect();
        net.lane_crosses = vec![vec![]; net.segs.len()];
        net.seg_move = vec![NONE; net.segs.len()];
        for (mi, m) in net.moves.iter().enumerate() {
            net.lane_crosses[m.seg_in].push(m.seg_cross);
            net.seg_move[m.seg_cross] = mi;
        }
        for ni in 0..map.nodes.len() {
            if net.nodes[ni].ring.is_none() {
                net.build_conflicts(map, ni);
                net.build_bike_conflicts(ni);
            }
        }
        net.fix_two_way();
        Ok(net)
    }

    /// 進口車道停止線點。
    fn stop_point(&self, ni: usize, arm: usize, lane: usize) -> P {
        let g = &self.geo[ni];
        let a = &g.arms[arm];
        if let Some(r) = g.round {
            // 圓環：進口落在外緣圓外 1 公尺的圓上
            let o = (lane as f64 + 0.5) * LANE_W;
            let rr = r + 1.0;
            let along = (rr * rr - o * o).max(1.0).sqrt();
            return add(add(g.center, a.u, along), a.rin, o);
        }
        a.in_pt(g.center, lane, 0.0)
    }

    /// 出口車道起點。
    fn exit_point(&self, ni: usize, arm: usize, lane: usize) -> P {
        let g = &self.geo[ni];
        let a = &g.arms[arm];
        if let Some(r) = g.round {
            let o = (lane as f64 + 0.5) * LANE_W;
            let rr = r + 1.0;
            let along = (rr * rr - o * o).max(1.0).sqrt();
            return add(add(g.center, a.u, along), a.rin, -o);
        }
        a.out_pt(g.center, lane, 0.0)
    }

    /// 進口車道往外的折線（由遠到近）：偏心式專用道有平滑的偏移漸變段。
    fn in_path(&self, ni: usize, arm: usize, lane: usize, length: f64) -> Vec<P> {
        let g = &self.geo[ni];
        let a = &g.arms[arm];
        if g.round.is_some() {
            let stop = self.stop_point(ni, arm, lane);
            return vec![add(stop, a.u, length), stop];
        }
        let mut pts = vec![a.in_pt(g.center, lane, length)];
        if (a.in_near[lane] - a.in_far[lane]).abs() > 1e-9 {
            let t = taper_len(length);
            for k in (0..=TAPER_STEPS).rev() {
                pts.push(a.in_pt(g.center, lane, t * f64::from(k) / f64::from(TAPER_STEPS)));
            }
        } else {
            pts.push(a.in_pt(g.center, lane, 0.0));
        }
        pts
    }

    /// 出口車道往外的折線（由路口端到遠端）：路口端讓出對向專用道的寬度，漸變段平滑收回。
    fn out_path(&self, ni: usize, arm: usize, lane: usize, length: f64) -> Vec<P> {
        let g = &self.geo[ni];
        let a = &g.arms[arm];
        if g.round.is_some() {
            let st = self.exit_point(ni, arm, lane);
            return vec![st, add(st, a.u, length)];
        }
        let mut pts = vec![a.out_pt(g.center, lane, 0.0)];
        if (a.out_near[lane] - a.out_far[lane]).abs() > 1e-9 {
            let t = taper_len(length);
            for k in 1..=TAPER_STEPS {
                pts.push(a.out_pt(g.center, lane, t * f64::from(k) / f64::from(TAPER_STEPS)));
            }
        }
        pts.push(a.out_pt(g.center, lane, length));
        pts
    }

    fn build_edge_segs(&mut self, map: &LabMap) -> Result<(), LabError> {
        // 1) 出口（外部或連接段）
        for (ni, n) in map.nodes.iter().enumerate() {
            for (ai, a) in n.arms.iter().enumerate() {
                let v = a.speed_kmh / 3.6;
                let link = map.link_of(ni, ai);
                for j in 0..usize::from(a.out_lanes) {
                    let start = self.exit_point(ni, ai, j);
                    let idx = self.segs.len();
                    if let Some((pn, pa)) = link {
                        let end = self.stop_point(pn, pa, j);
                        let seg = Seg::new(
                            SegKind::Approach {
                                node: pn,
                                arm: pa,
                                lane: j,
                            },
                            vec![start, end],
                            v,
                            v,
                        );
                        if seg.len < 5.0 {
                            return Err(LabError(format!(
                                "路口「{}」與連接的路口距離太近（連接段不足 5 公尺）",
                                n.label
                            )));
                        }
                        self.segs.push(seg);
                        self.nodes[pn].in_seg[pa][j] = idx;
                    } else {
                        let pts = self.out_path(ni, ai, j, a.length_m);
                        self.segs.push(Seg::new(SegKind::Exit, pts, v, v));
                    }
                    self.nodes[ni].out_seg[ai][j] = idx;
                }
            }
        }
        // 2) 外部進口
        for (ni, n) in map.nodes.iter().enumerate() {
            for (ai, a) in n.arms.iter().enumerate() {
                let v = a.speed_kmh / 3.6;
                for l in 0..a.in_lanes.len() {
                    if self.nodes[ni].in_seg[ai][l] != NONE {
                        continue;
                    }
                    let pts = self.in_path(ni, ai, l, a.length_m);
                    let idx = self.segs.len();
                    self.segs.push(Seg::new(
                        SegKind::Approach {
                            node: ni,
                            arm: ai,
                            lane: l,
                        },
                        pts,
                        v,
                        v,
                    ));
                    self.nodes[ni].in_seg[ai][l] = idx;
                }
            }
        }
        Ok(())
    }

    fn build_moves(&mut self, map: &LabMap, ni: usize) {
        let node = &map.nodes[ni];
        for (ai, arm) in node.arms.iter().enumerate() {
            for (l, lane) in arm.in_lanes.iter().enumerate() {
                for &o in &lane.to {
                    let turn = classify_turn(arm.angle_deg, node.arms[o].angle_deg);
                    // 同來向、同去向的服務車道，用來配對出口車道
                    let serving: Vec<usize> = arm
                        .in_lanes
                        .iter()
                        .enumerate()
                        .filter(|(_, ln)| ln.to.contains(&o))
                        .map(|(i, _)| i)
                        .collect();
                    let r = serving.iter().position(|&i| i == l).unwrap_or(0);
                    let n_out = usize::from(node.arms[o].out_lanes).max(1);
                    let out_lane = match turn {
                        Turn::Right => n_out - 1 - (serving.len() - 1 - r).min(n_out - 1),
                        _ => r.min(n_out - 1),
                    };
                    let p0 = self.stop_point(ni, ai, l);
                    let p3 = self.exit_point(ni, o, out_lane);
                    let u_in = unit(arm.angle_deg);
                    let u_out = unit(node.arms[o].angle_deg);
                    let dist = ((p3[0] - p0[0]).powi(2) + (p3[1] - p0[1]).powi(2)).sqrt();
                    let k = 0.4 * dist;
                    let pts = bezier(p0, add(p0, u_in, -k), add(p3, u_out, -k), p3, 16);
                    let v_arm = arm.speed_kmh / 3.6;
                    let limit = match turn {
                        Turn::Through => v_arm.min(SPEED_THROUGH_CAP),
                        Turn::Left => v_arm.min(SPEED_LEFT),
                        Turn::Right => v_arm.min(SPEED_RIGHT),
                    };
                    let mi = self.moves.len();
                    let seg_cross = self.segs.len();
                    self.segs
                        .push(Seg::new(SegKind::Cross { mv: mi }, pts, limit, v_arm));
                    let len = self.segs[seg_cross].len;
                    self.moves.push(Move {
                        node: ni,
                        in_arm: ai,
                        in_lane: l,
                        out_arm: o,
                        out_lane,
                        turn,
                        seg_in: self.nodes[ni].in_seg[ai][l],
                        seg_cross,
                        seg_out: self.nodes[ni].out_seg[o][out_lane],
                        len,
                        confs: vec![],
                        special: Special::None,
                    });
                    self.nodes[ni].moves.push(mi);
                }
            }
        }
    }

    fn build_conflicts(&mut self, map: &LabMap, ni: usize) {
        let ids = self.nodes[ni].moves.clone();
        let ctl = self.nodes[ni].control.clone();
        for &a in &ids {
            for &b in &ids {
                if a == b {
                    continue;
                }
                let (ma, mb) = (&self.moves[a], &self.moves[b]);
                // 同來向的兩條車道不互相讓行；但並進同一條出口車道（減車道）要有匯入規則
                let lane_merge = ma.in_arm == mb.in_arm
                    && ma.in_lane != mb.in_lane
                    && ma.out_arm != NONE
                    && ma.out_arm == mb.out_arm
                    && ma.out_lane == mb.out_lane;
                if ma.in_arm == mb.in_arm && !lane_merge {
                    continue;
                }
                // 自行車動線的衝突點另外明確指定（build_bike_conflicts）
                if ma.special == Special::Bike || mb.special == Special::Bike {
                    continue;
                }
                // 二段式左轉：兩條第一段互不相干；待轉區旁就是橫向來向，不算衝突
                let two = |m: &Move| matches!(m.special, Special::TwoStage { .. });
                if two(ma) && two(mb) {
                    continue;
                }
                if let Special::TwoStage { skip_arm, .. } = ma.special
                    && mb.in_arm == skip_arm
                {
                    continue;
                }
                if let Special::TwoStage { skip_arm, .. } = mb.special
                    && ma.in_arm == skip_arm
                {
                    continue;
                }
                // 對向兩個左轉：軌跡互相錯開，不算衝突
                if ma.turn == Turn::Left
                    && mb.turn == Turn::Left
                    && self.nodes[ni].opposite[ma.in_arm] == Some(mb.in_arm)
                {
                    continue;
                }
                let merge = ma.out_arm == mb.out_arm && ma.out_lane == mb.out_lane;
                let hit = if merge {
                    Some((ma.len, mb.len))
                } else {
                    poly_intersect(&self.segs[ma.seg_cross], &self.segs[mb.seg_cross])
                };
                let Some((sa, sb)) = hit else { continue };
                let rel = rel_for(&ctl, ma, mb, merge, self.nodes[ni].merge_tw102);
                self.moves[a].confs.push(Conf {
                    other: b,
                    s_self: sa,
                    s_other: sb,
                    rel,
                });
            }
        }
        let _ = map;
    }

    /// 號誌路口的輕型車專用動線：機車二段式左轉第一段、自行車專用道直行。
    fn build_special(&mut self, map: &LabMap, ni: usize) {
        let node = &map.nodes[ni];
        let fac = &node.facility;
        if !matches!(node.control, Control::Signal(_)) || !(fac.two_stage_left || fac.bike_lane) {
            return;
        }
        let base: Vec<usize> = self.nodes[ni].moves.clone();
        for a in 0..node.arms.len() {
            let pick = |this: &Net, f: &dyn Fn(&Move) -> bool| -> Option<usize> {
                base.iter()
                    .copied()
                    .filter(|&m| this.moves[m].in_arm == a && f(&this.moves[m]))
                    .max_by_key(|&m| this.moves[m].in_lane)
            };
            let Some(thr) = pick(self, &|m| m.turn == Turn::Through) else {
                continue;
            };
            let v_arm = node.arms[a].speed_kmh / 3.6;
            if fac.two_stage_left {
                let right = pick(self, &|m| m.turn == Turn::Right).map(|m| self.moves[m].out_arm);
                let left = pick(self, &|m| m.turn == Turn::Left).map(|m| self.moves[m].out_arm);
                if let (Some(c), Some(o)) = (right, left) {
                    let b = base
                        .iter()
                        .copied()
                        .filter(|&m| {
                            self.moves[m].in_arm == c
                                && self.moves[m].out_arm == o
                                && self.moves[m].turn == Turn::Through
                        })
                        .max_by_key(|&m| self.moves[m].in_lane);
                    if let Some(b) = b {
                        let r = self.moves[thr].in_lane;
                        let p0 = self.stop_point(ni, a, r);
                        let (bx, by, _) = self.segs[self.moves[b].seg_cross].at(TWO_STAGE_BOX_S);
                        let pts: Vec<P> = (0..=8)
                            .map(|i| {
                                let f = f64::from(i) / 8.0;
                                [p0[0] + (bx - p0[0]) * f, p0[1] + (by - p0[1]) * f]
                            })
                            .collect();
                        let mi = self.moves.len();
                        let seg_cross = self.segs.len();
                        self.segs.push(Seg::new(
                            SegKind::Cross { mv: mi },
                            pts,
                            v_arm.min(SPEED_THROUGH_CAP),
                            v_arm,
                        ));
                        let len = self.segs[seg_cross].len;
                        self.moves.push(Move {
                            node: ni,
                            in_arm: a,
                            in_lane: r,
                            out_arm: NONE,
                            out_lane: NONE,
                            turn: Turn::Through,
                            seg_in: self.nodes[ni].in_seg[a][r],
                            seg_cross,
                            seg_out: self.moves[b].seg_out,
                            len,
                            confs: vec![],
                            special: Special::TwoStage {
                                b_move: b,
                                box_s: TWO_STAGE_BOX_S,
                                skip_arm: c,
                            },
                        });
                        self.nodes[ni].moves.push(mi);
                        self.nodes[ni].two_stage[a] = Some(mi);
                    }
                }
            }
            if fac.bike_lane
                && let Some(t) = self.nodes[ni].opposite[a]
                && node.arms[t].out_lanes > 0
            {
                let r = self.moves[thr].in_lane;
                let n_out = usize::from(node.arms[t].out_lanes);
                // 自行車道：在進口最外側車道外緣再往外 BIKE_LANE_EXTRA，對向出口也一樣，兩端橫向位置相同
                let (ga, gt) = (&self.geo[ni].arms[a], &self.geo[ni].arms[t]);
                let c = self.geo[ni].center;
                let p0 = add(
                    add(c, ga.u, ga.d_stop),
                    ga.rin,
                    ga.lat + ga.in_ext + BIKE_LANE_EXTRA,
                );
                let p3 = add(
                    add(c, gt.u, gt.d_stop),
                    gt.rin,
                    gt.lat - gt.out_ext_near - BIKE_LANE_EXTRA,
                );
                let pts: Vec<P> = (0..=8)
                    .map(|i| {
                        let f = f64::from(i) / 8.0;
                        [p0[0] + (p3[0] - p0[0]) * f, p0[1] + (p3[1] - p0[1]) * f]
                    })
                    .collect();
                let mi = self.moves.len();
                let seg_cross = self.segs.len();
                self.segs.push(Seg::new(
                    SegKind::Cross { mv: mi },
                    pts,
                    v_arm.min(SPEED_THROUGH_CAP),
                    v_arm,
                ));
                let len = self.segs[seg_cross].len;
                let seg_out = self.nodes[ni].out_seg[t][n_out - 1];
                self.moves.push(Move {
                    node: ni,
                    in_arm: a,
                    in_lane: r,
                    out_arm: NONE,
                    out_lane: n_out - 1,
                    turn: Turn::Through,
                    seg_in: self.nodes[ni].in_seg[a][r],
                    seg_cross,
                    seg_out,
                    len,
                    confs: vec![],
                    special: Special::Bike,
                });
                self.nodes[ni].moves.push(mi);
                self.nodes[ni].bike_mv[a] = Some(mi);
            }
        }
    }

    /// 自行車直行與「同來向右轉車」「對向左轉車」的衝突：汽車讓自行車。
    /// 衝突點取汽車動線終點在自行車路徑上的投影（車在轉完彎、駛入出口車道的位置）。
    fn build_bike_conflicts(&mut self, ni: usize) {
        let ids = self.nodes[ni].moves.clone();
        for &k in &ids {
            if self.moves[k].special != Special::Bike {
                continue;
            }
            let (ka, kseg) = (self.moves[k].in_arm, self.moves[k].seg_cross);
            let opp = self.nodes[ni].opposite[ka];
            let (p0, p1) = {
                let sg = &self.segs[kseg];
                (sg.pts[0], sg.pts[sg.pts.len() - 1])
            };
            let (dx, dy) = (p1[0] - p0[0], p1[1] - p0[1]);
            let klen = self.segs[kseg].len.max(1e-9);
            for &r in &ids {
                let m = &self.moves[r];
                if m.special != Special::None {
                    continue;
                }
                let hits = (m.in_arm == ka && m.turn == Turn::Right)
                    || (Some(m.in_arm) == opp && m.turn == Turn::Left);
                if !hits {
                    continue;
                }
                let end = self.segs[m.seg_cross].pts[self.segs[m.seg_cross].pts.len() - 1];
                let s_k = (((end[0] - p0[0]) * dx + (end[1] - p0[1]) * dy) / klen).clamp(0.0, klen);
                let r_len = m.len;
                self.moves[r].confs.push(Conf {
                    other: k,
                    s_self: r_len,
                    s_other: s_k,
                    rel: Rel::Gap(TC_BIKE_YIELD),
                });
                self.moves[k].confs.push(Conf {
                    other: r,
                    s_self: s_k,
                    s_other: r_len,
                    rel: Rel::Free,
                });
            }
        }
    }

    fn build_ring(&mut self, map: &LabMap, ni: usize) {
        let node = &map.nodes[ni];
        let Control::Roundabout {
            radius_m,
            ring_lanes,
            ..
        } = node.control
        else {
            return;
        };
        let lanes = usize::from(ring_lanes);
        let n = node.arms.len();
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by(|&a, &b| {
            node.arms[a]
                .angle_deg
                .rem_euclid(360.0)
                .total_cmp(&node.arms[b].angle_deg.rem_euclid(360.0))
        });
        let mut pos_in_order = vec![0; n];
        for (k, &a) in order.iter().enumerate() {
            pos_in_order[a] = k;
        }
        let r_mid = radius_m - lanes as f64 * LANE_W / 2.0;
        let two_pi = 2.0 * std::f64::consts::PI;
        let phi_out: Vec<f64> = node
            .arms
            .iter()
            .map(|a| rad(a.angle_deg) - (f64::from(a.out_lanes) * LANE_W / 2.0) / r_mid.max(1.0))
            .collect();
        let phi_in: Vec<f64> = node
            .arms
            .iter()
            .map(|a| rad(a.angle_deg) + (a.in_lanes.len() as f64 * LANE_W / 2.0) / r_mid.max(1.0))
            .collect();
        let c = self.nodes[ni].center;
        let v_ref = node.arms.iter().map(|a| a.speed_kmh).sum::<f64>() / n as f64 / 3.6;
        let mut segs = vec![vec![NONE; lanes]; n];
        let mut spans = vec![0.0; n];
        for k in 0..n {
            let a0 = order[k];
            let a1 = order[(k + 1) % n];
            let mut span = (phi_out[a1] - phi_out[a0]).rem_euclid(two_pi);
            if span < 1e-6 {
                span = two_pi;
            }
            spans[k] = span;
            for lane in 0..lanes {
                let r = radius_m - (lanes - lane) as f64 * LANE_W + LANE_W / 2.0;
                let steps = ((span / rad(5.0)).ceil() as usize).max(2);
                let pts = (0..=steps)
                    .map(|i| {
                        let phi = phi_out[a0] + span * i as f64 / steps as f64;
                        [c[0] + r * libm::cos(phi), c[1] + r * libm::sin(phi)]
                    })
                    .collect();
                let idx = self.segs.len();
                self.segs.push(Seg::new(
                    SegKind::Ring { node: ni, k, lane },
                    pts,
                    SPEED_RING,
                    v_ref,
                ));
                segs[k][lane] = idx;
            }
        }
        let mut entry_pos = vec![vec![0.0; lanes]; n];
        for a in 0..n {
            let k = pos_in_order[a];
            let delta = (phi_in[a] - phi_out[a]).rem_euclid(two_pi);
            for lane in 0..lanes {
                let r = radius_m - (lanes - lane) as f64 * LANE_W + LANE_W / 2.0;
                let len = self.segs[segs[k][lane]].len;
                entry_pos[a][lane] = (r * delta).min(len - 1.0).max(0.0);
            }
        }
        self.nodes[ni].ring = Some(Ring {
            lanes,
            order,
            pos_in_order,
            segs,
            entry_pos,
        });
    }

    /// 圓環：進口段的終點接到環道的進入點、出口段的起點接到環道的駛離點，位置不跳。
    /// 進口車道 l 取環道車道 l（單車道與渦輪式與路線一致；一般雙車道的內側進入仍可能差半個車道寬）。
    fn join_ring_ends(&mut self, map: &LabMap, ni: usize) {
        let Some(ring) = self.nodes[ni].ring.clone() else {
            return;
        };
        let n = ring.order.len();
        for (ai, arm) in map.nodes[ni].arms.iter().enumerate() {
            let k = ring.pos_in_order[ai];
            for l in 0..arm.in_lanes.len() {
                let rl = l.min(ring.lanes - 1);
                let sg = self.nodes[ni].in_seg[ai][l];
                if sg == NONE || matches!(self.segs[sg].kind, SegKind::Approach { .. }) {
                    let (x, y, _) = self.segs[ring.segs[k][rl]].at(ring.entry_pos[ai][rl]);
                    let old = self.segs[sg].clone();
                    let mut pts = old.pts.clone();
                    pts.push([x, y]);
                    self.segs[sg] = Seg::new(old.kind, pts, old.limit, old.vref);
                }
            }
            for j in 0..usize::from(arm.out_lanes) {
                let rl = j.min(ring.lanes - 1);
                let sg = self.nodes[ni].out_seg[ai][j];
                let prev = ring.segs[(k + n - 1) % n][rl];
                let p = self.segs[prev].pts[self.segs[prev].pts.len() - 1];
                if self.segs[sg].kind == SegKind::Exit {
                    let old = self.segs[sg].clone();
                    let mut pts = vec![p];
                    pts.extend(old.pts.iter().copied());
                    self.segs[sg] = Seg::new(old.kind, pts, old.limit, old.vref);
                }
            }
        }
    }

    /// 動線索引表：(node, in_arm, in_lane, out_arm) → move。
    #[allow(dead_code)]
    pub fn move_table(&self) -> HashMap<(usize, usize, usize, usize), usize> {
        self.moves
            .iter()
            .enumerate()
            .map(|(i, m)| ((m.node, m.in_arm, m.in_lane, m.out_arm), i))
            .collect()
    }
}

/// 《道路交通安全規則》第 102 條第 1 項第 8 款：對向的左轉車與右轉車要進入同一車道時，右轉車讓左轉車先行。
/// 左轉車先行（`MergeFirst`，只在右轉車已經進到路口裡時才等）；右轉車讓已駛入或正在動的左轉車（`MergeYield`），
/// 還停著等對向空檔的左轉車不算，所以右轉車不會被它擋住（見 `micro.rs` 的 `guard`）。
/// 出口有兩條以上車道時，右轉進外側、左轉進內側，兩條動線不會進同一條出口車道，根本不會走到這裡。
/// 其餘組合回 `None`，維持先到先走。
fn merge_rule_tw102(a: &Move, b: &Move) -> Option<Rel> {
    match (a.turn, b.turn) {
        (Turn::Left, Turn::Right) => Some(Rel::MergeFirst),
        (Turn::Right, Turn::Left) => Some(Rel::MergeYield(TC_MERGE)),
        _ => None,
    }
}

fn rel_for(ctl: &Control, a: &Move, b: &Move, merge: bool, prio_merge: bool) -> Rel {
    let class_rel = |a: &Move, b: &Move, tc_left: f64| -> Rel {
        if merge || a.turn == b.turn {
            Rel::Fcfs
        } else if prio(a.turn) < prio(b.turn) {
            Rel::Free
        } else {
            Rel::Gap(tc_left)
        }
    };
    match ctl {
        Control::Uncontrolled | Control::Roundabout { .. } => Rel::Free,
        Control::AllWayStop => Rel::Fcfs,
        Control::Signal(_) => (prio_merge && merge)
            .then(|| merge_rule_tw102(a, b))
            .flatten()
            .unwrap_or_else(|| class_rel(a, b, TC_LEFT_SIGNAL)),
        Control::TwoWayStop | Control::TwoWayYield => {
            // minor 旗標在 NodeNet 上；這裡用 Move 的來向無法判斷，由呼叫端另外處理
            class_rel(a, b, TC_LEFT_MAJOR)
        }
    }
}

impl Net {
    /// 兩向停車／讓路：依主次要道路修正讓行關係（需要 minor 旗標，編譯後補上）。
    pub(crate) fn fix_two_way(&mut self) {
        for ni in 0..self.nodes.len() {
            let yield_only = match self.nodes[ni].control {
                Control::TwoWayStop => false,
                Control::TwoWayYield => true,
                _ => continue,
            };
            let minor = self.nodes[ni].minor.clone();
            let ids = self.nodes[ni].moves.clone();
            for &a in &ids {
                let (ina, turna) = (self.moves[a].in_arm, self.moves[a].turn);
                for ci in 0..self.moves[a].confs.len() {
                    let other = self.moves[a].confs[ci].other;
                    let inb = self.moves[other].in_arm;
                    let merge = self.moves[a].confs[ci].s_self >= self.moves[a].len - 1e-6
                        && self.moves[a].confs[ci].s_other >= self.moves[other].len - 1e-6;
                    let reduce = if yield_only { YIELD_TC_REDUCE } else { 0.0 };
                    let rel = match (minor[ina], minor[inb]) {
                        (true, false) => Rel::Gap(tc_minor(turna, !yield_only) - reduce),
                        (false, true) => Rel::Free,
                        _ => {
                            let b = &self.moves[other];
                            let a_ = &self.moves[a];
                            let tc = if minor[ina] {
                                tc_minor(turna, !yield_only) - reduce
                            } else {
                                TC_LEFT_MAJOR
                            };
                            if let Some(r) = (merge && self.nodes[ni].merge_tw102)
                                .then(|| merge_rule_tw102(a_, b))
                                .flatten()
                            {
                                r
                            } else if merge || a_.turn == b.turn {
                                Rel::Fcfs
                            } else if prio(a_.turn) < prio(b.turn) {
                                Rel::Free
                            } else {
                                Rel::Gap(tc)
                            }
                        }
                    };
                    self.moves[a].confs[ci].rel = rel;
                }
            }
        }
    }
}
