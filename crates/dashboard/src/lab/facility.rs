//! 輕型車設施的畫面幾何：待轉區、自行車道、轉角護島。純計算，不碰瀏覽器，有單元測試。
//!
//! 模型（`shared::lab`）的 `LabLayout` 只給車道與動線的折線，不分設施。這裡從兩個地方推出要畫的東西：
//! - 路網的 `Facility` 設定（哪個路口有待轉區、自行車道、護島）；
//! - `layout.segs` 裡路口內的「特殊動線」：`net.rs` 的 `build_special` 用 9 個點的直線（一般動線是 17 個點的貝茲曲線），
//!   起點正好在進口停止線上的是機車二段式左轉的第一段，其餘是自行車專用道的直行。
//!
//! 所有座標已經是畫面座標（靠左行駛時 x 已鏡像），所以這裡只在「右手邊」「左手邊」上依 `drive_left` 換邊。

use signalforge_shared::lab::map::{Control, LabMap};
use signalforge_shared::lab::micro::{LabLayout, LayoutKind};
use signalforge_shared::lab::params::{BIKE_LANE_EXTRA, LANE_W, LATERAL_DRAW_M};

type P = [f64; 2];

/// `build_special` 產生的特殊動線的點數（一般動線是 17 個點）。
const SPECIAL_PTS: usize = 9;
/// 自行車道向前、向後各畫多長（公尺）。
const BIKE_EXTEND_M: f64 = 45.0;
/// 自行車在路口內的位置比在進口段多偏的距離：路口內走 `BIKE_LANE_EXTRA` 外的專用動線，進口段只偏 `LATERAL_DRAW_M`。
const BIKE_SHIFT_M: f64 = LANE_W / 2.0 + BIKE_LANE_EXTRA;
/// 轉角護島半徑（公尺），純畫面。
const ISLAND_R: f64 = 2.0;

/// 二段式左轉的待轉區（白框）。
#[derive(Debug, Clone, PartialEq)]
pub struct WaitBox {
    pub center: P,
    /// 框的長邊方向（單位向量，順著橫向來向的行進方向）。
    pub dir: P,
    pub len: f64,
    pub width: f64,
}

#[derive(Debug, Clone, Default)]
pub struct FacilityGeom {
    /// 每個 `layout.segs` 是不是特殊動線（一般路面與箭頭不畫它們）。
    pub special: Vec<bool>,
    /// 自行車道中心線（含前後延伸），畫成淡綠色帶。
    pub bike_paths: Vec<Vec<P>>,
    /// 自行車在路口內的顯示位置（兩點的線段）：判斷一台自行車是在路口內還是在進口、出口段。
    bike_cross: Vec<[P; 2]>,
    pub boxes: Vec<WaitBox>,
    /// 機車第一段（進口停止線 → 待轉區）的路徑。
    pub stage1: Vec<[P; 2]>,
    /// 轉角護島（中心、半徑）。
    pub islands: Vec<(P, f64)>,
}

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1]]
}

fn add(a: P, b: P, k: f64) -> P {
    [a[0] + b[0] * k, a[1] + b[1] * k]
}

fn norm(a: P) -> Option<P> {
    let l = a[0].hypot(a[1]);
    (l > 1e-9).then(|| [a[0] / l, a[1] / l])
}

fn dist(a: P, b: P) -> f64 {
    sub(a, b)[0].hypot(sub(a, b)[1])
}

/// 行進方向 `d` 的「道路外側」：右手邊（靠右行駛）或左手邊（靠左行駛，畫面已鏡像）。
fn outer(d: P, drive_left: bool) -> P {
    if drive_left {
        [-d[1], d[0]]
    } else {
        [d[1], -d[0]]
    }
}

fn dist_to_segment(p: P, a: P, b: P) -> f64 {
    let ab = sub(b, a);
    let l2 = ab[0] * ab[0] + ab[1] * ab[1];
    if l2 < 1e-12 {
        return dist(p, a);
    }
    let t = (((p[0] - a[0]) * ab[0] + (p[1] - a[1]) * ab[1]) / l2).clamp(0.0, 1.0);
    dist(p, add(a, ab, t))
}

/// 兩條直線 `p1 + d1·t` 與 `p2 + d2·s` 的交點；平行回傳 `None`。
fn intersect(p1: P, d1: P, p2: P, d2: P) -> Option<P> {
    let det = d1[0] * d2[1] - d1[1] * d2[0];
    if det.abs() < 1e-9 {
        return None;
    }
    let w = sub(p2, p1);
    let t = (w[0] * d2[1] - w[1] * d2[0]) / det;
    Some(add(p1, d1, t))
}

