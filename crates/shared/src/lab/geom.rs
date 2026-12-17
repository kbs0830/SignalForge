//! 路口幾何：每個來向的中心線（分向線）、進出口車道的橫向位置、停止線距離、路口鋪面多邊形。
//!
//! 座標與 `net.rs` 相同：x 向東、y 向北（靠右行駛的座標系，靠左行駛由輸出端鏡像）。
//!
//! 每個來向有一條**中心線**（分向線）：從路口中心沿 `angle_deg` 方向往外，加上 `lateral_m` 的橫向偏移。
//! 進口車道在中心線的「駕駛右手邊」，出口車道在另一邊，車道編號 0 最靠近中心線。
//! 同一條道路兩端的來向（對向）中心線共線，所以直行車從進口到對向出口是一直線，不會平移。
//!
//! 進口左轉專用道（附加車道）占用靠中心線的車道位置，直行車道往外排；對向的出口車道在路口端
//! 也往外讓出同樣的寬度（中央留一條槽化區），再以平滑的漸變段在遠處回到中心線旁。

use super::map::{Control, LabMap, LeftMode, Node, Turn, classify_turn};
use super::params::*;

pub(crate) type P = [f64; 2];

pub(crate) fn rad(d: f64) -> f64 {
    d * std::f64::consts::PI / 180.0
}

pub(crate) fn unit(deg: f64) -> P {
    [libm::cos(rad(deg)), libm::sin(rad(deg))]
}

pub(crate) fn add(a: P, b: P, k: f64) -> P {
    [a[0] + b[0] * k, a[1] + b[1] * k]
}

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1]]
}

fn dot(a: P, b: P) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

fn norm(a: P) -> P {
    let l = a[0].hypot(a[1]).max(1e-12);
    [a[0] / l, a[1] / l]
}

