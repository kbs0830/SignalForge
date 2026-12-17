//! 路口實驗室的畫布繪圖：白天的平面圖。
//!
//! 世界座標是公尺（x 向東、y 向北），畫的時候把畫布變換翻成 y 向上，之後線寬、車長直接用公尺。
//! 幾何全部來自核心的 `LabLayout`（鋪面多邊形、標線、停止線、箭頭、行穿線、待轉區、護島、自行車道、建議視野），
//! 每幀只讀 `LabFrame`（車輛與燈號）。靜態的底圖（路面、標線）畫在離螢幕畫布上快取，鏡頭不動就直接貼上。
//! 日本靠左的模板核心已經鏡像，這裡不再翻。

use std::cell::RefCell;

use signalforge_shared::lab::control::Aspect;
use signalforge_shared::lab::layout::{
    ArrowKind, LabLayout, LayoutKind, LineKind, StopKind, ZoneKind,
};
use signalforge_shared::lab::map::{Demand, VehicleKind};
use signalforge_shared::lab::micro::{LabFrame, VehFrame};
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement};

use super::motion::{DrawVeh, NodeGeo};
use crate::gfx::{Ctx2dExt, Fit, context_2d, make_canvas};
use crate::viewctl::UserView;

type P = [f64; 2];

// ---- 白天平面圖配色 ----
const BLOCK: &str = "#D2D8CF";
const GROUND: &str = "#DDE2DA";
const ROAD: &str = "#3A3E44";
const KERB: &str = "#B9BEB8";
const PAINT: &str = "#F5F5F0";
const YELLOW: &str = "#F4B400";
const BRICK: &str = "#B5533C";
const GRASS: &str = "#A9C29A";
const LAMP_RED: &str = "#E5342B";
const LAMP_YELLOW: &str = "#F6C21C";
const LAMP_GREEN: &str = "#1FA85B";
const OUTLINE: &str = "#2B2F36";

/// 人行道寬（公尺）：路面外圍多畫一圈淺色。
const SIDEWALK_M: f64 = 2.4;
/// 汽車車身色：與首頁地圖相同的一組（對應 `draw.rs` 的 `CAR_COLORS`），依車輛編號輪流用。
const CAR_COLORS: [&str; 8] = [
    "#D8DBDD", "#8E9AA6", "#5F7C99", "#B7A27D", "#A5655F", "#6E9783", "#8A78A0", "#464C55",
];
/// 車身外框（對應 `draw.rs` 的 `CAR_OUTLINE`）。
const CAR_OUTLINE: &str = "rgba(24,27,31,0.75)";
const MOTO_COLOR: &str = "#C8651B";
const BIKE_COLOR: &str = "#138F8A";

/// 衝突點閃一下：位置與出生時間（毫秒）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Flash {
    pub x: f64,
    pub y: f64,
    pub born_ms: f64,
}

/// 閃爍標記持續多久（毫秒，真實時間）。
pub const FLASH_MS: f64 = 1100.0;

/// 圖例要列的東西：只列畫面上真的有的。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Present {
    pub moto: bool,
    pub bike: bool,
    pub signal: bool,
    pub crosswalk: bool,
    pub wait_box: bool,
    pub moto_box: bool,
    pub bike_path: bool,
    pub stop_sign: bool,
    pub yield_sign: bool,
}

/// 每幀會變的東西：快照（燈號）、補間後的車、衝突標記、現在時間（毫秒）。
#[derive(Clone, Copy)]
pub struct Dynamic<'a> {
    pub frame: &'a LabFrame,
    pub vehs: &'a [DrawVeh],
    pub flashes: &'a [Flash],
    pub now_ms: f64,
}

/// 號誌燈（每個號誌進口一組；有左轉專用道時多一個左轉箭頭燈）。
#[derive(Debug, Clone)]
pub struct Lamp {
    pub node: usize,
    pub arm: usize,
    pub p: P,
    /// 從路口往外的單位向量。
    pub d: P,
    /// 左轉專用道的車道編號（箭頭燈用）。
    pub bay_lane: Option<usize>,
    /// 主燈對應的車道編號（非左轉專用道的最小編號）。
    pub main_lane: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignKind {
    Stop,
    Yield,
}

#[derive(Debug, Clone)]
pub struct SignPost {
    pub p: P,
    pub kind: SignKind,
}

struct StaticCache {
    canvas: HtmlCanvasElement,
    key: (u32, u32, i64, i64, i64),
}

pub struct RScene {
    pub layout: LabLayout,
    pub lamps: Vec<Lamp>,
    pub signs: Vec<SignPost>,
    pub present: Present,
    /// 預設鏡頭範圍：(min_x, min_y, max_x, max_y)，來自核心的 `focus`。
    pub region: (f64, f64, f64, f64),
    cache: RefCell<Option<StaticCache>>,
}

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1]]
}

fn dot(a: P, b: P) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

fn unit(a: P) -> Option<P> {
    let l = a[0].hypot(a[1]);
    (l > 1e-9).then(|| [a[0] / l, a[1] / l])
}

