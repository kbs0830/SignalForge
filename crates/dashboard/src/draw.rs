//! 路口場景的 Canvas 繪製。
//!
//! 道路、斑馬線、建築與綠地是靜態的，只在尺寸改變時畫一次到快取畫布，每幀用一次 `drawImage` 貼上；
//! 車輛、行人、號誌燈頭、倒數與遮罩才是每幀重畫的動態部分。

use std::f64::consts::{PI, TAU};

use signalforge_shared::{Direction, Lamp, Turn};
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement};

use crate::gfx::{
    AMB_BLUE, AMB_RED, Ctx2dExt, EW_COLOR, Fit, GREEN, NS_COLOR, RED, Rgb, YELLOW, context_2d,
    fit_canvas, make_canvas, rgba,
};
use crate::lanegeo::{lane_edge, lane_use};
use crate::scene::{
    AMB_LEN, AMB_W, CAR_LEN, CAR_STYLES, CAR_W, CENTER, CROSS_FAR, CROSS_MID, CROSS_NEAR, CarMode,
    HALF_MEDIAN, HALF_ROAD, Lcg, STOP_LINE, Scene, WORLD, approach_angle, approach_dir,
    approach_name, to_world, waiting_spots,
};

/// 每個車色：車身、車頂亮部。
const CAR_COLORS: [(&str, &str); CAR_STYLES] = [
    ("#8aa0b4", "#9db1c4"),
    ("#c9d2da", "#dde3e9"),
    ("#4a6d8c", "#5a7e9d"),
    ("#7c8794", "#8d98a5"),
    ("#a35b52", "#b56c63"),
    ("#e0b53a", "#ecc653"),
    ("#3f5a52", "#506d64"),
    ("#6b7f94", "#7c90a5"),
];

/// 方向燈的琥珀色。
const TURN_SIGNAL: Rgb = (255, 176, 32);

const PED_TONES: [&str; 4] = ["#e8eef5", "#ffd9a0", "#bcd7f2", "#f5b8a6"];

/// 號誌燈頭離路口中心的位置（進口座標）。
const HEAD_LAT: f64 = HALF_ROAD + 18.0;
const HEAD_S: f64 = STOP_LINE + 26.0;

pub struct SceneRenderer {
    ctx: Option<CanvasRenderingContext2d>,
    bg: Option<Background>,
}

struct Background {
    canvas: HtmlCanvasElement,
    px_w: u32,
    px_h: u32,
    /// 畫背景時的每來向車道數；改變就要重畫。
    lanes: usize,
}

impl Default for SceneRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl SceneRenderer {
    pub const fn new() -> Self {
        Self {
            ctx: None,
            bg: None,
        }
    }

    /// 畫一幀。畫布尺寸不對就先調整；容器還沒排版好就跳過這一幀。
    pub fn draw(&mut self, canvas: &HtmlCanvasElement, scene: &Scene) {
        let Some(fit) = fit_canvas(canvas) else {
            return;
        };
        if self.ctx.is_none() {
            self.ctx = context_2d(canvas);
        }
        let Some(ctx) = self.ctx.clone() else {
            return;
        };

        if self
            .bg
            .as_ref()
            .is_none_or(|b| b.px_w != fit.px_w || b.px_h != fit.px_h || b.lanes != scene.lanes_n)
        {
            self.bg = build_background(fit, scene.lanes_n);
        }

        // 世界座標 → 畫布像素：等比縮放並置中
        let s = (f64::from(fit.px_w) / WORLD).min(f64::from(fit.px_h) / WORLD);
        let ox = (f64::from(fit.px_w) - WORLD * s) / 2.0;
        let oy = (f64::from(fit.px_h) - WORLD * s) / 2.0;

        ctx.xform(1.0, 0.0, 0.0, 1.0, 0.0, 0.0);
        match &self.bg {
            Some(bg) => {
                let _ = ctx.draw_image_with_html_canvas_element(&bg.canvas, 0.0, 0.0);
            }
            None => {
                ctx.fill_rect_c(
                    "#0a0e13",
                    0.0,
                    0.0,
                    f64::from(fit.px_w),
                    f64::from(fit.px_h),
                );
            }
        }

        ctx.xform(s, 0.0, 0.0, s, ox, oy);
        let css_scale = s / fit.dpr;
        let painter = Painter {
            ctx: &ctx,
            scene,
            css_scale,
        };
        painter.cars();
        painter.ambulances();
        painter.pedestrians();
        painter.heads();
        painter.labels();
        painter.hud();
        if !scene.online {
            painter.offline_overlay();
        }
        ctx.xform(1.0, 0.0, 0.0, 1.0, 0.0, 0.0);
    }
}

