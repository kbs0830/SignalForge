//! 排隊走勢小圖（Canvas 2D，數字帶最右邊約 220×56）。
//!
//! 資料每秒一筆，但畫面每一幀都重算 x 座標：「現在」固定在右邊，資料隨時間連續往左捲，
//! 新資料進來不會一格一格跳。y 軸縮放到資料實際的範圍（不從 0 開始留一大片空白），並且平滑過渡。

use std::collections::VecDeque;

use signalforge_shared::api::HistoryPoint;
use web_sys::CanvasRenderingContext2d;

use crate::gfx::{Ctx2dExt, Fit};

/// 圖上顯示最近幾秒。
pub const WINDOW_S: f64 = 180.0;
const MAX_POINTS: usize = 400;
/// y 軸至少顯示這麼多輛的範圍，數字很小時折線才不會被放大成劇烈起伏。
const MIN_SPAN: f64 = 4.0;

/// 西側（藍）與東側（瀝青黑）兩條線的顏色，與數字帶的圖例一致。
pub const W_LINE: &str = "#114b9b";
pub const E_LINE: &str = "#24272b";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pt {
    pub tick: u64,
    pub w: u32,
    pub e: u32,
}

#[derive(Debug)]
pub struct ChartData {
    pts: VecDeque<Pt>,
    /// 收到最後一筆資料時的本機時間（`performance.now()`，毫秒）。
    recv_ms: f64,
    /// 目前畫出來的 y 軸下限與上限（往目標緩動）。
    y_lo: f64,
    y_hi: f64,
}

impl Default for ChartData {
    fn default() -> Self {
        Self {
            pts: VecDeque::new(),
            recv_ms: 0.0,
            y_lo: 0.0,
            y_hi: MIN_SPAN,
        }
    }
}

thread_local! {
    /// 目前的倍速，由畫面（`ui.rs`）依 `LiveState.speed` 更新。圖的 x 軸是模擬秒，
    /// 「現在」的內插要用它換算現實經過的時間。
    static SPEED: std::cell::Cell<f64> = const { std::cell::Cell::new(1.0) };
}

/// 設定圖表內插用的倍速。
pub fn set_speed(speed: f64) {
    SPEED.with(|s| s.set(speed.max(1.0)));
}

fn current_speed() -> f64 {
    SPEED.with(std::cell::Cell::get)
}

/// 收到最後一筆資料後，現實過了 `real_ms` 毫秒，折合模擬的幾步（最多 1.2 步，避免斷線時圖一直往前捲）。
fn elapsed_steps(real_ms: f64, speed: f64) -> f64 {
    (real_ms / 1000.0 * speed).clamp(0.0, 1.2)
}

/// 把資料範圍 `[lo, hi]` 外擴成圖上要顯示的 y 軸範圍：至少 [`MIN_SPAN`]，上下各留一點邊。
pub fn y_range(lo: f64, hi: f64) -> (f64, f64) {
    let span = (hi - lo).max(MIN_SPAN);
    let mid = (hi + lo) / 2.0;
    let pad = span * 0.12;
    let (a, b) = (mid - span / 2.0 - pad, mid + span / 2.0 + pad);
    (a.max(0.0).floor(), b.ceil())
}

