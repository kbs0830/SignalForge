//! 可觀測性核心（階段 4）：tracing ＋ OpenTelemetry traces／metrics，經 OTLP HTTP／protobuf 匯出。
//!
//! controller 與 simulator 共用這裡的實作，各自的 `telemetry.rs` 只負責帶入 `service.name`。
//!
//! - **只有設了標準環境變數 `OTEL_EXPORTER_OTLP_ENDPOINT` 才啟用匯出**。沒設就只裝一般的 tracing
//!   輸出，OpenTelemetry 的 instrument 走全域的 no-op provider，沒有額外執行緒與記憶體。
//! - 匯出器是批次處理（獨立執行緒）：佇列大小、批次大小、排程間隔都有上限（見 [`BATCH_QUEUE`] 等），
//!   Pi 3B 這類小機器不會被拖垮；佇列滿了就丟棄新 span，不會阻塞業務邏輯。
//! - 傳輸只編進 HTTP／protobuf，且不含任何 TLS 後端（沒有 ring／aws-lc 的 C 編譯），
//!   所以 aarch64-musl 靜態連結也編得過；端點用明文 `http://` 指向本機或區網的收集器。
//! - 跨裝置的 trace context 用 [`inject_traceparent`]／[`set_remote_parent`]：W3C traceparent 的二進位形式
//!   固定 26 位元組，之後放進 CBOR 欄位（見 [`TRACEPARENT_LEN`]）。
//!
//! 匯出失敗（收集器沒開、網路不通）只會在 OpenTelemetry 內部記一筆，不影響主程式。

use std::sync::OnceLock;
use std::time::Duration;

use opentelemetry::metrics::{Counter, Gauge, Histogram, Meter, UpDownCounter};
use opentelemetry::trace::{
    SpanContext, SpanId, TraceContextExt, TraceFlags, TraceId, TraceState, TracerProvider as _,
};
use opentelemetry::{Context, KeyValue, global};
use opentelemetry_otlp::{MetricExporter, SpanExporter, WithExportConfig};
use opentelemetry_sdk::Resource;
use opentelemetry_sdk::metrics::{PeriodicReader, SdkMeterProvider};
use opentelemetry_sdk::trace::{BatchConfigBuilder, BatchSpanProcessor, SdkTracerProvider};
use tracing_opentelemetry::{OpenTelemetryLayer, OpenTelemetrySpanExt};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

/// 標準環境變數：OTLP 收集器的基底網址，例如 `http://127.0.0.1:4318`。
pub const ENV_ENDPOINT: &str = "OTEL_EXPORTER_OTLP_ENDPOINT";

/// span 批次匯出佇列上限（SDK 預設 2048）。Pi 3B 記憶體少，縮小；滿了丟棄新的。
pub const BATCH_QUEUE: usize = 512;
/// 單次匯出的 span 數上限（SDK 預設 512）。
pub const BATCH_SIZE: usize = 128;
/// span 批次排程間隔。
pub const BATCH_DELAY: Duration = Duration::from_secs(5);
/// metrics 匯出間隔（SDK 預設 60 秒，展示期間要看得到變化，縮短）。
pub const METRIC_INTERVAL: Duration = Duration::from_secs(10);
/// 匯出單次請求的逾時。
pub const EXPORT_TIMEOUT: Duration = Duration::from_secs(5);

/// 一組 OpenTelemetry provider。
pub struct Providers {
    pub tracer: SdkTracerProvider,
    pub meter: SdkMeterProvider,
}

impl Providers {
    /// flush 並關閉。**會阻塞**（等匯出執行緒結束），在 async 內請用 [`Guard::shutdown`]。
    fn shutdown_blocking(&self) {
        // 失敗只可能是「已經關過」或收集器不通，程式要結束了，忽略
        let _ = self.tracer.shutdown();
        let _ = self.meter.shutdown();
    }
}

/// 把基底網址接上訊號路徑：`http://h:4318/` ＋ `/v1/traces`。
fn signal_url(base: &str, path: &str) -> String {
    format!("{}{}", base.trim_end_matches('/'), path)
}

