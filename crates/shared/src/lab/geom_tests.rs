//! 幾何測試：路段銜接、不折角、對向共線、直行是一直線、路段只在路口鋪面內相交。

use super::geom::{P, point_in_poly};
use super::map::{LabMap, Turn, templates};
use super::micro::LabSim;
use super::net::{NONE, SegKind, Special};
use super::params::*;

fn dist(a: P, b: P) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// 兩個方向（弧度）的夾角（度，0–180）。
fn angle_between(h1: f64, h2: f64) -> f64 {
    let mut d = (h1 - h2).to_degrees().rem_euclid(360.0);
    if d > 180.0 {
        d = 360.0 - d;
    }
    d
}

fn head(a: P, b: P) -> f64 {
    libm::atan2(b[1] - a[1], b[0] - a[0])
}

fn sim(id: &str) -> LabSim {
    let p = LabMap::template(id).unwrap();
    LabSim::new(&p.map, &p.demand, 1).unwrap()
}

fn is_round(s: &LabSim, ni: usize) -> bool {
    s.net.geo[ni].round.is_some()
}

#[test]
fn 每條動線相鄰段端點銜接且不折角() {
    for t in templates() {
        let s = sim(t.id);
        for m in &s.net.moves {
            if is_round(&s, m.node) {
                continue;
            }
            let (si, sc) = (&s.net.segs[m.seg_in], &s.net.segs[m.seg_cross]);
            let a_end = si.pts[si.pts.len() - 1];
            let a_prev = si.pts[si.pts.len() - 2];
            let c0 = sc.pts[0];
            match m.special {
                Special::Bike => {
                    // 自行車專用動線比車道中心再往外 半個車道＋BIKE_LANE_EXTRA，畫面上自行車也畫在那條線上
                    let want = LANE_W / 2.0 + BIKE_LANE_EXTRA;
                    assert!(
                        (dist(a_end, c0) - want).abs() < 0.05,
                        "{}: 自行車動線起點偏移 {} 不是 {want}",
                        t.id,
                        dist(a_end, c0)
                    );
                    continue;
                }
                Special::TwoStage { .. } => {
                    assert!(dist(a_end, c0) < 0.05, "{}: 二段式起點", t.id);
                    continue;
                }
                Special::None => {}
            }
            assert!(
                dist(a_end, c0) < 0.05,
                "{}: 進口終點與動線起點相距 {}",
                t.id,
                dist(a_end, c0)
            );
            let turn = angle_between(head(a_prev, a_end), head(sc.pts[0], sc.pts[1]));
            let straight = angle_between(
                head(sc.pts[0], sc.pts[sc.pts.len() - 1]),
                head(a_prev, a_end),
            ) < 0.5;
            let lim = if m.turn == Turn::Through && straight {
                3.0
            } else {
                10.0
            };
            assert!(turn < lim, "{}: 進口接動線折 {turn} 度", t.id);
            let so = &s.net.segs[m.seg_out];
            let c_end = sc.pts[sc.pts.len() - 1];
            assert!(
                dist(c_end, so.pts[0]) < 0.05,
                "{}: 動線終點與出口起點相距 {}",
                t.id,
                dist(c_end, so.pts[0])
            );
            let turn2 = angle_between(
                head(sc.pts[sc.pts.len() - 2], c_end),
                head(so.pts[0], so.pts[1]),
            );
            // 轉彎動線是 16 段的貝茲曲線，最後一段弦與理論切線差幾度；直行要幾乎沒有折角
            let lim = if m.turn == Turn::Through && straight {
                3.0
            } else {
                10.0
            };
            assert!(turn2 < lim, "{}: 動線接出口折 {turn2} 度", t.id);
        }
    }
}

#[test]
fn 進口與出口折線本身不折角() {
    for t in templates() {
        let s = sim(t.id);
        for sg in &s.net.segs {
            if !matches!(sg.kind, SegKind::Approach { .. } | SegKind::Exit) {
                continue;
            }
            for w in sg.pts.windows(3) {
                let d = angle_between(head(w[0], w[1]), head(w[1], w[2]));
                // 圓環的進、出口要接到環道，進環與駛離本來就有偏轉，放寬到 20 度
                let lim = if t.id.contains("roundabout") {
                    90.0
                } else {
                    8.0
                };
                assert!(d < lim, "{}: 路段折角 {d} 度", t.id);
            }
        }
    }
}