pub fn build(map: &LabMap, layout: &LabLayout) -> FacilityGeom {
    let left = map.drive_left;
    let mut g = FacilityGeom {
        special: vec![false; layout.segs.len()],
        ..FacilityGeom::default()
    };

    // 各 (路口, 來向, 車道) 進口段的終點與方向
    let approach_end = |node: usize, arm: usize, lane: usize| -> Option<P> {
        layout
            .segs
            .iter()
            .find(|s| {
                s.kind == LayoutKind::Approach && s.node == node && s.arm == arm && s.lane == lane
            })
            .and_then(|s| s.pts.last().copied())
    };

    for (i, s) in layout.segs.iter().enumerate() {
        if s.kind != LayoutKind::Cross || s.pts.len() != SPECIAL_PTS {
            continue;
        }
        g.special[i] = true;
        let (p0, p1) = (s.pts[0], s.pts[SPECIAL_PTS - 1]);
        let Some(d) = norm(sub(p1, p0)) else { continue };
        let on_stop_line = approach_end(s.node, s.arm, s.lane).is_some_and(|e| dist(e, p0) < 0.05);
        if on_stop_line {
            // 機車二段式左轉第一段：起點在停止線上，終點在橫向來向的待轉區
            g.stage1.push([p0, p1]);
            // 待轉區的長邊順著橫向來向：取離終點最近的進口段終點的方向
            let cross_dir = layout
                .segs
                .iter()
                .filter(|a| a.kind == LayoutKind::Approach && a.node == s.node && a.arm != s.arm)
                .filter_map(|a| {
                    let n = a.pts.len();
                    (n >= 2).then(|| (a.pts[n - 1], norm(sub(a.pts[n - 1], a.pts[n - 2]))))
                })
                .filter_map(|(e, dir)| dir.map(|dd| (dist(e, p1), dd)))
                .min_by(|x, y| x.0.total_cmp(&y.0))
                .map(|(_, dd)| dd);
            if let Some(cd) = cross_dir {
                // 待轉區在橫向來向的停止線前端；終點在停止線前 2 m，所以框的中心比終點略後退
                g.boxes.push(WaitBox {
                    center: add(p1, cd, -0.4),
                    dir: cd,
                    len: 3.2,
                    width: LANE_W - 0.5,
                });
            }
        } else {
            // 自行車專用道：顯示位置比動線再往外偏一個 LATERAL_DRAW_M
            let o = outer(d, left);
            let (a, b) = (add(p0, o, LATERAL_DRAW_M), add(p1, o, LATERAL_DRAW_M));
            g.bike_cross.push([a, b]);
            // 前後延伸順著進口車道的方向（路口內的動線會斜一點，因為進口與出口的車道數不同）
            let ext = layout
                .segs
                .iter()
                .find(|a| {
                    a.kind == LayoutKind::Approach
                        && a.node == s.node
                        && a.arm == s.arm
                        && a.lane == s.lane
                })
                .and_then(|a| {
                    let n = a.pts.len();
                    (n >= 2)
                        .then(|| norm(sub(a.pts[n - 1], a.pts[n - 2])))
                        .flatten()
                })
                .unwrap_or(d);
            g.bike_paths.push(vec![
                add(a, ext, -BIKE_EXTEND_M),
                a,
                b,
                add(b, ext, BIKE_EXTEND_M),
            ]);
        }
    }

    // 轉角護島：每個有自行車專用道與護島的號誌路口，每個「來向右手邊」的角落一個
    for (ni, n) in map.nodes.iter().enumerate() {
        if !(matches!(n.control, Control::Signal(_))
            && n.facility.protected_corner
            && n.facility.bike_lane)
        {
            continue;
        }
        let Some(ln) = layout.nodes.get(ni) else {
            continue;
        };
        // 在靠右行駛的座標裡算，最後再鏡像
        let c = [if left { -ln.x } else { ln.x }, ln.y];
        let unit = |deg: f64| [deg.to_radians().cos(), deg.to_radians().sin()];
        for (ai, a) in n.arms.iter().enumerate() {
            if a.in_lanes.is_empty() {
                continue;
            }
            // 右手邊（逆時針方向）最近的下一個來向
            let next = n
                .arms
                .iter()
                .enumerate()
                .filter(|(bi, b)| *bi != ai && b.out_lanes > 0)
                .map(|(bi, b)| (bi, (b.angle_deg - a.angle_deg).rem_euclid(360.0)))
                .filter(|(_, delta)| (30.0..=150.0).contains(delta))
                .min_by(|x, y| x.1.total_cmp(&y.1));
            let Some((bi, _)) = next else { continue };
            let b = &n.arms[bi];
            let (ua, ub) = (unit(a.angle_deg), unit(b.angle_deg));
            // 進口右緣線與鄰近來向出口側的緣線，交點就是路口的角落（外側再留自行車道的寬度）
            let ra = [-ua[1], ua[0]];
            let rb = [ub[1], -ub[0]];
            let wa = a.in_lanes.len() as f64 * LANE_W + 2.0;
            let wb = f64::from(b.out_lanes) * LANE_W + 2.0;
            let pa = add(c, ra, wa);
            let pb = add(c, rb, wb);
            if let Some(corner) = intersect(pa, ua, pb, ub) {
                let inward = norm(sub(c, corner)).unwrap_or([0.0, 0.0]);
                let mid = add(corner, inward, 0.8);
                let centre = if left { [-mid[0], mid[1]] } else { mid };
                g.islands.push((centre, ISLAND_R));
            }
        }
    }
    g
}