impl RScene {
    pub fn new(demand: &Demand, layout: LabLayout) -> Self {
        let mut lamps = Vec::new();
        let mut signs = Vec::new();
        for sl in &layout.stop_lines {
            let Some(arm) = layout
                .arms
                .iter()
                .find(|a| a.node == sl.node && a.arm == sl.arm)
            else {
                continue;
            };
            let d = arm.dir;
            // 進口車輛的右手邊（從路口往外看是左手邊）
            let right = [-d[1], d[0]];
            let end = if dot(sl.a, right) >= dot(sl.b, right) {
                sl.a
            } else {
                sl.b
            };
            let signal = layout
                .nodes
                .get(sl.node)
                .is_some_and(|n| n.control == "signal");
            let side = [end[0] + right[0] * 1.9, end[1] + right[1] * 1.9];
            match (signal, sl.kind) {
                (true, StopKind::Stop) => {
                    let lanes = |bay: bool| {
                        layout
                            .segs
                            .iter()
                            .filter(move |s| {
                                s.kind == LayoutKind::Approach
                                    && s.node == sl.node
                                    && s.arm == sl.arm
                                    && s.bay == bay
                            })
                            .map(|s| s.lane)
                    };
                    lamps.push(Lamp {
                        node: sl.node,
                        arm: sl.arm,
                        p: [
                            end[0] + right[0] * 1.5 + d[0] * 0.8,
                            end[1] + right[1] * 1.5 + d[1] * 0.8,
                        ],
                        d,
                        bay_lane: lanes(true).min(),
                        main_lane: lanes(false).min(),
                    });
                }
                (false, StopKind::Stop) => signs.push(SignPost {
                    p: side,
                    kind: SignKind::Stop,
                }),
                (_, StopKind::Yield) => signs.push(SignPost {
                    p: side,
                    kind: SignKind::Yield,
                }),
                _ => {}
            }
        }
        let has_zone = |k: ZoneKind| layout.zones.iter().any(|z| z.kind == k);
        let present = Present {
            moto: demand.moto_share > 0.0,
            bike: demand.bike_share > 0.0,
            signal: !lamps.is_empty(),
            crosswalk: has_zone(ZoneKind::Crosswalk),
            wait_box: has_zone(ZoneKind::WaitBox),
            moto_box: has_zone(ZoneKind::MotoBox),
            bike_path: !layout.paths.is_empty(),
            stop_sign: signs.iter().any(|s| s.kind == SignKind::Stop),
            yield_sign: signs.iter().any(|s| s.kind == SignKind::Yield),
        };
        let region = region_of(&layout);
        Self {
            layout,
            lamps,
            signs,
            present,
            region,
            cache: RefCell::new(None),
        }
    }

    /// 路口的中心與半徑，方向燈判斷「快到路口了」用。
    pub fn node_geos(&self) -> Vec<NodeGeo> {
        self.layout
            .nodes
            .iter()
            .map(|n| NodeGeo {
                x: n.x,
                y: n.y,
                r: n.radius,
            })
            .collect()
    }

    /// 預設鏡頭 (scale, tx, ty)：世界 (x, y) → 畫面 (x·scale + tx, −y·scale + ty)。
    pub fn base_camera(&self, css_w: f64, css_h: f64) -> (f64, f64, f64) {
        let (x0, y0, x1, y1) = self.region;
        let pad = 8.0;
        let (rw, rh) = ((x1 - x0).max(20.0), (y1 - y0).max(20.0));
        let (fw, fh) = ((css_w - 2.0 * pad) / rw, (css_h - 2.0 * pad) / rh);
        // 視野接近正方形（單一路口）：貼滿畫布寬度，上下多餘的部分裁掉，路口才夠大；
        // 視野又長又扁（中正路兩個路口）：整個放進去
        let ratio = rw / rh;
        let s = if (0.8..=1.25).contains(&ratio) {
            fw.max(fh)
        } else {
            fw.min(fh)
        };
        let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
        (s, css_w / 2.0 - cx * s, css_h / 2.0 + cy * s)
    }

    pub fn draw(&self, ctx: &CanvasRenderingContext2d, fit: Fit, uv: UserView, dynamic: &Dynamic) {
        let Dynamic {
            frame,
            vehs,
            flashes,
            now_ms,
        } = *dynamic;
        let base = self.base_camera(fit.css_w, fit.css_h);
        let (s, tx, ty) = uv.compose(base, fit.css_w, fit.css_h);
        // 靜態底圖：鏡頭或尺寸變了才重畫
        let key = (
            fit.px_w,
            fit.px_h,
            (s * 1000.0) as i64,
            (tx * 100.0) as i64,
            (ty * 100.0) as i64,
        );
        {
            let mut cache = self.cache.borrow_mut();
            if cache.is_none() {
                *cache = make_canvas(fit.px_w, fit.px_h).map(|canvas| StaticCache {
                    canvas,
                    key: (0, 0, 0, 0, 0),
                });
            }
            if let Some(c) = cache.as_mut()
                && c.key != key
            {
                if c.canvas.width() != fit.px_w {
                    c.canvas.set_width(fit.px_w);
                }
                if c.canvas.height() != fit.px_h {
                    c.canvas.set_height(fit.px_h);
                }
                if let Some(cctx) = context_2d(&c.canvas) {
                    self.draw_static(&cctx, fit, s, tx, ty);
                }
                c.key = key;
            }
            ctx.xform(1.0, 0.0, 0.0, 1.0, 0.0, 0.0);
            ctx.clear_rect(0.0, 0.0, f64::from(fit.px_w), f64::from(fit.px_h));
            if let Some(c) = cache.as_ref() {
                let _ = ctx.draw_image_with_html_canvas_element(&c.canvas, 0.0, 0.0);
            }
        }

        ctx.xform(
            fit.dpr * s,
            0.0,
            0.0,
            -fit.dpr * s,
            fit.dpr * tx,
            fit.dpr * ty,
        );
        ctx.set_line_join("round");
        self.draw_lamps(ctx, frame, s);
        for v in vehs {
            draw_vehicle(ctx, v, s, now_ms);
        }
        for f in flashes {
            draw_flash(ctx, f, now_ms, s);
        }
        ctx.xform(1.0, 0.0, 0.0, 1.0, 0.0, 0.0);
    }

    // ------------------------------------------------------------ 靜態底圖