/// 建立 traces／metrics provider（**不碰全域狀態**，測試與 [`init`] 都用它）。
///
/// `endpoint` 是基底網址（不含 `/v1/traces`）。
pub fn build_providers(
    service_name: &str,
    endpoint: &str,
) -> Result<Providers, opentelemetry_otlp::ExporterBuildError> {
    let resource = Resource::builder()
        .with_service_name(service_name.to_owned())
        .with_attribute(KeyValue::new("service.version", env!("CARGO_PKG_VERSION")))
        .build();

    let span_exporter = SpanExporter::builder()
        .with_http()
        .with_endpoint(signal_url(endpoint, "/v1/traces"))
        .with_timeout(EXPORT_TIMEOUT)
        .build()?;
    let processor = BatchSpanProcessor::builder(span_exporter)
        .with_batch_config(
            BatchConfigBuilder::default()
                .with_max_queue_size(BATCH_QUEUE)
                .with_max_export_batch_size(BATCH_SIZE)
                .with_scheduled_delay(BATCH_DELAY)
                .build(),
        )
        .build();
    let tracer = SdkTracerProvider::builder()
        .with_span_processor(processor)
        .with_resource(resource.clone())
        .build();

    let metric_exporter = MetricExporter::builder()
        .with_http()
        .with_endpoint(signal_url(endpoint, "/v1/metrics"))
        .with_timeout(EXPORT_TIMEOUT)
        .build()?;
    let reader = PeriodicReader::builder(metric_exporter)
        .with_interval(METRIC_INTERVAL)
        .build();
    let meter = SdkMeterProvider::builder()
        .with_reader(reader)
        .with_resource(resource)
        .build();

    Ok(Providers { tracer, meter })
}

/// [`init`] 的回傳值；結束前呼叫 [`Guard::shutdown`] 把還沒送出的 span 與 metrics flush 掉。
/// 沒啟用匯出時什麼都不做。
#[must_use = "Guard 被丟掉就不會 flush 結束前的資料；main 結束前要呼叫 shutdown().await"]
pub struct Guard {
    providers: Option<Providers>,
}

impl Guard {
    /// 有沒有啟用 OTLP 匯出。
    pub fn is_enabled(&self) -> bool {
        self.providers.is_some()
    }

    /// flush 並關閉匯出。匯出器是阻塞式的 HTTP 客戶端，不能直接在 async 環境裡關，
    /// 所以放到 blocking 執行緒；最多等 [`EXPORT_TIMEOUT`] 的數倍，收集器不通也會結束。
    pub async fn shutdown(mut self) {
        if let Some(providers) = self.providers.take() {
            let _ = tokio::task::spawn_blocking(move || providers.shutdown_blocking()).await;
        }
    }
}

impl Drop for Guard {
    /// 後備：忘了呼叫 [`Guard::shutdown`] 時，在 blocking 執行緒關閉（不等待）。
    fn drop(&mut self) {
        if let Some(providers) = self.providers.take() {
            // 在 tokio 之外（例如測試或同步 main）直接關；在裡面就交給 blocking 池
            match tokio::runtime::Handle::try_current() {
                Ok(handle) => {
                    handle.spawn_blocking(move || providers.shutdown_blocking());
                }
                Err(_) => providers.shutdown_blocking(),
            }
        }
    }
}

/// 初始化 tracing；有設 `OTEL_EXPORTER_OTLP_ENDPOINT` 才加上 OpenTelemetry。
///
/// 日誌輸出與先前的 `tracing_subscriber::fmt().with_env_filter(...)` 相同（預設 `info`，可用 `RUST_LOG` 調整）。
/// 只能呼叫一次（會設全域 subscriber）。端點設了但建不起來（網址不合法）時，印警告並照常只用 tracing，
/// 不影響主程式。
pub fn init(service_name: &'static str) -> Guard {
    let endpoint = std::env::var(ENV_ENDPOINT)
        .ok()
        .filter(|v| !v.trim().is_empty());
    init_with(service_name, endpoint.as_deref())
}