fn build_background(fit: Fit, lanes: usize) -> Option<Background> {
    let canvas = make_canvas(fit.px_w, fit.px_h)?;
    let ctx = context_2d(&canvas)?;
    let s = (f64::from(fit.px_w) / WORLD).min(f64::from(fit.px_h) / WORLD);
    let ox = (f64::from(fit.px_w) - WORLD * s) / 2.0;
    let oy = (f64::from(fit.px_h) - WORLD * s) / 2.0;
    ctx.fill_rect_c(
        "#090d12",
        0.0,
        0.0,
        f64::from(fit.px_w),
        f64::from(fit.px_h),
    );
    ctx.xform(s, 0.0, 0.0, s, ox, oy);
    paint_background(&ctx, lanes);
    Some(Background {
        canvas,
        px_w: fit.px_w,
        px_h: fit.px_h,
        lanes,
    })
}

// ---------------------------------------------------------------- 靜態背景

fn paint_background(ctx: &CanvasRenderingContext2d, lanes: usize) {
    ctx.fill_rect_c("#0b1016", 0.0, 0.0, WORLD, WORLD);

    // 柏油路面（先畫路，街區再蓋上去，街區的圓角才會露出路面）
    ctx.fill_rect_c("#1f262e", 0.0, CENTER - HALF_ROAD, WORLD, HALF_ROAD * 2.0);
    ctx.fill_rect_c("#1f262e", CENTER - HALF_ROAD, 0.0, HALF_ROAD * 2.0, WORLD);
    // 路口中央的路面稍微亮一點
    ctx.fill_rect_c(
        "#232b34",
        CENTER - HALF_ROAD,
        CENTER - HALF_ROAD,
        HALF_ROAD * 2.0,
        HALF_ROAD * 2.0,
    );

    for (q, (sx, sy)) in [(1.0, 1.0), (-1.0, 1.0), (-1.0, -1.0), (1.0, -1.0)]
        .into_iter()
        .enumerate()
    {
        paint_block(ctx, q, sx, sy);
    }

    // 四個進口的標線（用進口座標畫一次，旋轉四次）
    for ap in 0..4 {
        ctx.save();
        let _ = ctx.translate(CENTER, CENTER);
        let _ = ctx.rotate(approach_angle(ap));
        paint_arm(ctx, lanes);
        ctx.restore();
    }

    // 暈影：邊緣壓暗，視線集中在路口
    if let Ok(g) = ctx.create_radial_gradient(CENTER, CENTER, 330.0, CENTER, CENTER, 740.0) {
        let _ = g.add_color_stop(0.0, "rgba(0,0,0,0)");
        let _ = g.add_color_stop(1.0, "rgba(0,0,0,0.62)");
        ctx.set_fill_style_canvas_gradient(&g);
        ctx.fill_rect(0.0, 0.0, WORLD, WORLD);
    }
}

/// 一個進口方向（進口座標，往 +s 延伸）的標線與斑馬線。`n` 是每來向車道數。
fn paint_arm(ctx: &CanvasRenderingContext2d, n: usize) {
    let far = 520.0;
    // 中央分隔帶（救護車插隊用）與雙黃線
    ctx.fill_rect_c(
        "#171d23",
        -HALF_MEDIAN,
        HALF_ROAD,
        HALF_MEDIAN * 2.0,
        far - HALF_ROAD,
    );
    let yellow = "rgba(234,179,8,0.82)";
    ctx.fill_rect_c(yellow, -HALF_MEDIAN - 1.6, CROSS_FAR, 2.2, far - CROSS_FAR);
    ctx.fill_rect_c(yellow, HALF_MEDIAN - 0.6, CROSS_FAR, 2.2, far - CROSS_FAR);

    let used = lane_edge(n, n);
    // 沒用到的外側路面（車道少時）當路肩，顏色略深
    if used < HALF_ROAD - 0.5 {
        for sign in [-1.0, 1.0] {
            let x0 = if sign > 0.0 { used } else { -HALF_ROAD };
            ctx.fill_rect_c("#1a2027", x0, CROSS_FAR, HALF_ROAD - used, far - CROSS_FAR);
        }
    }
    // 同向車道分隔虛線（進口與出口各一組）
    let white = "rgba(226,232,240,0.5)";
    for i in 1..n {
        let edge = lane_edge(n, i);
        let mut y = CROSS_FAR + 24.0;
        while y < far {
            for x in [-edge, edge] {
                ctx.fill_rect_c(white, x - 1.0, y, 2.0, 22.0);
            }
            y += 42.0;
        }
    }
    // 車道最外緣（有路肩時）與路緣實線
    let edge = "rgba(226,232,240,0.34)";
    if used < HALF_ROAD - 0.5 {
        for x in [-used, used] {
            ctx.fill_rect_c(white, x - 1.0, CROSS_FAR, 2.0, far - CROSS_FAR);
        }
    }
    for x in [-HALF_ROAD + 2.0, HALF_ROAD - 4.2] {
        ctx.fill_rect_c(edge, x, CROSS_FAR, 2.2, far - CROSS_FAR);
    }
    // 停止線（只在進口側）
    ctx.fill_rect_c(
        "rgba(241,245,249,0.92)",
        HALF_MEDIAN + 2.0,
        STOP_LINE,
        used - HALF_MEDIAN - 3.0,
        5.0,
    );
    // 斑馬線：條紋沿著車流方向，行人橫向通過
    let mut x = -HALF_ROAD + 3.0;
    while x + 8.0 <= HALF_ROAD - 2.0 {
        ctx.fill_rect_c(
            "rgba(241,245,249,0.8)",
            x,
            CROSS_NEAR,
            8.0,
            CROSS_FAR - CROSS_NEAR,
        );
        x += 14.0;
    }
    // 車道指向箭頭（左、直、右依車道用途）
    for lane in 0..n {
        let lat = crate::lanegeo::lane_lat(n, lane);
        for s in [214.0, 392.0] {
            paint_lane_arrow(ctx, lat, s, lane_use(n, lane));
        }
    }
}

