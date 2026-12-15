//! controller 的可觀測性：`service.name` ＝ `signalforge-controller`。
//!
//! 實作在 [`signalforge_link::telemetry`]（與 simulator 共用）。**只有設了 `OTEL_EXPORTER_OTLP_ENDPOINT`
//! 才匯出**，沒設就只有一般的 tracing 日誌。
//!
//! 接線的地方：
//!
//! - tick 耗時：引擎每個 tick 結束呼叫 `instruments().record_tick(elapsed)`
//! - SSE 訂閱數：`EngineHandle::sse_guard()` 建立時加一，guard 被 Drop 時減一
//! - 排隊長度：每次收到上報後，對兩個路口的四個來向設定 `set_queue_length`
//! - 跨裝置 trace：`coap.on_queue` 用 `set_remote_parent` 接到 Pi 的 `sensor.report` span 底下

pub use signalforge_link::telemetry::{Guard, instruments, set_remote_parent};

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
