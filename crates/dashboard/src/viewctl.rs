//! 場景鏡頭的使用者縮放與平移：純計算（不碰瀏覽器 API），方便在主機上測試。
//!
//! 最終的畫面變換＝先用預設鏡頭（全景／西側／東側）把世界座標放進畫布，
//! 再以畫布中心為原點縮放 `zoom`，最後平移 `pan`（CSS 像素）。

/// 使用者的縮放與平移。`zoom == 1`、`pan == 0` 就是預設視角。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UserView {
    pub zoom: f64,
    pub pan_x: f64,
    pub pan_y: f64,
}

impl Default for UserView {
    fn default() -> Self {
        Self::RESET
    }
}

pub const ZOOM_MIN: f64 = 0.6;
pub const ZOOM_MAX: f64 = 8.0;
/// 平移後至少要留在畫面內的場景邊長（CSS 像素），不讓整張圖被拖到看不見。
const KEEP_VISIBLE: f64 = 80.0;

impl UserView {
    pub const RESET: Self = Self {
        zoom: 1.0,
        pan_x: 0.0,
        pan_y: 0.0,
    };

    pub fn is_default(&self) -> bool {
        (self.zoom - 1.0).abs() < 1e-6 && self.pan_x.abs() < 0.01 && self.pan_y.abs() < 0.01
    }

    /// 以畫布上 `(px, py)`（CSS 像素）為不動點縮放 `factor` 倍。
    pub fn zoom_at(self, factor: f64, px: f64, py: f64, css_w: f64, css_h: f64) -> Self {
        let z = (self.zoom * factor).clamp(ZOOM_MIN, ZOOM_MAX);
        let k = z / self.zoom;
        let (cx, cy) = (css_w / 2.0, css_h / 2.0);
        Self {
            zoom: z,
            pan_x: px - cx - (px - cx - self.pan_x) * k,
            pan_y: py - cy - (py - cy - self.pan_y) * k,
        }
    }

    pub fn panned(self, dx: f64, dy: f64) -> Self {
        Self {
            pan_x: self.pan_x + dx,
            pan_y: self.pan_y + dy,
            ..self
        }
    }

    /// 把平移夾在合理範圍：場景方框（預設鏡頭下佔滿 `css_w × css_h`）縮放後至少要有一截留在畫面內。
    pub fn clamped(self, css_w: f64, css_h: f64) -> Self {
        let z = self.zoom.clamp(ZOOM_MIN, ZOOM_MAX);
        // 縮放後場景方框相對畫布中心的半寬、半高
        let (hw, hh) = (css_w * z / 2.0, css_h * z / 2.0);
        let max_x = hw + css_w / 2.0 - KEEP_VISIBLE.min(css_w / 2.0);
        let max_y = hh + css_h / 2.0 - KEEP_VISIBLE.min(css_h / 2.0);
        Self {
            zoom: z,
            pan_x: self.pan_x.clamp(-max_x, max_x),
            pan_y: self.pan_y.clamp(-max_y, max_y),
        }
    }

    /// 預設鏡頭的 (scale, tx, ty) 疊上使用者縮放與平移後的 (scale, tx, ty)。
    pub fn compose(self, base: (f64, f64, f64), css_w: f64, css_h: f64) -> (f64, f64, f64) {
        let (s0, tx0, ty0) = base;
        let (cx, cy) = (css_w / 2.0, css_h / 2.0);
        (
            s0 * self.zoom,
            (tx0 - cx) * self.zoom + cx + self.pan_x,
            (ty0 - cy) * self.zoom + cy + self.pan_y,
        )
    }
}

/// 兩指縮放：兩指距離從 `d0` 變成 `d1`、中點從 `m0` 移到 `m1`。
pub fn pinch(
    uv: UserView,
    d0: f64,
    d1: f64,
    m0: (f64, f64),
    m1: (f64, f64),
    css_w: f64,
    css_h: f64,
) -> UserView {
    if d0 < 1.0 || d1 < 1.0 {
        return uv.panned(m1.0 - m0.0, m1.1 - m0.1).clamped(css_w, css_h);
    }
    uv.zoom_at(d1 / d0, m0.0, m0.1, css_w, css_h)
        .panned(m1.0 - m0.0, m1.1 - m0.1)
        .clamped(css_w, css_h)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn world_to_css(base: (f64, f64, f64), w: f64) -> f64 {
        w * base.0 + base.1
    }

    #[test]
    fn 預設視角不改變變換() {
        let base = (0.7, 12.0, 30.0);
        assert_eq!(UserView::RESET.compose(base, 800.0, 480.0), base);
        assert!(UserView::RESET.is_default());
    }

    #[test]
    fn 以游標為不動點縮放() {
        let (w, h) = (800.0, 480.0);
        let base = (0.7, 12.0, 30.0);
        let uv = UserView::RESET.zoom_at(2.0, 300.0, 200.0, w, h);
        // 預設視角下落在 (300,200) 的世界座標，縮放後還在 (300,200)
        let world_x = (300.0 - base.1) / base.0;
        let after = uv.compose(base, w, h);
        assert!((world_to_css(after, world_x) - 300.0).abs() < 1e-9);
        let world_y = (200.0 - base.2) / base.0;
        assert!((world_y * after.0 + after.2 - 200.0).abs() < 1e-9);
        assert!((uv.zoom - 2.0).abs() < 1e-12);
    }

    #[test]
    fn 縮放有上下限() {
        let uv = UserView::RESET.zoom_at(1000.0, 10.0, 10.0, 800.0, 480.0);
        assert_eq!(uv.zoom, ZOOM_MAX);
        let uv = UserView::RESET.zoom_at(1e-6, 10.0, 10.0, 800.0, 480.0);
        assert_eq!(uv.zoom, ZOOM_MIN);
    }

    #[test]
    fn 平移被夾住_不會把整張圖拖出畫面() {
        let uv = UserView::RESET.panned(1e6, -1e6).clamped(800.0, 480.0);
        assert!(uv.pan_x < 800.0 && uv.pan_x > 0.0);
        assert!(uv.pan_y > -480.0 && uv.pan_y < 0.0);
        // 夾住之後場景方框還有一截在畫面內
        let right_edge = 400.0 + uv.pan_x - 400.0 * uv.zoom;
        assert!(right_edge <= 800.0 - 70.0);
    }

    #[test]
    fn 兩指縮放_中點移動帶動平移() {
        let uv = pinch(
            UserView::RESET,
            100.0,
            200.0,
            (400.0, 240.0),
            (420.0, 250.0),
            800.0,
            480.0,
        );
        assert!((uv.zoom - 2.0).abs() < 1e-9);
        // 中點本身在畫布中心：縮放不產生平移，只剩手指移動量
        assert!((uv.pan_x - 20.0).abs() < 1e-9 && (uv.pan_y - 10.0).abs() < 1e-9);
    }

    #[test]
    fn 重設回預設() {
        let uv = UserView::RESET.zoom_at(3.0, 100.0, 100.0, 800.0, 480.0);
        assert!(!uv.is_default());
        assert!(UserView::default().is_default());
    }
}
