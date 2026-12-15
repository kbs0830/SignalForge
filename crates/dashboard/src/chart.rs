//! 排隊即時折線圖（Canvas 2D）。
//!
//! 資料每秒一筆，但畫面每一幀都重算 x 座標：「現在」固定在右邊，資料隨時間連續往左捲，
//! 新資料進來不會一格一格跳。y 軸上限自動縮放，並且平滑過渡。

use std::collections::VecDeque;

use signalforge_shared::api::HistoryPoint;
use web_sys::CanvasRenderingContext2d;

use crate::gfx::{Ctx2dExt, EW_COLOR, Fit, NS_COLOR, Rgb, rgba};

/// 圖上顯示最近幾秒。
pub const WINDOW_S: f64 = 180.0;
const MAX_POINTS: usize = 400;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pt {
    pub tick: u64,
    pub ns: u32,
    pub ew: u32,
}

#[derive(Debug)]
pub struct ChartData {
    pts: VecDeque<Pt>,
    /// 收到最後一筆資料時的本機時間（`performance.now()`，毫秒）。
    recv_ms: f64,
    /// 目前畫出來的 y 軸上限（往目標緩動）。
    y_cur: f64,
}

impl Default for ChartData {
    fn default() -> Self {
        Self {
            pts: VecDeque::new(),
            recv_ms: 0.0,
            y_cur: 8.0,
        }
    }
}

/// 不小於 `v` 的「漂亮」上限，至少 8。
pub fn nice_max(v: f64) -> f64 {
    let v = v.max(8.0);
    let mut scale = 1.0;
    loop {
        for m in [1.0, 1.2, 1.5, 2.0, 2.5, 3.0, 4.0, 5.0, 6.0, 8.0] {
            let c = m * scale;
            if c >= v && c >= 8.0 {
                return c;
            }
        }
        scale *= 10.0;
    }
}

/// 格線間距：讓格線不超過 5 條，且是 1、2、5 的倍數。
pub fn grid_step(y_max: f64) -> f64 {
    let mut scale = 1.0;
    loop {
        for m in [1.0, 2.0, 5.0] {
            let s = m * scale;
            if y_max / s <= 5.0 {
                return s;
            }
        }
        scale *= 10.0;
    }
}

impl ChartData {
    pub fn set_history(&mut self, history: &[HistoryPoint], now_ms: f64) {
        self.pts.clear();
        for h in history {
            self.push_point(Pt {
                tick: h.tick,
                ns: h.ns,
                ew: h.ew,
            });
        }
        self.recv_ms = now_ms;
        self.y_cur = nice_max(self.visible_max());
    }

    pub fn is_empty(&self) -> bool {
        self.pts.is_empty()
    }

    /// 在已有資料前面補上更早的歷史（SSE 比快照先到時用）。
    pub fn merge_history(&mut self, history: &[HistoryPoint]) {
        let Some(first) = self.pts.front().map(|p| p.tick) else {
            return;
        };
        for h in history.iter().filter(|h| h.tick < first).rev() {
            self.pts.push_front(Pt {
                tick: h.tick,
                ns: h.ns,
                ew: h.ew,
            });
        }
        while self.pts.len() > MAX_POINTS {
            self.pts.pop_front();
        }
    }

    /// 收到新的狀態。同一個 tick 重複推送就覆蓋最後一點；tick 倒退（controller 重啟）就清掉重來。
    pub fn push(&mut self, tick: u64, ns: u32, ew: u32, now_ms: f64) {
        if self.pts.back().is_some_and(|l| tick < l.tick) {
            self.pts.clear();
        }
        self.push_point(Pt { tick, ns, ew });
        self.recv_ms = now_ms;
    }

    fn push_point(&mut self, p: Pt) {
        match self.pts.back_mut() {
            Some(last) if last.tick == p.tick => *last = p,
            Some(last) if p.tick < last.tick => {}
            _ => self.pts.push_back(p),
        }
        while self.pts.len() > MAX_POINTS {
            self.pts.pop_front();
        }
    }

    #[cfg(test)]
    pub fn last(&self) -> Option<Pt> {
        self.pts.back().copied()
    }

