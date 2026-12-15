//! 交流道場景的繪製（Canvas 2D）。
//!
//! 分三層：靜態底圖（道路、標線、分隔島、導引線；快取成離螢幕畫布）、動態層（燈號、車、行人、
//! 連接段占用、衝突閃光，每幀重畫）、前景（高架橋，快取，疊在車上讓車看起來在橋下）。
//! 路口 W 用本地座標畫，E 是整張圖繞中心轉 180 度（見 `world`）。

use std::f64::consts::PI;

use signalforge_shared::api::{IntersectionState, LiveState};
use signalforge_shared::geo::{Arm, Dest, Junction, Layout, Link, lane_count, lane_dests};
use signalforge_shared::types::SignalState;
use wasm_bindgen::JsValue;
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement};

use crate::gfx::{
    AMB_BLUE, AMB_RED, Ctx2dExt, Fit, GREEN, RED, Rgb, YELLOW, context_2d, fit_canvas, make_canvas,
    rgba,
};
use crate::scene::{Car, Mode, Scene};
use crate::state::View;
use crate::viewctl::UserView;
use crate::world::{
    self, BOX_B, BOX_L, BOX_R, BOX_T, CAR_L, CAR_W, CX, CY, EB_STOP, Frame, GAP, LW, N_STOP,
    ROAD_Y, WB_STOP, WORLD_BOTTOM, WORLD_H, WORLD_TOP, WORLD_W, XW, XWALK, build_path, guide_rgb,
    lane_lat, merge_len, merge_taper_start_x, y_eb, y_wb,
};

const ASPHALT: &str = "#1b232d";
const ASPHALT_EDGE: &str = "#2c3947";
const GROUND: &str = "#0a0f15";
const BLOCK: &str = "#0e151d";
const LANE_LINE: &str = "rgba(255,255,255,0.30)";
const EDGE_LINE: &str = "rgba(255,255,255,0.55)";
const YELLOW_LINE: &str = "rgba(255,196,61,0.85)";
const LABEL: &str = "rgba(148,163,184,0.85)";

const CAR_COLORS: [&str; 8] = [
    "#d7dde5", "#9db4cc", "#5b8def", "#f0b25c", "#e06c6c", "#78c4a0", "#b18ae0", "#5c6a7d",
];

