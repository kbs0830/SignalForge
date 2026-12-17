//! 交流道場景的繪製（Canvas 2D）。
//!
//! 分三層：靜態底圖（道路、標線、分隔島、導引線；快取成離螢幕畫布）、動態層（燈號、車、行人、
//! 連接段占用、下匝道停等區末端，每幀重畫）、前景（高架橋，快取，疊在車上讓車看起來在橋下）。
//! 路口 W 用本地座標畫，E 是整張圖繞中心轉 180 度（見 `world`）。

use std::f64::consts::PI;

use signalforge_shared::api::{IntersectionState, LiveState};
use signalforge_shared::geo::{
    Arm, Dest, HeadAspect, HeadDef, HeadKind, Junction, Layout, Link, head_aspect, heads,
};
use signalforge_shared::types::SignalState;
use wasm_bindgen::JsValue;
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement};

use crate::gfx::{
    AMB_BLUE, AMB_RED, Ctx2dExt, Fit, GREEN, PAL, RED, Rgb, YELLOW, context_2d, fit_canvas,
    make_canvas, rgba,
};
use crate::scene::{CAR_KINDS, Car, EarlyCut, Mode, Scene, countdown_is_cap, countdown_prefix};
use crate::state::View;
use crate::viewctl::UserView;
use crate::world::RAMP_AXIS_X;
use crate::world::{
    self, BOX_B, BOX_L, BOX_R, BOX_T, CAR_L, CAR_W, CX, CY, EB_STOP, Frame, GAP, LW, MED, MOTO_W,
    N_STOP, ROAD_Y, WB_STOP, WORLD_BOTTOM, WORLD_H, WORLD_TOP, WORLD_W, XW, XWALK, arm_heading,
    build_path, guide_rgb, lane_lat, local_lanes, merge_len, merge_taper_start_x, queue_xy,
    ramp_storage_end_s, y_eb, y_wb,
};

// 配色集中在 `gfx::PAL`（路面、標線、文字）與 `gfx::{RED, YELLOW, GREEN}`（燈號）；
// 這裡只留畫面專用的幾個衍生值。

/// 浮層（HUD、狀態牌、標籤）的白底與細框、次要文字色。
const CARD_BG: &str = "rgba(255,255,255,0.94)";
const CARD_EDGE: &str = "rgba(36,39,43,0.18)";
const TEXT_SUB: &str = "#4A4F57";
/// 圖例／標籤最小字級（螢幕像素）。
const MIN_PX: f64 = 13.0;

/// 一般車輛的車身色：多色、稍微去飽和。
const CAR_COLORS: [&str; 8] = [
    "#D8DBDD", "#8E9AA6", "#5F7C99", "#B7A27D", "#A5655F", "#6E9783", "#8A78A0", "#464C55",
];
const CAR_OUTLINE: &str = "rgba(24,27,31,0.75)";