/// 同 [`init`]，但端點由參數給（`None` ＝ 不匯出）。
pub fn init_with(service_name: &'static str, endpoint: Option<&str>) -> Guard {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let registry = tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::fmt::layer());

    let Some(endpoint) = endpoint else {
        registry.init();
        return Guard { providers: None };
    };

    match build_providers(service_name, endpoint) {
        Ok(providers) => {
            let tracer = providers.tracer.tracer(service_name);
            global::set_tracer_provider(providers.tracer.clone());
            global::set_meter_provider(providers.meter.clone());
            registry.with(OpenTelemetryLayer::new(tracer)).init();
            // 不記端點網址：可能含帳密或內部位址
            tracing::info!(
                service = service_name,
                "OpenTelemetry 匯出已啟用（OTLP HTTP／protobuf）"
            );
            Guard {
                providers: Some(providers),
            }
        }
        Err(_) => {
            registry.init();
            // 錯誤內容可能帶出端點網址，所以只記結果
            tracing::warn!("{ENV_ENDPOINT} 設定無法使用，不匯出 OpenTelemetry");
            Guard { providers: None }
        }
    }
}

// ---------------------------------------------------------------------------
// Metrics
// ---------------------------------------------------------------------------

/// SignalForge 的四個 metric instrument。沒啟用匯出時全域 meter 是 no-op，呼叫幾乎沒有成本。
///
/// 名稱與單位：
///
/// | instrument | 名稱 | 單位 | 屬性 |
/// |---|---|---|---|
/// | 直方圖 | `signalforge.tick.duration` | ms | — |
/// | up/down 計數 | `signalforge.sse.subscribers` | {subscriber} | — |
/// | 計數 | `signalforge.coap.retransmits` | {retransmit} | — |
/// | gauge | `signalforge.queue.length` | {vehicle} | `approach`（來向） |
pub struct Instruments {
    tick_duration: Histogram<f64>,
    sse_subscribers: UpDownCounter<i64>,
    coap_retransmits: Counter<u64>,
    queue_length: Gauge<u64>,
}

impl Instruments {
    /// 從指定的 meter 建立（測試用；正式程式用 [`instruments`]）。
    pub fn new(meter: &Meter) -> Self {
        Self {
            tick_duration: meter
                .f64_histogram("signalforge.tick.duration")
                .with_unit("ms")
                .with_description("一次 tick 的運算耗時")
                .with_boundaries(vec![
                    0.01, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 25.0, 50.0, 100.0,
                ])
                .build(),
            sse_subscribers: meter
                .i64_up_down_counter("signalforge.sse.subscribers")
                .with_unit("{subscriber}")
                .with_description("目前的 SSE 訂閱數")
                .build(),
            coap_retransmits: meter
                .u64_counter("signalforge.coap.retransmits")
                .with_unit("{retransmit}")
                .with_description("CoAP CON 訊息的重傳次數")
                .build(),
            queue_length: meter
                .u64_gauge("signalforge.queue.length")
                .with_unit("{vehicle}")
                .with_description("各來向的排隊長度（最近一次的值）")
                .build(),
        }
    }

    /// 記錄一次 tick 的耗時。
    pub fn record_tick(&self, elapsed: Duration) {
        self.tick_duration.record(elapsed.as_secs_f64() * 1e3, &[]);
    }

    /// SSE 訂閱加一（連線建立時呼叫）。
    pub fn sse_subscribed(&self) {
        self.sse_subscribers.add(1, &[]);
    }

    /// SSE 訂閱減一（連線結束時呼叫；要與 [`Self::sse_subscribed`] 成對，建議放在 Drop 裡）。
    pub fn sse_unsubscribed(&self) {
        self.sse_subscribers.add(-1, &[]);
    }

    /// 記錄 CoAP 重傳 `n` 次（`n == 0` 不記）。
    pub fn record_coap_retransmits(&self, n: u64) {
        if n > 0 {
            self.coap_retransmits.add(n, &[]);
        }
    }

    /// 記錄某來向目前的排隊長度（`approach` 例如 `"north"`）。
    pub fn set_queue_length(&self, approach: &'static str, len: u64) {
        self.queue_length
            .record(len, &[KeyValue::new("approach", approach)]);
    }
}