/// 一個箭頭頭：尖端在 `(x, y)`，朝 `(dx, dy)`（單位向量）。
fn arrow_head(
    ctx: &CanvasRenderingContext2d,
    (x, y): (f64, f64),
    (dx, dy): (f64, f64),
    len: f64,
    half_w: f64,
) {
    let (bx, by) = (x - dx * len, y - dy * len);
    let (px, py) = (-dy, dx);
    ctx.begin_path();
    ctx.move_to(x, y);
    ctx.line_to(bx + px * half_w, by + py * half_w);
    ctx.line_to(bx - px * half_w, by - py * half_w);
    ctx.close_path();
    ctx.fill();
}

/// 車道上的指向箭頭。畫在進口座標：車頭朝 `-s`（畫面上方），`(左, 直, 右)` 決定要畫哪幾個方向。
fn paint_lane_arrow(
    ctx: &CanvasRenderingContext2d,
    lat: f64,
    s: f64,
    (left, straight, right): (bool, bool, bool),
) {
    let col = "rgba(226,232,240,0.46)";
    ctx.fill_c(col);
    ctx.stroke_c(col, 3.4);
    ctx.set_line_cap("butt");
    // 主幹：只有轉彎時縮短，讓分支從幹的上端岔出去
    let top = if straight { s - 6.0 } else { s + 2.0 };
    ctx.begin_path();
    ctx.move_to(lat, s + 22.0);
    ctx.line_to(lat, top);
    ctx.stroke();
    if straight {
        arrow_head(ctx, (lat, s - 24.0), (0.0, -1.0), 15.0, 7.5);
    }
    for (on, sign) in [(left, -1.0), (right, 1.0)] {
        if !on {
            continue;
        }
        let (bx, by) = (lat + sign * 11.0, s - 9.0);
        ctx.begin_path();
        ctx.move_to(lat, top + 3.0);
        ctx.line_to(bx, by);
        ctx.stroke();
        let len = 11.0_f64.hypot(12.0);
        let dir = (sign * 11.0 / len, -12.0 / len);
        arrow_head(ctx, (bx + dir.0 * 7.0, by + dir.1 * 7.0), dir, 11.0, 6.0);
    }
}

/// 一個街區象限。`(sx, sy)` 是這個象限相對路口中心的方向。
fn paint_block(ctx: &CanvasRenderingContext2d, q: usize, sx: f64, sy: f64) {
    let (x0, x1) = (CENTER + sx * HALF_ROAD, CENTER + sx * (HALF_ROAD + 470.0));
    let (y0, y1) = (CENTER + sy * HALF_ROAD, CENTER + sy * (HALF_ROAD + 470.0));
    let (rx, ry) = (x0.min(x1), y0.min(y1));
    // 人行道底色＋路緣
    ctx.rrect_path(rx, ry, (x1 - x0).abs(), (y1 - y0).abs(), 20.0);
    ctx.fill_c("#171e26");
    ctx.fill();
    ctx.stroke_c("rgba(148,163,184,0.18)", 1.6);
    ctx.stroke();

    // 內側的街區內容：離路緣 38 單位開始
    let bx = |u: f64| CENTER + sx * (HALF_ROAD + u);
    let by = |v: f64| CENTER + sy * (HALF_ROAD + v);
    let mut rng = Lcg::new(0x9e37_79b9 ^ (q as u64 * 7919));
    let park = q == 1 || q == 3;

    if park {
        paint_park(ctx, &mut rng, &bx, &by, q == 1);
    } else {
        paint_buildings(ctx, &mut rng, &bx, &by);
    }

    // 路燈：沿著人行道，暖色光暈打在路面與人行道上
    for t in [130.0, 270.0, 410.0] {
        for (x, y) in [(bx(13.0), by(t)), (bx(t), by(13.0))] {
            ctx.glow(x, y, 64.0, (255, 214, 150), 0.13);
            ctx.fill_circle("#ffe3ae", x, y, 2.6);
        }
    }
}