    fn draw_static(&self, ctx: &CanvasRenderingContext2d, fit: Fit, s: f64, tx: f64, ty: f64) {
        ctx.xform(1.0, 0.0, 0.0, 1.0, 0.0, 0.0);
        ctx.fill_rect_c(BLOCK, 0.0, 0.0, f64::from(fit.px_w), f64::from(fit.px_h));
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
        let hair = (1.2 / s).max(0.14);

        // 路面三層：人行道（淺）→ 路緣 → 瀝青，每層全部路段畫完才畫下一層，路口交會處才乾淨
        for (color, extra) in [(GROUND, 2.0 * SIDEWALK_M), (KERB, 0.7), (ROAD, 0.0)] {
            ctx.set_stroke_style_str(color);
            ctx.set_fill_style_str(color);
            for seg in &self.layout.segs {
                if seg.kind == LayoutKind::Cross || seg.pts.len() < 2 {
                    continue;
                }
                ctx.set_line_width(lw + extra);
                trace(ctx, &seg.pts);
                ctx.stroke();
            }
            for n in &self.layout.nodes {
                if n.polygon.len() < 3 {
                    continue;
                }
                poly_path(ctx, &n.polygon);
                ctx.fill();
                if extra > 0.0 {
                    ctx.set_line_width(extra);
                    ctx.stroke();
                }
            }
        }

        // 槽化區（出口側讓出對向專用道的空間）、護島、圓環中心島
        for z in &self.layout.zones {
            if z.poly.len() < 3 {
                continue;
            }
            match z.kind {
                ZoneKind::FlushMedian => {
                    poly_path(ctx, &z.poly);
                    ctx.set_fill_style_str("#4A4F57");
                    ctx.fill();
                }
                ZoneKind::CurbBay => {
                    poly_path(ctx, &z.poly);
                    ctx.set_fill_style_str(ROAD);
                    ctx.fill();
                    ctx.set_stroke_style_str(PAINT);
                    ctx.set_line_width(0.15);
                    ctx.stroke();
                }
                ZoneKind::RingWeave => {
                    // 一般雙車道圓環：模型讓內側車道的車切到外側車道的位置（示意）
                    poly_path(ctx, &z.poly);
                    ctx.set_fill_style_str("rgba(244,180,0,0.22)");
                    ctx.fill();
                }
                ZoneKind::Island | ZoneKind::CornerIsland | ZoneKind::CentralIsland => {
                    poly_path(ctx, &z.poly);
                    ctx.set_fill_style_str(GRASS);
                    ctx.fill();
                    ctx.set_stroke_style_str(KERB);
                    ctx.set_line_width(0.45);
                    ctx.stroke();
                }
                _ => {}
            }
        }

        // 自行車道（磚紅）
        for p in &self.layout.paths {
            if p.pts.len() < 2 {
                continue;
            }
            ctx.set_stroke_style_str(BRICK);
            ctx.set_line_width(1.45);
            trace(ctx, &p.pts);
            ctx.stroke();
        }

        // 行人穿越道：斑馬紋
        for z in &self.layout.zones {
            if z.kind == ZoneKind::Crosswalk && z.poly.len() >= 4 {
                zebra(ctx, &z.poly);
            }
        }

        // 標線
        for l in &self.layout.lines {
            if l.pts.len() < 2 {
                continue;
            }
            match l.kind {
                LineKind::Divider => {
                    ctx.set_stroke_style_str(YELLOW);
                    ctx.set_line_width(0.5);
                    trace(ctx, &l.pts);
                    ctx.stroke();
                    ctx.set_stroke_style_str(ROAD);
                    ctx.set_line_width(0.15);
                    trace(ctx, &l.pts);
                    ctx.stroke();
                }
                LineKind::LaneDashed => {
                    ctx.set_stroke_style_str(PAINT);
                    ctx.set_line_width(hair);
                    dash(ctx, &[3.0, 4.5]);
                    trace(ctx, &l.pts);
                    ctx.stroke();
                    dash(ctx, &[]);
                }
                LineKind::RaisedDivider => {
                    // 渦輪式圓環的實體車道分隔：白邊、灰心的矮緣石（示意）
                    ctx.set_stroke_style_str(PAINT);
                    ctx.set_line_width(0.9);
                    trace(ctx, &l.pts);
                    ctx.stroke();
                    ctx.set_stroke_style_str(KERB);
                    ctx.set_line_width(0.6);
                    trace(ctx, &l.pts);
                    ctx.stroke();
                }
                LineKind::LaneSolid | LineKind::Edge | LineKind::FlushEdge => {
                    ctx.set_stroke_style_str(PAINT);
                    ctx.set_line_width(hair);
                    trace(ctx, &l.pts);
                    ctx.stroke();
                }
            }
        }

        // 待轉區、機車停等區：白框
        for z in &self.layout.zones {
            if matches!(z.kind, ZoneKind::WaitBox | ZoneKind::MotoBox) && z.poly.len() >= 3 {
                poly_path(ctx, &z.poly);
                ctx.set_fill_style_str("rgba(245,245,240,0.16)");
                ctx.fill();
                ctx.set_stroke_style_str(PAINT);
                ctx.set_line_width((1.8 / s).max(0.22));
                ctx.stroke();
            }
        }

        // 停止線、讓路線
        for sl in &self.layout.stop_lines {
            ctx.set_stroke_style_str(PAINT);
            match sl.kind {
                StopKind::Stop => ctx.set_line_width((2.2 / s).max(0.4)),
                StopKind::CarAdvance => ctx.set_line_width((1.6 / s).max(0.28)),
                StopKind::Yield => {
                    ctx.set_line_width((2.0 / s).max(0.4));
                    dash(ctx, &[0.7, 0.7]);
                }
            }
            ctx.begin_path();
            ctx.move_to(sl.a[0], sl.a[1]);
            ctx.line_to(sl.b[0], sl.b[1]);
            ctx.stroke();
            dash(ctx, &[]);
        }

        // 車道箭頭
        for a in &self.layout.arrows {
            draw_arrow(ctx, a.pos, a.heading_deg, a.kind);
        }

        // 停車、讓路標誌
        for sg in &self.signs {
            draw_sign(ctx, sg, s);
        }
    }

