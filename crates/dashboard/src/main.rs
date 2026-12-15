//! SignalForge 儀表板（重寫中）：Leptos 0.8（CSR）編成 WASM。
//!
//! 目前只有文字狀態頁，用來確認 SSE 與資料格式；畫面之後整個重寫。
//! 即時資料只走 SSE（EventSource）；所有 API 路徑都是相對路徑，由同源的 controller 提供。

mod anim;
mod app;
mod link_fmt;
mod net;
mod perf;
mod state;

fn main() {
    console_error_panic_hook::set_once();
    leptos::mount::mount_to_body(app::App);
}