type Mapper<'a> = &'a dyn Fn(f64) -> f64;

fn rect_uv(
    ctx: &CanvasRenderingContext2d,
    bx: Mapper,
    by: Mapper,
    (u0, v0, u1, v1): (f64, f64, f64, f64),
) -> (f64, f64, f64, f64) {
    let _ = ctx;
    let (xa, xb) = (bx(u0), bx(u1));
    let (ya, yb) = (by(v0), by(v1));
    (xa.min(xb), ya.min(yb), (xa - xb).abs(), (ya - yb).abs())
}

fn paint_buildings(ctx: &CanvasRenderingContext2d, rng: &mut Lcg, bx: Mapper, by: Mapper) {
    const ROOFS: [&str; 4] = ["#28323d", "#2d3844", "#242d38", "#303b48"];
    let mut v = 44.0;
    while v < 440.0 {
        let row_h = 90.0 + rng.next_f64() * 70.0;
        let mut u = 44.0;
        while u < 440.0 {
            let col_w = 90.0 + rng.next_f64() * 80.0;
            // 偶爾留一塊小廣場
            if rng.next_f64() > 0.14 {
                let inset = 0.0 + rng.next_f64() * 8.0;
                let (x, y, w, h) = rect_uv(
                    ctx,
                    bx,
                    by,
                    (u + inset, v + inset, u + col_w - 12.0, v + row_h - 12.0),
                );
                // 影子（光從路口方向來，往外側拉長）
                ctx.fill_rrect("rgba(0,0,0,0.38)", x + 5.0, y + 7.0, w, h, 4.0);
                let roof = ROOFS[rng.below(ROOFS.len())];
                ctx.fill_rrect(roof, x, y, w, h, 4.0);
                ctx.stroke_c("rgba(255,255,255,0.07)", 1.2);
                ctx.rrect_path(x + 0.6, y + 0.6, w - 1.2, h - 1.2, 4.0);
                ctx.stroke();
                // 屋頂內縮框與設備
                ctx.stroke_c("rgba(255,255,255,0.045)", 1.0);
                ctx.rrect_path(x + 7.0, y + 7.0, w - 14.0, h - 14.0, 2.0);
                ctx.stroke();
                for _ in 0..(1 + rng.below(3)) {
                    let (ew, eh) = (10.0 + rng.next_f64() * 16.0, 8.0 + rng.next_f64() * 12.0);
                    let ex = x + 10.0 + rng.next_f64() * (w - 20.0 - ew).max(1.0);
                    let ey = y + 10.0 + rng.next_f64() * (h - 20.0 - eh).max(1.0);
                    ctx.fill_rrect("rgba(255,255,255,0.07)", ex, ey, ew, eh, 2.0);
                    ctx.fill_rect_c("rgba(0,0,0,0.25)", ex, ey + eh - 2.0, ew, 2.0);
                }
                // 屋頂航空警示燈
                if rng.next_f64() > 0.55 {
                    let (lx, ly) = (x + w - 9.0, y + 9.0);
                    ctx.glow(lx, ly, 16.0, RED, 0.5);
                    ctx.fill_circle("#ff6b6e", lx, ly, 2.2);
                }
            }
            u += col_w;
        }
        v += row_h;
    }
}