    // ------------------------------------------------------------ 號誌燈

    fn draw_lamps(&self, ctx: &CanvasRenderingContext2d, frame: &LabFrame, s: f64) {
        // 有獨立的左轉時相（保護式）：左轉箭頭燈永遠畫出來，不只在跟直行燈不同色的時候
        let split_left = self
            .layout
            .phases
            .iter()
            .flatten()
            .any(|p| p.label.contains("左轉"));
        for lamp in &self.lamps {
            let lane_state = |lane: Option<usize>| {
                lane.and_then(|ln| {
                    frame
                        .signals
                        .iter()
                        .filter(|sf| sf.node == lamp.node)
                        .find_map(|sf| {
                            sf.lanes
                                .iter()
                                .find(|l| l.arm == lamp.arm && l.lane == ln)
                                .map(|l| (l.aspect, l.permissive))
                        })
                })
            };
            let main = lane_state(lamp.main_lane);
            let bay = lane_state(lamp.bay_lane);
            if let Some(st) = main {
                draw_lamp(ctx, lamp.p, lamp.d, st, false, s);
            }
            // 沒有獨立左轉時相：左轉燈與直行燈同色時只畫一顆；不同色才另畫左轉箭頭燈
            if let Some(st) = bay
                && (split_left || main.is_none_or(|m| m.0 != st.0))
            {
                let p = [lamp.p[0] + lamp.d[0] * 2.8, lamp.p[1] + lamp.d[1] * 2.8];
                draw_lamp(ctx, p, lamp.d, st, true, s);
            }
        }
    }
}

fn trace(ctx: &CanvasRenderingContext2d, pts: &[P]) {
    ctx.begin_path();
    ctx.move_to(pts[0][0], pts[0][1]);
    for p in &pts[1..] {
        ctx.line_to(p[0], p[1]);
    }
}

fn poly_path(ctx: &CanvasRenderingContext2d, pts: &[P]) {
    trace(ctx, pts);
    ctx.close_path();
}

fn dash(ctx: &CanvasRenderingContext2d, pattern: &[f64]) {
    let arr = js_sys::Array::new();
    for p in pattern {
        arr.push(&(*p).into());
    }
    let _ = ctx.set_line_dash(&arr);
}

/// 斑馬紋：長邊是行人過馬路的方向，白條沿短邊（車行方向）排開。
fn zebra(ctx: &CanvasRenderingContext2d, poly: &[P]) {
    let e1 = sub(poly[1], poly[0]);
    let e2 = sub(poly[2], poly[1]);
    let (long, short, origin) = if e1[0].hypot(e1[1]) >= e2[0].hypot(e2[1]) {
        (e1, e2, poly[0])
    } else {
        (e2, e1, poly[1])
    };
    let ll = long[0].hypot(long[1]);
    let Some(lu) = unit(long) else {
        return;
    };
    if ll < 0.5 {
        return;
    }
    ctx.set_fill_style_str(PAINT);
    let stripe = 0.5;
    let pitch = 1.0;
    let n = ((ll - stripe) / pitch).floor().max(0.0) as i32 + 1;
    let off = (ll - (f64::from(n - 1) * pitch + stripe)) / 2.0;
    for k in 0..n {
        let a = off + f64::from(k) * pitch;
        let p0 = [origin[0] + lu[0] * a, origin[1] + lu[1] * a];
        let p1 = [p0[0] + lu[0] * stripe, p0[1] + lu[1] * stripe];
        ctx.begin_path();
        ctx.move_to(p0[0], p0[1]);
        ctx.line_to(p1[0], p1[1]);
        ctx.line_to(p1[0] + short[0], p1[1] + short[1]);
        ctx.line_to(p0[0] + short[0], p0[1] + short[1]);
        ctx.close_path();
        ctx.fill();
    }
}

fn arrow_head(ctx: &CanvasRenderingContext2d, tip: P, ang: f64) {
    let (c, s) = (ang.cos(), ang.sin());
    let back = |l: f64, w: f64| [tip[0] - c * l - s * w, tip[1] - s * l + c * w];
    let (a, b) = (back(0.9, 0.5), back(0.9, -0.5));
    ctx.begin_path();
    ctx.move_to(tip[0], tip[1]);
    ctx.line_to(a[0], a[1]);
    ctx.line_to(b[0], b[1]);
    ctx.close_path();
    ctx.fill();
}

fn draw_arrow(ctx: &CanvasRenderingContext2d, pos: P, heading_deg: f64, kind: ArrowKind) {
    let (t, l, r) = match kind {
        ArrowKind::Through => (true, false, false),
        ArrowKind::Left => (false, true, false),
        ArrowKind::Right => (false, false, true),
        ArrowKind::ThroughLeft => (true, true, false),
        ArrowKind::ThroughRight => (true, false, true),
        ArrowKind::LeftRight => (false, true, true),
        ArrowKind::LeftThroughRight => (true, true, true),
    };
    let half = 1.7;
    ctx.save();
    let _ = ctx.translate(pos[0], pos[1]);
    let _ = ctx.rotate(heading_deg.to_radians());
    ctx.set_stroke_style_str(PAINT);
    ctx.set_fill_style_str(PAINT);
    ctx.set_line_width(0.3);
    let stem_end = if t { half - 0.8 } else { -0.1 };
    ctx.begin_path();
    ctx.move_to(-half, 0.0);
    ctx.line_to(stem_end, 0.0);
    ctx.stroke();
    if t {
        arrow_head(ctx, [half, 0.0], 0.0);
    }
    for (on, sgn) in [(l, 1.0), (r, -1.0)] {
        if on {
            ctx.begin_path();
            ctx.move_to(-0.1, 0.0);
            ctx.line_to(0.55, sgn * 0.95);
            ctx.stroke();
            arrow_head(ctx, [0.9, sgn * 1.45], sgn * 1.05);
        }
    }
    ctx.restore();
}

