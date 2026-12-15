//! Canvas 2D 的小工具：尺寸與 devicePixelRatio、常用路徑、發光、文字。

use leptos::prelude::window;
use wasm_bindgen::JsCast;
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement};

/// 系統字型堆疊，不載入任何外部字型。
pub const FONT: &str = "\"Segoe UI\", \"PingFang TC\", \"Microsoft JhengHei\", \"Noto Sans TC\", system-ui, sans-serif";

pub type Rgb = (u8, u8, u8);

pub const RED: Rgb = (255, 77, 79);
pub const YELLOW: Rgb = (255, 201, 61);
pub const GREEN: Rgb = (47, 214, 139);
pub const AMB_RED: Rgb = (255, 59, 78);
pub const AMB_BLUE: Rgb = (59, 130, 246);
pub const NS_COLOR: Rgb = (56, 189, 248);
pub const EW_COLOR: Rgb = (251, 146, 60);

pub fn rgba((r, g, b): Rgb, a: f64) -> String {
    format!("rgba({r},{g},{b},{a:.3})")
}

/// 畫布的 CSS 尺寸與實際像素尺寸。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fit {
    pub css_w: f64,
    pub css_h: f64,
    pub dpr: f64,
    pub px_w: u32,
    pub px_h: u32,
}

/// 讀容器目前的 CSS 尺寸，必要時調整畫布的實際像素（乘上 devicePixelRatio，手機才不會糊）。
/// 容器還沒排版好（寬高為 0）時回傳 `None`。
pub fn fit_canvas(canvas: &HtmlCanvasElement) -> Option<Fit> {
    let css_w = f64::from(canvas.client_width());
    let css_h = f64::from(canvas.client_height());
    if css_w < 2.0 || css_h < 2.0 {
        return None;
    }
    let dpr = window().device_pixel_ratio().clamp(1.0, 3.0);
    let px_w = (css_w * dpr).round() as u32;
    let px_h = (css_h * dpr).round() as u32;
    if canvas.width() != px_w {
        canvas.set_width(px_w);
    }
    if canvas.height() != px_h {
        canvas.set_height(px_h);
    }
    Some(Fit {
        css_w,
        css_h,
        dpr,
        px_w,
        px_h,
    })
}

pub fn context_2d(canvas: &HtmlCanvasElement) -> Option<CanvasRenderingContext2d> {
    canvas
        .get_context("2d")
        .ok()
        .flatten()?
        .dyn_into::<CanvasRenderingContext2d>()
        .ok()
}

/// 建一張離螢幕的畫布（背景快取用）。
pub fn make_canvas(w: u32, h: u32) -> Option<HtmlCanvasElement> {
    let c = leptos::prelude::document()
        .create_element("canvas")
        .ok()?
        .dyn_into::<HtmlCanvasElement>()
        .ok()?;
    c.set_width(w);
    c.set_height(h);
    Some(c)
}

/// 讓 `CanvasRenderingContext2d` 用起來順手一點。繪圖失敗（例如暫時拿不到 context）一律忽略，下一幀再畫。
pub trait Ctx2dExt {
    fn fill_c(&self, color: &str);
    fn stroke_c(&self, color: &str, width: f64);
    fn circle_path(&self, x: f64, y: f64, r: f64);
    fn rrect_path(&self, x: f64, y: f64, w: f64, h: f64, r: f64);
    fn fill_rect_c(&self, color: &str, x: f64, y: f64, w: f64, h: f64);
    fn fill_rrect(&self, color: &str, x: f64, y: f64, w: f64, h: f64, r: f64);
    fn fill_circle(&self, color: &str, x: f64, y: f64, r: f64);
    /// 圓形徑向光暈：中心 `a` 的不透明度，向外漸層到 0。
    fn glow(&self, x: f64, y: f64, r: f64, rgb: Rgb, a: f64);
    fn line_c(&self, color: &str, width: f64, x0: f64, y0: f64, x1: f64, y1: f64);
    #[allow(clippy::too_many_arguments)]
    fn text_at(&self, s: &str, x: f64, y: f64, px: f64, weight: &str, color: &str, align: &str);
    fn text_width(&self, s: &str, px: f64, weight: &str) -> f64;
    fn xform(&self, a: f64, b: f64, c: f64, d: f64, e: f64, f: f64);
}

impl Ctx2dExt for CanvasRenderingContext2d {
    fn fill_c(&self, color: &str) {
        self.set_fill_style_str(color);
    }

    fn stroke_c(&self, color: &str, width: f64) {
        self.set_stroke_style_str(color);
        self.set_line_width(width);
    }

    fn circle_path(&self, x: f64, y: f64, r: f64) {
        self.begin_path();
        let _ = self.arc(x, y, r.max(0.0), 0.0, std::f64::consts::TAU);
    }

    fn rrect_path(&self, x: f64, y: f64, w: f64, h: f64, r: f64) {
        self.begin_path();
        let _ = self.round_rect_with_f64(x, y, w, h, r);
    }

    fn fill_rect_c(&self, color: &str, x: f64, y: f64, w: f64, h: f64) {
        self.set_fill_style_str(color);
        self.fill_rect(x, y, w, h);
    }

    fn fill_rrect(&self, color: &str, x: f64, y: f64, w: f64, h: f64, r: f64) {
        self.set_fill_style_str(color);
        self.rrect_path(x, y, w, h, r);
        self.fill();
    }

    fn fill_circle(&self, color: &str, x: f64, y: f64, r: f64) {
        self.set_fill_style_str(color);
        self.circle_path(x, y, r);
        self.fill();
    }

    fn glow(&self, x: f64, y: f64, r: f64, rgb: Rgb, a: f64) {
        if a <= 0.004 || r <= 0.0 {
            return;
        }
        let Ok(g) = self.create_radial_gradient(x, y, 0.0, x, y, r) else {
            return;
        };
        let _ = g.add_color_stop(0.0, &rgba(rgb, a));
        let _ = g.add_color_stop(0.35, &rgba(rgb, a * 0.38));
        let _ = g.add_color_stop(1.0, &rgba(rgb, 0.0));
        self.set_fill_style_canvas_gradient(&g);
        self.circle_path(x, y, r);
        self.fill();
    }

    fn line_c(&self, color: &str, width: f64, x0: f64, y0: f64, x1: f64, y1: f64) {
        self.stroke_c(color, width);
        self.begin_path();
        self.move_to(x0, y0);
        self.line_to(x1, y1);
        self.stroke();
    }

    fn text_at(&self, s: &str, x: f64, y: f64, px: f64, weight: &str, color: &str, align: &str) {
        self.set_font(&format!("{weight} {px:.1}px {FONT}"));
        self.set_text_align(align);
        self.set_text_baseline("middle");
        self.set_fill_style_str(color);
        let _ = self.fill_text(s, x, y);
    }

    fn text_width(&self, s: &str, px: f64, weight: &str) -> f64 {
        self.set_font(&format!("{weight} {px:.1}px {FONT}"));
        self.measure_text(s)
            .map(|m| m.width())
            .unwrap_or(px * s.chars().count() as f64)
    }

    fn xform(&self, a: f64, b: f64, c: f64, d: f64, e: f64, f: f64) {
        let _ = self.set_transform(a, b, c, d, e, f);
    }
}
