//! SignalForge 儀表板：Leptos 0.8（CSR）編成 WASM。
//!
//! 中正路交流道的即時畫面（Canvas 2D）、前台控制區、即時數據與對照實驗。
//! 即時資料只走 SSE（EventSource）；所有 API 路徑都是相對路徑，由同源的 controller 提供。

mod anim;
mod app;
mod chart;
mod controls;
mod draw;
mod epoch;
mod exp_fmt;
mod exp_sum;
mod experiment;
mod follow;
mod gesture;
// 舊的西／東路口色（天藍、橘）新版頁面不再使用，常數留給畫布內部那邊決定去留
#[allow(dead_code)]
mod gfx;
mod lab;
mod link_fmt;
mod net;
mod perf;
mod scene;
mod state;
// `Panel` 是實驗室舊版外框，實驗室重做後沒人用了；ui.rs 清掉它之後這行 allow 就可以拿掉
#[allow(dead_code)]
mod ui;
mod viewctl;
mod world;

fn main() {
    console_error_panic_hook::set_once();
    leptos::mount::mount_to_body(app::App);
    // WASM 起來了：移除 index.html 的載入提示
    if let Some(el) = leptos::prelude::document().get_element_by_id("boot") {
        el.remove();
    }
}