impl ChartData {
    pub fn set_history(&mut self, history: &[HistoryPoint], now_ms: f64) {
        self.pts.clear();
        for h in history {
            self.push_point(Pt {
                tick: h.tick,
                w: h.w,
                e: h.e,
            });
        }
        self.recv_ms = now_ms;
        let (lo, hi) = self.visible_range();
        (self.y_lo, self.y_hi) = y_range(lo, hi);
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
                w: h.w,
                e: h.e,
            });
        }
        while self.pts.len() > MAX_POINTS {
            self.pts.pop_front();
        }
    }

    /// 收到新的狀態。同一個 tick 重複推送就覆蓋最後一點；tick 倒退（controller 重啟）就清掉重來。
    pub fn push(&mut self, tick: u64, w: u32, e: u32, now_ms: f64) {
        if self.pts.back().is_some_and(|l| tick < l.tick) {
            self.pts.clear();
        }
        self.push_point(Pt { tick, w, e });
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

    fn visible_range(&self) -> (f64, f64) {
        let Some(last) = self.pts.back() else {
            return (0.0, MIN_SPAN);
        };
        let from = last.tick as f64 - WINDOW_S - 1.0;
        let vals = self
            .pts
            .iter()
            .filter(|p| p.tick as f64 >= from)
            .flat_map(|p| [f64::from(p.w), f64::from(p.e)]);
        let (lo, hi) = vals.fold((f64::MAX, 0.0_f64), |(lo, hi), v| (lo.min(v), hi.max(v)));
        if lo > hi { (0.0, MIN_SPAN) } else { (lo, hi) }
    }

    /// 畫一幀。座標用 CSS 像素，內部乘上 dpr。
    pub fn draw(&mut self, ctx: &CanvasRenderingContext2d, fit: Fit, now_ms: f64, dt: f64) {
        let (w, h) = (fit.css_w, fit.css_h);
        ctx.xform(fit.dpr, 0.0, 0.0, fit.dpr, 0.0, 0.0);
        ctx.clear_rect(0.0, 0.0, w, h);

        // y 軸範圍平滑過渡
        let (lo, hi) = self.visible_range();
        let (t_lo, t_hi) = y_range(lo, hi);
        let k = 1.0 - (-5.0 * dt).exp();
        self.y_lo += (t_lo - self.y_lo) * k;
        self.y_hi += (t_hi - self.y_hi) * k;
        if (t_lo - self.y_lo).abs() < 0.01 && (t_hi - self.y_hi).abs() < 0.01 {
            (self.y_lo, self.y_hi) = (t_lo, t_hi);
        }
        let span = (self.y_hi - self.y_lo).max(1.0);

        // 左邊留給上下兩個刻度數字（13px），右邊留一點給最新值的圓點
        let (ml, mr, mt, mb) = (38.0, 5.0, 8.0, 8.0);
        let (px0, px1) = (ml, w - mr);
        let (py0, py1) = (mt, h - mb);
        let (pw, ph) = (px1 - px0, py1 - py0);
        if pw < 20.0 || ph < 12.0 {
            return;
        }
        let y_of = |v: f64| py1 - ((v - self.y_lo) / span).clamp(-0.05, 1.05) * ph;

        // 上下兩條細線與刻度數字（資料範圍的上下界）
        for v in [self.y_lo.round(), self.y_hi.round()] {
            let y = y_of(v);
            ctx.line_c("#c9cdc8", 1.0, px0, y.round() + 0.5, px1, y.round() + 0.5);
            ctx.text_at(
                &format!("{v:.0}"),
                px0 - 5.0,
                y,
                13.0,
                "400",
                "#5a6068",
                "right",
            );
        }

        let Some(last) = self.pts.back().copied() else {
            ctx.text_at(
                "等待資料",
                (px0 + px1) / 2.0,
                (py0 + py1) / 2.0,
                13.0,
                "400",
                "#5a6068",
                "center",
            );
            return;
        };

        // 「現在」的連續時間：最後一筆的 tick ＋ 收到後經過的模擬秒數（最多多算 1.2 步，斷線時就停住）。
        // 倍速 k 下現實 1 秒走 k 步，所以經過的現實秒數要乘上 k
        let now_tick = last.tick as f64 + elapsed_steps(now_ms - self.recv_ms, current_speed());
        let x_of = |tick: f64| px1 - pw * ((now_tick - tick) / WINDOW_S);

        ctx.save();
        ctx.begin_path();
        ctx.rect(px0, py0 - 4.0, pw + 1.0, ph + 8.0);
        ctx.clip();
        self.draw_series(ctx, W_LINE, |p| p.w, &x_of, &y_of, px1, last);
        self.draw_series(ctx, E_LINE, |p| p.e, &x_of, &y_of, px1, last);
        ctx.restore();

        // 最新值標記（畫在裁切範圍外，圓點才不會被切掉）
        for (color, val) in [(W_LINE, last.w), (E_LINE, last.e)] {
            ctx.fill_circle(color, px1, y_of(f64::from(val)), 3.2);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_series(
        &self,
        ctx: &CanvasRenderingContext2d,
        color: &str,
        val: impl Fn(&Pt) -> u32,
        x_of: &impl Fn(f64) -> f64,
        y_of: &impl Fn(f64) -> f64,
        px1: f64,
        last: Pt,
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
        ctx.begin_path();
        ctx.move_to(x_of(first.tick as f64), y_of(f64::from(val(first))));
        for p in iter {
            ctx.line_to(x_of(p.tick as f64), y_of(f64::from(val(p))));
        }
        // 最後一筆之後維持水平，延伸到「現在」
        ctx.line_to(px1, y_of(f64::from(val(&last))));
        ctx.set_line_join("round");
        ctx.set_line_cap("round");
        ctx.stroke_c(color, 2.0);
        ctx.stroke();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 倍速下圖的現在內插以模擬步數計() {
        // 1×：現實 0.5 秒 ＝ 0.5 步；8×：現實 0.125 秒 ＝ 1 步
        assert!((elapsed_steps(500.0, 1.0) - 0.5).abs() < 1e-9);
        assert!((elapsed_steps(125.0, 8.0) - 1.0).abs() < 1e-9);
        // 斷線太久最多多算 1.2 步；時鐘倒退不會是負的
        assert!((elapsed_steps(60_000.0, 8.0) - 1.2).abs() < 1e-9);
        assert_eq!(elapsed_steps(-5.0, 4.0), 0.0);
    }

    #[test]
    fn y軸縮放到資料範圍而不是從零開始() {
        // 資料在 40–50：範圍貼著資料，下限不是 0
        let (lo, hi) = y_range(40.0, 50.0);
        assert!(lo > 30.0 && lo < 40.0, "{lo}");
        assert!(hi > 50.0 && hi < 60.0, "{hi}");
        // 資料幾乎不動：至少顯示 MIN_SPAN 的範圍，下限不低於 0
        let (lo, hi) = y_range(1.0, 1.0);
        assert!(lo >= 0.0 && hi - lo >= MIN_SPAN, "{lo} {hi}");
        let (lo, _) = y_range(0.0, 2.0);
        assert_eq!(lo, 0.0);
    }

    #[test]
    fn 歷史填入後同tick覆蓋_倒退重來() {
        let mut c = ChartData::default();
        let hist: Vec<HistoryPoint> = (1..=5)
            .map(|t| HistoryPoint {
                tick: t,
                w: t as u32,
                e: 0,
            })
            .collect();
        c.set_history(&hist, 0.0);
        assert_eq!(c.pts.len(), 5);
        c.push(5, 99, 1, 10.0);
        assert_eq!(c.pts.len(), 5);
        assert_eq!(c.last().unwrap().w, 99);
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
