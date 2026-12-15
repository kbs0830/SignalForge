//! controller 的可觀測性：`service.name` ＝ `signalforge-controller`。
//!
//! 實作在 [`signalforge_link::telemetry`]（與 simulator 共用）。**只有設了 `OTEL_EXPORTER_OTLP_ENDPOINT`
//! 才匯出**，沒設就只有一般的 tracing 日誌。
//!
//! 之後在別處接線的小函式（先用 `instruments()` 取得 instrument）：
//!
//! - tick 耗時：引擎每個 tick 結束呼叫 `instruments().record_tick(elapsed)`
//! - SSE 訂閱數：`/api/stream` 的連線建立呼叫 `sse_subscribed()`，連線的 stream 被 Drop 時呼叫 `sse_unsubscribed()`
//! - 排隊長度：每次收到上報後，對每個來向呼叫 `set_queue_length("north", len)`
//! - 跨裝置 trace：收到 CoAP 上報時用 `set_remote_parent(&span, &traceparent_bytes)` 把 span 接到 Pi 的 span 底下

// 還沒全部接線：避免未使用警告，接完後可拿掉
#![allow(dead_code, unused_imports)]

pub use signalforge_link::telemetry::{
    Guard, TRACEPARENT_LEN, extract_traceparent, inject_traceparent, instruments, set_remote_parent,
};

/// OpenTelemetry resource 的 `service.name`。
pub const SERVICE_NAME: &str = "signalforge-controller";

/// 初始化 tracing；有設端點才啟用 OpenTelemetry。結束前要對回傳值呼叫 `shutdown().await`。
pub fn init() -> Guard {
    signalforge_link::telemetry::init(SERVICE_NAME)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_name_固定() {
        assert_eq!(SERVICE_NAME, "signalforge-controller");
    }
}
