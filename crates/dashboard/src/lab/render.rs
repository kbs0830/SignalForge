//! 路口實驗室的畫布繪圖：車道、標線、停止線與號誌、車輛。
//!
//! 世界座標是公尺（x 向東、y 向北），畫的時候把畫布變換翻成 y 向上，之後所有線寬、車長直接用公尺。
//! 幾何來自 `LabLayout`（靜態，開局取一次），每幀只讀 `LabFrame`（車輛與燈號）。
//! 計算部分（鏡頭、停止線位置、箭頭轉向）不碰瀏覽器，有單元測試。

use signalforge_shared::lab::control::Aspect;
use signalforge_shared::lab::map::{Control, LabMap, Turn};
use signalforge_shared::lab::micro::{LabFrame, LabLayout, LayoutKind, VehFrame};
use web_sys::CanvasRenderingContext2d;

use crate::gfx::{Ctx2dExt, Fit};
use crate::viewctl::UserView;

type P = [f64; 2];

/// 預設鏡頭最多顯示到路口外幾公尺。
const SHOW_RADIUS_M: f64 = 120.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkKind {
    Signal,
    Stop,
    Yield,
}

/// 進口停止線（或讓路線）。
#[derive(Debug, Clone)]
pub struct Mark {
    pub node: usize,
    pub arm: usize,
    pub lane: usize,
    pub p: P,
    pub d: P,
    pub kind: MarkKind,
}

/// 路旁的標誌（停、讓）。
#[derive(Debug, Clone)]
pub struct Sign {
    pub p: P,
    pub kind: MarkKind,
}

/// 車道上的轉向箭頭。
#[derive(Debug, Clone)]
pub struct Arrow {
    pub p: P,
    pub d: P,
    pub turn: Turn,
}

pub struct RScene {
    pub layout: LabLayout,
    pub marks: Vec<Mark>,
    pub signs: Vec<Sign>,
    pub arrows: Vec<Arrow>,
    /// 環島中心島 (x, y, 半徑)。
    pub islands: Vec<(f64, f64, f64)>,
    /// 預設鏡頭範圍：(min_x, min_y, max_x, max_y)。
    pub region: (f64, f64, f64, f64),
}

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1]]
}

fn len(a: P) -> f64 {
    a[0].hypot(a[1])
}

fn unit(a: P) -> Option<P> {
    let l = len(a);
    (l > 1e-9).then(|| [a[0] / l, a[1] / l])
}

/// 折線最後一段的單位方向（略過重疊點）。
pub fn end_dir(pts: &[P]) -> Option<P> {
    pts.windows(2).rev().find_map(|w| unit(sub(w[1], w[0])))
}

/// 折線第一段的單位方向。
pub fn start_dir(pts: &[P]) -> Option<P> {
    pts.windows(2).find_map(|w| unit(sub(w[1], w[0])))
}

/// 從折線終點往回 `dist` 公尺的位置與行進方向。折線不夠長回傳 `None`。
pub fn point_back(pts: &[P], dist: f64) -> Option<(P, P)> {
    let mut left = dist;
    for w in pts.windows(2).rev() {
        let seg = sub(w[1], w[0]);
        let l = len(seg);
        if l < 1e-9 {
            continue;
        }
        if left <= l {
            let t = (l - left) / l;
            return Some((
                [w[0][0] + seg[0] * t, w[0][1] + seg[1] * t],
                [seg[0] / l, seg[1] / l],
            ));
        }
        left -= l;
    }
    None
}

/// 動線的轉向：看路口內曲線起點與終點切線的夾角（直接用畫面座標，靠左行駛鏡像後也正確）。
pub fn turn_of(pts: &[P]) -> Option<Turn> {
    let a = start_dir(pts)?;
    let b = end_dir(pts)?;
    let cross = a[0] * b[1] - a[1] * b[0];
    let dot = a[0] * b[0] + a[1] * b[1];
    let ang = cross.atan2(dot).to_degrees();
    Some(if ang > 35.0 {
        Turn::Left
    } else if ang < -35.0 {
        Turn::Right
    } else {
        Turn::Through
    })
}