/// 平滑步階（0→1，兩端斜率為 0），漸變段用它讓車道不折角。
pub(crate) fn smooth(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// 距離路口端 `s` 公尺處的橫向位置：從近端值平滑漸變到遠端值，漸變段長 `taper`。
pub(crate) fn taper_off(near: f64, far: f64, s: f64, taper: f64) -> f64 {
    near + (far - near) * smooth(s / taper.max(1e-9))
}

/// 一個來向的幾何。
#[derive(Debug, Clone)]
pub(crate) struct ArmGeo {
    pub ang: f64,
    /// 從路口中心往外的單位向量。
    pub u: P,
    /// 駕駛進入時的右手邊單位向量（進口車道往這邊排）。
    pub rin: P,
    /// 中心線相對路口中心的橫向偏移（沿 `rin`）。
    pub lat: f64,
    pub n_in: usize,
    pub n_out: usize,
    /// 進口車道中心離中心線的距離：停止線處（近）與遠端。兩者只有偏心式左轉專用道不同。
    pub in_near: Vec<f64>,
    pub in_far: Vec<f64>,
    /// 出口車道中心離中心線的距離：路口端（近）與遠端。
    pub out_near: Vec<f64>,
    pub out_far: Vec<f64>,
    /// 進口最前面幾條「只能左轉」的專用道。
    pub bay: usize,
    pub offset_left: bool,
    /// 進口外緣、出口外緣離中心線的距離（路口端）；出口外緣在遠端的值。
    pub in_ext: f64,
    pub out_ext_near: f64,
    pub out_ext_far: f64,
    /// 與橫向道路相接的路口方框邊緣離中心的距離。
    pub d_mouth: f64,
    /// 鋪面多邊形（含轉角圓弧）在這個來向的外緣距離。
    pub d_poly: f64,
    pub d_stop: f64,
    pub length: f64,
    pub link: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct NodeGeo {
    pub center: P,
    /// 圓環外緣半徑；非圓環為 `None`。
    pub round: Option<f64>,
    pub signal: bool,
    pub arms: Vec<ArmGeo>,
    pub polygon: Vec<P>,
    /// 最大停止線距離（相容舊的 `radius`）。
    pub radius: f64,
}

impl ArmGeo {
    /// 中心線上距離中心 `d` 的點。
    pub fn axis_pt(&self, center: P, d: f64) -> P {
        add(add(center, self.u, d), self.rin, self.lat)
    }

    /// 進口車道 `lane` 在距離路口端（停止線）`s` 公尺處的中心點。
    pub fn in_pt(&self, center: P, lane: usize, s: f64) -> P {
        let off = taper_off(
            self.in_near[lane],
            self.in_far[lane],
            s,
            taper_len(self.length),
        );
        add(self.axis_pt(center, self.d_stop + s), self.rin, off)
    }

    /// 出口車道 `lane` 在距離路口端 `s` 公尺處的中心點。
    pub fn out_pt(&self, center: P, lane: usize, s: f64) -> P {
        let off = taper_off(
            self.out_near[lane],
            self.out_far[lane],
            s,
            taper_len(self.length),
        );
        add(self.axis_pt(center, self.d_stop + s), self.rin, -off)
    }
}

/// 漸變段長度：臂太短時縮短。
pub(crate) fn taper_len(length: f64) -> f64 {
    TAPER_M.min(length * 0.6).max(1.0)
}

fn node_geo(map: &LabMap, ni: usize) -> NodeGeo {
    let node: &Node = &map.nodes[ni];
    let center = [node.x, node.y];
    let round = match node.control {
        Control::Roundabout { radius_m, .. } => Some(radius_m),
        _ => None,
    };
    let signal = matches!(node.control, Control::Signal(_));
    let n = node.arms.len();
    let mut arms: Vec<ArmGeo> = node
        .arms
        .iter()
        .enumerate()
        .map(|(ai, a)| {
            let u = unit(a.angle_deg);
            let rin = [-u[1], u[0]];
            let bay = if round.is_some() {
                0
            } else {
                a.in_lanes
                    .iter()
                    .take_while(|l| {
                        l.to.iter().all(|&o| {
                            classify_turn(a.angle_deg, node.arms[o].angle_deg) == Turn::Left
                        })
                    })
                    .count()
            };
            // 專用道之後一定還有直行／右轉車道；全是左轉專用的來向（沒有直行）不算附加車道
            let bay = if bay >= a.in_lanes.len() { 0 } else { bay };
            let offset_left = a.left_mode == LeftMode::Offset && bay > 0;
            let in_far: Vec<f64> = (0..a.in_lanes.len())
                .map(|l| (l as f64 + 0.5) * LANE_W)
                .collect();
            let in_near: Vec<f64> = in_far
                .iter()
                .enumerate()
                .map(|(l, &o)| {
                    if offset_left && l < bay {
                        o - OFFSET_BAY_SHIFT_M
                    } else {
                        o
                    }
                })
                .collect();
            let link = map.link_of(ni, ai).is_some();
            ArmGeo {
                ang: a.angle_deg.rem_euclid(360.0),
                u,
                rin,
                lat: a.lateral_m,
                n_in: a.in_lanes.len(),
                n_out: usize::from(a.out_lanes),
                in_near,
                in_far,
                out_near: vec![],
                out_far: vec![],
                bay,
                offset_left,
                in_ext: a.in_lanes.len() as f64 * LANE_W,
                out_ext_near: 0.0,
                out_ext_far: 0.0,
                d_mouth: 0.0,
                d_poly: 0.0,
                d_stop: 0.0,
                length: a.length_m,
                link,
            }
        })
        .collect();
    // 對向來向（與 net.rs 相同的判斷）
    let opposite: Vec<Option<usize>> = (0..n)
        .map(|a| {
            (0..n).find(|&b| {
                b != a && {
                    let d = (node.arms[b].angle_deg - node.arms[a].angle_deg).rem_euclid(360.0);
                    (d - 180.0).abs() <= 25.0
                }
            })
        })
        .collect();
    // 出口車道：路口端讓出對向專用道的寬度，遠端回到中心線旁
    let bays: Vec<usize> = arms.iter().map(|a| a.bay).collect();
    let aligned = node.facility.aligned_median;
    for (ai, a) in arms.iter_mut().enumerate() {
        let gap = opposite[ai].map_or(0, |b| bays[b]) as f64 * LANE_W;
        a.out_near = (0..a.n_out)
            .map(|j| gap + (j as f64 + 0.5) * LANE_W)
            .collect();
        // 對稱路面（`Facility::aligned_median`）：出口車道不往中心線收回，對向左轉專用道讓出的槽化區沿整個進口段保留，
        // 路面以中心線為軸左右對稱，直行車道在路口兩側正對（本專題的模型每條車道都開滿整個進口段）。
        a.out_far = if a.link || aligned {
            a.out_near.clone()
        } else {
            (0..a.n_out).map(|j| (j as f64 + 0.5) * LANE_W).collect()
        };
        a.out_ext_near = if a.n_out > 0 {
            gap + a.n_out as f64 * LANE_W
        } else {
            0.0
        };
        a.out_ext_far = if a.link || aligned {
            a.out_ext_near
        } else {
            a.n_out as f64 * LANE_W
        };
    }
    // 方框邊緣與停止線距離
    if let Some(r) = round {
        for a in &mut arms {
            a.d_mouth = r;
            a.d_poly = r;
            a.d_stop = r + 1.0;
        }
    } else {
        let snap: Vec<(P, P, f64, f64, f64)> = arms
            .iter()
            .map(|a| (a.u, a.rin, a.lat, a.in_ext, a.out_ext_near))
            .collect();
        // 全部來向兩兩平行或垂直（既有所有模板）：用下面的原算法，結果逐位不變。
        // 只要有來向夾角不是 0／90／180 度（例如六岔路口每 60 度一條），改用斜交的算法。
        let oblique = snap.iter().enumerate().any(|(i, x)| {
            snap.iter().skip(i + 1).any(|y| {
                let d = dot(x.0, y.0).abs();
                d > 1e-6 && d < 1.0 - 1e-6
            })
        });
        for (ai, a) in arms.iter_mut().enumerate() {
            let mut dm: f64 = 0.0;
            for (bi, &(ub, rb, lb, ine, oute)) in snap.iter().enumerate() {
                if oblique {
                    if bi == ai {
                        continue;
                    }
                    // 來向 a、b 夾角 θ：兩條路面朝向對方的外緣相交處，到路口中心的距離
                    // d_a = (e_b + e_a·cosθ) / sinθ（θ = 90 度時就是 e_b）。夾角太小或接近對向的略過。
                    let cos_t = dot(ub, a.u);
                    let cross = a.u[0] * ub[1] - a.u[1] * ub[0];
                    if cross.abs() < 0.17 {
                        continue;
                    }
                    let (ea, eb) = if cross > 0.0 {
                        (a.lat + a.in_ext, oute - lb)
                    } else {
                        (a.out_ext_near - a.lat, lb + ine)
                    };
                    dm = dm.max((eb + ea * cos_t) / cross.abs());
                    continue;
                }
                if bi == ai || dot(ub, a.u).abs() > 0.5 {
                    continue;
                }
                // 橫向來向 b 在 a 的外向方向上最遠的鋪面位置
                let d = dot(rb, a.u);
                let ext = if d > 0.5 {
                    lb + ine
                } else if d < -0.5 {
                    oute - lb
                } else {
                    continue;
                };
                dm = dm.max(ext);
            }
            if dm <= 0.0 {
                dm = a.in_ext.max(a.out_ext_near).max(LANE_W);
            }
            a.d_mouth = dm;
            a.d_poly = dm;
            a.d_stop = dm
                + if signal {
                    CROSSWALK_GAP + CROSSWALK_W + STOP_AFTER_CROSSWALK
                } else {
                    STOP_GAP_NO_CROSSWALK
                };
        }
    }
    let radius = arms.iter().map(|a| a.d_stop).fold(0.0, f64::max);
    let mut g = NodeGeo {
        center,
        round,
        signal,
        arms,
        polygon: vec![],
        radius,
    };
    g.polygon = build_polygon(&mut g);
    g
}

/// 兩條射線 `p1 + d1·t`、`p2 + d2·s` 的交點。
fn intersect(p1: P, d1: P, p2: P, d2: P) -> Option<P> {
    let det = d1[0] * d2[1] - d1[1] * d2[0];
    if det.abs() < 1e-9 {
        return None;
    }
    let w = sub(p2, p1);
    let t = (w[0] * d2[1] - w[1] * d2[0]) / det;
    Some(add(p1, d1, t))
}

/// 路口鋪面多邊形（逆時針），含轉角圓弧。圓環是外緣圓。
fn build_polygon(g: &mut NodeGeo) -> Vec<P> {
    let c = g.center;
    if let Some(r) = g.round {
        return (0..48)
            .map(|i| {
                let a = std::f64::consts::TAU * f64::from(i) / 48.0;
                [c[0] + r * libm::cos(a), c[1] + r * libm::sin(a)]
            })
            .collect();
    }
    let n = g.arms.len();
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| {
        g.arms[a]
            .ang
            .total_cmp(&g.arms[b].ang)
            .then(g.arms[a].lat.total_cmp(&g.arms[b].lat))
    });
    // 每個轉角（相鄰兩個來向之間）的圓弧
    struct Corner {
        ta: P,
        tb: P,
        arc: Vec<P>,
    }
    let mut corners: Vec<Option<Corner>> = Vec::new();
    for k in 0..n {
        let a = &g.arms[order[k]];
        let b = &g.arms[order[(k + 1) % n]];
        let theta = libm::acos(dot(a.u, b.u).clamp(-1.0, 1.0));
        let ccw_diff = (b.ang - a.ang).rem_euclid(360.0);
        if !(rad(10.0)..=rad(170.0)).contains(&theta) || ccw_diff > 180.0 || ccw_diff < 10.0 {
            corners.push(None);
            continue;
        }
        let ea = add(c, a.rin, a.lat + a.in_ext);
        let eb = add(c, b.rin, b.lat - b.out_ext_near);
        let Some(kpt) = intersect(ea, a.u, eb, b.u) else {
            corners.push(None);
            continue;
        };
        let t = CURB_R / libm::tan(theta / 2.0);
        let ta = add(kpt, a.u, t);
        let tb = add(kpt, b.u, t);
        let bis = norm([a.u[0] + b.u[0], a.u[1] + b.u[1]]);
        let cc = add(kpt, bis, CURB_R / libm::sin(theta / 2.0));
        let a0 = libm::atan2(ta[1] - cc[1], ta[0] - cc[0]);
        let mut a1 = libm::atan2(tb[1] - cc[1], tb[0] - cc[0]);
        // 弧要走「靠近 K 的那一邊」：取短弧
        let mut d = a1 - a0;
        while d > std::f64::consts::PI {
            d -= std::f64::consts::TAU;
        }
        while d < -std::f64::consts::PI {
            d += std::f64::consts::TAU;
        }
        a1 = a0 + d;
        let steps = 6;
        let arc = (1..steps)
            .map(|i| {
                let ang = a0 + (a1 - a0) * f64::from(i) / f64::from(steps);
                [
                    cc[0] + CURB_R * libm::cos(ang),
                    cc[1] + CURB_R * libm::sin(ang),
                ]
            })
            .collect();
        corners.push(Some(Corner { ta, tb, arc }));
    }
    // 每個來向的鋪面外緣距離：不小於兩側圓弧切點的位置
    for k in 0..n {
        let ai = order[k];
        let mut d = g.arms[ai].d_mouth;
        if let Some(cn) = &corners[k] {
            d = d.max(dot(sub(cn.ta, c), g.arms[ai].u));
        }
        if let Some(cn) = &corners[(k + n - 1) % n] {
            d = d.max(dot(sub(cn.tb, c), g.arms[ai].u));
        }
        g.arms[ai].d_poly = d;
    }
    let mut poly: Vec<P> = Vec::new();
    for k in 0..n {
        let a = &g.arms[order[k]];
        let q1 = add(add(c, a.u, a.d_poly), a.rin, a.lat - a.out_ext_near);
        let q2 = add(add(c, a.u, a.d_poly), a.rin, a.lat + a.in_ext);
        poly.push(q1);
        poly.push(q2);
        if let Some(cn) = &corners[k] {
            poly.push(cn.ta);
            poly.extend(cn.arc.iter().copied());
            poly.push(cn.tb);
        }
    }
    poly
}

pub(crate) fn compute(map: &LabMap) -> Vec<NodeGeo> {
    (0..map.nodes.len()).map(|ni| node_geo(map, ni)).collect()
}

/// 點是否在多邊形內（射線法）。
#[cfg(test)]
pub(crate) fn point_in_poly(p: P, poly: &[P]) -> bool {
    let mut inside = false;
    let n = poly.len();
    let mut j = n - 1;
    for i in 0..n {
        let (a, b) = (poly[i], poly[j]);
        if (a[1] > p[1]) != (b[1] > p[1])
            && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
        {
            inside = !inside;
        }
        j = i;
    }
    inside
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 十字路口方框與停止線() {
        let p = LabMap::template("cross").unwrap();
        let g = compute(&p.map);
        let a = &g[0].arms[0];
        // 進口 3 條（含專用道）、出口 2 條；出口在路口端讓出 1 條車道寬
        assert_eq!(a.n_in, 3);
        assert_eq!(a.bay, 1);
        assert!((a.out_near[0] - 1.5 * LANE_W).abs() < 1e-9);
        assert!((a.out_far[0] - 0.5 * LANE_W).abs() < 1e-9);
        assert!(a.d_stop > a.d_mouth);
        assert!(g[0].polygon.len() >= 8);
    }
}
