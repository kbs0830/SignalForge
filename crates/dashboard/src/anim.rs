//! 時間與 `requestAnimationFrame` 的小工具。

use std::{cell::RefCell, rc::Rc};

use wasm_bindgen::{JsCast, closure::Closure};

/// `performance.now()`（毫秒，單調遞增）。
pub fn perf_now() -> f64 {
    web_sys::window()
        .and_then(|w| w.performance())
        .map_or(0.0, |p| p.now())
}

/// `Date.now()`（Unix 毫秒），量測推播延遲用。
pub fn wall_now() -> f64 {
    js_sys::Date::now()
}

/// 使用者是否要求減少動態效果。
pub fn prefers_reduced_motion() -> bool {
    web_sys::window()
        .and_then(|w| {
            w.match_media("(prefers-reduced-motion: reduce)")
                .ok()
                .flatten()
        })
        .is_some_and(|m| m.matches())
}

type FrameCell = Rc<RefCell<Option<Closure<dyn FnMut(f64)>>>>;

/// 永不停止的主動畫迴圈。`f` 收到 rAF 的時間戳（毫秒）。
/// 整個頁面只會有一條，所以閉包刻意不釋放。
pub fn frame_loop(mut f: impl FnMut(f64) + 'static) {
    let cell: FrameCell = Rc::new(RefCell::new(None));
    let again = cell.clone();
    *cell.borrow_mut() = Some(Closure::new(move |ts: f64| {
        f(ts);
        request(&again);
    }));
    request(&cell);
}

fn request(cell: &FrameCell) {
    if let (Some(w), Some(cb)) = (web_sys::window(), cell.borrow().as_ref()) {
        let _ = w.request_animation_frame(cb.as_ref().unchecked_ref());
    }
}