fn paint_park(
    ctx: &CanvasRenderingContext2d,
    rng: &mut Lcg,
    bx: Mapper,
    by: Mapper,
    with_pond: bool,
) {
    let (x, y, w, h) = rect_uv(ctx, bx, by, (40.0, 40.0, 450.0, 450.0));
    ctx.fill_rrect("#10231b", x, y, w, h, 10.0);
    // 草地紋理：淡淡的條帶
    for i in 0..9 {
        let t = 40.0 + f64::from(i) * 46.0;
        let (sx_, sy_, sw, sh) = rect_uv(ctx, bx, by, (40.0, t, 450.0, t + 23.0));
        ctx.fill_rect_c("rgba(255,255,255,0.016)", sx_, sy_, sw, sh);
    }
    // 步道
    ctx.stroke_c("#243229", 9.0);
    ctx.begin_path();
    ctx.move_to(bx(40.0), by(120.0));
    ctx.bezier_curve_to(
        bx(160.0),
        by(60.0),
        bx(200.0),
        by(260.0),
        bx(450.0),
        by(220.0),
    );
    ctx.stroke();
    ctx.stroke_c("#243229", 9.0);
    ctx.begin_path();
    ctx.move_to(bx(180.0), by(40.0));
    ctx.bezier_curve_to(
        bx(240.0),
        by(200.0),
        bx(120.0),
        by(320.0),
        bx(200.0),
        by(450.0),
    );
    ctx.stroke();

    // 池塘
    let pond = (bx(300.0), by(330.0));
    if with_pond {
        ctx.save();
        ctx.begin_path();
        let _ = ctx.ellipse(pond.0, pond.1, 70.0, 46.0, 0.4, 0.0, TAU);
        ctx.set_fill_style_str("#0f2f40");
        ctx.fill();
        ctx.stroke_c("rgba(148,200,230,0.25)", 1.5);
        ctx.stroke();
        ctx.begin_path();
        let _ = ctx.ellipse(pond.0 - 14.0, pond.1 - 8.0, 26.0, 10.0, 0.4, 0.0, TAU);
        ctx.set_fill_style_str("rgba(180,220,255,0.07)");
        ctx.fill();
        ctx.restore();
    }

    // 樹：先畫所有影子再畫樹冠
    let mut trees = Vec::new();
    for _ in 0..30 {
        let (u, v) = (58.0 + rng.next_f64() * 380.0, 58.0 + rng.next_f64() * 380.0);
        let r = 11.0 + rng.next_f64() * 9.0;
        let (px, py) = (bx(u), by(v));
        if with_pond && (px - pond.0).hypot(py - pond.1) < 84.0 {
            continue;
        }
        trees.push((px, py, r, rng.next_f64()));
    }
    for &(px, py, r, _) in &trees {
        ctx.fill_circle("rgba(0,0,0,0.3)", px + 4.0, py + 6.0, r);
    }
    for &(px, py, r, tone) in &trees {
        ctx.fill_circle(if tone > 0.5 { "#1b4332" } else { "#17382b" }, px, py, r);
        ctx.fill_circle(
            "rgba(120,200,150,0.14)",
            px - r * 0.25,
            py - r * 0.3,
            r * 0.55,
        );
    }
}

// ---------------------------------------------------------------- 動態部分

struct Painter<'a> {
    ctx: &'a CanvasRenderingContext2d,
    scene: &'a Scene,
    /// 世界單位 → CSS 像素。
    css_scale: f64,
}