fn draw_sign(ctx: &CanvasRenderingContext2d, sg: &SignPost, s: f64) {
    let [x, y] = sg.p;
    let r = 1.15;
    match sg.kind {
        SignKind::Stop => {
            ctx.begin_path();
            for i in 0..8 {
                let a = std::f64::consts::FRAC_PI_8 + f64::from(i) * std::f64::consts::FRAC_PI_4;
                let (px, py) = (x + r * a.cos(), y + r * a.sin());
                if i == 0 {
                    ctx.move_to(px, py);
                } else {
                    ctx.line_to(px, py);
                }
            }
            ctx.close_path();
            ctx.set_fill_style_str("#C4161C");
            ctx.fill();
            ctx.set_stroke_style_str("#FFFFFF");
            ctx.set_line_width(0.14);
            ctx.stroke();
            if r * s >= 8.0 {
                text_world(ctx, "停", x, y, 1.25, "#FFFFFF");
            }
        }
        SignKind::Yield => {
            ctx.begin_path();
            ctx.move_to(x - r, y + r * 0.75);
            ctx.line_to(x + r, y + r * 0.75);
            ctx.line_to(x, y - r * 0.95);
            ctx.close_path();
            ctx.set_fill_style_str("#FFFFFF");
            ctx.fill();
            ctx.set_stroke_style_str("#C4161C");
            ctx.set_line_width(0.3);
            ctx.stroke();
        }
    }
}

/// 在翻轉過的世界座標裡畫字（字高 `size` 公尺）。
fn text_world(ctx: &CanvasRenderingContext2d, s: &str, x: f64, y: f64, size: f64, color: &str) {
    ctx.save();
    let _ = ctx.translate(x, y);
    let _ = ctx.scale(1.0, -1.0);
    ctx.text_at(s, 0.0, 0.0, size, "700", color, "center");
    ctx.restore();
}

fn aspect_color(a: Aspect) -> &'static str {
    match a {
        Aspect::Green => LAMP_GREEN,
        Aspect::Yellow => LAMP_YELLOW,
        Aspect::Red => LAMP_RED,
    }
}

/// 一組號誌燈：深色燈箱、三顆燈泡亮目前那顆；縮得很小時只畫一顆亮燈。
/// `arrow` 為真時畫左轉箭頭燈：方形燈箱裡一個左轉箭頭，箭頭的顏色就是目前的燈色（綠箭頭亮時左轉車才走）。
fn draw_lamp(
    ctx: &CanvasRenderingContext2d,
    p: P,
    d: P,
    (aspect, permissive): (Aspect, bool),
    arrow: bool,
    s: f64,
) {
    let color = aspect_color(aspect);
    ctx.save();
    let _ = ctx.translate(p[0], p[1]);
    let _ = ctx.rotate(d[1].atan2(d[0]));
    if arrow {
        left_arrow_lamp(ctx, color, s);
    } else if s < 7.0 {
        // 遠看：一顆大亮點，外圍深色環
        ctx.fill_circle(OUTLINE, 0.0, 0.0, 0.95);
        ctx.fill_circle(color, 0.0, 0.0, 0.65);
    } else {
        ctx.fill_rrect(OUTLINE, -1.4, -0.6, 2.8, 1.2, 0.4);
        // 沿路方向：離路口最遠的是紅，最近的是綠
        for (i, (a, c)) in [
            (Aspect::Green, LAMP_GREEN),
            (Aspect::Yellow, LAMP_YELLOW),
            (Aspect::Red, LAMP_RED),
        ]
        .into_iter()
        .enumerate()
        {
            let x = -0.85 + 0.85 * i as f64;
            let lit = a == aspect;
            ctx.fill_circle(if lit { c } else { "#5D6168" }, x, 0.0, 0.32);
            if lit && permissive && a == Aspect::Green {
                ctx.set_stroke_style_str("#FFFFFF");
                ctx.set_line_width(0.1);
                ctx.circle_path(x, 0.0, 0.4);
                ctx.stroke();
            }
        }
    }
    ctx.restore();
}

/// 左轉箭頭燈（局部座標：+x 離開路口、−y 是駕駛的左手邊，與畫布的 y 軸方向一致）：深色方箱，裡面一個彎成「先直走再往左」的箭頭。
/// 縮得小時整個放大一點，才看得出是箭頭。
fn left_arrow_lamp(ctx: &CanvasRenderingContext2d, color: &str, s: f64) {
    let k = if s < 7.0 { 1.5 } else { 1.0 };
    ctx.scale(k, k).ok();
    ctx.fill_rrect(OUTLINE, -0.95, -0.95, 1.9, 1.9, 0.35);
    ctx.set_stroke_style_str(color);
    ctx.set_fill_style_str(color);
    ctx.set_line_width(0.28);
    // 車往 -x 走：從路口外側（+x）進來，轉向 -y（左）
    ctx.begin_path();
    ctx.move_to(0.55, 0.0);
    ctx.line_to(-0.2, 0.0);
    ctx.line_to(-0.2, -0.25);
    ctx.stroke();
    ctx.begin_path();
    ctx.move_to(-0.2, -0.75);
    ctx.line_to(-0.58, -0.2);
    ctx.line_to(0.18, -0.2);
    ctx.close_path();
    ctx.fill();
}