impl FacilityGeom {
    /// 有自行車專用道（畫面上才需要把進口、出口段的自行車對到車道上）。
    pub fn has_bike_lane(&self) -> bool {
        !self.bike_cross.is_empty()
    }

    /// 一台自行車要多往道路外側偏多少才會落在畫出來的自行車道上。
    ///
    /// 核心模型在路口內走自行車專用動線（比車道中心再往外 `BIKE_SHIFT_M`），但進口與出口段只偏 `LATERAL_DRAW_M`，
    /// 如果照原樣畫，車一進路口就橫跳 2.75 m。這裡只修畫面位置，不影響任何模擬數字。
    pub fn bike_shift(&self, pos: P, heading_deg: f64, drive_left: bool) -> P {
        if self
            .bike_cross
            .iter()
            .any(|[a, b]| dist_to_segment(pos, *a, *b) < 0.2)
        {
            return [0.0, 0.0];
        }
        let h = heading_deg.to_radians();
        let o = outer([h.cos(), h.sin()], drive_left);
        [o[0] * BIKE_SHIFT_M, o[1] * BIKE_SHIFT_M]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use signalforge_shared::lab::LabSim;

    fn geom(id: &str) -> (FacilityGeom, LabLayout) {
        let p = LabMap::template(id).unwrap();
        let sim = LabSim::new(&p.map, &p.demand, 1).unwrap();
        let layout = sim.layout();
        (build(&p.map, &layout), layout)
    }

    #[test]
    fn 一般路口沒有任何設施() {
        let (g, _) = geom("cross");
        assert!(g.special.iter().all(|s| !s));
        assert!(g.boxes.is_empty() && g.bike_paths.is_empty() && g.islands.is_empty());
    }

    #[test]
    fn 兩段式左轉每個來向一個待轉區() {
        for id in ["tw_moto_two_stage", "jp_genpatsu_two_stage"] {
            let (g, _) = geom(id);
            assert_eq!(g.boxes.len(), 4, "{id}");
            assert_eq!(g.stage1.len(), 4, "{id}");
            assert!(g.bike_paths.is_empty());
        }
        // 對照組沒有
        assert!(geom("tw_moto_none").0.boxes.is_empty());
        assert!(geom("tw_moto_box").0.boxes.is_empty());
    }

    #[test]
    fn 荷蘭保護型路口有自行車道和四個護島() {
        let (g, _) = geom("nl_protected_intersection");
        assert_eq!(g.bike_paths.len(), 4);
        assert_eq!(g.islands.len(), 4);
        assert!(g.has_bike_lane());
        // 一般路口有自行車道但沒有護島
        let (g, _) = geom("nl_conventional");
        assert_eq!(g.bike_paths.len(), 4);
        assert!(g.islands.is_empty());
    }

    #[test]
    fn 特殊動線不會被當成一般路面() {
        let (g, layout) = geom("nl_protected_intersection");
        assert_eq!(g.special.len(), layout.segs.len());
        assert_eq!(g.special.iter().filter(|s| **s).count(), 4);
    }

    #[test]
    fn 待轉區在橫向來向的停止線附近() {
        let (g, layout) = geom("tw_moto_two_stage");
        for b in &g.boxes {
            let near = layout
                .segs
                .iter()
                .filter(|s| s.kind == LayoutKind::Approach)
                .filter_map(|s| s.pts.last())
                .map(|e| dist(*e, b.center))
                .fold(f64::MAX, f64::min);
            assert!(near < 4.0, "待轉區離最近的停止線 {near} m");
        }
    }

    #[test]
    fn 自行車在路口內不偏移在進口段往外偏() {
        let (g, _) = geom("nl_protected_intersection");
        // 路口內：自行車道中心線上的點
        let [a, b] = g.bike_cross[0];
        let mid = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
        let h = (b[1] - a[1]).atan2(b[0] - a[0]).to_degrees();
        assert_eq!(g.bike_shift(mid, h, false), [0.0, 0.0]);
        // 進口段：離開自行車道的點要偏 2.75 m
        let d = g.bike_paths[0][0];
        let far = [d[0] + 1.0, d[1] + 1.0];
        let s = g.bike_shift(far, h, false);
        assert!((s[0].hypot(s[1]) - BIKE_SHIFT_M).abs() < 1e-9);
    }

    #[test]
    fn 靠左行駛的自行車偏向左手邊() {
        let o_r = outer([1.0, 0.0], false);
        let o_l = outer([1.0, 0.0], true);
        assert_eq!(o_r, [0.0, -1.0]);
        assert_eq!(o_l, [0.0, 1.0]);
    }

    #[test]
    fn 直線交點() {
        let p = intersect([0.0, 0.0], [1.0, 0.0], [5.0, -3.0], [0.0, 1.0]).unwrap();
        assert!((p[0] - 5.0).abs() < 1e-9 && p[1].abs() < 1e-9);
        assert!(intersect([0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 0.0]).is_none());
    }
}