    fn visible_max(&self) -> f64 {
        let Some(last) = self.pts.back() else {
            return 8.0;
        };
        let from = last.tick as f64 - WINDOW_S - 1.0;
        self.pts
            .iter()
            .filter(|p| p.tick as f64 >= from)
            .map(|p| p.ns.max(p.ew))
            .max()
            .map_or(8.0, f64::from)
    }

    /// 畫一幀。座標用 CSS 像素，內部乘上 dpr。
    pub fn draw(&mut self, ctx: &CanvasRenderingContext2d, fit: Fit, now_ms: f64, dt: f64) {
        let (w, h) = (fit.css_w, fit.css_h);
        ctx.xform(fit.dpr, 0.0, 0.0, fit.dpr, 0.0, 0.0);
        ctx.clear_rect(0.0, 0.0, w, h);

        // y 軸上限平滑過渡
        let target = nice_max(self.visible_max() * 1.12);
        let k = 1.0 - (-5.0 * dt).exp();
        self.y_cur += (target - self.y_cur) * k;
        if (target - self.y_cur).abs() < 0.01 {
            self.y_cur = target;
        }
        let y_max = self.y_cur.max(1.0);

        let small = w < 420.0;
        let (ml, mr, mt, mb) = (if small { 28.0 } else { 34.0 }, 10.0, 12.0, 22.0);
        let (px0, px1) = (ml, w - mr);
        let (py0, py1) = (mt, h - mb);
        let (pw, ph) = (px1 - px0, py1 - py0);
        if pw < 20.0 || ph < 20.0 {
            return;
        }
        let y_of = |v: f64| py1 - (v / y_max).min(1.05) * ph;
        let label_px = if small { 10.5 } else { 11.0 };

        // 水平格線與 y 軸刻度
        let step = grid_step(y_max);
        let mut v = 0.0;
        while v <= y_max + 1e-9 {
            let y = y_of(v);
            let strong = v == 0.0;
            ctx.line_c(
                if strong {
                    "rgba(148,163,184,0.35)"
                } else {
                    "rgba(148,163,184,0.12)"
                },
                1.0,
                px0,
                y.round() + 0.5,
                px1,
                y.round() + 0.5,
            );
            ctx.text_at(
                &format!("{v:.0}"),
                px0 - 6.0,
                y,
                label_px,
                "400",
                "rgba(148,163,184,0.85)",
                "right",
            );
            v += step;
        }

        // x 軸：固定的相對時間刻度（資料往左捲，刻度不動）
        for (i, label) in [(3, "-3 分"), (2, "-2 分"), (1, "-1 分"), (0, "現在")] {
            let x = px1 - pw * (f64::from(i) * 60.0 / WINDOW_S);
            if i > 0 {
                ctx.line_c(
                    "rgba(148,163,184,0.08)",
                    1.0,
                    x.round() + 0.5,
                    py0,
                    x.round() + 0.5,
                    py1,
                );
            }
            let align = if i == 0 {
                "right"
            } else if i == 3 {
                "left"
            } else {
                "center"
            };
            let lx = match i {
                0 => px1,
                3 => px0,
                _ => x,
            };
            ctx.text_at(
                label,
                lx,
                h - 8.0,
                label_px,
                "400",
                "rgba(148,163,184,0.7)",
                align,
            );
        }

        let Some(last) = self.pts.back().copied() else {
            ctx.text_at(
                "等待資料…",
                (px0 + px1) / 2.0,
                (py0 + py1) / 2.0,
                13.0,
                "400",
                "rgba(148,163,184,0.7)",
                "center",
            );
            return;
        };

        // 「現在」的連續時間：最後一筆的 tick ＋ 收到後經過的秒數（最多多算 1.2 秒，斷線時就停住）
        let since = ((now_ms - self.recv_ms) / 1000.0).clamp(0.0, 1.2);
        let now_tick = last.tick as f64 + since;
        let x_of = |tick: f64| px1 - pw * ((now_tick - tick) / WINDOW_S);

        ctx.save();
        ctx.begin_path();
        ctx.rect(px0, py0 - 4.0, pw + 1.0, ph + 8.0);
        ctx.clip();

        self.draw_series(ctx, NS_COLOR, |p| p.ns, &x_of, &y_of, px1, py1, last, true);
        self.draw_series(ctx, EW_COLOR, |p| p.ew, &x_of, &y_of, px1, py1, last, false);

        ctx.restore();

        // 最新值標記（畫在裁切範圍外，圓點才不會被切掉）
        for (rgb, val) in [(NS_COLOR, last.ns), (EW_COLOR, last.ew)] {
            let y = y_of(f64::from(val));
            ctx.glow(px1, y, 12.0, rgb, 0.45);
            ctx.fill_circle(&rgba(rgb, 1.0), px1, y, 3.4);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_series(
        &self,
        ctx: &CanvasRenderingContext2d,
        rgb: Rgb,
        val: impl Fn(&Pt) -> u32,
        x_of: &impl Fn(f64) -> f64,
        y_of: &impl Fn(f64) -> f64,
        px1: f64,
        py1: f64,
        last: Pt,
        draw_fill: bool,
    ) {
        let first_visible = self
            .pts
            .iter()
            .position(|p| x_of(p.tick as f64) >= -10.0)
            .map_or(0, |i| i.saturating_sub(1));
        let mut iter = self.pts.iter().skip(first_visible);
        let Some(first) = iter.next() else {
            return;
        };

        let path = |ctx: &CanvasRenderingContext2d| {
            ctx.begin_path();
            ctx.move_to(x_of(first.tick as f64), y_of(f64::from(val(first))));
            for p in iter.clone() {
                ctx.line_to(x_of(p.tick as f64), y_of(f64::from(val(p))));
            }
            // 最後一筆之後維持水平，延伸到「現在」
            ctx.line_to(px1, y_of(f64::from(val(&last))));
        };

        if draw_fill {
            // 只有一條線畫填色，避免兩色疊在一起變濁
            path(ctx);
            ctx.line_to(px1, py1);
            ctx.line_to(x_of(first.tick as f64), py1);
            ctx.close_path();
            ctx.fill_c(&rgba(rgb, 0.07));
            ctx.fill();
        }
        path(ctx);
        ctx.set_line_join("round");
        ctx.set_line_cap("round");
        ctx.stroke_c(&rgba(rgb, 0.95), 2.0);
        ctx.stroke();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn y軸上限取漂亮的數字() {
        assert_eq!(nice_max(0.0), 8.0);
        assert_eq!(nice_max(8.0), 8.0);
        assert_eq!(nice_max(9.0), 10.0);
        assert_eq!(nice_max(13.0), 15.0);
        assert_eq!(nice_max(21.0), 25.0);
        assert_eq!(nice_max(61.0), 80.0);
        assert_eq!(nice_max(101.0), 120.0);
    }

    #[test]
    fn 格線不超過五條() {
        for m in [8.0, 10.0, 15.0, 25.0, 40.0, 80.0, 120.0, 500.0] {
            let step = grid_step(m);
            assert!(m / step <= 5.0, "{m} / {step}");
            assert!(m / step >= 2.0 || m < 3.0, "{m} / {step}");
        }
    }

    #[test]
    fn 歷史填入後同tick覆蓋_倒退重來() {
        let mut c = ChartData::default();
        let hist: Vec<HistoryPoint> = (1..=5)
            .map(|t| HistoryPoint {
                tick: t,
                ns: t as u32,
                ew: 0,
            })
            .collect();
        c.set_history(&hist, 0.0);
        assert_eq!(c.pts.len(), 5);
        c.push(5, 99, 1, 10.0);
        assert_eq!(c.pts.len(), 5);
        assert_eq!(c.last().unwrap().ns, 99);
        c.push(6, 3, 3, 20.0);
        assert_eq!(c.pts.len(), 6);
        c.push(2, 1, 1, 30.0); // controller 重啟
        assert_eq!(c.pts.len(), 1);
    }

    #[test]
    fn 資料量有上限() {
        let mut c = ChartData::default();
        for t in 0..1000 {
            c.push(t, 1, 1, 0.0);
        }
        assert_eq!(c.pts.len(), MAX_POINTS);
        assert_eq!(c.last().unwrap().tick, 999);
    }
}
