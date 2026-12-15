//! 可以停下來的 `requestAnimationFrame` 迴圈（主畫面那條永不停止，路口實驗室離開頁面時要停）。

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use wasm_bindgen::{JsCast, closure::Closure};

type Step = Rc<RefCell<dyn FnMut(f64) -> bool>>;

/// 每個畫面幀呼叫一次 `f(時間戳毫秒)`；`f` 回傳 `false` 或 `alive` 變成 `false` 就停。
pub fn run(alive: Arc<AtomicBool>, f: impl FnMut(f64) -> bool + 'static) {
    let step: Step = Rc::new(RefCell::new(f));
    request(alive, step);
}

fn request(alive: Arc<AtomicBool>, step: Step) {
    let Some(w) = web_sys::window() else { return };
    // 每一幀配一個一次性的回呼，用完就釋放，不會留下自己指向自己的循環
    let cb = Closure::once_into_js(move |ts: f64| {
        if !alive.load(Ordering::Relaxed) {
            return;
        }
        let go = (step.borrow_mut())(ts);
        if go {
            request(alive, step);
        }
    });
    let _ = w.request_animation_frame(cb.unchecked_ref());
}