fn draw_flash(ctx: &CanvasRenderingContext2d, f: &Flash, now_ms: f64, s: f64) {
    let age = (now_ms - f.born_ms) / FLASH_MS;
    if !(0.0..1.0).contains(&age) {
        return;
    }
    ctx.set_global_alpha(1.0 - age);
    ctx.set_stroke_style_str(LAMP_RED);
    ctx.set_line_width((2.4 / s).max(0.3));
    ctx.circle_path(f.x, f.y, 1.8 + age * 3.0);
    ctx.stroke();
    ctx.set_fill_style_str(LAMP_RED);
    ctx.set_global_alpha((1.0 - age) * 0.35);
    ctx.circle_path(f.x, f.y, 1.8 + age * 3.0);
    ctx.fill();
    ctx.set_global_alpha(1.0);
}

/// 車輛外觀（公尺）：汽車有四種車型與車窗、機車有騎士與安全帽、自行車有兩個輪子。
/// 縮得很小時把車寬加粗一點才看得到，但不超過車道寬。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    pub kind: VehicleKind,
    pub color: &'static str,
    /// 汽車車型：0 小客車、1 休旅、2 箱型車、3 小貨車（與首頁地圖同一組）。
    pub body: usize,
    pub width_m: f64,
    /// 實際畫的車長：機車與自行車有最小螢幕尺寸，縮小時也看得出是一台車與行進方向。
    pub len_m: f64,
}

pub fn car_color(id: u32) -> &'static str {
    CAR_COLORS[(id as usize).wrapping_mul(7) % CAR_COLORS.len()]
}

/// 車型：比例以小客車為主（對應 `scene.rs` 的 `random_style`，同樣是為了畫面調整、不是統計值）。
pub fn car_body(id: u32) -> usize {
    let r = id.wrapping_mul(2_654_435_761) >> 16;
    match r % 100 {
        0..=61 => 0,
        62..=81 => 1,
        82..=92 => 2,
        _ => 3,
    }
}

pub fn vehicle_look(v: &VehFrame, scale: f64) -> Look {
    // 最小螢幕尺寸（像素）：汽車寬 ≥ 3、機車 ≥ 17×8、自行車 ≥ 13×6.5
    let (color, width_m, len_m) = match v.kind {
        VehicleKind::Car => (car_color(v.id), (3.0 / scale).clamp(1.8, 2.5), v.len),
        VehicleKind::Motorcycle => (
            MOTO_COLOR,
            (8.0 / scale).clamp(0.9, 1.7),
            v.len.max(17.0 / scale).min(4.2),
        ),
        VehicleKind::Bicycle => (
            BIKE_COLOR,
            (6.5 / scale).clamp(0.6, 1.3),
            v.len.max(13.0 / scale).min(3.4),
        ),
    };
    Look {
        kind: v.kind,
        color,
        body: if v.kind == VehicleKind::Car {
            car_body(v.id)
        } else {
            0
        },
        width_m,
        len_m,
    }
}

fn ellipse(ctx: &CanvasRenderingContext2d, x: f64, y: f64, rx: f64, ry: f64) {
    ctx.begin_path();
    let _ = ctx.ellipse(x, y, rx, ry, 0.0, 0.0, std::f64::consts::TAU);
}

/// 汽車車身與車窗（局部座標：車頭朝 +x，原點在車身中心）。
/// 對應 `draw.rs` 的 `paint_body`：那邊的尺寸單位是像素（車長 18），這裡換成公尺，
/// 絕對尺寸一律乘 `u = 車長 / 18`，四種車型的車窗與車斗比例相同。
fn paint_car_body(ctx: &CanvasRenderingContext2d, look: &Look, edge: f64, scale: f64) {
    let (l, w) = (look.len_m, look.width_m);
    let u = l / 18.0;
    let r = (if look.body == 2 { 1.6 } else { 2.4 } * u).min(w * 0.3);
    ctx.fill_rrect(look.color, -l / 2.0, -w / 2.0, l, w, r);
    ctx.rrect_path(-l / 2.0, -w / 2.0, l, w, r);
    ctx.set_stroke_style_str(CAR_OUTLINE);
    ctx.set_line_width(edge);
    ctx.stroke();
    if scale < 3.5 {
        return;
    }
    let glass = "rgba(20,26,34,0.62)";
    let glass_back = "rgba(20,26,34,0.4)";
    let roof = "rgba(255,255,255,0.22)";
    let (gy, gh) = (-w / 2.0 + 1.2 * u, w - 2.4 * u);
    match look.body {
        1 => {
            ctx.fill_rect_c(glass, l * 0.12, gy, l * 0.2, gh);
            ctx.fill_rect_c(roof, -l * 0.3, gy, l * 0.42, gh);
            ctx.fill_rect_c(glass_back, -l * 0.42, gy + 0.2 * u, l * 0.1, gh - 0.4 * u);
        }
        2 => {
            ctx.fill_rect_c(glass, l * 0.24, gy, l * 0.17, gh);
            ctx.fill_rect_c(roof, -l * 0.46, -w / 2.0 + 0.9 * u, l * 0.68, w - 1.8 * u);
            ctx.fill_rect_c(
                "rgba(24,27,31,0.28)",
                -l * 0.1,
                -w / 2.0 + 0.9 * u,
                0.7 * u,
                w - 1.8 * u,
            );
        }
        3 => {
            ctx.fill_rect_c(glass, l * 0.1, gy, l * 0.22, gh);
            ctx.fill_rect_c(roof, -l * 0.06, gy, l * 0.14, gh);
            ctx.fill_rect_c(
                "rgba(24,27,31,0.55)",
                -l * 0.46,
                -w / 2.0 + 1.1 * u,
                l * 0.36,
                w - 2.2 * u,
            );
        }
        _ => {
            ctx.fill_rect_c(glass, l * 0.06, gy, l * 0.26, gh);
            ctx.fill_rect_c(glass_back, -l * 0.34, gy + 0.2 * u, l * 0.2, gh - 0.4 * u);
        }
    }
}

