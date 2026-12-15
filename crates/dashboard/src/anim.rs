//! 時間小工具。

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