impl RScene {
    pub fn new(map: &LabMap, layout: LabLayout) -> Self {
        let mut marks = Vec::new();
        let mut arrows = Vec::new();
        let mut signs: Vec<Sign> = Vec::new();
        let mut islands = Vec::new();

        // 每條進口車道的轉向集合（來自路口內動線）
        let turns_of = |node: usize, arm: usize, lane: usize| -> Vec<Turn> {
            let mut v: Vec<Turn> = Vec::new();
            for s in &layout.segs {
                if s.kind == LayoutKind::Cross
                    && s.node == node
                    && s.arm == arm
                    && s.lane == lane
                    && let Some(t) = turn_of(&s.pts)
                    && !v.contains(&t)
                {
                    v.push(t);
                }
            }
            v
        };

        for s in &layout.segs {
            if s.kind != LayoutKind::Approach || s.pts.len() < 2 {
                continue;
            }
            let Some(node) = map.nodes.get(s.node) else {
                continue;
            };
            let minor = node.arms.get(s.arm).is_some_and(|a| a.minor);
            let kind = match node.control {
                Control::Signal(_) => Some(MarkKind::Signal),
                Control::AllWayStop => Some(MarkKind::Stop),
                Control::TwoWayStop => minor.then_some(MarkKind::Stop),
                Control::TwoWayYield => minor.then_some(MarkKind::Yield),
                Control::Roundabout { .. } => Some(MarkKind::Yield),
                Control::Uncontrolled => None,
            };
            let (Some(&p), Some(d)) = (s.pts.last(), end_dir(&s.pts)) else {
                continue;
            };
            if let Some(kind) = kind {
                marks.push(Mark {
                    node: s.node,
                    arm: s.arm,
                    lane: s.lane,
                    p,
                    d,
                    kind,
                });
            }
            // 轉向箭頭：圓環進口不畫
            if !matches!(node.control, Control::Roundabout { .. })
                && let Some((ap, ad)) = point_back(&s.pts, 14.0)
            {
                for t in turns_of(s.node, s.arm, s.lane) {
                    arrows.push(Arrow {
                        p: ap,
                        d: ad,
                        turn: t,
                    });
                }
            }
        }

        // 標誌：每個 (路口, 來向) 一個，立在最靠右側那條車道的外側
        let mut keys: Vec<(usize, usize)> = marks
            .iter()
            .filter(|m| m.kind != MarkKind::Signal)
            .map(|m| (m.node, m.arm))
            .collect();
        keys.sort_unstable();
        keys.dedup();
        for (n, a) in keys {
            let ms: Vec<&Mark> = marks.iter().filter(|m| m.node == n && m.arm == a).collect();
            let Some(first) = ms.first() else { continue };
            let d = first.d;
            let right = [d[1], -d[0]];
            let best = ms
                .iter()
                .max_by(|x, y| {
                    (x.p[0] * right[0] + x.p[1] * right[1])
                        .total_cmp(&(y.p[0] * right[0] + y.p[1] * right[1]))
                })
                .copied()
                .unwrap_or(first);
            let off = layout.lane_width * 0.5 + 2.2;
            signs.push(Sign {
                p: [
                    best.p[0] + right[0] * off - d[0] * 2.0,
                    best.p[1] + right[1] * off - d[1] * 2.0,
                ],
                kind: best.kind,
            });
        }

        for (ln, n) in layout.nodes.iter().zip(&map.nodes) {
            if let Control::Roundabout {
                radius_m,
                ring_lanes,
                ..
            } = n.control
            {
                let r = radius_m - f64::from(ring_lanes) * layout.lane_width - 0.5;
                if r > 1.0 {
                    islands.push((ln.x, ln.y, r));
                }
            }
        }

        let region = region_of(&layout);
        Self {
            layout,
            marks,
            signs,
            arrows,
            islands,
            region,
        }
    }

    /// 預設鏡頭 (scale, tx, ty)：世界 (x, y) → 畫面 (x·scale + tx, −y·scale + ty)。
    pub fn base_camera(&self, css_w: f64, css_h: f64) -> (f64, f64, f64) {
        let (x0, y0, x1, y1) = self.region;
        let pad = 14.0;
        let (rw, rh) = ((x1 - x0).max(20.0), (y1 - y0).max(20.0));
        let s = ((css_w - 2.0 * pad) / rw).min((css_h - 2.0 * pad) / rh);
        let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
        (s, css_w / 2.0 - cx * s, css_h / 2.0 + cy * s)
    }

