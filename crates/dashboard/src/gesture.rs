//! 場景畫布的手勢：滑鼠拖曳平移、滾輪縮放、觸控單指平移與雙指縮放。
//!
//! 全部用 Pointer Events。畫布預設 `touch-action: pan-y`（放大前單指上下滑仍然捲動頁面、雙指由我們處理），
//! 放大之後改成 `none`，單指就能拖曳地圖。

use std::cell::RefCell;
use std::rc::Rc;

use leptos::prelude::*;
use wasm_bindgen::{JsCast, closure::Closure};
use web_sys::{AddEventListenerOptions, HtmlCanvasElement, PointerEvent, WheelEvent};

use crate::viewctl::{UserView, pinch};

/// 使用者縮放與平移的 signal（主畫面與路口實驗室各用一個）。
pub type ViewSig = RwSignal<UserView>;

#[derive(Default)]
struct Pointers {
    /// (pointerId, x, y)，座標相對畫布左上角（CSS 像素）。
    list: Vec<(i32, f64, f64)>,
}

fn local(canvas: &HtmlCanvasElement, e: &PointerEvent) -> (f64, f64) {
    let r = canvas.get_bounding_client_rect();
    (
        f64::from(e.client_x()) - r.left(),
        f64::from(e.client_y()) - r.top(),
    )
}

fn size(canvas: &HtmlCanvasElement) -> (f64, f64) {
    (
        f64::from(canvas.client_width()).max(1.0),
        f64::from(canvas.client_height()).max(1.0),
    )
}

/// 依縮放程度切換 `touch-action`。
pub fn sync_touch_action(canvas: &HtmlCanvasElement, uv: &UserView) {
    let v = if uv.is_default() { "pan-y" } else { "none" };
    let _ = canvas.set_attribute("style", &format!("touch-action: {v}"));
}

/// 掛上手勢；每個畫布只掛一次。
pub fn attach(canvas: &HtmlCanvasElement, view: ViewSig) {
    let ptrs: Rc<RefCell<Pointers>> = Rc::default();
    sync_touch_action(canvas, &UserView::RESET);

    let apply = move |canvas: &HtmlCanvasElement, uv: UserView| {
        let (w, h) = size(canvas);
        let uv = uv.clamped(w, h);
        sync_touch_action(canvas, &uv);
        view.set(uv);
    };

    let down = {
        let (c, ptrs) = (canvas.clone(), ptrs.clone());
        Closure::<dyn FnMut(PointerEvent)>::new(move |e: PointerEvent| {
            let (x, y) = local(&c, &e);
            let _ = c.set_pointer_capture(e.pointer_id());
            let mut p = ptrs.borrow_mut();
            p.list.retain(|q| q.0 != e.pointer_id());
            p.list.push((e.pointer_id(), x, y));
        })
    };
    let mv = {
        let (c, ptrs) = (canvas.clone(), ptrs.clone());
        Closure::<dyn FnMut(PointerEvent)>::new(move |e: PointerEvent| {
            let (x, y) = local(&c, &e);
            let (w, h) = size(&c);
            let mut p = ptrs.borrow_mut();
            let Some(i) = p.list.iter().position(|q| q.0 == e.pointer_id()) else {
                return;
            };
            let old = p.list.clone();
            p.list[i] = (e.pointer_id(), x, y);
            let uv = view.get_untracked();
            let next = match p.list.len() {
                1 => uv.panned(x - old[i].1, y - old[i].2),
                2 => {
                    let (a0, b0) = (old[0], old[1]);
                    let (a1, b1) = (p.list[0], p.list[1]);
                    let d = |a: (i32, f64, f64), b: (i32, f64, f64)| (a.1 - b.1).hypot(a.2 - b.2);
                    let m = |a: (i32, f64, f64), b: (i32, f64, f64)| {
                        ((a.1 + b.1) / 2.0, (a.2 + b.2) / 2.0)
                    };
                    pinch(uv, d(a0, b0), d(a1, b1), m(a0, b0), m(a1, b1), w, h)
                }
                _ => return,
            };
            drop(p);
            apply(&c, next);
            e.prevent_default();
        })
    };
    let up = {
        let ptrs = ptrs.clone();
        Closure::<dyn FnMut(PointerEvent)>::new(move |e: PointerEvent| {
            ptrs.borrow_mut().list.retain(|q| q.0 != e.pointer_id());
        })
    };
    let wheel = {
        let c = canvas.clone();
        Closure::<dyn FnMut(WheelEvent)>::new(move |e: WheelEvent| {
            e.prevent_default();
            let unit = match e.delta_mode() {
                1 => 16.0,
                2 => 400.0,
                _ => 1.0,
            };
            let factor = (-e.delta_y() * unit * 0.0015).exp();
            let r = c.get_bounding_client_rect();
            let (x, y) = (
                f64::from(e.client_x()) - r.left(),
                f64::from(e.client_y()) - r.top(),
            );
            let (w, h) = size(&c);
            let uv = view.get_untracked().zoom_at(factor, x, y, w, h);
            apply(&c, uv);
        })
    };

    let add = |name: &str, f: &js_sys::Function, passive: bool| {
        let opts = AddEventListenerOptions::new();
        opts.set_passive(passive);
        let _ =
            canvas.add_event_listener_with_callback_and_add_event_listener_options(name, f, &opts);
    };
    add("pointerdown", down.as_ref().unchecked_ref(), true);
    add("pointermove", mv.as_ref().unchecked_ref(), false);
    add("pointerup", up.as_ref().unchecked_ref(), true);
    add("pointercancel", up.as_ref().unchecked_ref(), true);
    add("pointerleave", up.as_ref().unchecked_ref(), true);
    add("wheel", wheel.as_ref().unchecked_ref(), false);
    // 畫布與頁面同壽命，閉包刻意不釋放
    down.forget();
    mv.forget();
    up.forget();
    wheel.forget();
}

/// 以畫布中心為準縮放（按鈕用）。
pub fn zoom_by(canvas: &HtmlCanvasElement, view: ViewSig, factor: f64) {
    let (w, h) = size(canvas);
    let uv = view
        .get_untracked()
        .zoom_at(factor, w / 2.0, h / 2.0, w, h)
        .clamped(w, h);
    sync_touch_action(canvas, &uv);
    view.set(uv);
}

/// 回到預設視角。
pub fn reset(canvas: Option<HtmlCanvasElement>, view: ViewSig) {
    if let Some(c) = canvas {
        sync_touch_action(&c, &UserView::RESET);
    }
    view.set(UserView::RESET);
}