/// 鏡頭範圍（世界座標）：x、y、寬、高。
pub fn view_rect(v: View) -> (f64, f64, f64, f64) {
    match v {
        View::Full => (0.0, WORLD_TOP, WORLD_W, WORLD_H),
        View::West => (0.0, 170.0, 620.0, 600.0),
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
    let (vx, vy, vw, vh) = view_rect(view);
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
        paint_dynamic(&ctx, scene, now_ms, cam.scale);
        ctx.xform(1.0, 0.0, 0.0, 1.0, 0.0, 0.0);
        if let Some(f) = &self.fg {
            let _ = ctx.draw_image_with_html_canvas_element(&f.canvas, 0.0, 0.0);
        }
        apply_cam(&ctx, fit, cam);
        paint_overlay(&ctx, scene, now_ms);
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
            paint_base(&ctx, key.after);
        }
        if let Some(ctx) = context_2d(&fc) {
            apply_cam(&ctx, fit, cam);
            paint_viaduct(&ctx);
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

/// 斑馬線：`along_x` 為真表示條紋沿 x 方向排列（橫跨南北向道路）。
fn zebra(ctx: &CanvasRenderingContext2d, x: f64, y: f64, w: f64, h: f64, along_x: bool) {
    ctx.fill_c("rgba(255,255,255,0.62)");
    if along_x {
        let mut px = x + 1.0;
        while px + 3.0 <= x + w {
            ctx.fill_rect(px, y, 3.0, h);
            px += 6.0;
        }
    } else {
        let mut py = y + 1.0;
        while py + 3.0 <= y + h {
            ctx.fill_rect(x, py, w, 3.0);
            py += 6.0;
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

fn paint_base(ctx: &CanvasRenderingContext2d, after: bool) {
    ctx.fill_rect_c(
        GROUND,
        -40.0,
        WORLD_TOP - 60.0,
        WORLD_W + 80.0,
        WORLD_H + 120.0,
    );
    for rot in [false, true] {
        with_frame(ctx, rot, || paint_blocks(ctx));
    }
    for rot in [false, true] {
        with_frame(ctx, rot, || paint_roads(ctx, after));
    }
    for rot in [false, true] {
        with_frame(ctx, rot, || paint_markings(ctx, after));
    }
    paint_labels(ctx);
}

fn paint_blocks(ctx: &CanvasRenderingContext2d) {
    for (x, y, w, h) in [
        (10.0, 172.0, 236.0, 268.0),
        (410.0, 172.0, 124.0, 268.0),
        (10.0, 602.0, 236.0, 268.0),
        (410.0, 602.0, 124.0, 268.0),
    ] {
        ctx.fill_rrect(BLOCK, x, y, w, h, 10.0);
    }
}

fn paint_roads(ctx: &CanvasRenderingContext2d, after: bool) {
    ctx.fill_c(ASPHALT);
    // 中正一路西側（外部）：北半 3 車道、南半 4 車道
    ctx.fill_rect(0.0, 474.0, BOX_L, 580.0 - 474.0);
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
    // 北側：平面側車道、下匝道與兩者之間
    ctx.fill_rect(XW - 51.0, 230.0, 102.0, BOX_T - 230.0);
    ctx.fill_rect(XW - 51.0, WORLD_TOP, 42.0, 70.0);
    // 下匝道：從高架橋斜下來
    ctx.save();
    ctx.stroke_c(ASPHALT, 44.0);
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
    ctx.stroke_c(ASPHALT, 34.0);
    ctx.begin_path();
    ctx.move_to(XW + 23.0, BOX_B + 50.0);
    ctx.bezier_curve_to(XW + 23.0, 700.0, 566.0, 780.0, 572.0, WORLD_BOTTOM + 30.0);
    ctx.stroke();
    ctx.restore();
    // 路緣
    ctx.stroke_c(ASPHALT_EDGE, 1.2);
    ctx.stroke_rect(0.0, 474.0, BOX_L, 106.0);
}

fn paint_markings(ctx: &CanvasRenderingContext2d, after: bool) {
    // 東西向：車道線與中央雙黃線
    for (x0, x1) in [(0.0, BOX_L - 2.0), (BOX_R + 2.0, CX)] {
        dash(ctx, 8.0, 8.0);
        for y in [502.0, 488.0] {
            ctx.line_c(LANE_LINE, 1.0, x0, y, x1, y);
        }
        let southern: &[f64] = if x0 < 100.0 {
            &[538.0, 552.0, 566.0]
        } else {
            &[538.0, 552.0]
        };
        for &y in southern {
            ctx.line_c(LANE_LINE, 1.0, x0, y, x1, y);
        }
        no_dash(ctx);
        for y in [ROAD_Y - 2.5, ROAD_Y + 2.5] {
            ctx.line_c(YELLOW_LINE, 1.3, x0, y, x1, y);
        }
    }
    ctx.line_c(EDGE_LINE, 1.2, 0.0, 580.0, BOX_L, 580.0);
    ctx.line_c(EDGE_LINE, 1.2, BOX_R, 566.0, CX, 566.0);
    ctx.line_c(EDGE_LINE, 1.2, BOX_R, 474.0, CX, 474.0);

    // 北側各車道線
    dash(ctx, 8.0, 8.0);
    for x in [XW - 37.0, XW - 23.0, XW + 23.0, XW + 37.0] {
        ctx.line_c(LANE_LINE, 1.0, x, WORLD_TOP + 70.0, x, N_STOP);
    }
    no_dash(ctx);
    ctx.line_c(EDGE_LINE, 1.2, XW - 51.0, WORLD_TOP, XW - 51.0, BOX_T);
    ctx.line_c(EDGE_LINE, 1.2, XW + 51.0, 230.0, XW + 51.0, BOX_T);
    // 南側出口車道線
    dash(ctx, 8.0, 8.0);
    for x in [XW - 37.0, XW - 23.0, XW + 23.0] {
        ctx.line_c(LANE_LINE, 1.0, x, BOX_B + 20.0, x, WORLD_BOTTOM);
    }
    no_dash(ctx);

    // 平面側車道與下匝道之間：現況是漆出來的槽化區，改善後是實體分隔島
    let (gx0, gx1) = (XW - GAP / 2.0, XW + GAP / 2.0);
    if after {
        let pts = [
            (gx0, N_STOP + 1.0),
            (gx1, N_STOP + 1.0),
            (gx1 - 2.0, N_STOP - 60.0),
            (XW, N_STOP - 130.0),
            (gx0 + 2.0, N_STOP - 60.0),
        ];
        path_poly(ctx, &pts);
        ctx.fill_c("#1f7a4c");
        ctx.fill();
        ctx.stroke_c("#4ade80", 1.4);
        ctx.stroke();
        ctx.fill_c("rgba(74,222,128,0.25)");
        path_poly(
            ctx,
            &[
                (gx0 + 4.0, N_STOP - 4.0),
                (gx1 - 4.0, N_STOP - 4.0),
                (XW, N_STOP - 100.0),
            ],
        );
        ctx.fill();
        // 南側出口端的分隔
        ctx.fill_rect_c("#1f7a4c", gx0 + 3.0, BOX_B + 2.0, GAP - 6.0, 48.0);
    } else {
        let pts = [
            (gx0, N_STOP),
            (gx1, N_STOP),
            (gx1, N_STOP - 66.0),
            (XW, N_STOP - 96.0),
            (gx0, N_STOP - 66.0),
        ];
        hatch(ctx, &pts, "rgba(255,255,255,0.55)");
        path_poly(ctx, &pts);
        ctx.stroke_c("rgba(255,255,255,0.7)", 1.2);
        ctx.stroke();
        ctx.fill_c("rgba(255,255,255,0.0)");
    }

    // 斑馬線
    zebra(ctx, XW - 51.0, BOX_T - XWALK, 102.0, XWALK - 2.0, true);
    zebra(ctx, XW - 51.0, BOX_B + 2.0, 102.0, XWALK - 2.0, true);
    zebra(
        ctx,
        BOX_L - XWALK + 2.0,
        BOX_T + 2.0,
        XWALK - 4.0,
        BOX_B - BOX_T - 4.0,
        false,
    );
    zebra(
        ctx,
        BOX_R + 2.0,
        BOX_T + 2.0,
        XWALK - 4.0,
        BOX_B - BOX_T - 4.0,
        false,
    );

    if after {
        // 彩色導引線：紅＝右轉中正一路、綠＝直行上國道、藍＝直行三多路
        for arm in [Arm::Frontage, Arm::OffRamp] {
            for lane in 0..lane_count(Junction::W, arm) {
                let dests = lane_dests(Junction::W, arm)[lane];
                let n = dests.len();
                for (k, &dest) in dests.iter().enumerate() {
                    let path = build_path(arm, lane, dest, true);
                    let off = (k as f64 - (n as f64 - 1.0) / 2.0) * 3.2;
                    let col = guide_rgb(dest);
                    ctx.stroke_c(&rgba(col, 0.9), 2.0);
                    ctx.begin_path();
                    let mut started = false;
                    for &(x, y) in &path.pts {
                        if y < N_STOP - 130.0 {
                            continue;
                        }
                        if y > BOX_B + 8.0 || x < BOX_L - 30.0 {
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
                }
            }
        }
        // 匯入標線（藍色虛線）：標出加長的右轉匯入段
        ctx.stroke_c("rgba(96,165,250,0.9)", 1.6);
        dash(ctx, 6.0, 5.0);
        ctx.begin_path();
        ctx.move_to(EB_STOP - merge_len(true) + 0.0, 474.0);
        ctx.line_to(BOX_L, 474.0);
        ctx.stroke();
        no_dash(ctx);
        // 行人庇護島＋斜坡道（西北角）
        path_poly(
            ctx,
            &[
                (252.0, BOX_T - 14.0),
                (226.0, BOX_T - 14.0),
                (252.0, BOX_T + 3.0),
            ],
        );
        ctx.fill_c("rgba(125,211,252,0.5)");
        ctx.fill();
        ctx.stroke_c("rgba(125,211,252,0.95)", 1.2);
        ctx.stroke();
        hatch(
            ctx,
            &[
                (226.0, BOX_T - 26.0),
                (244.0, BOX_T - 26.0),
                (244.0, BOX_T - 16.0),
                (226.0, BOX_T - 16.0),
            ],
            "rgba(148,163,184,0.7)",
        );
    }
    // 行人觸動按鈕的桿子（西北角）
    ctx.fill_circle("#cbd5e1", 262.0, BOX_T - 22.0, 2.2);
}

fn paint_labels(ctx: &CanvasRenderingContext2d) {
    let t = |s: &str, x: f64, y: f64| ctx.text_at(s, x, y, 11.0, "500", LABEL, "center");
    t("中正一路", 120.0, 598.0);
    t("中正一路", 1080.0, 442.0);
    // 路名標籤放在四周的狀態牌、左上／右上／左下的浮層（HUD）都碰不到的位置
    t("平面側車道", 300.0, 268.0);
    t("下匝道", 420.0, 290.0);
    t("武營路・三多路", 300.0, 812.0);
    t("上匝道", 452.0, 752.0);
    t("平面側車道", 900.0, 772.0);
    t("下匝道", 780.0, 750.0);
    t("東側便道", 900.0, 228.0);
    t("上匝道", 748.0, 288.0);
}

fn paint_viaduct(ctx: &CanvasRenderingContext2d) {
    // 甲板：半透明，讓橋下的車隱約看得到
    ctx.fill_rect_c("rgba(16,22,30,0.58)", 540.0, WORLD_TOP, 120.0, WORLD_H);
    ctx.stroke_c("rgba(120,134,152,0.8)", 2.0);
    ctx.stroke_rect(540.0, WORLD_TOP, 120.0, WORLD_H);
    ctx.stroke_c("rgba(255,255,255,0.55)", 1.2);
    for x in [598.0, 602.0] {
        ctx.line_c("rgba(255,255,255,0.55)", 1.2, x, WORLD_TOP, x, WORLD_BOTTOM);
    }
    dash(ctx, 10.0, 10.0);
    for x in [570.0, 630.0] {
        ctx.line_c("rgba(255,255,255,0.35)", 1.0, x, WORLD_TOP, x, WORLD_BOTTOM);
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
        ctx.fill_rrect("#2b3440", x, y, w, h, 2.5);
        ctx.stroke_c("rgba(160,174,192,0.6)", 1.0);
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
            ctx.fill_c("rgba(255,255,255,0.35)");
            ctx.fill();
        }
    }
    ctx.save();
    let _ = ctx.translate(600.0, 330.0);
    let _ = ctx.rotate(-PI / 2.0);
    ctx.text_at(
        "中山高速公路（高架）",
        0.0,
        0.0,
        13.0,
        "600",
        "rgba(203,213,225,0.7)",
        "center",
    );
    ctx.restore();
    ctx.save();
    let _ = ctx.translate(600.0, 730.0);
    let _ = ctx.rotate(-PI / 2.0);
    ctx.text_at(
        "中山高速公路（高架）",
        0.0,
        0.0,
        13.0,
        "600",
        "rgba(203,213,225,0.7)",
        "center",
    );
    ctx.restore();
}

// ---------------------------------------------------------------- 動態層

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lamp {
    Red,
    Yellow,
    Green,
    Amb,
}

fn arm_lamp(inter: &IntersectionState, arm: Arm) -> Lamp {
    match inter.signal {
        SignalState::Green { .. } if inter.release.contains(arm) => Lamp::Green,
        SignalState::Ambulance { .. } if inter.release.contains(arm) => Lamp::Amb,
        SignalState::Yellow { phase, .. }
            if inter
                .phases
                .get(usize::from(phase))
                .is_some_and(|p| p.arms.contains(&arm)) =>
        {
            Lamp::Yellow
        }
        _ => Lamp::Red,
    }
}

fn lamp_rgb(l: Lamp) -> Rgb {
    match l {
        Lamp::Red => RED,
        Lamp::Yellow => YELLOW,
        Lamp::Green => GREEN,
        Lamp::Amb => AMB_BLUE,
    }
}

fn lane_span(arm: Arm) -> (f64, f64) {
    let n = lane_count(Junction::W, arm);
    let (a, b) = (lane_lat(arm, 0), lane_lat(arm, n - 1));
    (a.min(b) - LW / 2.0, a.max(b) + LW / 2.0)
}

fn paint_dynamic(ctx: &CanvasRenderingContext2d, scene: &Scene, now_ms: f64, scale: f64) {
    let Some(st) = &scene.live else {
        return;
    };
    paint_link(ctx, st, scene.time);
    for j in Junction::ALL {
        paint_signals(ctx, scene, st, j, now_ms);
    }
    for l in &scene.lanes {
        for c in &l.cars {
            paint_car(ctx, c, scene);
        }
    }
    for c in &scene.movers {
        if !matches!(c.mode, Mode::Queue) {
            paint_car(ctx, c, scene);
        }
    }
    paint_overflow(ctx, scene);
    paint_ped_zones(ctx, scene, st, scale);
    paint_peds(ctx, scene, st);
    paint_ambulance_mark(ctx, scene, scale);
    for f in &scene.flashes {
        let k = f.age / crate::scene::FLASH_S;
        let r = 10.0 + k * 38.0;
        ctx.stroke_c(&rgba(RED, (1.0 - k) * 0.9), 2.5);
        ctx.circle_path(f.x, f.y, r);
        ctx.stroke();
        ctx.glow(f.x, f.y, 34.0, RED, (1.0 - k) * 0.5);
        if k < 0.75 {
            ctx.text_at(
                "交織衝突",
                f.x,
                f.y - 26.0 - k * 10.0,
                13.0,
                "700",
                &rgba((255, 140, 140), 1.0 - k),
                "center",
            );
        }
    }
}

fn paint_link(ctx: &CanvasRenderingContext2d, st: &LiveState, time: f64) {
    for (link, y0, label_x, label_y) in [
        (Link::Westbound, 474.0, 455.0, 462.0),
        (Link::Eastbound, 524.0, 745.0, 578.0),
    ] {
        let d = st.link.get(link);
        let ratio = if d.capacity > 0 {
            f64::from(d.occupancy) / f64::from(d.capacity)
        } else {
            0.0
        };
        let full = d.capacity > 0 && d.occupancy >= d.capacity;
        let (a, rgb) = if full {
            (0.26 + 0.12 * (time * 6.0).sin(), RED)
        } else {
            ((ratio - 0.4).max(0.0) * 0.45, YELLOW)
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
        let arrow = if link == Link::Eastbound {
            "→"
        } else {
            "←"
        };
        let text = format!(
            "{} 連接段{} 占用 {}／{}{}",
            arrow,
            if link == Link::Eastbound {
                "東行"
            } else {
                "西行"
            },
            d.occupancy,
            d.capacity,
            if full { "　滿載" } else { "" }
        );
        chip(
            ctx,
            &text,
            label_x,
            label_y,
            if full { RED } else { (148, 163, 184) },
            ratio,
        );
    }
}

/// 一個小標籤，底下一條占用比例的細條。
fn chip(ctx: &CanvasRenderingContext2d, text: &str, cx: f64, cy: f64, rgb: Rgb, ratio: f64) {
    let w = ctx.text_width(text, 12.0, "600") + 16.0;
    let (x, y, h) = (cx - w / 2.0, cy - 9.0, 18.0);
    ctx.fill_rrect("rgba(10,15,21,0.86)", x, y, w, h, 5.0);
    ctx.stroke_c(&rgba(rgb, 0.7), 1.0);
    ctx.rrect_path(x, y, w, h, 5.0);
    ctx.stroke();
    ctx.fill_rect_c(
        &rgba(rgb, 0.85),
        x + 4.0,
        y + h - 3.0,
        (w - 8.0) * ratio.clamp(0.0, 1.0),
        2.0,
    );
    ctx.text_at(
        text,
        cx,
        cy - 1.0,
        12.0,
        "600",
        "rgba(226,232,240,0.95)",
        "center",
    );
}

fn paint_signals(
    ctx: &CanvasRenderingContext2d,
    scene: &Scene,
    st: &LiveState,
    j: Junction,
    now_ms: f64,
) {
    let f = Frame::of(j);
    let inter = st.intersection(j);
    let elapsed = if scene.recv_ms > 0.0 {
        ((now_ms - scene.recv_ms) / 1000.0).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let rem_f = (f64::from(inter.signal.remaining()) - elapsed).max(0.0);
    for own in Arm::ALL {
        let local = f.arm(own);
        let lamp = arm_lamp(inter, own);
        let rgb = lamp_rgb(lamp);
        let (a, b) = lane_span(local);
        // 停止線
        let (p0, p1) = match local {
            Arm::Frontage | Arm::OffRamp => ((a, N_STOP), (b, N_STOP)),
            Arm::Eb => ((EB_STOP, a), (EB_STOP, b)),
            Arm::Wb => ((WB_STOP, a), (WB_STOP, b)),
        };
        let (w0, w1) = (f.pt(p0), f.pt(p1));
        ctx.glow((w0.0 + w1.0) / 2.0, (w0.1 + w1.1) / 2.0, 26.0, rgb, 0.16);
        ctx.stroke_c(&rgba(rgb, 0.95), 3.2);
        ctx.begin_path();
        ctx.move_to(w0.0, w0.1);
        ctx.line_to(w1.0, w1.1);
        ctx.stroke();
        // 行人觸動：W 的右轉車道暫停
        if j == Junction::W && inter.ped_hold_s > 0 && matches!(own, Arm::Frontage | Arm::OffRamp) {
            let lat = lane_lat(local, 2);
            ctx.stroke_c(&rgba(RED, 1.0), 4.0);
            ctx.begin_path();
            ctx.move_to(lat - LW / 2.0 + 1.0, N_STOP);
            ctx.line_to(lat + LW / 2.0 - 1.0, N_STOP);
            ctx.stroke();
        }
        // 燈頭與倒數
        let anchor = match local {
            Arm::Frontage => (XW - 51.0 - 16.0, N_STOP - 14.0),
            Arm::OffRamp => (XW + 51.0 + 16.0, N_STOP - 14.0),
            Arm::Eb => (EB_STOP - 8.0, BOX_B + 24.0),
            Arm::Wb => (WB_STOP + 8.0, BOX_T - 24.0),
        };
        let (hx, hy) = f.pt(anchor);
        paint_head(
            ctx,
            hx,
            hy,
            lamp,
            rem_f,
            matches!(lamp, Lamp::Green | Lamp::Yellow | Lamp::Amb),
        );
    }
}

fn paint_head(ctx: &CanvasRenderingContext2d, x: f64, y: f64, lamp: Lamp, rem: f64, show: bool) {
    ctx.fill_rrect("#0a0e13", x - 15.0, y - 7.5, 30.0, 15.0, 4.0);
    ctx.stroke_c("rgba(148,163,184,0.45)", 1.0);
    ctx.rrect_path(x - 15.0, y - 7.5, 30.0, 15.0, 4.0);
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
        let cx = x - 9.0 + i as f64 * 9.0;
        ctx.fill_circle(&rgba(rgb, if on { 1.0 } else { 0.16 }), cx, y, 3.2);
        if on {
            ctx.glow(cx, y, 11.0, rgb, 0.55);
        }
    }
    if show {
        ctx.text_at(
            &format!("{}", rem.ceil() as i64),
            x,
            y + 14.0,
            11.0,
            "700",
            &rgba(lamp_rgb(lamp), 1.0),
            "center",
        );
    }
}

fn paint_car(ctx: &CanvasRenderingContext2d, c: &Car, scene: &Scene) {
    let l = if c.amb { CAR_L + 3.0 } else { CAR_L };
    let w = if c.amb { CAR_W + 1.5 } else { CAR_W };
    ctx.save();
    let _ = ctx.translate(c.x, c.y);
    let _ = ctx.rotate(c.heading);
    ctx.fill_rrect(
        if c.amb {
            "#f4f7fb"
        } else {
            CAR_COLORS[c.style % CAR_COLORS.len()]
        },
        -l / 2.0,
        -w / 2.0,
        l,
        w,
        2.4,
    );
    ctx.fill_rect_c(
        "rgba(8,12,18,0.55)",
        l * 0.06,
        -w / 2.0 + 1.2,
        l * 0.26,
        w - 2.4,
    );
    ctx.fill_rect_c(
        "rgba(8,12,18,0.35)",
        -l * 0.34,
        -w / 2.0 + 1.4,
        l * 0.2,
        w - 2.8,
    );
    let braking = matches!(c.mode, Mode::Queue) && !c.moving;
    let tail = if braking { "#ff3b3b" } else { "#7a1f26" };
    ctx.fill_rect_c(tail, -l / 2.0, -w / 2.0 + 0.6, 1.6, 2.0);
    ctx.fill_rect_c(tail, -l / 2.0, w / 2.0 - 2.6, 1.6, 2.0);
    ctx.fill_rect_c("#fff3b0", l / 2.0 - 1.4, -w / 2.0 + 0.6, 1.4, 2.0);
    ctx.fill_rect_c("#fff3b0", l / 2.0 - 1.4, w / 2.0 - 2.6, 1.4, 2.0);
    let sig = c.signaling();
    if sig != 0 && ((scene.time * 2.6) % 1.0 < 0.5 || scene.reduced_motion) {
        let sy = if sig > 0 {
            w / 2.0 - 1.2
        } else {
            -w / 2.0 + 1.2
        };
        ctx.fill_circle("#ffa51f", l / 2.0 - 1.0, sy, 1.9);
        ctx.fill_circle("#ffa51f", -l / 2.0 + 1.0, sy, 1.5);
    }
    if c.amb {
        ctx.fill_rect_c("#e11d48", -l * 0.1, -0.9, l * 0.35, 1.8);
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

/// 超出可見長度的排隊，在車道遠端標「+N」。
fn paint_overflow(ctx: &CanvasRenderingContext2d, scene: &Scene) {
    for j in Junction::ALL {
        for own in Arm::ALL {
            let f = Frame::of(j);
            let local = f.arm(own);
            let sum: u32 = scene
                .lanes
                .iter()
                .filter(|l| l.j == j && l.own_arm == own)
                .map(|l| l.overflow())
                .sum();
            if sum == 0 {
                continue;
            }
            let (a, b) = lane_span(local);
            let mid = (a + b) / 2.0;
            let far = world::arm_len(local) + 10.0;
            let p = match local {
                Arm::Frontage | Arm::OffRamp => (mid, N_STOP - far),
                Arm::Eb => (EB_STOP - far, mid),
                Arm::Wb => (WB_STOP + far - 18.0, mid),
            };
            let (x, y) = f.pt(p);
            let text = format!("+{sum}");
            let w = ctx.text_width(&text, 11.0, "700") + 10.0;
            ctx.fill_rrect("rgba(255,77,79,0.9)", x - w / 2.0, y - 7.5, w, 15.0, 7.0);
            ctx.text_at(&text, x, y, 11.0, "700", "#fff", "center");
        }
    }
}

/// 世界座標下的救護車位置（排隊中或在路上）。
fn ambulance_pos(scene: &Scene) -> Option<(f64, f64)> {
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
    ctx.glow(x, y, (26.0 + 10.0 * pulse) * k, rgb, 0.55);
    ctx.stroke_c(&rgba(rgb, 0.55 + 0.4 * pulse), 2.0 * k);
    ctx.circle_path(x, y, (15.0 + 6.0 * pulse) * k);
    ctx.stroke();
    let (w, h) = (52.0 * k, 17.0 * k);
    let (cx, cy) = (x, y - 24.0 * k);
    ctx.fill_rrect(
        "rgba(190,18,60,0.95)",
        cx - w / 2.0,
        cy - h / 2.0,
        w,
        h,
        8.0 * k,
    );
    ctx.text_at(
        "救護車",
        cx,
        cy + 0.5 * k,
        11.0 * k,
        "700",
        "#fff",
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
        ctx.stroke_c(&rgba(YELLOW, 0.22 + 0.2 * pulse), 13.0);
        ctx.begin_path();
        ctx.move_to(a.0, a.1);
        ctx.line_to(b.0, b.1);
        ctx.stroke();
        ctx.stroke_c(&rgba((255, 244, 200), 0.85), 1.6);
        dash(ctx, 5.0, 4.0);
        ctx.begin_path();
        ctx.move_to(a.0, a.1);
        ctx.line_to(b.0, b.1);
        ctx.stroke();
        ctx.restore();
    }
    let (a, b) = lines[0];
    let (mx, my) = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0 - 20.0 * k);
    let text = if ped_phase {
        "行人過街中・四向停止"
    } else {
        "行人過街中・右轉暫停"
    };
    let fs = 11.0 * k;
    let tw = ctx.text_width(text, fs, "700") + 16.0 * k;
    ctx.fill_rrect(
        "rgba(120,90,10,0.95)",
        mx - tw / 2.0,
        my - 9.0 * k,
        tw,
        18.0 * k,
        9.0 * k,
    );
    ctx.text_at(text, mx, my + 0.5 * k, fs, "700", "#fef08a", "center");
}

fn paint_peds(ctx: &CanvasRenderingContext2d, scene: &Scene, st: &LiveState) {
    const TONES: [&str; 4] = ["#fcd34d", "#f9a8d4", "#93c5fd", "#fdba74"];
    for p in &scene.peds {
        let x = p.from.0 + (p.to.0 - p.from.0) * p.t;
        let y = p.from.1 + (p.to.1 - p.from.1) * p.t;
        let bob = (p.phase).sin() * 0.5;
        ctx.fill_circle("rgba(255,255,255,0.9)", x + bob, y, 3.6);
        ctx.fill_circle(TONES[p.tone % 4], x + bob, y, 2.9);
        ctx.fill_circle("rgba(10,15,21,0.65)", x + bob, y, 1.1);
    }
    if st.pedestrian_pending {
        let pulse = 0.5 + 0.5 * (scene.time * 5.0).sin();
        let (bx, by) = (262.0, BOX_T - 22.0);
        ctx.glow(bx, by, 22.0, YELLOW, 0.35 + 0.3 * pulse);
        ctx.fill_circle("#facc15", bx, by, 3.0);
        for (k, tone) in TONES.iter().enumerate().take(3) {
            ctx.fill_circle(tone, 246.0 + k as f64 * 5.0, BOX_T - 12.0, 2.4);
        }
        ctx.text_at(
            "行人已按鈕",
            246.0,
            BOX_T - 36.0,
            10.0,
            "600",
            "rgba(250,204,21,0.95)",
            "center",
        );
    }
}

// ---------------------------------------------------------------- 疊加層（高架橋之上）

fn signal_text(inter: &IntersectionState, ped_hold: bool) -> String {
    let phase_label = |p: u8| {
        inter
            .phases
            .get(usize::from(p))
            .map_or("", |p| p.label.as_str())
            .to_owned()
    };
    let mut s = match inter.signal {
        SignalState::Green { phase, .. } => format!("綠燈・{}", phase_label(phase)),
        SignalState::Yellow { phase, .. } => format!("黃燈・{}", phase_label(phase)),
        SignalState::AllRed { .. } => "全紅清空".to_owned(),
        SignalState::Pedestrian { .. } => "行人時相（四向紅燈）".to_owned(),
        SignalState::Ambulance { phase, .. } => format!("救護車優先・{}", phase_label(phase)),
    };
    if ped_hold {
        s.push_str("・右轉暫停");
    }
    s
}

fn paint_overlay(ctx: &CanvasRenderingContext2d, scene: &Scene, now_ms: f64) {
    for d in &scene.deco {
        ctx.save();
        let _ = ctx.translate(d.x, d.y);
        let _ = ctx.rotate(if d.v > 0.0 { PI / 2.0 } else { -PI / 2.0 });
        ctx.fill_rrect(CAR_COLORS[d.style % 8], -8.0, -3.4, 16.0, 6.8, 2.0);
        ctx.restore();
    }
    let Some(st) = &scene.live else {
        return;
    };
    let elapsed = if scene.recv_ms > 0.0 {
        ((now_ms - scene.recv_ms) / 1000.0).clamp(0.0, 1.0)
    } else {
        0.0
    };
    for j in Junction::ALL {
        let inter = st.intersection(j);
        // 狀態牌：W 在西北空地，E 在東南空地
        let (w, h) = (232.0, 44.0);
        let (x, y) = match j {
            Junction::W => (16.0, 196.0),
            Junction::E => (2.0 * CX - 16.0 - w, 2.0 * CY - 196.0 - h),
        };
        ctx.fill_rrect("rgba(10,15,21,0.9)", x, y, w, h, 8.0);
        ctx.stroke_c("rgba(148,163,184,0.35)", 1.0);
        ctx.rrect_path(x, y, w, h, 8.0);
        ctx.stroke();
        let lamp = inter
            .arms
            .iter()
            .map(|a| arm_lamp(inter, a.arm))
            .find(|l| *l != Lamp::Red)
            .unwrap_or(Lamp::Red);
        let rgb = lamp_rgb(lamp);
        ctx.fill_circle(&rgba(rgb, 1.0), x + 12.0, y + 14.0, 4.0);
        ctx.text_at(
            j.label(),
            x + 22.0,
            y + 14.0,
            12.0,
            "700",
            "rgba(226,232,240,0.98)",
            "left",
        );
        let rem = (f64::from(inter.signal.remaining()) - elapsed).max(0.0);
        ctx.text_at(
            &format!("{} 秒", rem.ceil() as i64),
            x + w - 10.0,
            y + 14.0,
            12.0,
            "700",
            &rgba(rgb, 1.0),
            "right",
        );
        ctx.text_at(
            &signal_text(inter, inter.ped_hold_s > 0),
            x + 10.0,
            y + 29.0,
            10.5,
            "500",
            "rgba(148,163,184,0.95)",
            "left",
        );
        let total = f64::from(inter.total_s).max(1.0);
        let frac = (rem / total).clamp(0.0, 1.0);
        ctx.fill_rect_c(
            "rgba(148,163,184,0.18)",
            x + 8.0,
            y + h - 5.0,
            w - 16.0,
            2.5,
        );
        ctx.fill_rect_c(
            &rgba(rgb, 0.9),
            x + 8.0,
            y + h - 5.0,
            (w - 16.0) * frac,
            2.5,
        );
    }
}

fn paint_hud(ctx: &CanvasRenderingContext2d, scene: &Scene, fit: Fit, cam: Cam) {
    let Some(st) = &scene.live else {
        ctx.text_at(
            "等待第一筆資料…",
            fit.css_w / 2.0,
            fit.css_h / 2.0,
            14.0,
            "500",
            LABEL,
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
    let w = ctx.text_width(label, 12.0, "700") + 22.0;
    ctx.fill_rrect("rgba(10,15,21,0.88)", pad, pad, w, 22.0, 11.0);
    ctx.fill_circle(&rgba(rgb, 1.0), pad + 11.0, pad + 11.0, 3.5);
    ctx.text_at(
        label,
        pad + 20.0,
        pad + 11.5,
        12.0,
        "700",
        "rgba(226,232,240,0.98)",
        "left",
    );
    // 右上：交織衝突
    let text = format!("交織衝突 {} 次", st.weaving_conflicts);
    let tw = ctx.text_width(&text, 12.0, "700") + 18.0;
    let hot = scene.flashes.iter().any(|f| f.age < 0.6);
    ctx.fill_rrect(
        if hot {
            "rgba(120,20,30,0.92)"
        } else {
            "rgba(10,15,21,0.88)"
        },
        fit.css_w - pad - tw,
        pad,
        tw,
        22.0,
        11.0,
    );
    ctx.text_at(
        &text,
        fit.css_w - pad - tw / 2.0,
        pad + 11.5,
        12.0,
        "700",
        if hot {
            "#fecaca"
        } else {
            "rgba(226,232,240,0.98)"
        },
        "center",
    );
    // 左下：導引線圖例（改善後）
    if after && !small {
        let items = [
            (guide_rgb(Dest::West), "右轉中正一路"),
            (guide_rgb(Dest::OnRamp), "直行上國道"),
            (guide_rgb(Dest::Surface), "直行三多路"),
        ];
        let mut x = pad;
        let y = fit.css_h - pad - 11.0;
        ctx.fill_rrect(
            "rgba(10,15,21,0.88)",
            pad - 2.0,
            y - 11.0,
            330.0,
            22.0,
            11.0,
        );
        x += 8.0;
        ctx.text_at(
            "彩色導引線",
            x,
            y,
            11.0,
            "700",
            "rgba(203,213,225,0.9)",
            "left",
        );
        x += 68.0;
        for (c, t) in items {
            ctx.line_c(&rgba(c, 1.0), 3.0, x, y, x + 16.0, y);
            ctx.text_at(t, x + 21.0, y, 11.0, "500", "rgba(203,213,225,0.9)", "left");
            x += 24.0 + ctx.text_width(t, 11.0, "500") + 8.0;
        }
    }
    if !st.sensor.online {
        let t = "感知層離線：排隊數字為最後一筆";
        let w = ctx.text_width(t, 12.0, "600") + 20.0;
        ctx.fill_rrect(
            "rgba(120,70,10,0.92)",
            (fit.css_w - w) / 2.0,
            fit.css_h - pad - 24.0,
            w,
            22.0,
            11.0,
        );
        ctx.text_at(
            t,
            fit.css_w / 2.0,
            fit.css_h - pad - 13.0,
            12.0,
            "600",
            "#fde68a",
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
    let (px, py) = (cx + dx * k, cy + dy * k);
    let ang = dy.atan2(dx);
    let pulse = 0.5 + 0.5 * (scene.time * 6.0).sin();
    ctx.save();
    let _ = ctx.translate(px, py);
    let _ = ctx.rotate(ang);
    ctx.glow(0.0, 0.0, 26.0, AMB_RED, 0.5 + 0.3 * pulse);
    ctx.begin_path();
    ctx.move_to(12.0, 0.0);
    ctx.line_to(-8.0, -9.0);
    ctx.line_to(-8.0, 9.0);
    ctx.close_path();
    ctx.fill_c("#ef2d4f");
    ctx.fill();
    ctx.stroke_c("#fff", 1.5);
    ctx.stroke();
    ctx.restore();
    let (lx, ly) = (px - ang.cos() * 34.0, py - ang.sin() * 22.0);
    let (lx, ly) = (
        lx.clamp(30.0, fit.css_w - 30.0),
        ly.clamp(14.0, fit.css_h - 14.0),
    );
    ctx.fill_rrect("rgba(190,18,60,0.95)", lx - 24.0, ly - 9.0, 48.0, 18.0, 9.0);
    ctx.text_at("救護車", lx, ly + 0.5, 11.0, "700", "#fff", "center");
}