    pub fn draw(&self, ctx: &CanvasRenderingContext2d, fit: Fit, uv: UserView, frame: &LabFrame) {
        let base = self.base_camera(fit.css_w, fit.css_h);
        let (s, tx, ty) = uv.compose(base, fit.css_w, fit.css_h);
        ctx.xform(fit.dpr, 0.0, 0.0, fit.dpr, 0.0, 0.0);
        ctx.clear_rect(0.0, 0.0, fit.css_w, fit.css_h);
        ctx.xform(
            fit.dpr * s,
            0.0,
            0.0,
            -fit.dpr * s,
            fit.dpr * tx,
            fit.dpr * ty,
        );
        ctx.set_line_join("round");
        ctx.set_line_cap("butt");

        let lw = self.layout.lane_width;
        // 不論縮放多少，車道分隔線至少約 1.4 像素寬
        let gap = (1.4 / s).max(0.22);

        // 圓環中心島
        for &(x, y, r) in &self.islands {
            ctx.fill_circle("#14261c", x, y, r);
            ctx.stroke_c("#2c4a39", gap);
            ctx.circle_path(x, y, r);
            ctx.stroke();
        }

        // 路面：先畫整條車道寬的邊線色，再畫縮小一點的路面色，相鄰車道之間就留出分隔線
        for pass in 0..2 {
            for seg in &self.layout.segs {
                if seg.pts.len() < 2 {
                    continue;
                }
                if pass == 0 && seg.kind == LayoutKind::Cross {
                    continue;
                }
                let (color, w) = match (pass, seg.kind) {
                    (0, _) => ("#3d4a58", lw),
                    (_, LayoutKind::Cross) => ("#1c2530", lw - gap),
                    _ => ("#161d26", lw - gap),
                };
                ctx.set_stroke_style_str(color);
                ctx.set_line_width(w);
                ctx.begin_path();
                ctx.move_to(seg.pts[0][0], seg.pts[0][1]);
                for p in &seg.pts[1..] {
                    ctx.line_to(p[0], p[1]);
                }
                ctx.stroke();
            }
        }

        // 轉向箭頭
        let alen = (14.0 / s).clamp(3.2, 7.0);
        for a in &self.arrows {
            draw_arrow(ctx, a, alen);
        }

        // 停止線、讓路線、號誌
        let line_w = (2.4 / s).clamp(0.5, 1.1);
        for m in &self.marks {
            let n = [-m.d[1], m.d[0]];
            let half = lw / 2.0 - gap / 2.0;
            let (a, b) = (
                [m.p[0] - n[0] * half, m.p[1] - n[1] * half],
                [m.p[0] + n[0] * half, m.p[1] + n[1] * half],
            );
            match m.kind {
                MarkKind::Signal => {
                    let (color, glow) = signal_color(frame, m.node, m.arm, m.lane);
                    ctx.set_stroke_style_str(color);
                    ctx.set_line_width(line_w * 1.6);
                    ctx.begin_path();
                    ctx.move_to(a[0], a[1]);
                    ctx.line_to(b[0], b[1]);
                    ctx.stroke();
                    if glow {
                        ctx.set_global_alpha(0.25);
                        ctx.set_line_width(line_w * 4.0);
                        ctx.stroke();
                        ctx.set_global_alpha(1.0);
                    }
                }
                MarkKind::Stop => {
                    ctx.set_stroke_style_str("#e5e7eb");
                    ctx.set_line_width(line_w * 1.4);
                    ctx.begin_path();
                    ctx.move_to(a[0], a[1]);
                    ctx.line_to(b[0], b[1]);
                    ctx.stroke();
                }
                MarkKind::Yield => {
                    ctx.set_stroke_style_str("#e5e7eb");
                    ctx.set_line_width(line_w);
                    dash(ctx, &[line_w * 1.8, line_w * 1.8]);
                    ctx.begin_path();
                    ctx.move_to(a[0], a[1]);
                    ctx.line_to(b[0], b[1]);
                    ctx.stroke();
                    dash(ctx, &[]);
                }
            }
        }

        // 標誌
        let sr = (5.0 / s).clamp(1.4, 3.2);
        for sg in &self.signs {
            draw_sign(ctx, sg, sr);
        }

        // 車輛
        for v in &frame.vehicles {
            draw_vehicle(ctx, v, s);
        }
        ctx.xform(1.0, 0.0, 0.0, 1.0, 0.0, 0.0);
    }
}