/// 煞車燈、頭燈、方向燈（對應 `draw.rs` 的 `paint_car`）。局部座標同 `paint_car_body`。
fn paint_car_lights(ctx: &CanvasRenderingContext2d, look: &Look, v: &DrawVeh, now_ms: f64) {
    let (l, w) = (look.len_m, look.width_m);
    let u = l / 18.0;
    let (tail, tw) = if v.brake {
        ("#FF3B3B", 2.2 * u)
    } else {
        ("#8E2A30", 1.6 * u)
    };
    for sy in [-w / 2.0 + 0.6 * u, w / 2.0 - 2.6 * u] {
        ctx.fill_rect_c(tail, -l / 2.0, sy, tw, 2.0 * u);
        ctx.fill_rect_c("#FFF3B0", l / 2.0 - 1.4 * u, sy, 1.4 * u, 2.0 * u);
    }
    if v.blink != 0 && (now_ms / 1000.0 * 2.6) % 1.0 < 0.5 {
        // 世界座標 y 向上：車的左手邊是 +y
        let sy = f64::from(v.blink) * (w / 2.0 - 1.2 * u);
        ctx.fill_circle("#FFA51F", l / 2.0 - 1.0 * u, sy, 1.9 * u);
        ctx.fill_circle("#FFA51F", -l / 2.0 + 1.0 * u, sy, 1.5 * u);
    }
}

fn draw_vehicle(ctx: &CanvasRenderingContext2d, dv: &DrawVeh, scale: f64, now_ms: f64) {
    let v = &dv.v;
    let look = vehicle_look(v, scale);
    let (l, w) = (look.len_m, look.width_m);
    let edge = (1.0 / scale).max(0.1);
    ctx.save();
    if dv.alpha < 1.0 {
        ctx.set_global_alpha(dv.alpha);
    }
    // (x, y) 是車頭位置，車身往後；下面改用車身中心當原點
    let _ = ctx.translate(v.x, v.y);
    let _ = ctx.rotate(v.heading_deg.to_radians());
    let _ = ctx.translate(-l / 2.0, 0.0);
    match look.kind {
        VehicleKind::Car => {
            paint_car_body(ctx, &look, edge, scale);
            paint_car_lights(ctx, &look, dv, now_ms);
        }
        VehicleKind::Motorcycle => {
            // 車身窄、騎士肩膀比車身寬，白色安全帽在中段，車頭一盞黃燈、車尾一盞紅燈
            ctx.rrect_path(-l / 2.0, -w * 0.2, l, w * 0.4, w * 0.2);
            ctx.set_fill_style_str(look.color);
            ctx.fill();
            ctx.set_stroke_style_str(CAR_OUTLINE);
            ctx.set_line_width(edge * 1.2);
            ctx.stroke();
            ctx.fill_rect_c(CAR_OUTLINE, l * 0.14, -w * 0.46, w * 0.12, w * 0.92);
            ellipse(ctx, -l * 0.05, 0.0, l * 0.16, w * 0.42);
            ctx.set_fill_style_str("#2B2F36");
            ctx.fill();
            ctx.fill_circle("#FFFFFF", -l * 0.03, 0.0, w * 0.26);
            ctx.fill_circle("#FFF3B0", l / 2.0 - w * 0.1, 0.0, w * 0.14);
            ctx.fill_circle(
                if dv.brake { "#FF3B3B" } else { "#8E2A30" },
                -l / 2.0 + w * 0.1,
                0.0,
                w * 0.16,
            );
        }
        VehicleKind::Bicycle => {
            // 兩個細輪子、一根車架、青色外套的騎士與白色安全帽
            let wl = l * 0.3;
            for x in [-l / 2.0, l / 2.0 - wl] {
                ctx.fill_rrect(CAR_OUTLINE, x, -w * 0.12, wl, w * 0.24, w * 0.12);
            }
            ctx.fill_rect_c("#5A5F66", -l * 0.2, -w * 0.04, l * 0.4, w * 0.08);
            ctx.fill_rect_c(CAR_OUTLINE, l * 0.2, -w * 0.4, w * 0.1, w * 0.8);
            ellipse(ctx, -l * 0.05, 0.0, l * 0.14, w * 0.36);
            ctx.set_fill_style_str(look.color);
            ctx.fill();
            ctx.set_stroke_style_str(CAR_OUTLINE);
            ctx.set_line_width(edge);
            ctx.stroke();
            ctx.fill_circle("#FFFFFF", -l * 0.02, 0.0, w * 0.24);
        }
    }
    ctx.restore();
}

/// 找出這一瞬間最像「衝突」的一對車（方向差大、距離最近），回傳兩車中點。
pub fn conflict_spot(vs: &[VehFrame]) -> Option<(f64, f64)> {
    let mut best: Option<(f64, (f64, f64))> = None;
    for (i, a) in vs.iter().enumerate() {
        for b in &vs[i + 1..] {
            let d = (a.x - b.x).hypot(a.y - b.y);
            if d > 8.0 {
                continue;
            }
            let dh = (a.heading_deg - b.heading_deg).rem_euclid(360.0);
            let dh = dh.min(360.0 - dh);
            if dh < 20.0 {
                continue;
            }
            if best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, ((a.x + b.x) / 2.0, (a.y + b.y) / 2.0)));
            }
        }
    }
    best.map(|(_, p)| p)
}