/// 全域 instrument 組（第一次呼叫時用全域 meter 建立）。
///
/// 要在 [`init`] 之後才第一次呼叫，否則會綁到 no-op meter。
pub fn instruments() -> &'static Instruments {
    static INSTRUMENTS: OnceLock<Instruments> = OnceLock::new();
    INSTRUMENTS.get_or_init(|| Instruments::new(&global::meter("signalforge")))
}

// ---------------------------------------------------------------------------
// W3C traceparent（二進位，26 位元組）
// ---------------------------------------------------------------------------

/// 二進位 traceparent 的長度：版本 1 ＋ trace-id 16 ＋ span-id 8 ＋ flags 1。
///
/// 欄位順序與 W3C Trace Context 的文字形式 `00-<trace-id>-<span-id>-<flags>` 相同，只是不轉十六進位，
/// 省掉一半的位元組（文字形式 55 位元組）。放在 CBOR 的 byte string 欄位即可。
pub const TRACEPARENT_LEN: usize = 26;

/// 把 span context 編成 26 位元組。無效的 context（沒有 trace／span id）回 `None`。
pub fn encode_span_context(sc: &SpanContext) -> Option<[u8; TRACEPARENT_LEN]> {
    if !sc.is_valid() {
        return None;
    }
    let mut out = [0u8; TRACEPARENT_LEN];
    // out[0] = 版本 0
    out[1..17].copy_from_slice(&sc.trace_id().to_bytes());
    out[17..25].copy_from_slice(&sc.span_id().to_bytes());
    out[25] = sc.trace_flags().to_u8();
    Some(out)
}

/// 解 26 位元組的 traceparent。長度不對、版本為 0xff、trace／span id 全零都回 `None`。
/// 回傳的是 remote span context。
pub fn decode_span_context(bytes: &[u8]) -> Option<SpanContext> {
    let bytes: &[u8; TRACEPARENT_LEN] = bytes.try_into().ok()?;
    if bytes[0] == 0xff {
        return None; // W3C：版本 ff 不合法
    }
    let trace_id = TraceId::from_bytes(bytes[1..17].try_into().ok()?);
    let span_id = SpanId::from_bytes(bytes[17..25].try_into().ok()?);
    let sc = SpanContext::new(
        trace_id,
        span_id,
        TraceFlags::new(bytes[25]),
        true,
        TraceState::default(),
    );
    sc.is_valid().then_some(sc)
}

/// 目前 tracing span 的 traceparent；沒有 OpenTelemetry layer（沒啟用匯出）或不在 span 內回 `None`。
///
/// 發送端在送出 CoAP 上報**之前**、處在要當父節點的 span 內呼叫，把結果放進 CBOR 欄位。
pub fn inject_traceparent() -> Option<[u8; TRACEPARENT_LEN]> {
    let cx = tracing::Span::current().context();
    encode_span_context(cx.span().span_context())
}

/// 把二進位 traceparent 解成 OpenTelemetry [`Context`]（內含 remote span context）。
pub fn extract_traceparent(bytes: &[u8]) -> Option<Context> {
    let sc = decode_span_context(bytes)?;
    Some(Context::new().with_remote_span_context(sc))
}