fn dash(ctx: &CanvasRenderingContext2d, pattern: &[f64]) {
    let arr = js_sys::Array::new();
    for p in pattern {
        arr.push(&(*p).into());
    }
    let _ = ctx.set_line_dash(&arr);
}

/// 該進口車道目前的燈色與是否發光。許可式（要讓行）的綠燈用另一個顏色。
fn signal_color(frame: &LabFrame, node: usize, arm: usize, lane: usize) -> (&'static str, bool) {
    for sf in frame.signals.iter().filter(|s| s.node == node) {
        if let Some(l) = sf.lanes.iter().find(|l| l.arm == arm && l.lane == lane) {
            return match (l.aspect, l.permissive) {
                (Aspect::Green, false) => ("#2fd68b", true),
                (Aspect::Green, true) => ("#a3e635", true),
                (Aspect::Yellow, _) => ("#ffc93d", true),
                (Aspect::Red, _) => ("#ff4d4f", true),
            };
        }
    }
    ("#64748b", false)
}

fn draw_arrow(ctx: &CanvasRenderingContext2d, a: &Arrow, l: f64) {
    // 先轉成沿車道的座標：前進方向 d，左手邊 n
    let d = a.d;
    let n = [-d[1], d[0]];
    let at = |f: f64, s: f64| [a.p[0] + d[0] * f + n[0] * s, a.p[1] + d[1] * f + n[1] * s];
    let head = l * 0.38;
    let hw = l * 0.28;
    ctx.set_stroke_style_str("rgba(226,232,240,0.62)");
    ctx.set_fill_style_str("rgba(226,232,240,0.62)");
    ctx.set_line_width(l * 0.1);
    ctx.begin_path();
    let (tip, ang): (P, f64) = match a.turn {
        Turn::Through => {
            let b = at(-l * 0.5, 0.0);
            let m = at(l * 0.5 - head, 0.0);
            ctx.move_to(b[0], b[1]);
            ctx.line_to(m[0], m[1]);
            (at(l * 0.5, 0.0), 0.0)
        }
        Turn::Left | Turn::Right => {
            let sgn = if a.turn == Turn::Left { 1.0 } else { -1.0 };
            let b = at(-l * 0.5, 0.0);
            let k = at(0.0, 0.0);
            let m = at(l * 0.25 - head * 0.5, sgn * (l * 0.45 - head * 0.5));
            ctx.move_to(b[0], b[1]);
            ctx.line_to(k[0], k[1]);
            ctx.line_to(m[0], m[1]);
            (at(l * 0.25, sgn * l * 0.45), sgn * 0.78)
        }
    };
    ctx.stroke();
    // 箭頭尖：以 d 轉 ang 為方向
    let (c, sn) = (ang.cos(), ang.sin());
    let dir = [d[0] * c - d[1] * sn, d[0] * sn + d[1] * c];
    let nn = [-dir[1], dir[0]];
    ctx.begin_path();
    ctx.move_to(tip[0], tip[1]);
    ctx.line_to(
        tip[0] - dir[0] * head + nn[0] * hw,
        tip[1] - dir[1] * head + nn[1] * hw,
    );
    ctx.line_to(
        tip[0] - dir[0] * head - nn[0] * hw,
        tip[1] - dir[1] * head - nn[1] * hw,
    );
    ctx.close_path();
    ctx.fill();
}