/// 預設鏡頭範圍：核心給的建議視野；沒有就取所有路段的外框。
fn region_of(layout: &LabLayout) -> (f64, f64, f64, f64) {
    let f = layout.focus;
    if f[2] - f[0] > 1.0 && f[3] - f[1] > 1.0 {
        return (f[0], f[1], f[2], f[3]);
    }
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
        (-60.0, -60.0, 60.0, 60.0)
    } else {
        bb
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use signalforge_shared::lab::map::Turn;
    use signalforge_shared::lab::{LabMap, LabSim};

    fn scene(id: &str) -> RScene {
        let p = LabMap::template(id).unwrap();
        let sim = LabSim::new(&p.map, &p.demand, 1).unwrap();
        RScene::new(&p.demand, sim.layout())
    }

    fn veh(id: u32, x: f64, y: f64, h: f64, kind: VehicleKind) -> VehFrame {
        VehFrame {
            id,
            x,
            y,
            heading_deg: h,
            speed: 5.0,
            accel: 0.0,
            len: 4.0,
            turn: Turn::Through,
            kind,
        }
    }

    #[test]
    fn 預設鏡頭把視野放進畫布() {
        // 長條視野（中正路）整個放得進去；方形視野允許上下裁掉但寬度一定放得進去
        for id in ["chongzheng"] {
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
    fn 方形視野貼滿寬度() {
        let sc = scene("cross");
        let (w, h) = (800.0, 480.0);
        let (s, tx, _) = sc.base_camera(w, h);
        let (x0, _, x1, _) = sc.region;
        assert!(x0 * s + tx >= 0.0 && x1 * s + tx <= w);
        // 比整個放進去的比例尺大
        assert!(s > (h - 16.0) / (sc.region.3 - sc.region.1));
    }

    #[test]
    fn 號誌路口每個進口一組燈而且有左轉箭頭燈() {
        let sc = scene("cross");
        assert_eq!(sc.lamps.len(), 4);
        assert!(sc.signs.is_empty());
        assert!(sc.lamps.iter().all(|l| l.bay_lane.is_some()));
        assert!(sc.lamps.iter().all(|l| l.main_lane.is_some()));
        assert!(sc.present.signal && sc.present.crosswalk);
        let sc = scene("simple_cross");
        assert!(sc.lamps.iter().all(|l| l.bay_lane.is_none()));
    }

    #[test]
    fn 停車與讓路標誌() {
        let sc = scene("two_way_stop");
        assert_eq!(sc.signs.len(), 2);
        assert!(sc.signs.iter().all(|s| s.kind == SignKind::Stop));
        assert!(sc.lamps.is_empty());
        let sc = scene("all_way_stop");
        assert_eq!(sc.signs.len(), 4);
        let sc = scene("roundabout_1");
        assert!(!sc.signs.is_empty());
        assert!(sc.signs.iter().all(|s| s.kind == SignKind::Yield));
    }

    #[test]
    fn 設施有進圖例() {
        let sc = scene("tw_moto_two_stage");
        assert!(sc.present.wait_box && sc.present.moto);
        let sc = scene("nl_protected_intersection");
        assert!(sc.present.bike && sc.present.bike_path);
        let sc = scene("cross");
        assert!(!sc.present.moto && !sc.present.bike && !sc.present.bike_path);
    }

    #[test]
    fn 每個模板都有鏡頭範圍和燈或標誌() {
        for t in signalforge_shared::lab::map::templates() {
            let sc = scene(t.id);
            assert!(sc.region.2 > sc.region.0, "{}", t.id);
            assert!(
                !sc.lamps.is_empty() || !sc.signs.is_empty(),
                "{} 沒有燈也沒有標誌",
                t.id
            );
        }
    }

    #[test]
    fn 三種車的外觀不同() {
        let (c, m, b) = (
            vehicle_look(&veh(1, 0.0, 0.0, 0.0, VehicleKind::Car), 3.0),
            vehicle_look(&veh(1, 0.0, 0.0, 0.0, VehicleKind::Motorcycle), 3.0),
            vehicle_look(&veh(1, 0.0, 0.0, 0.0, VehicleKind::Bicycle), 3.0),
        );
        assert!(c.width_m > m.width_m && m.width_m > b.width_m);
        assert!(c.color != m.color && m.color != b.color && c.color != b.color);
    }

    #[test]
    fn 機車與自行車有最小螢幕尺寸() {
        // 預設縮放大約每公尺 5 到 6 像素：機車至少 17×8 像素、自行車至少 13×6.5 像素
        for scale in [5.6, 8.0] {
            let m = vehicle_look(&veh(1, 0.0, 0.0, 0.0, VehicleKind::Motorcycle), scale);
            assert!(
                m.len_m * scale >= 16.9 && m.width_m * scale >= 7.9,
                "{scale}: {m:?}"
            );
            let b = vehicle_look(&veh(2, 0.0, 0.0, 0.0, VehicleKind::Bicycle), scale);
            assert!(
                b.len_m * scale >= 12.9 && b.width_m * scale >= 6.4,
                "{scale}: {b:?}"
            );
        }
    }

    #[test]
    fn 衝突點取方向差大又最近的一對() {
        let c = VehicleKind::Car;
        // 同向的一對不算；交叉的一對取中點
        let vs = [
            veh(1, 0.0, 0.0, 0.0, c),
            veh(2, 2.0, 0.0, 0.0, c),
            veh(3, 0.0, 3.0, 90.0, c),
        ];
        let (x, y) = conflict_spot(&vs).unwrap();
        assert!(y > 0.0 && x.abs() < 2.0);
        assert!(conflict_spot(&vs[..2]).is_none());
    }
}