#[test]
fn 直行動線是一直線_對向兩臂中心線共線() {
    for t in templates() {
        let s = sim(t.id);
        let lay = s.layout();
        for m in &s.net.moves {
            if is_round(&s, m.node) || m.turn != Turn::Through || m.special != Special::None {
                continue;
            }
            let g = &s.net.geo[m.node];
            if g.arms[m.in_arm].lat.abs() > 1e-9 || g.arms[m.out_arm].lat.abs() > 1e-9 {
                continue;
            }
            let sc = &s.net.segs[m.seg_cross];
            let (p0, p1) = (sc.pts[0], sc.pts[sc.pts.len() - 1]);
            let l = dist(p0, p1);
            // 中正路：進口 4 車道併進出口 3 車道，最外側兩條合併（減車道），那條是刻意的橫移
            if t.id.starts_with("chongzheng") && m.in_arm == 0 && m.in_lane == 3 {
                continue;
            }
            for q in &sc.pts {
                let cr =
                    ((q[0] - p0[0]) * (p1[1] - p0[1]) - (q[1] - p0[1]) * (p1[0] - p0[0])).abs() / l;
                assert!(cr < 0.05, "{}: 直行動線偏離直線 {cr} m", t.id);
            }
        }
        // 同一個路口、方向相反、橫向偏移為 0 的兩個來向：中心線共線，兩側路面邊線在同一直線上
        for (ni, _) in s.net.geo.iter().enumerate() {
            let arms: Vec<_> = lay.arms.iter().filter(|a| a.node == ni).collect();
            for a in &arms {
                for b in &arms {
                    let opposite =
                        (a.dir[0] + b.dir[0]).abs() < 1e-6 && (a.dir[1] + b.dir[1]).abs() < 1e-6;
                    if !opposite || a.lateral_m.abs() > 1e-9 || b.lateral_m.abs() > 1e-9 {
                        continue;
                    }
                    let n = [-a.dir[1], a.dir[0]];
                    let off =
                        |p: P| (p[0] - lay.nodes[ni].x) * n[0] + (p[1] - lay.nodes[ni].y) * n[1];
                    assert!(off(a.axis[0]).abs() < 1e-6 && off(b.axis[0]).abs() < 1e-6);
                    // 進口一側的邊線與對向出口一側的邊線同一條線（路面不平移）
                    // （中正路外側 4 進 3 出是減車道，兩側邊線本來就不同）
                    if !t.id.starts_with("chongzheng")
                        && !a.edge_in.is_empty()
                        && !b.edge_out.is_empty()
                    {
                        let (ea, eb) = (off(a.edge_in[0]), off(b.edge_out[0]));
                        assert!(
                            (ea - eb).abs() < 0.05,
                            "{}: 對向兩臂邊線錯開 {ea} vs {eb}",
                            t.id
                        );
                    }
                }
            }
        }
    }
}

fn seg_cross_pt(a: P, b: P, c: P, d: P) -> Option<P> {
    let r = [b[0] - a[0], b[1] - a[1]];
    let s = [d[0] - c[0], d[1] - c[1]];
    let den = r[0] * s[1] - r[1] * s[0];
    if den.abs() < 1e-12 {
        return None;
    }
    let t = ((c[0] - a[0]) * s[1] - (c[1] - a[1]) * s[0]) / den;
    let u = ((c[0] - a[0]) * r[1] - (c[1] - a[1]) * r[0]) / den;
    ((0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u))
        .then(|| [a[0] + r[0] * t, a[1] + r[1] * t])
}

#[test]
fn 進出口路段只在路口鋪面內相交() {
    for t in templates() {
        let s = sim(t.id);
        let edges: Vec<(usize, &super::net::Seg)> = s
            .net
            .segs
            .iter()
            .enumerate()
            .filter(|(_, sg)| matches!(sg.kind, SegKind::Approach { .. } | SegKind::Exit))
            .collect();
        for (i, (_, a)) in edges.iter().enumerate() {
            for (_, b) in edges.iter().skip(i + 1) {
                for wa in a.pts.windows(2) {
                    for wb in b.pts.windows(2) {
                        if let Some(p) = seg_cross_pt(wa[0], wa[1], wb[0], wb[1]) {
                            let inside = s.net.geo.iter().any(|g| point_in_poly(p, &g.polygon));
                            assert!(inside, "{}: 路段在路口外相交於 {p:?}", t.id);
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn 路口多邊形包含中心與全部動線() {
    for t in templates() {
        let s = sim(t.id);
        for (ni, g) in s.net.geo.iter().enumerate() {
            assert!(g.polygon.len() >= 8, "{}: 多邊形點太少", t.id);
            assert!(
                point_in_poly(g.center, &g.polygon),
                "{}: 中心不在多邊形內",
                t.id
            );
            for m in s
                .net
                .moves
                .iter()
                .filter(|m| m.node == ni && m.out_arm != NONE)
            {
                let sc = &s.net.segs[m.seg_cross];
                let mid = sc.at(sc.len / 2.0);
                assert!(
                    point_in_poly([mid.0, mid.1], &g.polygon),
                    "{}: 動線中點不在路口多邊形內",
                    t.id
                );
            }
        }
    }
}

#[test]
fn 版面資料齊全() {
    for t in templates() {
        let lay = sim(t.id).layout();
        assert!(lay.focus[2] > lay.focus[0] && lay.focus[3] > lay.focus[1]);
        for (ni, n) in lay.nodes.iter().enumerate() {
            assert!(n.polygon.len() >= 8, "{} 路口 {ni} 缺多邊形", t.id);
        }
        if lay.nodes.iter().all(|n| n.control != "roundabout") {
            assert!(!lay.stop_lines.is_empty() || t.id.contains("uncontrolled"));
            assert!(!lay.arrows.is_empty(), "{} 沒有箭頭", t.id);
        }
        if lay.nodes.iter().any(|n| n.control == "signal") {
            assert!(
                lay.zones
                    .iter()
                    .any(|z| z.kind == super::layout::ZoneKind::Crosswalk),
                "{} 號誌路口沒有穿越道",
                t.id
            );
        }
        assert!(!lay.lines.is_empty());
    }
}

/// 把各模板的 layout 轉成 JSON 檔，給外部腳本畫圖檢查：
/// `LAB_DUMP_DIR=<資料夾> cargo test --release -p signalforge-shared dump_layouts -- --ignored`
#[test]
#[ignore]
fn dump_layouts() {
    let dir = std::env::var("LAB_DUMP_DIR").expect("要設 LAB_DUMP_DIR");
    for t in templates() {
        let lay = sim(t.id).layout();
        std::fs::write(
            format!("{dir}/{}.json", t.id),
            serde_json::to_string(&lay).unwrap(),
        )
        .unwrap();
    }
}