fn draw_sign(ctx: &CanvasRenderingContext2d, sg: &Sign, r: f64) {
    let [x, y] = sg.p;
    match sg.kind {
        MarkKind::Stop => {
            ctx.fill_circle("#dc2626", x, y, r);
            ctx.set_stroke_style_str("#f8fafc");
            ctx.set_line_width(r * 0.18);
            ctx.circle_path(x, y, r);
            ctx.stroke();
            ctx.fill_rect_c("#f8fafc", x - r * 0.62, y - r * 0.14, r * 1.24, r * 0.28);
        }
        MarkKind::Yield => {
            ctx.set_fill_style_str("#f8fafc");
            ctx.set_stroke_style_str("#dc2626");
            ctx.set_line_width(r * 0.3);
            ctx.begin_path();
            // 尖端朝下（世界座標 y 向上，所以尖端 y 較小）
            ctx.move_to(x - r, y + r * 0.8);
            ctx.line_to(x + r, y + r * 0.8);
            ctx.line_to(x, y - r * 0.9);
            ctx.close_path();
            ctx.fill();
            ctx.stroke();
        }
        MarkKind::Signal => {}
    }
}

/// 車輛外觀。`LabFrame` 之後可能多一個車種欄位（機車、自行車）：在這裡依車種換顏色與尺寸，其餘繪圖不用動。
pub struct Look {
    pub color: &'static str,
    pub width_m: f64,
    pub len_scale: f64,
}

pub fn vehicle_look(v: &VehFrame, scale: f64) -> Look {
    // 縮得很小時把車寬加粗一點才看得到，但不超過車道寬
    let width_m = (3.2 / scale).clamp(1.9, 2.6);
    let color = if v.speed < 0.5 {
        "#fb7185"
    } else if v.speed < 3.0 {
        "#fbbf24"
    } else {
        "#7dd3fc"
    };
    Look {
        color,
        width_m,
        len_scale: 1.0,
    }
}

fn draw_vehicle(ctx: &CanvasRenderingContext2d, v: &VehFrame, scale: f64) {
    let look = vehicle_look(v, scale);
    let l = v.len * look.len_scale;
    ctx.save();
    let _ = ctx.translate(v.x, v.y);
    let _ = ctx.rotate(v.heading_deg.to_radians());
    // (x, y) 是車頭位置，車身往後
    ctx.set_fill_style_str(look.color);
    ctx.fill_rect(-l, -look.width_m / 2.0, l, look.width_m);
    // 煞車燈
    if v.accel < -1.0 {
        ctx.set_fill_style_str("#ef4444");
        ctx.fill_rect(-l, -look.width_m / 2.0, l * 0.14, look.width_m);
    }
    ctx.restore();
}

