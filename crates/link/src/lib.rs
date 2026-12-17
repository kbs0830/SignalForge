//! SignalForge 裝置段傳輸。
//!
//! - [`dtls`]：DTLS 1.3（純 Rust）＋雙向憑證驗證＋SHA-256 指紋釘選，以 datagram 為單位收送。
//! - [`coap`]：CoAP（RFC 7252）client／server，每個 CoAP 訊息就是一個 DTLS datagram；payload 當不透明位元組。
//! - [`inspect`]：不解密的 DTLS 封包檢視（判斷紀錄種類、解析 ServerHello 的 `supported_versions`）。
//!
//! - [`telemetry`]：tracing ＋ OpenTelemetry（OTLP）初始化、metric instrument、跨裝置 traceparent（階段 4）。
//!
//! CoAP 疊在 [`dtls`] 上面，CBOR 再疊在 CoAP payload 上（不歸這個 crate）；這裡不留任何明文或降級路徑。

pub mod coap;
pub mod dtls;
pub mod inspect;
pub mod pacer;
pub mod telemetry;
