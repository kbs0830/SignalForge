//! simulator 的可觀測性：`service.name` ＝ `signalforge-simulator`。
//!
//! 實作在 [`signalforge_link::telemetry`]（與 controller 共用；批次佇列已縮小給 Pi 3B）。
//! **只有設了 `OTEL_EXPORTER_OTLP_ENDPOINT` 才匯出**，沒設就只有一般的 tracing 日誌。
//!
//! 已接線的地方：
//!
//! - CoAP 重傳次數：`signalforge-link` 的 CoAP client 每次 `post` 結束時回報（`signalforge.coap.retransmits`）
//! - 跨裝置 trace：`sensor.report` span 內呼叫 `inject_traceparent()`，26 位元組放進 `QueueReport.traceparent`
//! - tick 耗時：每秒的節點 tick（`signalforge.tick.duration`）

pub use signalforge_link::telemetry::{
    Guard, TRACEPARENT_LEN, extract_traceparent, inject_traceparent, instruments, set_remote_parent,
};

/// OpenTelemetry resource 的 `service.name`。
pub const SERVICE_NAME: &str = "signalforge-simulator";

/// 初始化 tracing；有設端點才啟用 OpenTelemetry。結束前要對回傳值呼叫 `shutdown().await`。
pub fn init() -> Guard {
    signalforge_link::telemetry::init(SERVICE_NAME)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_name_固定() {
        assert_eq!(SERVICE_NAME, "signalforge-simulator");
    }
}
