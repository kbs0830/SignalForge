//! 把 [`LabMap`] 編譯成模擬用的內部路網：路段（approach／cross／ring／exit）、動線、衝突表。

use std::collections::HashMap;

use super::map::{Control, LabError, LabMap, Turn, classify_turn};
use super::params::*;

pub(crate) type P = [f64; 2];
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
}

#[derive(Debug, Clone)]
pub(crate) struct Conf {
    pub other: usize,
    pub s_self: f64,
    pub s_other: f64,
    pub rel: Rel,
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
    pub radius: f64,
    pub control: Control,
    pub minor: Vec<bool>,
    pub in_seg: Vec<Vec<usize>>,
    pub out_seg: Vec<Vec<usize>>,
    pub moves: Vec<usize>,
    pub opposite: Vec<Option<usize>>,
    pub ring: Option<Ring>,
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
}

fn rad(d: f64) -> f64 {
    d * std::f64::consts::PI / 180.0
}

fn unit(deg: f64) -> P {
    [libm::cos(rad(deg)), libm::sin(rad(deg))]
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

fn tc_minor(turn: Turn) -> f64 {
    match turn {
        Turn::Left => TC_MINOR_LEFT,
        Turn::Through => TC_MINOR_THROUGH,
        Turn::Right => TC_MINOR_RIGHT,
    }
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
        };
        for (ni, n) in map.nodes.iter().enumerate() {
            net.nodes.push(NodeNet {
                center: [n.x, n.y],
                radius: n.radius(),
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
            } else {
                net.build_moves(map, ni);
            }
        }
        net.lane_crosses = vec![vec![]; net.segs.len()];
        net.seg_move = vec![NONE; net.segs.len()];
        for (mi, m) in net.moves.iter().enumerate() {
            net.lane_crosses[m.seg_in].push(m.seg_cross);
            net.seg_move[m.seg_cross] = mi;
        }
        for ni in 0..map.nodes.len() {
            if net.nodes[ni].ring.is_none() {
                net.build_conflicts(map, ni);
            }
        }
        net.fix_two_way();
        Ok(net)
    }

    /// 進口車道停止線點、出口車道起點。
    fn stop_point(&self, map: &LabMap, ni: usize, arm: usize, lane: usize) -> P {
        let nn = &self.nodes[ni];
        let u = unit(map.nodes[ni].arms[arm].angle_deg);
        let right_in = [-u[1], u[0]];
        let o = (lane as f64 + 0.5) * LANE_W;
        let along = (nn.radius * nn.radius - o * o).max(1.0).sqrt();
        add(add(nn.center, u, along), right_in, o)
    }

    fn exit_point(&self, map: &LabMap, ni: usize, arm: usize, lane: usize) -> P {
        let nn = &self.nodes[ni];
        let u = unit(map.nodes[ni].arms[arm].angle_deg);
        let right_out = [u[1], -u[0]];
        let o = (lane as f64 + 0.5) * LANE_W;
        let along = (nn.radius * nn.radius - o * o).max(1.0).sqrt();
        add(add(nn.center, u, along), right_out, o)
    }

    fn build_edge_segs(&mut self, map: &LabMap) -> Result<(), LabError> {
        // 1) 出口（外部或連接段）
        for (ni, n) in map.nodes.iter().enumerate() {
            for (ai, a) in n.arms.iter().enumerate() {
                let v = a.speed_kmh / 3.6;
                let link = map.link_of(ni, ai);
                for j in 0..usize::from(a.out_lanes) {
                    let start = self.exit_point(map, ni, ai, j);
                    let idx = self.segs.len();
                    if let Some((pn, pa)) = link {
                        let end = self.stop_point(map, pn, pa, j);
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
                        let u = unit(a.angle_deg);
                        let end = add(start, u, a.length_m);
                        self.segs
                            .push(Seg::new(SegKind::Exit, vec![start, end], v, v));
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
                    let stop = self.stop_point(map, ni, ai, l);
                    let u = unit(a.angle_deg);
                    let start = add(stop, u, a.length_m);
                    let idx = self.segs.len();
                    self.segs.push(Seg::new(
                        SegKind::Approach {
                            node: ni,
                            arm: ai,
                            lane: l,
                        },
                        vec![start, stop],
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
                    let p0 = self.stop_point(map, ni, ai, l);
                    let p3 = self.exit_point(map, ni, o, out_lane);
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
                if ma.in_arm == mb.in_arm {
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
                let rel = rel_for(&ctl, ma, mb, merge);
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

fn rel_for(ctl: &Control, a: &Move, b: &Move, merge: bool) -> Rel {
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
        Control::Signal(_) => class_rel(a, b, TC_LEFT_MAJOR),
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
                        (true, false) => Rel::Gap(tc_minor(turna) - reduce),
                        (false, true) => Rel::Free,
                        _ => {
                            let b = &self.moves[other];
                            let a_ = &self.moves[a];
                            let tc = if minor[ina] {
                                tc_minor(turna) - reduce
                            } else {
                                TC_LEFT_MAJOR
                            };
                            if merge || a_.turn == b.turn {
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