impl Painter<'_> {
    /// 文字大小：至少 `min_css` 個 CSS 像素，手機上才看得清楚。
    fn fs(&self, base: f64, min_css: f64) -> f64 {
        base.max(min_css / self.css_scale)
    }

    fn cars(&self) {
        let ctx = self.ctx;
        let scene = self.scene;
        for ap in 0..4 {
            ctx.save();
            let _ = ctx.translate(CENTER, CENTER);
            let _ = ctx.rotate(approach_angle(ap));
            for c in scene.cars.iter().filter(|c| c.ap == ap) {
                // 畫面外的車不畫
                if c.pos.abs() > 560.0 || c.lat.abs() > 560.0 {
                    continue;
                }
                let (body, light) = CAR_COLORS[c.style % CAR_STYLES];
                let stopped = c.mode == CarMode::Queued && c.v < 6.0;
                let (hw, hl) = (CAR_W / 2.0, CAR_LEN / 2.0);
                ctx.save();
                let _ = ctx.translate(c.lat, c.pos);
                let _ = ctx.rotate(c.heading);
                let (x, y) = (0.0, 0.0);
                ctx.fill_rrect(
                    "rgba(0,0,0,0.38)",
                    x - hw + 1.5,
                    y - hl + 3.0,
                    CAR_W,
                    CAR_LEN,
                    5.0,
                );
                ctx.fill_rrect(body, x - hw, y - hl, CAR_W, CAR_LEN, 5.0);
                // 車頂與玻璃（車頭朝 -y）
                ctx.fill_rrect(light, x - hw + 3.0, y - hl + 14.0, CAR_W - 6.0, 10.0, 3.0);
                ctx.fill_rrect(
                    "rgba(8,12,18,0.72)",
                    x - hw + 3.0,
                    y - hl + 6.0,
                    CAR_W - 6.0,
                    8.0,
                    2.5,
                );
                ctx.fill_rrect(
                    "rgba(8,12,18,0.66)",
                    x - hw + 3.5,
                    y + hl - 10.0,
                    CAR_W - 7.0,
                    5.5,
                    2.0,
                );
                // 頭燈
                for dx in [-hw + 2.0, hw - 6.0] {
                    ctx.fill_rrect(
                        "rgba(255,244,214,0.95)",
                        x + dx,
                        y - hl + 0.8,
                        4.0,
                        2.6,
                        1.0,
                    );
                }
                // 煞車燈：停下來時亮，行進中暗
                let tail = if stopped { 0.98 } else { 0.5 };
                for dx in [-hw + 1.6, hw - 5.6] {
                    ctx.fill_rrect(&rgba(RED, tail), x + dx, y + hl - 3.4, 4.0, 2.6, 1.0);
                }
                if stopped {
                    ctx.glow(x, y + hl + 3.0, 12.0, RED, 0.22);
                }
                // 方向燈：要轉彎的車前後角閃爍（車頭朝 -y，左轉在 -x 側）
                if let Some(turn) = c.signaling() {
                    let on = scene.reduced_motion
                        || (scene.time * 2.6 + c.id as f64 * 0.37).fract() < 0.55;
                    let side = if turn == Turn::Left { -1.0 } else { 1.0 };
                    let sx = side * (hw - 1.4);
                    for sy in [-hl + 2.6, hl - 2.8] {
                        if on {
                            ctx.glow(x + sx, y + sy, 15.0, TURN_SIGNAL, 0.55);
                            ctx.fill_circle("rgba(255,184,40,1)", x + sx, y + sy, 2.6);
                        } else {
                            ctx.fill_circle("rgba(120,76,12,0.65)", x + sx, y + sy, 2.2);
                        }
                    }
                }
                ctx.restore();
            }
            ctx.restore();
        }
    }

    fn ambulances(&self) {
        let ctx = self.ctx;
        let (fr, fb) = self.scene.amb_flash();
        for a in &self.scene.ambulances {
            ctx.save();
            let _ = ctx.translate(CENTER, CENTER);
            let _ = ctx.rotate(approach_angle(a.ap));
            let (x, y) = (0.0, a.pos);
            let (hw, hl) = (AMB_W / 2.0, AMB_LEN / 2.0);

            // 閃燈打在路面上的光
            ctx.glow(-8.0, y - 10.0, 120.0, AMB_RED, 0.2 * fr);
            ctx.glow(8.0, y - 10.0, 120.0, AMB_BLUE, 0.2 * fb);

            ctx.fill_rrect(
                "rgba(0,0,0,0.4)",
                x - hw + 1.5,
                y - hl + 3.0,
                AMB_W,
                AMB_LEN,
                5.0,
            );
            ctx.fill_rrect("#e9eef3", x - hw, y - hl, AMB_W, AMB_LEN, 5.0);
            ctx.fill_rect_c("#e5393f", x - hw, y + 2.0, AMB_W, 5.0);
            ctx.fill_rrect(
                "rgba(8,12,18,0.75)",
                x - hw + 3.0,
                y - hl + 5.0,
                AMB_W - 6.0,
                8.0,
                2.5,
            );
            // 車頂十字
            ctx.fill_rect_c("#e5393f", x - 1.6, y + 9.0, 3.2, 10.0);
            ctx.fill_rect_c("#e5393f", x - 5.0, y + 12.4, 10.0, 3.2);
            // 警示燈條
            ctx.fill_rrect(
                &rgba(AMB_RED, 0.28 + 0.72 * fr),
                x - 10.0,
                y - 5.0,
                9.6,
                4.4,
                1.5,
            );
            ctx.fill_rrect(
                &rgba(AMB_BLUE, 0.28 + 0.72 * fb),
                x + 0.4,
                y - 5.0,
                9.6,
                4.4,
                1.5,
            );
            for dx in [-hw + 2.0, hw - 6.0] {
                ctx.fill_rrect(
                    "rgba(255,244,214,0.95)",
                    x + dx,
                    y - hl + 0.8,
                    4.0,
                    2.6,
                    1.0,
                );
            }
            ctx.glow(-6.0, y - 3.0, 44.0, AMB_RED, 0.62 * fr);
            ctx.glow(6.0, y - 3.0, 44.0, AMB_BLUE, 0.62 * fb);
            ctx.restore();
        }
    }

    fn pedestrians(&self) {
        let ctx = self.ctx;
        let scene = self.scene;

        // 按鈕已按、還沒開始過街：兩端有人等
        if scene.pedestrian_pending && !scene.ped_phase {
            let pulse = if scene.reduced_motion {
                0.5
            } else {
                0.5 + 0.5 * (scene.time * 3.2).sin()
            };
            for (i, &(cw, lat, off)) in waiting_spots().iter().enumerate() {
                let (x, y) = to_world(cw, lat, CROSS_MID + off);
                ctx.glow(x, y, 22.0, YELLOW, 0.12 + 0.2 * pulse);
                let face = approach_angle(cw) + if lat > 0.0 { PI } else { 0.0 };
                let sway = if scene.reduced_motion {
                    0.0
                } else {
                    (scene.time * 2.0 + i as f64).sin() * 0.6
                };
                self.draw_ped(x, y, face, 0.0, PED_TONES[i % 4], 1.0, sway);
            }
        }

        for p in &scene.peds {
            let (x, y) = to_world(p.cw, p.lat, CROSS_MID + p.off);
            let face = approach_angle(p.cw) + if p.dir < 0.0 { PI } else { 0.0 };
            self.draw_ped(x, y, face, p.phase, PED_TONES[p.tone % 4], p.alpha(), 0.0);
        }
    }

    /// 俯視的行人：肩膀、頭、前後擺動的腳。`face` 是面向的角度。
    #[allow(clippy::too_many_arguments)]
    fn draw_ped(&self, x: f64, y: f64, face: f64, phase: f64, tone: &str, alpha: f64, sway: f64) {
        if alpha <= 0.01 {
            return;
        }
        let ctx = self.ctx;
        ctx.save();
        let _ = ctx.translate(x, y);
        let _ = ctx.rotate(face);
        ctx.set_global_alpha(alpha);
        let step = (phase * 9.0).sin();
        // 腳
        ctx.fill_circle("rgba(20,26,34,0.9)", step * 3.4, -2.4, 1.9);
        ctx.fill_circle("rgba(20,26,34,0.9)", -step * 3.4, 2.4, 1.9);
        // 影子與肩膀
        ctx.fill_c("rgba(0,0,0,0.35)");
        ctx.begin_path();
        let _ = ctx.ellipse(1.2, 1.8, 3.4, 7.0, 0.0, 0.0, TAU);
        ctx.fill();
        ctx.set_fill_style_str(tone);
        ctx.begin_path();
        let _ = ctx.ellipse(0.0, sway, 3.2, 6.8 + step.abs() * 0.5, 0.0, 0.0, TAU);
        ctx.fill();
        // 頭
        ctx.fill_circle("#26303b", 0.6, sway, 3.5);
        ctx.fill_circle("rgba(255,255,255,0.18)", 0.2, sway - 0.8, 1.4);
        ctx.set_global_alpha(1.0);
        ctx.restore();
    }

    fn heads(&self) {
        let ctx = self.ctx;
        let scene = self.scene;
        for ap in 0..4 {
            let (x, y) = to_world(ap, HEAD_LAT, HEAD_S);
            let (hw, hh) = (11.0, 31.0);
            // 燈桿底座與燈箱
            ctx.fill_circle("rgba(0,0,0,0.4)", x + 2.0, y + 3.0, 15.0);
            ctx.fill_rrect("#0a0e13", x - hw, y - hh, hw * 2.0, hh * 2.0, 6.0);
            ctx.stroke_c("#37434f", 1.6);
            ctx.rrect_path(x - hw, y - hh, hw * 2.0, hh * 2.0, 6.0);
            ctx.stroke();

            let colors: [Rgb; 3] = [RED, YELLOW, GREEN];
            for (i, rgb) in colors.into_iter().enumerate() {
                let ly = y + (i as f64 - 1.0) * 19.0;
                let lit = scene.lamps[ap][i].clamp(0.0, 1.0);
                // 熄滅的燈仍留一點底色，才看得出燈箱結構
                ctx.fill_circle(&rgba(rgb, 0.1 + 0.9 * lit), x, ly, 6.6);
                if lit > 0.02 {
                    ctx.glow(x, ly, 40.0, rgb, 0.62 * lit);
                    ctx.fill_circle(
                        &format!("rgba(255,255,255,{:.3})", 0.5 * lit),
                        x - 1.6,
                        ly - 1.8,
                        2.0,
                    );
                }
            }

            // 倒數秒數（綠燈、黃燈才有）
            if let Some((sec, lamp)) = scene.head_countdown(ap) {
                let (tx, ty) = to_world(ap, HEAD_LAT, HEAD_S + 54.0);
                let px = self.fs(26.0, 13.0);
                let color = match lamp {
                    Lamp::Green => GREEN,
                    _ => YELLOW,
                };
                ctx.fill_rrect(
                    "rgba(5,8,12,0.66)",
                    tx - px * 0.95,
                    ty - px * 0.68,
                    px * 1.9,
                    px * 1.36,
                    px * 0.3,
                );
                ctx.text_at(
                    &sec.to_string(),
                    tx,
                    ty + px * 0.04,
                    px,
                    "700",
                    &rgba(color, 1.0),
                    "center",
                );
            }
        }
    }

    /// 進口方向標籤（含排隊台數）與超出畫面的「+N」。
    fn labels(&self) {
        /// 把寬 w、高 h 的標籤中心夾在畫面內並留邊距，手機上字級放大時才不會被畫布邊緣切掉。
        fn keep_inside(x: f64, y: f64, w: f64, h: f64) -> (f64, f64) {
            const MARGIN: f64 = 6.0;
            let world = crate::scene::WORLD;
            (
                x.clamp(w / 2.0 + MARGIN, world - w / 2.0 - MARGIN),
                y.clamp(h / 2.0 + MARGIN, world - h / 2.0 - MARGIN),
            )
        }

        let ctx = self.ctx;
        let scene = self.scene;
        let px = self.fs(17.0, 11.0);
        for ap in 0..4 {
            let dir = approach_dir(ap);
            let rgb = if dir == Direction::NorthSouth {
                NS_COLOR
            } else {
                EW_COLOR
            };
            let n = scene.total_in(ap);
            let (x, y) = to_world(ap, -46.0, 474.0);
            let text = format!("{} {}", approach_name(ap), n);
            let w = ctx.text_width(&text, px, "600") + px * 1.0;
            let (x, y) = keep_inside(x, y, w, px * 1.7);
            ctx.fill_rrect(
                "rgba(5,8,12,0.7)",
                x - w / 2.0,
                y - px * 0.85,
                w,
                px * 1.7,
                px * 0.5,
            );
            ctx.stroke_c(&rgba(rgb, 0.6), 1.2);
            ctx.rrect_path(x - w / 2.0, y - px * 0.85, w, px * 1.7, px * 0.5);
            ctx.stroke();
            ctx.text_at(
                &text,
                x,
                y + px * 0.04,
                px,
                "600",
                &rgba(rgb, 1.0),
                "center",
            );

            let over = scene.overflow(ap);
            if over > 0 {
                let (x, y) = to_world(ap, 46.0, 474.0);
                let text = format!("+{over}");
                let w = ctx.text_width(&text, px, "700") + px * 1.0;
                let (x, y) = keep_inside(x, y, w, px * 1.7);
                ctx.fill_rrect(
                    "rgba(255,201,61,0.92)",
                    x - w / 2.0,
                    y - px * 0.85,
                    w,
                    px * 1.7,
                    px * 0.5,
                );
                ctx.text_at(&text, x, y + px * 0.04, px, "700", "#1a1400", "center");
            }
        }
    }

    /// 左上角提示：行人等待。
    fn hud(&self) {
        let scene = self.scene;
        if scene.pedestrian_pending && !scene.ped_phase {
            let px = self.fs(17.0, 11.0);
            let text = "行人等待過街";
            let w = self.ctx.text_width(text, px, "600") + px * 1.6;
            let (x, y) = (18.0, 18.0 + px * 0.85);
            self.ctx
                .fill_rrect("rgba(5,8,12,0.72)", x, y - px * 0.85, w, px * 1.7, px * 0.5);
            self.ctx
                .fill_circle(&rgba(YELLOW, 1.0), x + px * 0.8, y, px * 0.28);
            self.ctx.text_at(
                text,
                x + px * 1.3,
                y + px * 0.04,
                px,
                "600",
                "#ffd770",
                "left",
            );
        }
    }

    fn offline_overlay(&self) {
        let ctx = self.ctx;
        ctx.fill_rect_c("rgba(5,8,12,0.58)", 0.0, 0.0, WORLD, WORLD);
        let title = self.fs(56.0, 22.0);
        let sub = self.fs(22.0, 12.0);
        let (w, h) = ((sub * 19.0).max(title * 5.0), title * 1.9 + sub * 1.5);
        let (cx, cy) = (CENTER, CENTER);
        ctx.fill_rrect(
            "rgba(12,16,22,0.92)",
            cx - w / 2.0,
            cy - h / 2.0,
            w,
            h,
            14.0,
        );
        ctx.stroke_c("rgba(255,77,79,0.85)", 2.0);
        ctx.rrect_path(cx - w / 2.0, cy - h / 2.0, w, h, 14.0);
        ctx.stroke();
        ctx.text_at(
            "感知離線",
            cx,
            cy - h * 0.2,
            title,
            "700",
            "#ff6b6e",
            "center",
        );
        let age = self
            .scene
            .last_report_age_ms
            .map(|ms| format!("已 {} 秒沒收到上報", ms / 1000))
            .unwrap_or_else(|| "尚未收到任何上報".to_string());
        ctx.text_at(
            "排隊數字為最後一筆，不是即時資料",
            cx,
            cy + h * 0.14,
            sub,
            "500",
            "#cbd5e1",
            "center",
        );
        ctx.text_at(
            &age,
            cx,
            cy + h * 0.14 + sub * 1.4,
            sub * 0.9,
            "400",
            "#94a3b8",
            "center",
        );
    }
}