/// 預設鏡頭範圍：所有幾何的外框，但最多到路口外 `SHOW_RADIUS_M`。
fn region_of(layout: &LabLayout) -> (f64, f64, f64, f64) {
    let mut bb = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for s in &layout.segs {
        for p in &s.pts {
            bb = (
                bb.0.min(p[0]),
                bb.1.min(p[1]),
                bb.2.max(p[0]),
                bb.3.max(p[1]),
            );
        }
    }
    if bb.0 > bb.2 {
        return (-60.0, -60.0, 60.0, 60.0);
    }
    let mut nb = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for n in &layout.nodes {
        let r = SHOW_RADIUS_M.max(n.radius + 20.0);
        nb = (
            nb.0.min(n.x - r),
            nb.1.min(n.y - r),
            nb.2.max(n.x + r),
            nb.3.max(n.y + r),
        );
    }
    if nb.0 > nb.2 {
        return bb;
    }
    // 取兩個外框的交集
    let (x0, y0, x1, y1) = (
        bb.0.max(nb.0),
        bb.1.max(nb.1),
        bb.2.min(nb.2),
        bb.3.min(nb.3),
    );
    if x0 >= x1 || y0 >= y1 {
        bb
    } else {
        (x0, y0, x1, y1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use signalforge_shared::lab::LabMap;
    use signalforge_shared::lab::LabSim;

    fn scene(id: &str) -> RScene {
        let p = LabMap::template(id).unwrap();
        let sim = LabSim::new(&p.map, &p.demand, 1).unwrap();
        RScene::new(&p.map, sim.layout())
    }

    #[test]
    fn 折線往回找點() {
        let pts = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]];
        let (p, d) = point_back(&pts, 4.0).unwrap();
        assert!((p[0] - 10.0).abs() < 1e-9 && (p[1] - 6.0).abs() < 1e-9);
        assert_eq!(d, [0.0, 1.0]);
        let (p, d) = point_back(&pts, 15.0).unwrap();
        assert!((p[0] - 5.0).abs() < 1e-9 && p[1].abs() < 1e-9);
        assert_eq!(d, [1.0, 0.0]);
        assert!(point_back(&pts, 25.0).is_none());
    }

    #[test]
    fn 轉向由切線夾角判斷() {
        // 向東進、向北出＝左轉（y 向上，逆時針）
        let left = [
            [0.0, 0.0],
            [10.0, 0.0],
            [14.0, 1.0],
            [15.0, 5.0],
            [15.0, 15.0],
        ];
        assert_eq!(turn_of(&left), Some(Turn::Left));
        let right: Vec<P> = left.iter().map(|p| [p[0], -p[1]]).collect();
        assert_eq!(turn_of(&right), Some(Turn::Right));
        let straight = [[0.0, 0.0], [10.0, 0.0], [20.0, 0.5]];
        assert_eq!(turn_of(&straight), Some(Turn::Through));
        assert_eq!(turn_of(&[[0.0, 0.0]]), None);
    }

    #[test]
    fn 無管制路口沒有停止線和標誌() {
        let mut p = LabMap::template("two_way_stop").unwrap();
        for n in &mut p.map.nodes {
            n.control = Control::Uncontrolled;
        }
        let sim = LabSim::new(&p.map, &p.demand, 1).unwrap();
        let sc = RScene::new(&p.map, sim.layout());
        assert!(sc.marks.is_empty() && sc.signs.is_empty());
        assert!(!sc.arrows.is_empty());
    }

    #[test]
    fn 兩向停車只有次要道路有標誌() {
        let sc = scene("two_way_stop");
        // 十字路口 4 個來向，次要道路 2 個
        assert_eq!(sc.signs.len(), 2);
        assert!(sc.marks.iter().all(|m| m.kind == MarkKind::Stop));
    }

    #[test]
    fn 號誌路口每條進口車道一條燈線() {
        let sc = scene("cross");
        assert!(!sc.marks.is_empty() && sc.signs.is_empty());
        assert!(sc.marks.iter().all(|m| m.kind == MarkKind::Signal));
        // 專用左轉道上有左轉箭頭
        assert!(sc.arrows.iter().any(|a| a.turn == Turn::Left));
        assert!(sc.arrows.iter().any(|a| a.turn == Turn::Through));
    }

    #[test]
    fn 圓環有中心島和讓路標誌() {
        let sc = scene("roundabout_1");
        assert_eq!(sc.islands.len(), 1);
        assert!(sc.signs.iter().all(|s| s.kind == MarkKind::Yield));
        assert!(!sc.signs.is_empty());
        assert!(sc.arrows.is_empty());
    }

    #[test]
    fn 預設鏡頭把範圍放進畫布() {
        for id in ["cross", "roundabout_2", "chongzheng", "jp_right_turn_lane"] {
            let sc = scene(id);
            let (w, h) = (800.0, 480.0);
            let (s, tx, ty) = sc.base_camera(w, h);
            let (x0, y0, x1, y1) = sc.region;
            for (x, y) in [(x0, y0), (x1, y1)] {
                let (px, py) = (x * s + tx, -y * s + ty);
                assert!(
                    (0.0..=w).contains(&px) && (0.0..=h).contains(&py),
                    "{id}: {px},{py}"
                );
            }
        }
    }

    #[test]
    fn 靠左行駛的箭頭由鏡像後的幾何算出() {
        // 日本右轉專用車道：模型內是左轉專用道，鏡像後畫面上是右轉箭頭
        let sc = scene("jp_right_turn_lane");
        assert!(sc.arrows.iter().any(|a| a.turn == Turn::Right));
        // 最右側（鏡像後最靠左）的直行車道仍共用右轉，畫面上也會有左轉箭頭，所以只檢查右轉專用道的箭頭存在
    }
}