/// 讓 `span` 以 `bytes` 描述的遠端 span 為父節點（接成同一條 trace）。成功回 `true`。
///
/// 必須在 span 建立後、第一次進入前呼叫（`tracing-opentelemetry` 的限制）；
/// 與 `#[tracing::instrument]` 並用時，建議 `#[instrument(skip_all, fields(...))]` 之外
/// 改成手動 `info_span!` 再呼叫本函式。沒啟用匯出時回 `false`，無副作用。
pub fn set_remote_parent(span: &tracing::Span, bytes: &[u8]) -> bool {
    match extract_traceparent(bytes) {
        Some(cx) => span.set_parent(cx).is_ok(),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opentelemetry::metrics::MeterProvider as _;
    use opentelemetry::trace::Tracer as _;
    use opentelemetry_sdk::metrics::InMemoryMetricExporter;
    use opentelemetry_sdk::metrics::data::{AggregatedMetrics, MetricData};
    use opentelemetry_sdk::trace::InMemorySpanExporter;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn sample() -> SpanContext {
        SpanContext::new(
            TraceId::from_bytes([1; 16]),
            SpanId::from_bytes([2; 8]),
            TraceFlags::SAMPLED,
            false,
            TraceState::default(),
        )
    }

    #[test]
    fn traceparent_編碼後長度固定且欄位順序正確() {
        let bytes = encode_span_context(&sample()).unwrap();
        assert_eq!(bytes.len(), 26);
        assert_eq!(bytes[0], 0);
        assert_eq!(&bytes[1..17], &[1; 16]);
        assert_eq!(&bytes[17..25], &[2; 8]);
        assert_eq!(bytes[25], 1);
    }

    #[test]
    fn traceparent_來回編解碼相同() {
        let sc = sample();
        let back = decode_span_context(&encode_span_context(&sc).unwrap()).unwrap();
        assert_eq!(back.trace_id(), sc.trace_id());
        assert_eq!(back.span_id(), sc.span_id());
        assert_eq!(back.trace_flags(), sc.trace_flags());
        assert!(back.is_remote());
    }

    #[test]
    fn traceparent_壞輸入一律回_none() {
        let good = encode_span_context(&sample()).unwrap();
        assert!(decode_span_context(&[]).is_none());
        assert!(decode_span_context(&good[..25]).is_none());
        let mut long = good.to_vec();
        long.push(0);
        assert!(decode_span_context(&long).is_none());
        let mut bad_version = good;
        bad_version[0] = 0xff;
        assert!(decode_span_context(&bad_version).is_none());
        let mut zero_trace = good;
        zero_trace[1..17].fill(0);
        assert!(decode_span_context(&zero_trace).is_none());
        let mut zero_span = good;
        zero_span[17..25].fill(0);
        assert!(decode_span_context(&zero_span).is_none());
        assert!(extract_traceparent(&[0u8; 26]).is_none());
    }

    #[test]
    fn 無效的_span_context_不編碼() {
        assert!(encode_span_context(&SpanContext::empty_context()).is_none());
    }

    #[test]
    fn 沒有_otel_layer_時_inject_回_none_且_set_remote_parent_回_false() {
        // 沒裝任何 subscriber：不在 OpenTelemetry 的 span 內
        assert!(inject_traceparent().is_none());
        let span = tracing::info_span!("x");
        let bytes = encode_span_context(&sample()).unwrap();
        assert!(!set_remote_parent(&span, &bytes));
    }

    /// 兩個「裝置」：發送端的 span 經 traceparent 帶到接收端，接成同一條 trace。
    #[test]
    fn 跨裝置的_span_接成同一條_trace() {
        let exporter = InMemorySpanExporter::default();
        let provider = SdkTracerProvider::builder()
            .with_simple_exporter(exporter.clone())
            .build();
        let subscriber =
            tracing_subscriber::registry().with(OpenTelemetryLayer::new(provider.tracer("test")));

        tracing::subscriber::with_default(subscriber, || {
            // 發送端（Pi）
            let sender = tracing::info_span!("sensor.report");
            let bytes = sender
                .in_scope(inject_traceparent)
                .expect("在 span 內要有 traceparent");
            drop(sender);

            // 接收端（controller）：只拿到 26 位元組
            let receiver = tracing::info_span!("controller.handle_report");
            assert!(set_remote_parent(&receiver, &bytes));
            receiver.in_scope(|| {});
            drop(receiver);
        });
        provider.force_flush().unwrap();

        let spans = exporter.get_finished_spans().unwrap();
        assert_eq!(spans.len(), 2);
        let sender = spans.iter().find(|s| s.name == "sensor.report").unwrap();
        let receiver = spans
            .iter()
            .find(|s| s.name == "controller.handle_report")
            .unwrap();
        assert_eq!(
            receiver.span_context.trace_id(),
            sender.span_context.trace_id()
        );
        assert_eq!(receiver.parent_span_id, sender.span_context.span_id());
    }

    /// 真的把 traceparent 放進 `QueueReport` 的 CBOR、解碼後再接上 controller 的 span：
    /// 兩個「裝置」之間只經過線上格式，仍是同一條 trace。
    #[test]
    fn traceparent_經_queue_report_的_cbor_跨裝置串成同一條_trace() {
        use signalforge_shared::Scenario;
        use signalforge_shared::node::SensorNode;
        use signalforge_shared::sim::SimConfig;
        use signalforge_shared::wire::{cbor, decode_report};

        let exporter = InMemorySpanExporter::default();
        let provider = SdkTracerProvider::builder()
            .with_simple_exporter(exporter.clone())
            .build();
        let subscriber =
            tracing_subscriber::registry().with(OpenTelemetryLayer::new(provider.tracer("test")));

        tracing::subscriber::with_default(subscriber, || {
            // Pi：在 sensor.report span 內把 traceparent 放進上報，編成 CBOR
            let mut node = SensorNode::new(SimConfig::default(), 1, 1, Scenario::PeakAsymmetric);
            let mut report = node.tick(1_765_000_000_000).report;
            let sender = tracing::info_span!("sensor.report");
            sender.in_scope(|| {
                report.traceparent = inject_traceparent().map(|b| b.to_vec());
            });
            drop(sender);
            let wire = cbor::to_vec(&report);
            assert!(
                report
                    .traceparent
                    .as_ref()
                    .is_some_and(|t| t.len() == TRACEPARENT_LEN)
            );

            // controller：只拿到線上位元組，解碼後建 coap.on_queue span 並接上遠端父節點
            let decoded = decode_report(&wire).unwrap();
            let receiver = tracing::info_span!("coap.on_queue", seq = decoded.seq);
            assert!(set_remote_parent(
                &receiver,
                decoded.traceparent.as_deref().unwrap()
            ));
            // 引擎的子 span 也在同一條 trace 裡
            receiver.in_scope(|| {
                let _engine = tracing::info_span!("engine.report").entered();
            });
            drop(receiver);
        });
        provider.force_flush().unwrap();

        let spans = exporter.get_finished_spans().unwrap();
        let by = |n: &str| {
            spans
                .iter()
                .find(|s| s.name == n)
                .unwrap_or_else(|| panic!("缺 span {n}"))
        };
        let (pi, ctrl, engine) = (
            by("sensor.report"),
            by("coap.on_queue"),
            by("engine.report"),
        );
        assert_eq!(ctrl.span_context.trace_id(), pi.span_context.trace_id());
        assert_eq!(ctrl.parent_span_id, pi.span_context.span_id());
        assert_eq!(engine.span_context.trace_id(), pi.span_context.trace_id());
        assert_eq!(engine.parent_span_id, ctrl.span_context.span_id());
    }

    #[test]
    fn instrument_的值都能被匯出() {
        let exporter = InMemoryMetricExporter::default();
        let provider = SdkMeterProvider::builder()
            .with_reader(PeriodicReader::builder(exporter.clone()).build())
            .build();
        let inst = Instruments::new(&provider.meter("test"));

        inst.record_tick(Duration::from_micros(1500));
        inst.sse_subscribed();
        inst.sse_subscribed();
        inst.sse_unsubscribed();
        inst.record_coap_retransmits(0);
        inst.record_coap_retransmits(3);
        inst.set_queue_length("north", 7);
        provider.force_flush().unwrap();

        let finished = exporter.get_finished_metrics().unwrap();
        let metrics: Vec<_> = finished
            .iter()
            .flat_map(|rm| rm.scope_metrics())
            .flat_map(|sm| sm.metrics())
            .collect();
        let find = |name: &str| {
            metrics
                .iter()
                .find(|m| m.name() == name)
                .unwrap_or_else(|| panic!("缺 metric {name}"))
                .data()
        };

        match find("signalforge.tick.duration") {
            AggregatedMetrics::F64(MetricData::Histogram(h)) => {
                let p = h.data_points().next().unwrap();
                assert_eq!(p.count(), 1);
                assert!((p.sum() - 1.5).abs() < 1e-9, "單位是毫秒");
            }
            other => panic!("tick 應為 f64 直方圖：{other:?}"),
        }
        match find("signalforge.sse.subscribers") {
            AggregatedMetrics::I64(MetricData::Sum(s)) => {
                assert_eq!(s.data_points().next().unwrap().value(), 1);
            }
            other => panic!("sse 應為 i64 sum：{other:?}"),
        }
        match find("signalforge.coap.retransmits") {
            AggregatedMetrics::U64(MetricData::Sum(s)) => {
                assert_eq!(s.data_points().next().unwrap().value(), 3);
            }
            other => panic!("retransmits 應為 u64 sum：{other:?}"),
        }
        match find("signalforge.queue.length") {
            AggregatedMetrics::U64(MetricData::Gauge(g)) => {
                let p = g.data_points().next().unwrap();
                assert_eq!(p.value(), 7);
                assert!(
                    p.attributes()
                        .any(|kv| kv.key.as_str() == "approach" && kv.value.as_str() == "north")
                );
            }
            other => panic!("queue 應為 u64 gauge：{other:?}"),
        }
    }

    #[test]
    fn 端點網址接路徑時不會多一個斜線() {
        assert_eq!(
            signal_url("http://h:4318/", "/v1/traces"),
            "http://h:4318/v1/traces"
        );
        assert_eq!(
            signal_url("http://h:4318", "/v1/metrics"),
            "http://h:4318/v1/metrics"
        );
    }

    #[test]
    fn 不合法的端點回錯誤而不是_panic() {
        assert!(build_providers("t", "not a url").is_err());
    }

    /// 最小的 OTLP 接收器：記下每個請求的路徑、content-type、本文長度，回 200 空本文。
    async fn mini_receiver(listener: TcpListener, seen: tokio::sync::mpsc::UnboundedSender<Seen>) {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            let seen = seen.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    // 讀到標頭結束
                    let header_end = loop {
                        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break p + 4;
                        }
                        match sock.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    };
                    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
                    let path = head
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("")
                        .to_owned();
                    let header = |name: &str| {
                        head.lines()
                            .find_map(|l| {
                                let (k, v) = l.split_once(':')?;
                                k.eq_ignore_ascii_case(name).then(|| v.trim().to_owned())
                            })
                            .unwrap_or_default()
                    };
                    let content_length: usize = header("content-length").parse().unwrap_or(0);
                    while buf.len() < header_end + content_length {
                        match sock.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    }
                    let _ = seen.send(Seen {
                        path,
                        content_type: header("content-type"),
                        body_len: content_length,
                    });
                    buf.drain(..header_end + content_length);
                    if sock
                        .write_all(
                            b"HTTP/1.1 200 OK\r\ncontent-type: application/x-protobuf\r\ncontent-length: 0\r\n\r\n",
                        )
                        .await
                        .is_err()
                    {
                        return;
                    }
                }
            });
        }
    }

    #[derive(Debug)]
    struct Seen {
        path: String,
        content_type: String,
        body_len: usize,
    }

    /// 真的走一次 OTLP：span 與 metrics 都送到本機的最小接收器，收到非空的 protobuf。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn otlp_http_protobuf_匯出會送到接收器() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(mini_receiver(listener, tx));

        let providers = build_providers("signalforge-test", &endpoint).unwrap();
        let tracer = providers.tracer.tracer("test");
        tracer.in_span("demo", |_cx| {});
        let inst = Instruments::new(&providers.meter.meter("test"));
        inst.set_queue_length("east", 4);

        // shutdown 會 flush；匯出器是阻塞式，放 blocking 執行緒
        tokio::task::spawn_blocking(move || providers.shutdown_blocking())
            .await
            .unwrap();

        let mut got = Vec::new();
        while let Ok(Some(s)) = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await {
            got.push(s);
            if got.iter().any(|s| s.path == "/v1/traces")
                && got.iter().any(|s| s.path == "/v1/metrics")
            {
                break;
            }
        }
        for path in ["/v1/traces", "/v1/metrics"] {
            let s = got
                .iter()
                .find(|s| s.path == path)
                .unwrap_or_else(|| panic!("沒收到 {path}：{got:?}"));
            assert_eq!(s.content_type, "application/x-protobuf");
            assert!(s.body_len > 0, "{path} 本文是空的");
        }
    }
}