/// 鏡頭範圍（世界座標）：x、y、寬、高。
pub fn view_rect(v: View) -> (f64, f64, f64, f64) {
    match v {
        View::Full => (0.0, WORLD_TOP, WORLD_W, WORLD_H),
        // 上緣對齊世界頂端（下匝道從橋面底下露出來的地方，停等區末端與接近中的救護車都在那裡）
        View::West => (0.0, WORLD_TOP, 620.0, 600.0),
        View::East => (580.0, 270.0, 620.0, 600.0),
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Cam {
    scale: f64,
    tx: f64,
    ty: f64,
}

fn camera(fit: Fit, view: View, uv: UserView) -> Cam {
    let (vx, vy, vw, vh) = if view == View::Full && fit.css_w < 480.0 {
        // 手機：全景左右各裁掉 100 px 的外圍路段，同樣寬度下放大約兩成，字比較看得清楚
        (100.0, WORLD_TOP, WORLD_W - 200.0, WORLD_H)
    } else {
        view_rect(view)
    };
    let scale = (fit.css_w / vw).min(fit.css_h / vh);
    let base = (
        scale,
        (fit.css_w - vw * scale) / 2.0 - vx * scale,
        (fit.css_h - vh * scale) / 2.0 - vy * scale,
    );
    let (scale, tx, ty) = uv
        .clamped(fit.css_w, fit.css_h)
        .compose(base, fit.css_w, fit.css_h);
    Cam { scale, tx, ty }
}

fn apply_cam(ctx: &CanvasRenderingContext2d, fit: Fit, cam: Cam) {
    let k = fit.dpr * cam.scale;
    ctx.xform(k, 0.0, 0.0, k, fit.dpr * cam.tx, fit.dpr * cam.ty);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LayerKey {
    px_w: u32,
    px_h: u32,
    view: View,
    after: bool,
    /// 鏡頭（縮放、平移）量化後的值，變了就重畫快取層。
    cam_q: [i64; 3],
}

struct Layer {
    canvas: HtmlCanvasElement,
}

pub struct SceneRenderer {
    base: Option<Layer>,
    fg: Option<Layer>,
    key: Option<LayerKey>,
}

impl Default for SceneRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl SceneRenderer {
    pub fn new() -> Self {
        Self {
            base: None,
            fg: None,
            key: None,
        }
    }

    pub fn draw(
        &mut self,
        canvas: &HtmlCanvasElement,
        scene: &Scene,
        view: View,
        uv: UserView,
        now_ms: f64,
    ) {
        let (Some(ctx), Some(fit)) = (context_2d(canvas), fit_canvas(canvas)) else {
            return;
        };
        let cam = camera(fit, view, uv);
        let key = LayerKey {
            px_w: fit.px_w,
            px_h: fit.px_h,
            view,
            after: scene.after,
            cam_q: [
                (cam.scale * 1000.0).round() as i64,
                (cam.tx * 4.0).round() as i64,
                (cam.ty * 4.0).round() as i64,
            ],
        };
        if self.key != Some(key) || self.base.is_none() || self.fg.is_none() {
            self.rebuild(key, fit, cam);
        }

        ctx.xform(1.0, 0.0, 0.0, 1.0, 0.0, 0.0);
        ctx.clear_rect(0.0, 0.0, f64::from(fit.px_w), f64::from(fit.px_h));
        if let Some(b) = &self.base {
            let _ = ctx.draw_image_with_html_canvas_element(&b.canvas, 0.0, 0.0);
        }
        apply_cam(&ctx, fit, cam);
        // 世界範圍外（鏡頭放大、平移後看得到的邊界外）不畫車：排隊太長的尾巴在路的盡頭就切掉
        ctx.save();
        ctx.begin_path();
        ctx.rect(0.0, WORLD_TOP, WORLD_W, WORLD_H);
        ctx.clip();
        paint_dynamic(&ctx, scene, now_ms, cam.scale);
        ctx.restore();
        ctx.xform(1.0, 0.0, 0.0, 1.0, 0.0, 0.0);
        if let Some(f) = &self.fg {
            let _ = ctx.draw_image_with_html_canvas_element(&f.canvas, 0.0, 0.0);
        }
        apply_cam(&ctx, fit, cam);
        // 目前看得到的世界座標範圍（x0, y0, x1, y1）：文字牌夾在裡面，不被畫面邊緣裁掉
        let vis = (
            -cam.tx / cam.scale,
            -cam.ty / cam.scale,
            (fit.css_w - cam.tx) / cam.scale,
            (fit.css_h - cam.ty) / cam.scale,
        );
        paint_overlay(&ctx, scene, now_ms, cam.scale, vis);
        ctx.xform(fit.dpr, 0.0, 0.0, fit.dpr, 0.0, 0.0);
        paint_hud(&ctx, scene, fit, cam);
    }

    fn rebuild(&mut self, key: LayerKey, fit: Fit, cam: Cam) {
        let (Some(bc), Some(fc)) = (
            make_canvas(fit.px_w, fit.px_h),
            make_canvas(fit.px_w, fit.px_h),
        ) else {
            return;
        };
        if let Some(ctx) = context_2d(&bc) {
            apply_cam(&ctx, fit, cam);
            // 目前畫面看得到的世界座標 x 範圍：路名牌不要被畫面邊緣裁掉
            let vis = (-cam.tx / cam.scale, (fit.css_w - cam.tx) / cam.scale);
            paint_base(&ctx, key.after, cam.scale, vis);
        }
        if let Some(ctx) = context_2d(&fc) {
            apply_cam(&ctx, fit, cam);
            paint_viaduct(&ctx, cam.scale);
        }
        self.base = Some(Layer { canvas: bc });
        self.fg = Some(Layer { canvas: fc });
        self.key = Some(key);
    }
}

// ---------------------------------------------------------------- 小工具

fn path_poly(ctx: &CanvasRenderingContext2d, pts: &[(f64, f64)]) {
    ctx.begin_path();
    for (i, p) in pts.iter().enumerate() {
        if i == 0 {
            ctx.move_to(p.0, p.1);
        } else {
            ctx.line_to(p.0, p.1);
        }
    }
    ctx.close_path();
}

fn dash(ctx: &CanvasRenderingContext2d, on: f64, off: f64) {
    let arr = js_sys::Array::new();
    arr.push(&JsValue::from_f64(on));
    arr.push(&JsValue::from_f64(off));
    let _ = ctx.set_line_dash(&arr);
}

fn no_dash(ctx: &CanvasRenderingContext2d) {
    let _ = ctx.set_line_dash(&js_sys::Array::new());
}

fn with_frame(ctx: &CanvasRenderingContext2d, rot: bool, f: impl FnOnce()) {
    ctx.save();
    if rot {
        let _ = ctx.translate(2.0 * CX, 2.0 * CY);
        let _ = ctx.rotate(PI);
    }
    f();
    ctx.restore();
}

/// 行人穿越道（枕木紋斑馬線）：`along_x` 為真表示條紋沿 x 方向排列（橫跨南北向道路）。
fn zebra(ctx: &CanvasRenderingContext2d, x: f64, y: f64, w: f64, h: f64, along_x: bool) {
    ctx.fill_c(PAL.line_white);
    if along_x {
        let mut px = x + 1.0;
        while px + 4.0 <= x + w {
            ctx.fill_rect(px, y, 4.0, h);
            px += 8.0;
        }
    } else {
        let mut py = y + 1.0;
        while py + 4.0 <= y + h {
            ctx.fill_rect(x, py, w, 4.0);
            py += 8.0;
        }
    }
}

/// 在矩形內畫斜線（槽化區）。
fn hatch(ctx: &CanvasRenderingContext2d, pts: &[(f64, f64)], color: &str) {
    ctx.save();
    path_poly(ctx, pts);
    ctx.clip();
    ctx.stroke_c(color, 1.6);
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for p in pts {
        x0 = x0.min(p.0);
        y0 = y0.min(p.1);
        x1 = x1.max(p.0);
        y1 = y1.max(p.1);
    }
    let mut k = x0 - (y1 - y0);
    while k < x1 {
        ctx.begin_path();
        ctx.move_to(k, y1);
        ctx.line_to(k + (y1 - y0), y0);
        ctx.stroke();
        k += 6.0;
    }
    ctx.restore();
}

// ---------------------------------------------------------------- 靜態底圖

fn paint_base(ctx: &CanvasRenderingContext2d, after: bool, scale: f64, vis: (f64, f64)) {
    ctx.fill_rect_c(
        PAL.ground,
        -40.0,
        WORLD_TOP - 60.0,
        WORLD_W + 80.0,
        WORLD_H + 120.0,
    );
    for rot in [false, true] {
        with_frame(ctx, rot, || paint_blocks(ctx));
    }
    for rot in [false, true] {
        with_frame(ctx, rot, || paint_roads(ctx, after, rot));
    }
    for rot in [false, true] {
        with_frame(ctx, rot, || paint_markings(ctx, after, rot));
    }
    paint_labels(ctx, scale, vis);
}

fn paint_blocks(ctx: &CanvasRenderingContext2d) {
    for (x, y, w, h) in [
        (10.0, 172.0, 236.0, 268.0),
        (410.0, 172.0, 124.0, 268.0),
        (10.0, 614.0, 236.0, 256.0),
        (410.0, 614.0, 124.0, 256.0),
    ] {
        ctx.fill_rrect(PAL.block, x, y, w, h, 10.0);
    }
}

/// 本地座標下，西側外部段南緣（y）：W.Eb 5 條車道外加機車道，E.Wb 只有 4 條。
fn west_south_edge(rot: bool) -> f64 {
    let j = if rot { Junction::E } else { Junction::W };
    let n = local_lanes(j, Arm::Eb).len() as f64;
    ROAD_Y + MED / 2.0 + n * LW + if rot { 0.0 } else { MOTO_W }
}

fn paint_roads(ctx: &CanvasRenderingContext2d, after: bool, rot: bool) {
    ctx.fill_c(PAL.asphalt);
    // 中正一路西側（外部）：北半 3 車道（外加匯入車道）、南半 W 側 5 條車道＋機車道、E 側 4 條
    let south = west_south_edge(rot);
    ctx.fill_rect(0.0, 474.0, BOX_L, south - 474.0);
    // 右轉匯入段（第 4 條西行車道，只有 W 側有）：改善前短、改善後長
    let xs = merge_taper_start_x(after);
    path_poly(
        ctx,
        &[
            (xs - 30.0, 474.0),
            (xs, BOX_T),
            (BOX_L, BOX_T),
            (BOX_L, 474.0),
        ],
    );
    ctx.fill();
    // 路口方框
    ctx.fill_rect(BOX_L, BOX_T, BOX_R - BOX_L, BOX_B - BOX_T);
    // 連接段（本路口這一半）
    ctx.fill_rect(BOX_R, 474.0, CX - BOX_R, 92.0);
    // 北側：平面側車道（4 條）、下匝道（3 條，東側多留一條分隔島的位置）與兩者之間
    ctx.fill_rect(FRONT_X0, 230.0, XW + 59.0 - FRONT_X0, BOX_T - 230.0);
    ctx.fill_rect(FRONT_X0, WORLD_TOP, XW - 9.0 - FRONT_X0, 70.0);
    // 下匝道：從高架橋斜下來
    ctx.save();
    ctx.stroke_c(PAL.asphalt, 44.0);
    ctx.begin_path();
    ctx.move_to(XW + 30.0, 244.0);
    ctx.bezier_curve_to(XW + 30.0, 190.0, 470.0, 176.0, 556.0, 164.0);
    ctx.stroke();
    ctx.restore();
    // 南側：平面道路 3 車道、上國道 2 車道
    ctx.fill_rect(XW - 51.0, BOX_B, 102.0, 64.0);
    ctx.fill_rect(
        XW - 51.0,
        BOX_B + 64.0,
        42.0,
        WORLD_BOTTOM + 30.0 - BOX_B - 64.0,
    );
    ctx.save();
    ctx.stroke_c(PAL.asphalt, 34.0);
    ctx.begin_path();
    ctx.move_to(XW + 23.0, BOX_B + 50.0);
    ctx.bezier_curve_to(XW + 23.0, 700.0, 566.0, 780.0, 572.0, WORLD_BOTTOM + 30.0);
    ctx.stroke();
    ctx.restore();
    // 路緣
    ctx.stroke_c(PAL.curb, 1.6);
    ctx.stroke_rect(0.0, 474.0, BOX_L, south - 474.0);
}

/// 近路口的一段車道線改白色實線的長度。
const NEAR_SOLID: f64 = 40.0;

fn paint_markings(ctx: &CanvasRenderingContext2d, after: bool, rot: bool) {
    let junction = if rot { Junction::E } else { Junction::W };
    // 東西向：車道線（白虛線，近路口一段改實線）與中央分向線（雙黃實線）
    for (x0, x1) in [(0.0, BOX_L - 2.0), (BOX_R + 2.0, CX)] {
        let west_side = x0 < 100.0;
        // 這一段靠近路口的是哪一端：西側段在右端，連接段在左端
        let (d0, d1, s0, s1) = if west_side {
            (x0, x1 - NEAR_SOLID, x1 - NEAR_SOLID, x1)
        } else {
            (x0 + NEAR_SOLID, x1, x0, x0 + NEAR_SOLID)
        };
        let southern: &[f64] = if west_side {
            &EB_DIVIDERS[..local_lanes(junction, Arm::Eb).len() - 1]
        } else {
            &EB_DIVIDERS[..2]
        };
        let lanes: Vec<f64> = WB_DIVIDERS.iter().chain(southern.iter()).copied().collect();
        dash(ctx, 8.0, 8.0);
        for &y in &lanes {
            ctx.line_c(PAL.line_white, 1.2, d0, y, d1, y);
        }
        no_dash(ctx);
        for &y in &lanes {
            ctx.line_c(PAL.line_white, 1.2, s0, y, s1, y);
        }
        for y in [ROAD_Y - 2.5, ROAD_Y + 2.5] {
            ctx.line_c(PAL.line_yellow, 1.6, x0, y, x1, y);
        }
    }
    let west_edge = west_south_edge(rot) - if rot { 0.0 } else { MOTO_W };
    ctx.line_c(PAL.line_white, 1.4, 0.0, west_edge, BOX_L, west_edge);
    if !rot {
        // 機車道（只畫、不模擬）：最外側車道外緣再加一條窄道，淡色底＋白虛線
        ctx.fill_rect_c("rgba(255,255,255,0.10)", 0.0, west_edge, BOX_L, MOTO_W);
        dash(ctx, 6.0, 6.0);
        ctx.line_c(
            PAL.line_white,
            1.0,
            0.0,
            west_edge + 0.5,
            EB_STOP - 4.0,
            west_edge + 0.5,
        );
        no_dash(ctx);
    }
    ctx.line_c(PAL.line_white, 1.4, BOX_R, EB_EDGE_LINK, CX, EB_EDGE_LINK);
    ctx.line_c(PAL.line_white, 1.4, BOX_R, WB_EDGE, CX, WB_EDGE);

    // 北側各車道線：白虛線，近停止線一段改實線
    let far_end = N_STOP - NEAR_SOLID;
    for x in [
        FRONT_DIVIDERS[2],
        FRONT_DIVIDERS[1],
        FRONT_DIVIDERS[0],
        OFF_DIVIDERS[0],
        OFF_DIVIDERS[1],
    ] {
        dash(ctx, 8.0, 8.0);
        ctx.line_c(PAL.line_white, 1.2, x, WORLD_TOP + 70.0, x, far_end);
        no_dash(ctx);
        ctx.line_c(PAL.line_white, 1.2, x, far_end, x, N_STOP);
    }
    ctx.line_c(
        PAL.line_white,
        1.4,
        FRONT_EDGE,
        WORLD_TOP,
        FRONT_EDGE,
        BOX_T,
    );
    ctx.line_c(PAL.line_white, 1.4, OFF_EDGE, 230.0, OFF_EDGE, BOX_T);
    // 南側出口車道線
    dash(ctx, 8.0, 8.0);
    for x in [XW - 37.0, XW - 23.0, XW + 23.0] {
        ctx.line_c(PAL.line_white, 1.2, x, BOX_B + 20.0, x, WORLD_BOTTOM);
    }
    no_dash(ctx);

    // 平面側車道與下匝道之間：漆出來的槽化區（兩種配置一樣；改善後不是靠分隔島）
    let (gx0, gx1) = (XW - GAP / 2.0, XW + GAP / 2.0);
    let pts = [
        (gx0, N_STOP),
        (gx1, N_STOP),
        (gx1, N_STOP - 66.0),
        (XW, N_STOP - 96.0),
        (gx0, N_STOP - 66.0),
    ];
    hatch(ctx, &pts, "rgba(245,245,240,0.8)");
    path_poly(ctx, &pts);
    ctx.stroke_c(PAL.line_white, 1.4);
    ctx.stroke();

    // 停止線：粗白實線，垂直於車道、緊貼斑馬線
    for arm in Arm::ALL {
        let (a, b) = lane_span(junction, arm);
        let (p0, p1) = stop_line_ends(arm, a, b);
        ctx.line_c(PAL.line_white, STOP_LINE_W, p0.0, p0.1, p1.0, p1.1);
    }

    // 行人穿越道（斑馬線）：近端邊緣貼齊停止線外緣
    for (x, y, w, h, along_x) in crosswalk_rects() {
        zebra(ctx, x, y, w, h, along_x);
    }

    // 車道箭頭：改善後的平面側／下匝道由彩色導引線取代
    for arm in Arm::ALL {
        if after && matches!(arm, Arm::Frontage | Arm::OffRamp) {
            continue;
        }
        paint_lane_arrows(ctx, junction, arm);
    }

    if after {
        // 彩色導引線（依交通局圖面）：紅＝右轉中正一路、綠＝直行上國道、藍＝直行三多路
        // （底下墊一條白邊，深色路面上才看得清楚）。下匝道直左車道的左轉也是進中正一路，同用紅色。
        for arm in [Arm::Frontage, Arm::OffRamp] {
            let lanes = local_lanes(junction, arm);
            for (lane, dests) in lanes.iter().enumerate() {
                let n = dests.len();
                for (k, &dest) in dests.iter().enumerate() {
                    let path = build_path(arm, lane, dest, true);
                    let off = (k as f64 - (n as f64 - 1.0) / 2.0) * 3.2;
                    let col = guide_rgb(dest);
                    let trace = |ctx: &CanvasRenderingContext2d| {
                        ctx.begin_path();
                        let mut started = false;
                        for &(x, y) in &path.pts {
                            if y < N_STOP - 130.0 {
                                continue;
                            }
                            if y > BOX_B + 8.0 || x < BOX_L - 30.0 || x > BOX_R + 8.0 {
                                break;
                            }
                            let (px, py) = if y < BOX_T { (x + off, y) } else { (x, y) };
                            if started {
                                ctx.line_to(px, py);
                            } else {
                                ctx.move_to(px, py);
                                started = true;
                            }
                        }
                        ctx.stroke();
                    };
                    ctx.stroke_c("rgba(245,245,240,0.7)", 3.8);
                    trace(ctx);
                    ctx.stroke_c(&rgba(col, 1.0), 2.2);
                    trace(ctx);
                }
            }
        }
        // 匯入標線（藍色虛線）：標出加長的右轉匯入段
        dash(ctx, 6.0, 5.0);
        ctx.line_c(
            "rgba(245,245,240,0.8)",
            3.4,
            EB_STOP - merge_len(true),
            474.0,
            BOX_L,
            474.0,
        );
        ctx.line_c(
            &rgba(guide_rgb(Dest::West), 1.0),
            1.8,
            EB_STOP - merge_len(true),
            474.0,
            BOX_L,
            474.0,
        );
        no_dash(ctx);
        paint_after_features(ctx);
    }
    // 行人觸動按鈕的桿子（西北角）
    ctx.fill_circle(PAL.deck_edge, FRONT_X0 - 5.0, BOX_T - 22.0, 2.4);
}

/// 改善構想圖上的設施（只在改善後畫）：實體分隔島（下匝道東側）、行人庇護島（北側斑馬線中間，
/// 平面側車道與下匝道之間的槽化區正對面）、指示牌（平面側車道上游）。
/// 位置依圖面的相對關係估的，不是量測值。
fn paint_after_features(ctx: &CanvasRenderingContext2d) {
    // 實體分隔島：下匝道最東側車道外緣，深綠色加淺色邊
    let (ix, iy, iw, ih) = (XW + 52.0, N_STOP - 150.0, 8.0, 104.0);
    ctx.fill_rrect(ISLAND_GREEN, ix, iy, iw, ih, 4.0);
    ctx.stroke_c("rgba(245,245,240,0.8)", 1.0);
    ctx.rrect_path(ix, iy, iw, ih, 4.0);
    ctx.stroke();
    // 行人庇護島：北側斑馬線中間的淺綠色小島（行人過一半可以停在這裡），上面畫斜線
    let (rx0, rx1) = (XW - GAP / 2.0 + 1.0, XW + GAP / 2.0 - 1.0);
    let (ry0, ry1) = (BOX_T - XWALK + 1.0, BOX_T - 3.0);
    let refuge = [(rx0, ry0), (rx1, ry0), (rx1, ry1), (rx0, ry1)];
    ctx.fill_rrect(REFUGE_GREEN, rx0, ry0, rx1 - rx0, ry1 - ry0, 2.0);
    hatch(ctx, &refuge, "rgba(255,255,255,0.7)");
    // 指示牌：兩面綠底白箭頭的牌子，立在平面側車道上游的路肩
    for x in [FRONT_X0 + 6.0, FRONT_X0 + 34.0] {
        let y = WORLD_TOP + 14.0;
        ctx.fill_rrect(SIGN_GREEN, x, y, 24.0, 15.0, 2.0);
        ctx.line_c(
            "rgba(255,255,255,0.95)",
            1.4,
            x + 12.0,
            y + 12.0,
            x + 12.0,
            y + 4.0,
        );
        path_poly(
            ctx,
            &[(x + 12.0, y + 3.0), (x + 8.0, y + 7.5), (x + 16.0, y + 7.5)],
        );
        ctx.fill_c("rgba(255,255,255,0.95)");
        ctx.fill();
    }
}

/// 設施顏色：深綠（實體分隔島）、淺綠（行人庇護島）、指示牌綠。
const ISLAND_GREEN: &str = "#2F7D52";
const REFUGE_GREEN: &str = "#5FAE82";
const SIGN_GREEN: &str = "#1E7A4C";

/// 停止線粗度。
const STOP_LINE_W: f64 = 3.2;

/// 東西向車道分隔線（y）：由車道中心線算出，兩側共用同一組數字，所以路口兩邊共線。
/// 西行（北側）兩條、東行（南側）三條，各是相鄰兩車道中心的中點。
const WB_DIVIDERS: [f64; 2] = [ROAD_Y - MED_HALF - LW, ROAD_Y - MED_HALF - 2.0 * LW];
const EB_DIVIDERS: [f64; 4] = [
    ROAD_Y + MED_HALF + LW,
    ROAD_Y + MED_HALF + 2.0 * LW,
    ROAD_Y + MED_HALF + 3.0 * LW,
    ROAD_Y + MED_HALF + 4.0 * LW,
];
const MED_HALF: f64 = MED / 2.0;
/// 道路邊線。
const WB_EDGE: f64 = ROAD_Y - MED_HALF - 3.0 * LW;
const EB_EDGE_LINK: f64 = ROAD_Y + MED_HALF + 3.0 * LW;
/// 北側兩組車道（平面側車道、下匝道）的分隔線與邊線（x）。
const FRONT_DIVIDERS: [f64; 3] = [
    XW - GAP / 2.0 - LW,
    XW - GAP / 2.0 - 2.0 * LW,
    XW - GAP / 2.0 - 3.0 * LW,
];
const OFF_DIVIDERS: [f64; 2] = [XW + GAP / 2.0 + LW, XW + GAP / 2.0 + 2.0 * LW];
const FRONT_EDGE: f64 = XW - GAP / 2.0 - 4.0 * LW;
/// 平面側車道（4 條）鋪面的西緣。
const FRONT_X0: f64 = FRONT_EDGE - 1.0;
const OFF_EDGE: f64 = XW + GAP / 2.0 + 3.0 * LW;

/// 四條斑馬線（x, y, 寬, 高, 條紋是否沿 x 排列）：深度 `XWALK - 2`，
/// 近端（面向來車那邊）貼著停止線外緣、遠端離路口方框 2。
fn crosswalk_rects() -> [(f64, f64, f64, f64, bool); 4] {
    let d = XWALK - 2.0;
    [
        (XW - 51.0, BOX_T - XWALK, 102.0, d, true),
        (XW - 51.0, BOX_B + 2.0, 102.0, d, true),
        (BOX_L - XWALK, BOX_T + 2.0, d, BOX_B - BOX_T - 4.0, false),
        (BOX_R + 2.0, BOX_T + 2.0, d, BOX_B - BOX_T - 4.0, false),
    ]
}

/// 本地座標下，來向 `arm` 的停止線兩端（沿車道橫向 `a..b`）。
fn stop_line_ends(arm: Arm, a: f64, b: f64) -> ((f64, f64), (f64, f64)) {
    match arm {
        Arm::Frontage | Arm::OffRamp => ((a, N_STOP), (b, N_STOP)),
        Arm::Eb => ((EB_STOP, a), (EB_STOP, b)),
        Arm::Wb => ((WB_STOP, a), (WB_STOP, b)),
    }
}

/// 去向相對於行駛方向：0 直行、1 右轉、-1 左轉；掉頭等不畫。
fn turn_kind(arm: Arm, dest: Dest) -> Option<i8> {
    if matches!(arm, Arm::Frontage | Arm::OffRamp) && matches!(dest, Dest::Surface | Dest::OnRamp) {
        return Some(0);
    }
    let (hx, hy) = match arm {
        Arm::Frontage | Arm::OffRamp => (0.0, 1.0),
        Arm::Eb => (1.0, 0.0),
        Arm::Wb => (-1.0, 0.0),
    };
    let (dx, dy) = match dest {
        Dest::West => (-1.0, 0.0),
        Dest::East => (1.0, 0.0),
        Dest::Surface => (0.0, 1.0),
        Dest::OnRamp => (0.0, -1.0),
    };
    let dot: f64 = hx * dx + hy * dy;
    let cross: f64 = hx * dy - hy * dx;
    if dot > 0.5 {
        Some(0)
    } else if cross > 0.5 {
        Some(1)
    } else if cross < -0.5 {
        Some(-1)
    } else {
        None
    }
}

/// 在每條車道停止線後方畫白色導向箭頭（直行、右轉、左轉可疊畫）。
fn paint_lane_arrows(ctx: &CanvasRenderingContext2d, junction: Junction, arm: Arm) {
    let ang = match arm {
        Arm::Frontage | Arm::OffRamp => PI / 2.0,
        Arm::Eb => 0.0,
        Arm::Wb => PI,
    };
    for (lane, dests) in local_lanes(junction, arm).iter().enumerate() {
        let lat = lane_lat(arm, lane);
        let (sx, sy) = match arm {
            Arm::Frontage | Arm::OffRamp => (lat, N_STOP - 38.0),
            Arm::Eb => (EB_STOP - 30.0, lat),
            Arm::Wb => (WB_STOP + 30.0, lat),
        };
        let kinds: Vec<i8> = dests.iter().filter_map(|&d| turn_kind(arm, d)).collect();
        if kinds.is_empty() {
            continue;
        }
        ctx.save();
        let _ = ctx.translate(sx, sy);
        let _ = ctx.rotate(ang);
        ctx.fill_c("rgba(245,245,240,0.92)");
        for side in [0_i8, 1, -1] {
            if !kinds.contains(&side) {
                continue;
            }
            if side == 0 {
                ctx.line_c("rgba(245,245,240,0.92)", 1.6, -8.0, 0.0, 4.0, 0.0);
                path_poly(ctx, &[(9.0, 0.0), (3.0, -3.2), (3.0, 3.2)]);
                ctx.fill();
            } else {
                let s = f64::from(side);
                ctx.line_c("rgba(245,245,240,0.92)", 1.6, -8.0, 0.0, 0.0, 0.0);
                ctx.line_c("rgba(245,245,240,0.92)", 1.6, 0.0, 0.0, 4.0, 4.0 * s);
                ctx.save();
                let _ = ctx.translate(4.0, 4.0 * s);
                let _ = ctx.rotate((4.0 * s).atan2(4.0));
                path_poly(ctx, &[(4.0, 0.0), (-1.0, -3.0), (-1.0, 3.0)]);
                ctx.fill();
                ctx.restore();
            }
        }
        ctx.restore();
    }
}

fn paint_labels(ctx: &CanvasRenderingContext2d, scale: f64, vis: (f64, f64)) {
    // 路名用螢幕像素定字級（≥13px），縮小時世界座標的字會跟著放大
    let fs = (MIN_PX + 1.0) / scale.max(0.1);
    let fs = fs.clamp(MIN_PX, 26.0);
    // 字的水平位置夾在目前看得到的範圍內（手機全景左右各裁掉一段，靠邊的路名會被切掉）
    let t = |s: &str, x: f64, y: f64, align: &str| {
        let w = ctx.text_width(s, fs, "700");
        let (lo, hi) = (vis.0 + 6.0, vis.1 - 6.0);
        let (left, shift) = match align {
            "right" => (x - w, 0.0),
            "left" => (x, 0.0),
            _ => (x - w / 2.0, w / 2.0),
        };
        let left = left.clamp(lo, (hi - w).max(lo));
        let ax = match align {
            "right" => left + w,
            "left" => left,
            _ => left + shift,
        };
        ctx.text_halo(s, ax, y, fs, "700", PAL.text, align);
    };
    // 路名放在路面外側的街廓上，避開號誌燈箱（EB/WB 燈箱在停止線外 8px 處）與倒數數字
    t("中正一路", 130.0, 626.0, "center");
    t("中正一路", 1070.0, 422.0, "center");
    // 兩個路口對稱，路名只標一次（西側路口的那一組）
    t("平面側車道", 266.0, 268.0, "right");
    t("下匝道", 420.0, 290.0, "center");
    t("武營路・三多路", 300.0, 812.0, "center");
    t("上匝道", 452.0, 752.0, "center");
}

fn paint_viaduct(ctx: &CanvasRenderingContext2d, scale: f64) {
    // 橋面：半透明，讓橋下的道路與車隱約看得到
    ctx.fill_rect_c(PAL.deck, 540.0, WORLD_TOP, 120.0, WORLD_H);
    ctx.stroke_c(PAL.deck_edge, 2.4);
    ctx.stroke_rect(540.0, WORLD_TOP, 120.0, WORLD_H);
    // 中央分向線：雙黃實線；車道線：白虛線
    for x in [598.0, 602.0] {
        ctx.line_c(PAL.line_yellow, 1.4, x, WORLD_TOP, x, WORLD_BOTTOM);
    }
    dash(ctx, 10.0, 10.0);
    for x in [570.0, 630.0] {
        ctx.line_c("rgba(245,245,240,0.85)", 1.2, x, WORLD_TOP, x, WORLD_BOTTOM);
    }
    no_dash(ctx);
    // 橋墩
    for (x, y, w, h) in [
        (594.0, 512.0, 12.0, 16.0),
        (542.0, 466.0, 10.0, 10.0),
        (648.0, 466.0, 10.0, 10.0),
        (542.0, 564.0, 10.0, 10.0),
        (648.0, 564.0, 10.0, 10.0),
    ] {
        ctx.fill_rrect("#9AA0A6", x, y, w, h, 2.5);
        ctx.stroke_c(PAL.deck_edge, 1.2);
        ctx.rrect_path(x, y, w, h, 2.5);
        ctx.stroke();
    }
    // 方向箭頭
    for (x, down) in [(584.0, true), (616.0, false)] {
        for y in [260.0, 420.0, 640.0, 800.0] {
            let d = if down { 1.0 } else { -1.0 };
            path_poly(
                ctx,
                &[
                    (x, y + 7.0 * d),
                    (x - 4.0, y - 3.0 * d),
                    (x + 4.0, y - 3.0 * d),
                ],
            );
            ctx.fill_c("rgba(245,245,240,0.8)");
            ctx.fill();
        }
    }
    // 橋名只標一次：直排在橋面上，下緣要留在西行連接段牌子（y≈452，高度隨字級放大）的上面；
    // 放不下（手機全景字放大很多）就改短的橋名，不跟連接段牌子疊在一起
    let fs = ((MIN_PX + 1.0) / scale.max(0.1)).clamp(MIN_PX, 26.0);
    let chip_top = 452.0 - 11.0 * (MIN_PX / scale.max(0.1)).clamp(MIN_PX, 32.0) / MIN_PX;
    let room = chip_top - 8.0 - (WORLD_TOP + 8.0);
    let mut name = "中山高速公路（高架）";
    if ctx.text_width(name, fs, "700") > room {
        name = "中山高速";
    }
    let tw = ctx.text_width(name, fs, "700");
    let cy = 330.0_f64
        .min(chip_top - 8.0 - tw / 2.0)
        .max(WORLD_TOP + 8.0 + tw / 2.0);
    ctx.save();
    let _ = ctx.translate(600.0, cy);
    let _ = ctx.rotate(-PI / 2.0);
    ctx.text_halo(name, 0.0, 0.0, fs, "700", PAL.text, "center");
    ctx.restore();
}

// ---------------------------------------------------------------- 動態層

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Lamp {
    Red,
    Yellow,
    Green,
    Amb,
}

/// 一個燈頭現在的燈色（燈頭定義與顏色都由 `shared::geo` 決定，這裡只轉成畫圖用的 `Lamp`）。
pub fn head_lamp(j: Junction, layout: Layout, h: &HeadDef, inter: &IntersectionState) -> Lamp {
    // 行人觸動（改善後）：W 的下匝道、平面側車道右轉往中正一路的動線暫停，它專用的右轉箭頭燈要顯示紅燈，
    // 不能照時相亮綠（後端那段時間不放行這兩條動線）
    if j == Junction::W
        && inter.ped_hold_s > 0
        && h.kind == HeadKind::RightArrow
        && matches!(h.arm, Arm::Frontage | Arm::OffRamp)
    {
        return Lamp::Red;
    }
    match head_aspect(j, layout, h, &inter.signal) {
        HeadAspect::Green if matches!(inter.signal, SignalState::Ambulance { .. }) => Lamp::Amb,
        HeadAspect::Green => Lamp::Green,
        HeadAspect::Yellow => Lamp::Yellow,
        HeadAspect::Red => Lamp::Red,
    }
}

/// 一個來向「整體」的燈色：有任何燈頭亮綠就是綠，其次黃，否則紅（資訊牌上的小圓點用）。
fn arm_lamp(j: Junction, layout: Layout, inter: &IntersectionState, arm: Arm) -> Lamp {
    let ls: Vec<Lamp> = heads(j, layout)
        .iter()
        .filter(|h| h.arm == arm)
        .map(|h| head_lamp(j, layout, h, inter))
        .collect();
    ls.iter()
        .find(|l| matches!(l, Lamp::Green | Lamp::Amb))
        .or_else(|| ls.iter().find(|l| **l == Lamp::Yellow))
        .copied()
        .unwrap_or(Lamp::Red)
}

/// 燈頭在本地座標（西側路口）的位置與倒數數字的位置。`i` 是這個來向的第幾個燈頭。
///
/// 每個燈頭貼著它管的來向、停止線外側的路緣；同一個來向的多個燈頭沿路緣排開（北側往下、
/// 南側往下、東側往右），倒數數字放在第一個燈頭的外側。位置挑過，讓四個來向的燈頭
/// 與數字互不重疊（`head_boxes_do_not_overlap` 測試鎖住）。
fn head_slot(local: Arm, i: usize) -> (f64, f64) {
    let step = 18.0 * i as f64;
    match local {
        Arm::Frontage => (FRONT_X0 - 22.0, N_STOP - 34.0 + step),
        Arm::OffRamp => (XW + 51.0 + 22.0, N_STOP - 34.0 + step),
        Arm::Eb => (EB_STOP - 8.0, BOX_B + 24.0 + step),
        Arm::Wb => (WB_STOP + 36.0 + 46.0 * i as f64, WB_EDGE - 26.0),
    }
}

/// 倒數數字的中心（本地座標）：北、南側放在路外那一側，東側放在第一個燈頭正下方。
fn countdown_slot(local: Arm) -> (f64, f64) {
    let (x, y) = head_slot(local, 0);
    match local {
        Arm::Frontage | Arm::Eb => (x - 34.0, y),
        Arm::OffRamp => (x + 34.0, y),
        Arm::Wb => (x, y + 17.0),
    }
}

/// 燈頭的外框（本地座標的 x0, y0, x1, y1）。
const HEAD_W: f64 = 40.0;
const HEAD_H: f64 = 15.0;

fn lamp_rgb(l: Lamp) -> Rgb {
    match l {
        Lamp::Red => RED,
        Lamp::Yellow => YELLOW,
        Lamp::Green => GREEN,
        Lamp::Amb => AMB_BLUE,
    }
}

fn lane_span(j: Junction, arm: Arm) -> (f64, f64) {
    let n = local_lanes(j, arm).len();
    let (a, b) = (lane_lat(arm, 0), lane_lat(arm, n - 1));
    (a.min(b) - LW / 2.0, a.max(b) + LW / 2.0)
}

fn paint_dynamic(ctx: &CanvasRenderingContext2d, scene: &Scene, now_ms: f64, scale: f64) {
    let Some(st) = &scene.live else {
        return;
    };
    paint_link(ctx, st, scene.time);
    for j in Junction::ALL {
        paint_signals(ctx, scene, st, j, now_ms, scale);
    }
    for l in &scene.lanes {
        // 下匝道排隊超過停等區容量的車：車下墊紅框，一眼看出是回堵到國道的那幾台
        let over_from = if l.own_arm == Arm::OffRamp {
            st.intersection(l.j).ramp_capacity_per_lane as usize
        } else {
            usize::MAX
        };
        for (k, c) in l.cars.iter().enumerate() {
            if k >= over_from && over_from > 0 {
                paint_over_cap_mark(ctx, c);
            }
            paint_car(ctx, c, scene);
        }
    }
    for c in &scene.movers {
        if !matches!(c.mode, Mode::Queue) {
            paint_car(ctx, c, scene);
        }
    }
    // 接近中的救護車畫在其他車之上
    if let Some(ap) = &scene.approach {
        paint_car(ctx, &ap.car, scene);
    }
    paint_ped_zones(ctx, scene, st, scale);
    paint_peds(ctx, scene, st);
    paint_ambulance_mark(ctx, scene, scale);
}

// ---------------------------------------------------------------- 下匝道停等區末端

/// 停等區末端標線的幾何（世界座標）：標線三個點（車道 0 側外緣、中心、車道 2 側外緣）、
/// 中心點、朝「車道 0 那一側」的單位法向量。
struct RampEnd {
    c: (f64, f64),
    n: (f64, f64),
    pts: [(f64, f64); 3],
}

/// 路口 `j` 的下匝道停等區末端；`cap` 是每車道可停台數（0 ＝ 還不知道）。
/// 每條車道各自量距離（彎道上內外側的路程不一樣長），所以標線是穿過三條車道同一個車位的折線。
fn ramp_end(j: Junction, cap: u32) -> Option<RampEnd> {
    if cap == 0 {
        return None;
    }
    let f = Frame::of(j);
    let s = ramp_storage_end_s(cap);
    let at = |lat: f64| {
        let (x, y, _) = queue_xy(Arm::OffRamp, lat, s);
        f.pt((x, y))
    };
    let edge = 1.5 * LW + 3.0;
    let (a, c, b) = (
        at(RAMP_AXIS_X + edge),
        at(RAMP_AXIS_X),
        at(RAMP_AXIS_X - edge),
    );
    // 法向量用中心線的行駛方向算（標線兩端各自量距離，連線是斜的，不能拿來當法向）
    let (_, _, h) = queue_xy(Arm::OffRamp, RAMP_AXIS_X, s);
    let rot = if f.rot { -1.0 } else { 1.0 };
    Some(RampEnd {
        c,
        n: (h.sin() * rot, -h.cos() * rot),
        pts: [a, c, b],
    })
}

/// 下匝道停等區末端的橫線（疊在高架橋與車之上，改善後的末端剛好在橋面邊緣）：平常是黃色虛線，回堵時改紅色實線。
fn paint_ramp_end_lines(ctx: &CanvasRenderingContext2d, st: &LiveState) {
    for j in Junction::ALL {
        let inter = st.intersection(j);
        let Some(e) = ramp_end(j, inter.ramp_capacity_per_lane) else {
            continue;
        };
        let trace = |ctx: &CanvasRenderingContext2d| {
            ctx.begin_path();
            ctx.move_to(e.pts[0].0, e.pts[0].1);
            ctx.line_to(e.pts[1].0, e.pts[1].1);
            ctx.line_to(e.pts[2].0, e.pts[2].1);
            ctx.stroke();
        };
        ctx.save();
        if inter.ramp_overflow > 0 {
            ctx.stroke_c(&rgba((196, 22, 28), 1.0), 3.2);
            trace(ctx);
        } else {
            ctx.stroke_c(&rgba(YELLOW, 1.0), 3.2);
            trace(ctx);
            dash(ctx, 5.0, 4.0);
            ctx.stroke_c(PAL.text, 1.0);
            trace(ctx);
            no_dash(ctx);
        }
        ctx.restore();
    }
}

/// 超出停等區末端的那台車：車身外加一圈紅框與淡紅底。
fn paint_over_cap_mark(ctx: &CanvasRenderingContext2d, c: &Car) {
    ctx.save();
    let _ = ctx.translate(c.x, c.y);
    let _ = ctx.rotate(c.heading);
    let (l, w) = (CAR_L + 5.0, CAR_W + 5.0);
    ctx.fill_rect_c("rgba(196,22,28,0.28)", -l / 2.0, -w / 2.0, l, w);
    ctx.stroke_c("rgba(196,22,28,0.95)", 1.6);
    ctx.stroke_rect(-l / 2.0, -w / 2.0, l, w);
    ctx.restore();
}

/// 停等區末端的文字牌（在高架橋之上）：平常寫「停等區末端」，回堵時改紅底寫「回堵到國道 N 輛」。
/// 小畫布（手機全景）平常不寫字，只有回堵時才寫短的。
fn paint_ramp_end_labels(
    ctx: &CanvasRenderingContext2d,
    st: &LiveState,
    scale: f64,
    vis: (f64, f64, f64, f64),
) {
    let small = scale < 0.55;
    for j in Junction::ALL {
        let inter = st.intersection(j);
        let Some(e) = ramp_end(j, inter.ramp_capacity_per_lane) else {
            continue;
        };
        let over = inter.ramp_overflow;
        let text = match (over > 0, small) {
            (true, false) => format!("回堵到國道 {over} 輛"),
            (true, true) => format!("回堵 {over} 輛"),
            (false, false) => "停等區末端".to_owned(),
            (false, true) => continue,
        };
        let fs = (MIN_PX / scale.max(0.1)).clamp(MIN_PX, 32.0);
        let (w, h) = (
            ctx.text_width(&text, fs, "700") + 14.0 * fs / MIN_PX,
            22.0 * fs / MIN_PX,
        );
        // 牌子貼在標線外側（車道 0 那一側）：南北向為主就放在標線旁，東西向為主就往下／上掛
        let gap = 22.0 + 6.0;
        let (mut x, mut y) = if e.n.0.abs() >= e.n.1.abs() {
            (e.c.0 + e.n.0.signum() * (gap + w / 2.0), e.c.1)
        } else {
            (
                e.c.0 - e.n.1.signum() * (w / 2.0 - 6.0),
                e.c.1 + e.n.1.signum() * (gap + h / 2.0),
            )
        };
        x = x.clamp(w / 2.0 + 2.0, WORLD_W - w / 2.0 - 2.0);
        // 上緣讓出左上、右上的膠囊（44 螢幕像素）
        let top = WORLD_TOP.max(vis.1 + 44.0 / scale);
        y = y.clamp(top + h / 2.0 + 2.0, WORLD_BOTTOM - h / 2.0 - 2.0);
        if over > 0 {
            ctx.fill_rrect(PAL.alert, x - w / 2.0, y - h / 2.0, w, h, 2.0);
            ctx.text_at(&text, x, y + 0.5, fs, "800", "#FFFFFF", "center");
        } else {
            ctx.fill_rrect(CARD_BG, x - w / 2.0, y - h / 2.0, w, h, 2.0);
            ctx.stroke_c(CARD_EDGE, 1.0);
            ctx.stroke_rect(x - w / 2.0, y - h / 2.0, w, h);
            ctx.text_at(&text, x, y + 0.5, fs, "700", PAL.text, "center");
        }
    }
}

/// 連接段占用的底色（橋下的路面）：占用越高越黃，滿載時紅色閃動。
fn paint_link(ctx: &CanvasRenderingContext2d, st: &LiveState, time: f64) {
    for (link, y0) in [(Link::Westbound, 474.0), (Link::Eastbound, 524.0)] {
        let d = st.link.get(link);
        let ratio = if d.capacity > 0 {
            f64::from(d.occupancy) / f64::from(d.capacity)
        } else {
            0.0
        };
        let full = d.capacity > 0 && d.occupancy >= d.capacity;
        let (a, rgb) = if full {
            (0.34 + 0.14 * (time * 6.0).sin(), RED)
        } else {
            ((ratio - 0.4).max(0.0) * 0.6, YELLOW)
        };
        if a > 0.01 {
            ctx.fill_rect_c(
                &rgba(rgb, a),
                BOX_R + 2.0,
                y0,
                2.0 * CX - 2.0 * BOX_R - 4.0,
                42.0,
            );
        }
    }
}

/// 連接段占用的文字牌（疊在高架橋之上，字才不會被橋面的黃線與橋墩劃過）。
fn paint_link_chips(ctx: &CanvasRenderingContext2d, st: &LiveState, scale: f64) {
    for (link, label_x, label_y) in [
        (Link::Westbound, 562.0, 452.0),
        (Link::Eastbound, 676.0, 584.0),
    ] {
        let d = st.link.get(link);
        let ratio = if d.capacity > 0 {
            f64::from(d.occupancy) / f64::from(d.capacity)
        } else {
            0.0
        };
        let full = d.capacity > 0 && d.occupancy >= d.capacity;
        let dir = if link == Link::Eastbound {
            "東行"
        } else {
            "西行"
        };
        // 小畫布：字放大後牌子會壓到燈箱，改放橋下正中央並拿掉箭頭與「滿載」字樣
        let (text, label_x) = if scale < 0.55 {
            (format!("{dir} {}/{}", d.occupancy, d.capacity), CX)
        } else {
            let arrow = if link == Link::Eastbound {
                "→"
            } else {
                "←"
            };
            (
                format!(
                    "{arrow} {dir} {}/{}{}",
                    d.occupancy,
                    d.capacity,
                    if full { " 滿載" } else { "" }
                ),
                label_x,
            )
        };
        chip(ctx, &text, label_x, label_y, full, ratio, scale);
    }
}

/// 連接段占用的小標籤：白底深色字，底下一條占用比例細條；滿載時改紅底白字。
fn chip(
    ctx: &CanvasRenderingContext2d,
    text: &str,
    cx: f64,
    cy: f64,
    full: bool,
    ratio: f64,
    scale: f64,
) {
    // 縮小時字以螢幕 13 px 定大小（世界座標下放大），牌子跟著長高
    let fs = (MIN_PX / scale.max(0.1)).clamp(MIN_PX, 32.0);
    let w = ctx.text_width(text, fs, "700") + 18.0 * fs / MIN_PX;
    let h = 22.0 * fs / MIN_PX;
    let (x, y) = (cx - w / 2.0, cy - h / 2.0);
    if full {
        ctx.fill_rrect(PAL.alert, x, y, w, h, 6.0);
    } else {
        ctx.fill_rrect(CARD_BG, x, y, w, h, 6.0);
        ctx.stroke_c(CARD_EDGE, 1.0);
        ctx.rrect_path(x, y, w, h, 6.0);
        ctx.stroke();
    }
    ctx.fill_rect_c(
        if full {
            "rgba(255,255,255,0.9)"
        } else {
            "rgba(36,39,43,0.55)"
        },
        x + 5.0,
        y + h - 3.5,
        (w - 10.0) * ratio.clamp(0.0, 1.0),
        2.0,
    );
    ctx.text_at(
        text,
        cx,
        cy - 1.5,
        fs,
        "700",
        if full { "#FFFFFF" } else { PAL.text },
        "center",
    );
}

/// 這個路口目前的倒數是不是「上限」（智慧配時的綠燈、救護車優先）。
fn is_cap(st: &LiveState, inter: &IntersectionState) -> bool {
    countdown_is_cap(
        st.mode == signalforge_shared::types::Mode::Smart,
        st.sensor.online,
        &inter.signal,
    )
}

fn paint_signals(
    ctx: &CanvasRenderingContext2d,
    scene: &Scene,
    st: &LiveState,
    j: Junction,
    now_ms: f64,
    scale: f64,
) {
    let f = Frame::of(j);
    let inter = st.intersection(j);
    let elapsed = if scene.recv_ms > 0.0 {
        ((now_ms - scene.recv_ms) / 1000.0).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let rem_f = (f64::from(inter.signal.remaining()) - elapsed).max(0.0);
    // 倒數數字以螢幕像素定字級（至少 13px）
    let nfs = (MIN_PX / scale.max(0.1)).clamp(MIN_PX, 19.0);
    let cap = is_cap(st, inter);
    let layout = st.layout;
    let all = heads(j, layout);
    for own in Arm::ALL {
        let local = f.arm(own);
        // 行人觸動：W 的右轉車道暫停（停止線改紅）
        if j == Junction::W && inter.ped_hold_s > 0 && matches!(own, Arm::Frontage | Arm::OffRamp) {
            ctx.stroke_c(&rgba(RED, 1.0), 4.0);
            for lane in signalforge_shared::geo::lanes_for(j, own, j.right_out()) {
                let lat = lane_lat(local, lane);
                ctx.begin_path();
                ctx.move_to(lat - LW / 2.0 + 1.0, N_STOP);
                ctx.line_to(lat + LW / 2.0 - 1.0, N_STOP);
                ctx.stroke();
            }
        }
        // 燈頭：每個來向實際有的燈頭（圓形、左轉箭頭、右轉箭頭），顏色由 head_aspect 決定
        let mut show = false;
        for (i, h) in all.iter().filter(|h| h.arm == own).enumerate() {
            let lamp = head_lamp(j, layout, h, inter);
            show |= matches!(lamp, Lamp::Green | Lamp::Yellow | Lamp::Amb);
            let (hx, hy) = f.pt(head_slot(local, i));
            // 箭頭指向：本地座標的行進方向往左或往右轉 90 度，再轉成畫面座標
            let th = arm_heading(local);
            let dir_local = match h.kind {
                HeadKind::LeftArrow => Some((th.sin(), -th.cos())),
                HeadKind::RightArrow => Some((-th.sin(), th.cos())),
                HeadKind::Round => None,
            };
            let o = f.pt((0.0, 0.0));
            let dir = dir_local.map(|(dx, dy)| {
                let p = f.pt((dx, dy));
                (p.0 - o.0, p.1 - o.1)
            });
            paint_head(ctx, hx, hy, lamp, dir);
        }
        // 智慧配時的綠燈倒數只是上限：燈頭旁不畫數字（實際的感應式號誌也不裝倒數器）
        if show && !cap {
            let (nx, ny) = f.pt(countdown_slot(local));
            paint_countdown(ctx, nx, ny, rem_f, nfs);
        }
    }
}

/// 台灣式橫式三燈箱：左紅、中黃、右綠；不亮的燈暗色，亮的燈帶柔和外暈。
/// `arrow` 有值時是箭頭燈：三顆燈都畫成指向該方向的箭頭（左轉箭頭、右轉箭頭），不是圓點。
fn paint_head(
    ctx: &CanvasRenderingContext2d,
    x: f64,
    y: f64,
    lamp: Lamp,
    arrow: Option<(f64, f64)>,
) {
    let (w, h) = (HEAD_W, HEAD_H);
    ctx.fill_rrect("#1B1E22", x - w / 2.0, y - h / 2.0, w, h, 5.0);
    ctx.stroke_c("rgba(255,255,255,0.4)", 1.0);
    ctx.rrect_path(x - w / 2.0, y - h / 2.0, w, h, 5.0);
    ctx.stroke();
    for (i, (l, rgb)) in [
        (Lamp::Red, RED),
        (Lamp::Yellow, YELLOW),
        (Lamp::Green, GREEN),
    ]
    .into_iter()
    .enumerate()
    {
        let on = l == lamp || (lamp == Lamp::Amb && l == Lamp::Green);
        let cx = x - 12.0 + i as f64 * 12.0;
        if on {
            ctx.glow(cx, y, 15.0, rgb, 0.55);
        }
        let color = rgba(rgb, if on { 1.0 } else { 0.18 });
        match arrow {
            None => {
                ctx.fill_circle(&color, cx, y, 4.4);
                if on {
                    ctx.fill_circle("rgba(255,255,255,0.35)", cx - 1.2, y - 1.2, 1.4);
                }
            }
            Some((dx, dy)) => paint_arrow(ctx, &color, cx, y, dx, dy),
        }
    }
}

/// 以 (cx, cy) 為中心、指向 (dx, dy) 的實心箭頭（長約 10 px）。
fn paint_arrow(ctx: &CanvasRenderingContext2d, color: &str, cx: f64, cy: f64, dx: f64, dy: f64) {
    let n = dx.hypot(dy).max(1e-9);
    let (ux, uy) = (dx / n, dy / n);
    let (px, py) = (-uy, ux);
    let pt = |a: f64, b: f64| (cx + ux * a + px * b, cy + uy * a + py * b);
    // 箭桿與箭頭：桿從 -4.5 到 0.5，頭從 0.5 到 5
    let pts = [
        pt(-4.5, -1.1),
        pt(0.5, -1.1),
        pt(0.5, -3.4),
        pt(5.0, 0.0),
        pt(0.5, 3.4),
        pt(0.5, 1.1),
        pt(-4.5, 1.1),
    ];
    path_poly(ctx, &pts);
    ctx.fill_c(color);
    ctx.fill();
}

/// 倒數秒數（數字字型，白色描邊字）。
fn paint_countdown(ctx: &CanvasRenderingContext2d, x: f64, y: f64, rem: f64, nfs: f64) {
    let s = format!("{}", rem.ceil() as i64);
    ctx.set_font(&format!("700 {nfs:.1}px {}", crate::gfx::FONT_NUM));
    ctx.set_text_align("center");
    ctx.set_text_baseline("middle");
    ctx.set_line_join("round");
    ctx.set_stroke_style_str(PAL.halo);
    ctx.set_line_width(3.2);
    let _ = ctx.stroke_text(&s, x, y);
    ctx.text_num(&s, x, y, nfs, "700", PAL.text, "center");
}

/// 車身與車窗（局部座標：車頭朝 +x，原點在車身中心）。
/// 車型只改車頂、車窗與車斗的畫法，車身長寬一律是 `l`、`w`，與排隊長度的換算不變。
fn paint_body(ctx: &CanvasRenderingContext2d, color: &str, kind: usize, l: f64, w: f64, amb: bool) {
    let r = if kind == 2 { 1.6 } else { 2.4 };
    ctx.fill_rrect(color, -l / 2.0, -w / 2.0, l, w, r);
    ctx.stroke_c(CAR_OUTLINE, 0.8);
    ctx.rrect_path(-l / 2.0, -w / 2.0, l, w, r);
    ctx.stroke();
    let glass = "rgba(20,26,34,0.62)";
    let glass_back = "rgba(20,26,34,0.4)";
    let roof = "rgba(255,255,255,0.22)";
    let (gy, gh) = (-w / 2.0 + 1.2, w - 2.4);
    match if amb { 2 } else { kind } {
        // 休旅、掀背：擋風玻璃較前、車頂長、後窗短
        1 => {
            ctx.fill_rect_c(glass, l * 0.12, gy, l * 0.2, gh);
            ctx.fill_rect_c(roof, -l * 0.3, gy, l * 0.42, gh);
            ctx.fill_rect_c(glass_back, -l * 0.42, gy + 0.2, l * 0.1, gh - 0.4);
        }
        // 箱型車：車頭短、擋風玻璃靠前，後面一整片車頂
        2 => {
            ctx.fill_rect_c(glass, l * 0.24, gy, l * 0.17, gh);
            ctx.fill_rect_c(roof, -l * 0.46, -w / 2.0 + 0.9, l * 0.68, w - 1.8);
            ctx.fill_rect_c(
                "rgba(24,27,31,0.28)",
                -l * 0.1,
                -w / 2.0 + 0.9,
                0.7,
                w - 1.8,
            );
        }
        // 小貨車：前半是車廂，後半是車斗（深色內襯、四周有邊）
        3 => {
            ctx.fill_rect_c(glass, l * 0.1, gy, l * 0.22, gh);
            ctx.fill_rect_c(roof, -l * 0.06, gy, l * 0.14, gh);
            ctx.fill_rect_c(
                "rgba(24,27,31,0.55)",
                -l * 0.46,
                -w / 2.0 + 1.1,
                l * 0.36,
                w - 2.2,
            );
        }
        // 小客車
        _ => {
            ctx.fill_rect_c(glass, l * 0.06, gy, l * 0.26, gh);
            ctx.fill_rect_c(glass_back, -l * 0.34, gy + 0.2, l * 0.2, gh - 0.4);
        }
    }
}

fn paint_car(ctx: &CanvasRenderingContext2d, c: &Car, scene: &Scene) {
    let l = if c.amb { CAR_L + 3.0 } else { CAR_L };
    let w = if c.amb { CAR_W + 1.5 } else { CAR_W };
    ctx.save();
    if c.fade > 0.0 {
        ctx.set_global_alpha((1.0 - c.fade).clamp(0.0, 1.0));
    }
    let _ = ctx.translate(c.x, c.y);
    let _ = ctx.rotate(c.heading);
    let color = if c.amb {
        "#F7F8F8"
    } else {
        CAR_COLORS[c.style % CAR_COLORS.len()]
    };
    paint_body(
        ctx,
        color,
        (c.style / CAR_COLORS.len()) % CAR_KINDS,
        l,
        w,
        c.amb,
    );
    // 煞車燈：停等中的排隊車、或減速中的車（路口裡、進場、跟車）
    let braking = c.brake || (matches!(c.mode, Mode::Queue) && !c.moving);
    let (tail, tw) = if braking {
        ("#FF3B3B", 2.2)
    } else {
        ("#8E2A30", 1.6)
    };
    ctx.fill_rect_c(tail, -l / 2.0, -w / 2.0 + 0.6, tw, 2.0);
    ctx.fill_rect_c(tail, -l / 2.0, w / 2.0 - 2.6, tw, 2.0);
    ctx.fill_rect_c("#FFF3B0", l / 2.0 - 1.4, -w / 2.0 + 0.6, 1.4, 2.0);
    ctx.fill_rect_c("#FFF3B0", l / 2.0 - 1.4, w / 2.0 - 2.6, 1.4, 2.0);
    let sig = c.signaling();
    if sig != 0 && ((scene.time * 2.6) % 1.0 < 0.5 || scene.reduced_motion) {
        let sy = if sig > 0 {
            w / 2.0 - 1.2
        } else {
            -w / 2.0 + 1.2
        };
        ctx.fill_circle("#FFA51F", l / 2.0 - 1.0, sy, 1.9);
        ctx.fill_circle("#FFA51F", -l / 2.0 + 1.0, sy, 1.5);
    }
    if c.amb {
        // 白底紅條＋閃燈
        ctx.fill_rect_c(PAL.alert, -l / 2.0 + 1.0, -0.9, l - 2.0, 1.8);
        ctx.fill_rect_c(PAL.alert, -l * 0.1, -w / 2.0 + 0.8, 1.8, w - 1.6);
        let red_phase = scene.reduced_motion || (scene.time * 5.0) % 1.0 < 0.5;
        let (rgb, side) = if red_phase {
            (AMB_RED, -1.0)
        } else {
            (AMB_BLUE, 1.0)
        };
        ctx.fill_circle(&rgba(rgb, 1.0), 0.0, side * (w / 2.0 - 1.4), 2.0);
        ctx.glow(0.0, side * 2.0, 22.0, rgb, 0.7);
    }
    ctx.restore();
}

/// 千分位：1296 → "1,296"。
fn fmt_thousands(n: u32) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// 排隊超過可見長度時，在該來向隊尾外側畫一張數字牌「還有 N 輛」（同一來向各車道合併）。
/// 不再疊一排小晶片；牌子放在道路外側的空地，並夾在世界範圍內，確保看得到。
fn paint_overflow(ctx: &CanvasRenderingContext2d, scene: &Scene) {
    for j in Junction::ALL {
        for own in Arm::ALL {
            let f = Frame::of(j);
            let local = f.arm(own);
            // 下匝道的超額另有「回堵到國道 N 輛」牌（沿匝道排到橋面邊緣，畫得下的都畫出來）
            if own == Arm::OffRamp {
                continue;
            }
            let sum: u32 = scene
                .lanes
                .iter()
                .filter(|l| l.j == j && l.own_arm == own)
                .map(|l| l.overflow())
                .sum();
            if sum == 0 {
                continue;
            }
            let text = format!("還有 {} 輛", fmt_thousands(sum));
            let fsz = MIN_PX + 1.0;
            let w = ctx.text_width(&text, fsz, "800") + 20.0;
            let h = 22.0;
            let (a, b) = lane_span(j, local);
            let tail = world::arm_len(local);
            // 本地座標下的牌子中心
            let p = match local {
                Arm::Frontage => (b - w / 2.0, N_STOP - tail - 14.0),
                Arm::OffRamp => (a + w / 2.0, N_STOP - tail - 14.0),
                Arm::Eb => (4.0 + w / 2.0, b + 18.0),
                Arm::Wb => (WB_STOP + tail - w / 2.0, a - 18.0),
            };
            let (x, y) = f.pt(p);
            let x = x.clamp(w / 2.0 + 4.0, WORLD_W - w / 2.0 - 4.0);
            let y = y.clamp(WORLD_TOP + h / 2.0 + 4.0, WORLD_BOTTOM - h / 2.0 - 4.0);
            ctx.fill_rrect(PAL.alert, x - w / 2.0, y - h / 2.0, w, h, 6.0);
            ctx.stroke_c("rgba(255,255,255,0.9)", 1.2);
            ctx.rrect_path(x - w / 2.0, y - h / 2.0, w, h, 6.0);
            ctx.stroke();
            ctx.text_at(&text, x, y + 0.5, fsz, "800", "#FFFFFF", "center");
        }
    }
}

// 世界座標下的救護車位置（排隊中或在路上）。
fn ambulance_pos(scene: &Scene) -> Option<(f64, f64)> {
    if let Some(ap) = &scene.approach {
        return Some((ap.car.x, ap.car.y));
    }
    scene
        .lanes
        .iter()
        .flat_map(|l| l.cars.iter())
        .chain(scene.movers.iter())
        .find(|c| c.amb)
        .map(|c| (c.x, c.y))
}

/// 救護車的光暈與標籤：全景縮得很小時也要一眼看到（大小以螢幕像素為準）。
fn paint_ambulance_mark(ctx: &CanvasRenderingContext2d, scene: &Scene, scale: f64) {
    let Some((x, y)) = ambulance_pos(scene) else {
        return;
    };
    let k = (1.0 / scale).max(1.0);
    let pulse = 0.5 + 0.5 * (scene.time * 6.0).sin();
    let rgb = if (scene.time * 5.0) % 1.0 < 0.5 {
        AMB_RED
    } else {
        AMB_BLUE
    };
    ctx.glow(x, y, (26.0 + 10.0 * pulse) * k, rgb, 0.5);
    ctx.stroke_c(&rgba(rgb, 0.55 + 0.4 * pulse), 2.0 * k);
    ctx.circle_path(x, y, (15.0 + 6.0 * pulse) * k);
    ctx.stroke();
}

/// 救護車頭上的「救護車」牌（疊在高架橋之上、不被世界範圍裁掉）：
/// 預設在車上方；上方放不下（車在畫面頂端，或會壓到左上、右上的膠囊）就改放車下方，左右也夾在看得到的範圍內。
/// `vis` 是目前看得到的世界座標範圍（x0, y0, x1, y1）。
fn paint_ambulance_label(
    ctx: &CanvasRenderingContext2d,
    scene: &Scene,
    scale: f64,
    vis: (f64, f64, f64, f64),
) {
    let Some((x, y)) = ambulance_pos(scene) else {
        return;
    };
    let k = (1.0 / scale).max(1.0);
    let (w, h) = (60.0 * k, 20.0 * k);
    // 畫面上方 44 螢幕像素是左上、右上的膠囊
    let top_clear = vis.1 + 44.0 / scale;
    let mut cy = y - 26.0 * k;
    if cy - h / 2.0 < top_clear {
        cy = y + 26.0 * k;
    }
    let cy = cy.clamp(top_clear + h / 2.0, vis.3 - h / 2.0 - 4.0 / scale);
    let cx = x.clamp(vis.0 + w / 2.0 + 4.0 / scale, vis.2 - w / 2.0 - 4.0 / scale);
    ctx.fill_rrect(PAL.alert, cx - w / 2.0, cy - h / 2.0, w, h, 8.0 * k);
    ctx.text_at(
        "救護車",
        cx,
        cy + 0.5 * k,
        MIN_PX * k,
        "700",
        "#FFFFFF",
        "center",
    );
}

/// 行人按鈕觸發後：亮起正在放行行人的斑馬線（脈動的黃色帶），並標明「行人過街中」。
fn paint_ped_zones(ctx: &CanvasRenderingContext2d, scene: &Scene, st: &LiveState, scale: f64) {
    let w = st.intersection(Junction::W);
    let ped_phase = matches!(w.signal, SignalState::Pedestrian { .. });
    let hold = w.ped_hold_s > 0;
    if !ped_phase && !hold {
        return;
    }
    let pulse = 0.5 + 0.5 * (scene.time * 4.0).sin();
    let k = (1.0 / scale).max(1.0);
    let lines = crate::scene::ped_lines(ped_phase);
    for (a, b) in &lines {
        ctx.save();
        ctx.set_line_cap("round");
        ctx.stroke_c(&rgba(YELLOW, 0.3 + 0.25 * pulse), 13.0);
        ctx.begin_path();
        ctx.move_to(a.0, a.1);
        ctx.line_to(b.0, b.1);
        ctx.stroke();
        ctx.stroke_c(&rgba((255, 250, 225), 0.9), 1.6);
        dash(ctx, 5.0, 4.0);
        ctx.begin_path();
        ctx.move_to(a.0, a.1);
        ctx.line_to(b.0, b.1);
        ctx.stroke();
        ctx.restore();
    }
    let (a, b) = lines[0];
    let (mx, my) = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0 - 22.0 * k);
    let text = if ped_phase {
        "行人過街中・四向停止"
    } else {
        "行人過街中・右轉暫停"
    };
    let fs = MIN_PX * k;
    let tw = ctx.text_width(text, fs, "700") + 18.0 * k;
    ctx.fill_rrect(
        &rgba(YELLOW, 1.0),
        mx - tw / 2.0,
        my - 11.0 * k,
        tw,
        22.0 * k,
        9.0 * k,
    );
    ctx.text_at(text, mx, my + 0.5 * k, fs, "700", PAL.text, "center");
}

fn paint_peds(ctx: &CanvasRenderingContext2d, scene: &Scene, st: &LiveState) {
    const TONES: [&str; 4] = ["#E0A526", "#D77AA6", "#4F86C6", "#E1782F"];
    for p in &scene.peds {
        let x = p.from.0 + (p.to.0 - p.from.0) * p.t;
        let y = p.from.1 + (p.to.1 - p.from.1) * p.t;
        let bob = (p.phase).sin() * 0.5;
        ctx.fill_circle("rgba(255,255,255,0.95)", x + bob, y, 3.8);
        ctx.fill_circle(TONES[p.tone % 4], x + bob, y, 3.0);
        ctx.fill_circle("rgba(36,39,43,0.7)", x + bob, y, 1.1);
    }
    if st.pedestrian_pending {
        let pulse = 0.5 + 0.5 * (scene.time * 5.0).sin();
        let (bx, by) = (262.0, BOX_T - 22.0);
        ctx.glow(bx, by, 22.0, YELLOW, 0.45 + 0.3 * pulse);
        ctx.fill_circle("#F4B400", bx, by, 3.2);
        for (k, tone) in TONES.iter().enumerate().take(3) {
            ctx.fill_circle(tone, 246.0 + k as f64 * 5.0, BOX_T - 12.0, 2.4);
        }
        ctx.text_halo(
            "行人已按鈕",
            246.0,
            BOX_T - 38.0,
            MIN_PX,
            "700",
            PAL.text,
            "center",
        );
    }
}

// ---------------------------------------------------------------- 疊加層（高架橋之上）

fn signal_text(
    inter: &IntersectionState,
    ped_hold: bool,
    cur_label: &str,
    early: Option<EarlyCut>,
) -> String {
    let mut s = match inter.signal {
        SignalState::Green { .. } => format!("綠燈・{cur_label}"),
        // 提早換燈：只寫事實，原因在右側「最近事件」
        SignalState::Yellow { .. } if early.is_some() => "黃燈・提早換燈".to_owned(),
        SignalState::Yellow { .. } => format!("黃燈・{cur_label}"),
        SignalState::AllRed { .. } if early.is_some() => "全紅清空・提早換燈".to_owned(),
        SignalState::AllRed { .. } => "全紅清空".to_owned(),
        SignalState::Pedestrian { .. } => "行人時相（四向紅燈）".to_owned(),
        SignalState::Ambulance { .. } => format!("救護車優先・{cur_label}"),
    };
    if ped_hold {
        s.push_str("・右轉暫停");
    }
    s
}

fn paint_overlay(
    ctx: &CanvasRenderingContext2d,
    scene: &Scene,
    now_ms: f64,
    scale: f64,
    vis: (f64, f64, f64, f64),
) {
    for d in &scene.deco {
        ctx.save();
        let _ = ctx.translate(d.x, d.y);
        let _ = ctx.rotate(if d.v > 0.0 { PI / 2.0 } else { -PI / 2.0 });
        ctx.fill_rrect(CAR_COLORS[d.style % 8], -8.0, -3.4, 16.0, 6.8, 2.0);
        ctx.stroke_c(CAR_OUTLINE, 0.8);
        ctx.rrect_path(-8.0, -3.4, 16.0, 6.8, 2.0);
        ctx.stroke();
        ctx.restore();
    }
    let Some(st) = &scene.live else {
        return;
    };
    paint_overflow(ctx, scene);
    paint_link_chips(ctx, st, scale);
    paint_ambulance_label(ctx, scene, scale, vis);
    paint_ramp_end_lines(ctx, st);
    paint_ramp_end_labels(ctx, st, scale, vis);
    let elapsed = if scene.recv_ms > 0.0 {
        ((now_ms - scene.recv_ms) / 1000.0).clamp(0.0, 1.0)
    } else {
        0.0
    };
    for j in Junction::ALL {
        let inter = st.intersection(j);
        // 小畫布（手機全景）：只留路口名與倒數，字以螢幕 13 px 定大小
        if scale < 0.55 {
            let fs = MIN_PX / scale;
            let rem = (f64::from(inter.signal.remaining()) - elapsed).max(0.0);
            let lamp = inter
                .arms
                .iter()
                .map(|a| arm_lamp(j, st.layout, inter, a.arm))
                .find(|l| *l != Lamp::Red)
                .unwrap_or(Lamp::Red);
            let cap = is_cap(st, inter);
            let num = format!("{} 秒", rem.ceil() as i64);
            // 智慧配時提早換燈：小牌也要寫出來（跟單一路口視角的牌子同一句話）
            let early = scene.early[j.index()].is_some()
                && matches!(
                    inter.signal,
                    SignalState::Yellow { .. } | SignalState::AllRed { .. }
                );
            // 「最多」比數字小、同一條基線，寫在數字左邊；字以螢幕 13 px 為下限，所以數字放大一點
            let long = countdown_prefix(&inter.signal, cap);
            let (mut pre, pfs, nfs) = if cap {
                (long, fs, fs * 1.2)
            } else {
                ("", fs, fs)
            };
            let mw = ctx.text_width(&num, nfs, "700");
            let mut pw = ctx.text_width(pre, pfs, "700");
            // 手機全景左右各裁掉 100 px，牌子在裁切線與高架橋面（x 540–660）之間：
            // 放不下就把「路口」兩個字拿掉（西側／東側），不壓到橋面
            let (m, deck_gap) = (104.0, 8.0);
            let avail = 540.0 - deck_gap - m;
            let full = j.label();
            let short = full.trim_end_matches("路口");
            // 「最多 N 秒」那一行最寬，一律用短名，不讓路名隨秒數位數忽長忽短
            let mut name = if cap { short } else { full };
            let mut nw = ctx.text_width(name, fs, "700");
            if nw + mw + pw + fs * 2.6 > avail {
                name = short;
                nw = ctx.text_width(name, fs, "700");
            }
            // 還是放不下：「綠燈最多再」縮成「最多再」（卡上其他字已經寫了現在是什麼燈）
            if cap && nw + mw + pw + fs * 2.6 > avail {
                pre = "最多再";
                pw = ctx.text_width(pre, pfs, "700");
            }
            let w = nw + mw + pw + fs * 2.6;
            // 提早換燈多一行小字；牌子底邊不動、往上長，不往路口的車道上蓋
            let h0 = fs * 1.9;
            let h = if early { h0 + fs * 1.2 } else { h0 };
            let (x, y) = match j {
                Junction::W => (m, 340.0 + h0 - h),
                Junction::E => (2.0 * CX - m - w, 2.0 * CY - 340.0 - h0),
            };
            ctx.fill_rrect(CARD_BG, x, y, w, h, fs * 0.5);
            // 第一行的垂直中心（提早換燈時牌子多一行，第一行在上半）
            let cy = y + h0 / 2.0;
            ctx.fill_circle(&rgba(lamp_rgb(lamp), 1.0), x + fs * 0.8, cy, fs * 0.32);
            ctx.text_at(name, x + fs * 1.4, cy, fs, "700", PAL.text, "left");
            ctx.text_at(&num, x + w - fs * 0.5, cy, nfs, "700", PAL.text, "right");
            if early {
                ctx.text_at(
                    "提早換燈",
                    x + fs * 1.4,
                    y + h0 + fs * 0.45,
                    fs,
                    "500",
                    TEXT_SUB,
                    "left",
                );
            }
            if cap {
                ctx.text_at(
                    pre,
                    x + w - fs * 0.5 - mw - fs * 0.25,
                    cy,
                    pfs,
                    "700",
                    TEXT_SUB,
                    "right",
                );
            }
            continue;
        }
        // 狀態牌：W 在西側街廓，E 在東側街廓（點對稱）。字以螢幕 13 px 為下限（放大到 1.35 倍為止）
        let kf = (1.0 / scale.max(0.1)).clamp(1.0, 1.35);
        let fs = MIN_PX * kf;
        let (w, h) = (236.0, 60.0 * kf);
        let (x, y) = match j {
            Junction::W => (12.0, 322.0),
            Junction::E => (2.0 * CX - 12.0 - w, 2.0 * CY - 322.0 - h),
        };
        ctx.fill_rrect(CARD_BG, x, y, w, h, 2.0);
        ctx.stroke_c(CARD_EDGE, 1.0);
        ctx.rrect_path(x, y, w, h, 2.0);
        ctx.stroke();
        let lamp = inter
            .arms
            .iter()
            .map(|a| arm_lamp(j, st.layout, inter, a.arm))
            .find(|l| *l != Lamp::Red)
            .unwrap_or(Lamp::Red);
        let rgb = lamp_rgb(lamp);
        let rem = (f64::from(inter.signal.remaining()) - elapsed).max(0.0);
        let ry = y + 15.0 * kf;
        ctx.fill_circle(&rgba(rgb, 1.0), x + 12.0 * kf, ry, 5.0 * kf);
        ctx.text_at(j.label(), x + 24.0 * kf, ry, fs, "700", PAL.text, "left");
        let cap = is_cap(st, inter);
        let num = format!("{} 秒", rem.ceil() as i64);
        let nfs = 17.0 * kf;
        ctx.text_num(&num, x + w - 10.0, ry, nfs, "700", PAL.text, "right");
        if cap {
            // 「綠燈最多再」比數字小、同一條基線，貼在數字左邊（路名在左，最長的「西側路口」）
            ctx.set_font(&format!("700 {nfs:.1}px {}", crate::gfx::FONT_NUM));
            let nw = ctx.measure_text(&num).map_or(nfs * 3.0, |m| m.width());
            ctx.text_at(
                countdown_prefix(&inter.signal, cap),
                x + w - 10.0 - nw - 4.0,
                ry,
                fs,
                "700",
                TEXT_SUB,
                "right",
            );
        }
        // 時相列：每個時相一格（目前的格子依剩餘秒數走滿），被跳過的畫成空心虛線
        let total = f64::from(inter.total_s).max(1.0);
        let frac = (1.0 - rem / total).clamp(0.0, 1.0);
        paint_phase_strip(
            ctx,
            (x + 8.0, y + 29.0 * kf, w - 16.0, 6.0 * kf),
            inter,
            &scene.phase_track[j.index()],
            rgb,
            frac,
            scene.early[j.index()],
        );
        let (cur, next) = phase_cur_next(inter, &scene.phase_track[j.index()]);
        let label = |i: Option<usize>| {
            i.and_then(|i| inter.phases.get(i))
                .map_or("", |p| p.label.as_str())
                .to_owned()
        };
        let early = scene.early[j.index()];
        let mut head = signal_text(inter, inter.ped_hold_s > 0, &label(cur), early);
        let nxt = label(next);
        let tail = format!("　→ {nxt}");
        let maxw = w - 20.0;
        if !nxt.is_empty() && ctx.text_width(&format!("{head}{tail}"), fs, "500") <= maxw {
            head.push_str(&tail);
        } else if ctx.text_width(&head, fs, "500") > maxw {
            // 太長：「＋右轉箭頭」這類補充只留前半
            if let Some((a, _)) = head.split_once('＋') {
                head = a.to_owned();
            }
        }
        ctx.text_at(&head, x + 10.0, y + 46.0 * kf, fs, "500", TEXT_SUB, "left");
    }
}

/// 目前時相與下一個時相的索引：綠燈、黃燈用目前的時相；全紅（`phase_index` 為空）用最後走過的那一個。
fn phase_cur_next(
    inter: &IntersectionState,
    t: &crate::scene::PhaseTrack,
) -> (Option<usize>, Option<usize>) {
    let n = inter.phases.len();
    let cur = inter.phase_index.or(t.last);
    let next = cur.filter(|_| n > 0).map(|c| (c + 1) % n);
    (cur, next)
}

/// 時相列：每個時相一格。本輪已走過＝實心深色；目前＝依剩餘秒數走滿的燈色；
/// 提早結束的綠燈＝只塗實際走過的部分；被跳過＝空心虛線；還沒到＝空心實線。
fn paint_phase_strip(
    ctx: &CanvasRenderingContext2d,
    (x, y, w, h): (f64, f64, f64, f64),
    inter: &IntersectionState,
    t: &crate::scene::PhaseTrack,
    rgb: Rgb,
    frac: f64,
    early: Option<EarlyCut>,
) {
    let n = inter.phases.len().max(1);
    let gap = 4.0;
    let cw = (w - gap * (n as f64 - 1.0)) / n as f64;
    let cur = inter.phase_index;
    for i in 0..n {
        let cx = x + i as f64 * (cw + gap);
        let skipped = t.skipped.get(i).copied().unwrap_or(false);
        let visited = t.visited.get(i).copied().unwrap_or(false);
        if let Some(c) = early.filter(|c| c.phase == i) {
            // 提早結束的綠燈：只塗到實際走過的比例，其餘留空（虛線外框），不讓它看起來像跑滿
            ctx.fill_rect_c("rgba(36,39,43,0.62)", cx, y, cw * c.frac, h);
            dash(ctx, 3.0, 3.0);
            ctx.stroke_c("rgba(36,39,43,0.55)", 1.2);
            ctx.stroke_rect(cx + 0.6, y + 0.6, cw - 1.2, h - 1.2);
            no_dash(ctx);
        } else if cur == Some(i) {
            ctx.fill_rect_c("rgba(36,39,43,0.14)", cx, y, cw, h);
            ctx.fill_rect_c(&rgba(rgb, 1.0), cx, y, cw * frac, h);
        } else if skipped {
            dash(ctx, 3.0, 3.0);
            ctx.stroke_c("rgba(36,39,43,0.55)", 1.2);
            ctx.stroke_rect(cx + 0.6, y + 0.6, cw - 1.2, h - 1.2);
            no_dash(ctx);
        } else if visited {
            ctx.fill_rect_c("rgba(36,39,43,0.62)", cx, y, cw, h);
        } else {
            ctx.stroke_c("rgba(36,39,43,0.55)", 1.2);
            ctx.stroke_rect(cx + 0.6, y + 0.6, cw - 1.2, h - 1.2);
        }
    }
}

fn paint_hud(ctx: &CanvasRenderingContext2d, scene: &Scene, fit: Fit, cam: Cam) {
    let Some(st) = &scene.live else {
        ctx.text_halo(
            "等待第一筆資料…",
            fit.css_w / 2.0,
            fit.css_h / 2.0,
            14.0,
            "600",
            PAL.text,
            "center",
        );
        return;
    };
    let small = fit.css_w < 480.0;
    let pad = 8.0;
    // 左上：配置標籤
    let after = st.layout == Layout::After;
    let label = if after {
        "改善後"
    } else {
        "改善前（現況）"
    };
    let rgb: Rgb = if after { GREEN } else { YELLOW };
    let w = ctx.text_width(label, MIN_PX, "700") + 28.0;
    ctx.fill_rrect(CARD_BG, pad, pad, w, 26.0, 13.0);
    ctx.stroke_c(CARD_EDGE, 1.0);
    ctx.rrect_path(pad, pad, w, 26.0, 13.0);
    ctx.stroke();
    ctx.fill_circle(&rgba(rgb, 1.0), pad + 13.0, pad + 13.0, 4.5);
    ctx.text_at(
        label,
        pad + 24.0,
        pad + 13.5,
        MIN_PX,
        "700",
        PAL.text,
        "left",
    );
    // 右上：匝道回堵（與首頁 KPI 同一個來源 epoch::ramp_secs）；正在溢出時多寫現在幾輛並反白
    let overflow = crate::epoch::ramp_overflow_now(st);
    let secs = crate::epoch::ramp_secs(st);
    // 窄畫面放不下就改短一點的寫法，不要壓到左上角的配置標籤
    let room = fit.css_w - 2.0 * pad - w - 8.0;
    let candidates = if overflow > 0 {
        vec![
            format!("匝道回堵 {secs} 秒，現在溢出 {overflow} 輛"),
            format!("回堵 {secs} 秒・溢出 {overflow} 輛"),
            format!("溢出 {overflow} 輛"),
        ]
    } else {
        vec![format!("匝道回堵 {secs} 秒"), format!("回堵 {secs} 秒")]
    };
    let text = candidates
        .iter()
        .find(|t| ctx.text_width(t, MIN_PX, "700") + 22.0 <= room)
        .unwrap_or(&candidates[candidates.len() - 1])
        .clone();
    let tw = ctx.text_width(&text, MIN_PX, "700") + 22.0;
    let hot = overflow > 0;
    ctx.fill_rrect(
        if hot { PAL.alert } else { CARD_BG },
        fit.css_w - pad - tw,
        pad,
        tw,
        26.0,
        13.0,
    );
    if !hot {
        ctx.stroke_c(CARD_EDGE, 1.0);
        ctx.rrect_path(fit.css_w - pad - tw, pad, tw, 26.0, 13.0);
        ctx.stroke();
    }
    ctx.text_at(
        &text,
        fit.css_w - pad - tw / 2.0,
        pad + 13.5,
        MIN_PX,
        "700",
        if hot { "#FFFFFF" } else { PAL.text },
        "center",
    );
    // 左下：導引線圖例（改善後）。顏色與名稱照交通局改善構想圖；機車道只畫、不模擬，現況也要註明
    if !small {
        let items: Vec<(Rgb, &str)> = if after {
            vec![
                (guide_rgb(Dest::West), "右轉中正一路"),
                (guide_rgb(Dest::OnRamp), "直行上國道"),
                (guide_rgb(Dest::Surface), "直行三多路"),
            ]
        } else {
            Vec::new()
        };
        let y = fit.css_h - pad - 13.0;
        let title = if after { "導引線" } else { "" };
        let note = "機車道僅示意、不模擬";
        let mut total = 10.0 + 12.0;
        if after {
            total += ctx.text_width(title, MIN_PX, "700");
            for (_, t) in &items {
                total += 24.0 + ctx.text_width(t, MIN_PX, "500") + 12.0;
            }
            total += 6.0;
        }
        total += ctx.text_width(note, MIN_PX, "500");
        ctx.fill_rrect(CARD_BG, pad, y - 13.0, total, 26.0, 13.0);
        ctx.stroke_c(CARD_EDGE, 1.0);
        ctx.rrect_path(pad, y - 13.0, total, 26.0, 13.0);
        ctx.stroke();
        let mut x = pad + 10.0;
        if after {
            ctx.text_at(title, x, y, MIN_PX, "700", PAL.text, "left");
            x += ctx.text_width(title, MIN_PX, "700") + 12.0;
            for (c, t) in items {
                ctx.line_c(&rgba(c, 1.0), 3.4, x, y, x + 16.0, y);
                ctx.text_at(t, x + 21.0, y, MIN_PX, "500", PAL.text, "left");
                x += 24.0 + ctx.text_width(t, MIN_PX, "500") + 12.0;
            }
            x += 6.0;
        }
        ctx.text_at(note, x, y, MIN_PX, "500", TEXT_SUB, "left");
    }
    if !st.sensor.online {
        let t = "感知層離線：排隊數字為最後一筆";
        let w = ctx.text_width(t, MIN_PX, "600") + 24.0;
        ctx.fill_rrect(
            &rgba(YELLOW, 1.0),
            (fit.css_w - w) / 2.0,
            fit.css_h - pad - 26.0,
            w,
            26.0,
            13.0,
        );
        ctx.text_at(
            t,
            fit.css_w / 2.0,
            fit.css_h - pad - 12.5,
            MIN_PX,
            "600",
            PAL.text,
            "center",
        );
    }
    paint_ambulance_edge(ctx, scene, fit, cam);
    let _ = (y_eb(0), y_wb(0));
}

/// 救護車在畫面外（放大或平移後）：在邊緣畫一個指向它的箭頭。
fn paint_ambulance_edge(ctx: &CanvasRenderingContext2d, scene: &Scene, fit: Fit, cam: Cam) {
    let Some((ax, ay)) = ambulance_pos(scene) else {
        return;
    };
    let (sx, sy) = (cam.scale * ax + cam.tx, cam.scale * ay + cam.ty);
    let m = 22.0;
    if sx >= m && sx <= fit.css_w - m && sy >= m && sy <= fit.css_h - m {
        return;
    }
    let (cx, cy) = (fit.css_w / 2.0, fit.css_h / 2.0);
    let (dx, dy) = (sx - cx, sy - cy);
    let kx = if dx.abs() > 1e-6 {
        (cx - m) / dx.abs()
    } else {
        f64::INFINITY
    };
    let ky = if dy.abs() > 1e-6 {
        (cy - m) / dy.abs()
    } else {
        f64::INFINITY
    };
    let k = kx.min(ky).min(1.0);
    // 上緣讓出左上、右上的膠囊（高 34 螢幕像素），箭頭與牌子不放進去
    let top = 46.0;
    let (px, py) = (cx + dx * k, (cy + dy * k).max(top));
    let ang = dy.atan2(dx);
    let pulse = 0.5 + 0.5 * (scene.time * 6.0).sin();
    ctx.save();
    let _ = ctx.translate(px, py);
    let _ = ctx.rotate(ang);
    ctx.glow(0.0, 0.0, 26.0, AMB_RED, 0.4 + 0.3 * pulse);
    ctx.begin_path();
    ctx.move_to(12.0, 0.0);
    ctx.line_to(-8.0, -9.0);
    ctx.line_to(-8.0, 9.0);
    ctx.close_path();
    ctx.fill_c(PAL.alert);
    ctx.fill();
    ctx.stroke_c("#fff", 1.5);
    ctx.stroke();
    ctx.restore();
    let (lx, ly) = (px - ang.cos() * 38.0, py - ang.sin() * 24.0);
    let (lx, ly) = (
        lx.clamp(34.0, fit.css_w - 34.0),
        ly.clamp(top, fit.css_h - 16.0),
    );
    ctx.fill_rrect(PAL.alert, lx - 28.0, ly - 11.0, 56.0, 22.0, 11.0);
    ctx.text_at("救護車", lx, ly + 0.5, MIN_PX, "700", "#FFFFFF", "center");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 同一個視角（兩個路口一起看）裡，所有燈頭與倒數數字的外框兩兩不重疊；
    /// 現況與改善後都檢查。倒數數字以最寬的三位數、19 px 估外框。
    #[test]
    fn 燈頭與倒數數字兩兩不重疊() {
        for layout in [Layout::Before, Layout::After] {
            let mut boxes: Vec<(String, [f64; 4])> = Vec::new();
            for j in Junction::ALL {
                let f = Frame::of(j);
                let hs = heads(j, layout);
                for own in Arm::ALL {
                    let local = f.arm(own);
                    for (i, _) in hs.iter().filter(|h| h.arm == own).enumerate() {
                        let (x, y) = f.pt(head_slot(local, i));
                        boxes.push((
                            format!("{layout:?} {j:?}.{own:?} 燈頭{i}"),
                            [
                                x - HEAD_W / 2.0,
                                y - HEAD_H / 2.0,
                                x + HEAD_W / 2.0,
                                y + HEAD_H / 2.0,
                            ],
                        ));
                    }
                    let (x, y) = f.pt(countdown_slot(local));
                    boxes.push((
                        format!("{layout:?} {j:?}.{own:?} 倒數"),
                        [x - 14.0, y - 9.5, x + 14.0, y + 9.5],
                    ));
                }
            }
            for (a, (na, ra)) in boxes.iter().enumerate() {
                for (nb, rb) in &boxes[a + 1..] {
                    let overlap = ra[0] < rb[2] && rb[0] < ra[2] && ra[1] < rb[3] && rb[1] < ra[3];
                    assert!(!overlap, "{na} 與 {nb} 重疊：{ra:?} {rb:?}");
                }
            }
        }
    }

    /// 道路對齊：同一條路在路口兩側的車道線共線、停止線貼齊斑馬線外緣、
    /// 分隔線落在相鄰車道中心的正中間。
    #[test]
    fn 車道線與車道中心一致_停止線貼齊斑馬線() {
        use crate::world::{y_eb, y_wb};
        // 東西向：分隔線在相鄰車道中心的中點；邊線在最外側車道外緣
        assert!((WB_DIVIDERS[0] - (y_wb(0) + y_wb(1)) / 2.0).abs() < 1e-9);
        assert!((WB_DIVIDERS[1] - (y_wb(1) + y_wb(2)) / 2.0).abs() < 1e-9);
        assert!((WB_EDGE - (y_wb(2) - LW / 2.0)).abs() < 1e-9);
        for (k, d) in EB_DIVIDERS.iter().enumerate() {
            assert!(
                (d - (y_eb(k) + y_eb(k + 1)) / 2.0).abs() < 1e-9,
                "東行分隔線 {k}"
            );
        }
        // 西側段南緣：W.Eb 5 條車道（外加機車道）、E.Wb 4 條
        assert!((west_south_edge(false) - MOTO_W - (y_eb(4) + LW / 2.0)).abs() < 1e-9);
        assert!((west_south_edge(true) - (y_eb(3) + LW / 2.0)).abs() < 1e-9);
        assert!((EB_EDGE_LINK - (y_eb(2) + LW / 2.0)).abs() < 1e-9);
        // 北側
        let f = |l: usize| lane_lat(Arm::Frontage, l);
        let o = |l: usize| lane_lat(Arm::OffRamp, l);
        for (k, d) in FRONT_DIVIDERS.iter().enumerate() {
            assert!((d - (f(k) + f(k + 1)) / 2.0).abs() < 1e-9);
        }
        for (k, d) in OFF_DIVIDERS.iter().enumerate() {
            assert!((d - (o(2 - k) + o(1 - k)) / 2.0).abs() < 1e-9);
        }
        assert!((FRONT_EDGE - (f(3) - LW / 2.0)).abs() < 1e-9);
        // 停止線垂直車道（與行進方向正交）、內緣貼齊斑馬線外緣（誤差 0.5px 內）
        for arm in Arm::ALL {
            let (a, b) = lane_span(Junction::W, arm);
            let (p0, p1) = stop_line_ends(arm, a, b);
            let vertical = matches!(arm, Arm::Frontage | Arm::OffRamp);
            if vertical {
                assert_eq!(p0.1, p1.1, "{arm:?} 停止線應是水平線");
            } else {
                assert_eq!(p0.0, p1.0, "{arm:?} 停止線應是垂直線");
            }
            let (pos, box_edge, dir) = match arm {
                Arm::Frontage | Arm::OffRamp => (p0.1, BOX_T, -1.0),
                Arm::Eb => (p0.0, BOX_L, -1.0),
                Arm::Wb => (p0.0, BOX_R, 1.0),
            };
            let inner = pos + dir * -(STOP_LINE_W / 2.0); // 朝路口那一側的邊
            let xwalk_outer = box_edge + dir * XWALK;
            assert!(
                (inner - xwalk_outer).abs() <= 0.5,
                "{arm:?} 停止線內緣 {inner} 與斑馬線外緣 {xwalk_outer} 差太多"
            );
        }
        // 斑馬線近端邊緣與停止線同一側
        let r = crosswalk_rects();
        assert!((r[0].1 - (BOX_T - XWALK)).abs() < 1e-9);
        assert!((r[2].0 - (BOX_L - XWALK)).abs() < 1e-9);
        assert!((r[3].0 + r[3].2 - (BOX_R + XWALK)).abs() < 1e-9);
    }

    #[test]
    fn 千分位格式() {
        assert_eq!(fmt_thousands(0), "0");
        assert_eq!(fmt_thousands(999), "999");
        assert_eq!(fmt_thousands(1296), "1,296");
        assert_eq!(fmt_thousands(1_234_567), "1,234,567");
    }

    #[test]
    fn 去向相對於行駛方向的轉向() {
        // 北來向（往南開）：西是右轉、東是左轉、三多路與上匝道都是直行
        assert_eq!(turn_kind(Arm::Frontage, Dest::West), Some(1));
        assert_eq!(turn_kind(Arm::Frontage, Dest::East), Some(-1));
        assert_eq!(turn_kind(Arm::Frontage, Dest::Surface), Some(0));
        assert_eq!(turn_kind(Arm::OffRamp, Dest::OnRamp), Some(0));
        // 東行：往東直行、往南右轉
        assert_eq!(turn_kind(Arm::Eb, Dest::East), Some(0));
        assert_eq!(turn_kind(Arm::Eb, Dest::Surface), Some(1));
        // 西行：往北（上匝道）是右轉
        assert_eq!(turn_kind(Arm::Wb, Dest::OnRamp), Some(1));
    }
}
