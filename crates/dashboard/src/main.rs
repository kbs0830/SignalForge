//! SignalForge 儀表板：Leptos 0.8（CSR）編成 WASM，路口場景與圖表用 Canvas 2D 自己畫。
//!
//! 即時資料只走 SSE（EventSource）；所有 API 路徑都是相對路徑，由同源的 controller 提供。

mod anim;
mod app;
mod chart;
mod draw;
mod exp_fmt;
mod experiment;
mod gfx;
mod lanegeo;
mod link_fmt;
mod net;
mod perf;
mod scene;
mod state;
mod ui;

fn main() {
    console_error_panic_hook::set_once();
    leptos::mount::mount_to_body(app::App);
}
