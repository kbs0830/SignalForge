//! CoAP（RFC 7252）疊在 [`crate::dtls`] 上面：每個 CoAP 訊息就是一個 DTLS 應用資料 datagram。
//!
//! - [`CoapClient`]：感知層（Pi）用。對資源 `POST`，等 piggybacked ACK，逾時依 [`Retransmit`] 退避重傳。
//! - [`CoapServer`]：controller 用。擋掉不合規的請求、依 Message ID 做重複偵測、把合規的請求交給 handler。
//!
//! payload 一律當成不透明位元組（實際內容是 CBOR，編解碼不在這一層），Content-Format 固定為
//! `application/cbor`（60）。傳輸全部走 DTLS 1.3，這一層沒有任何明文路徑；訊息編解碼用 `coap-lite`，
//! 只用它的 `Packet`，不用它內建的明文 UDP 傳輸。
//!
//! 與 RFC 7252 的對應與刻意省略的部分：
//!
//! | 項目 | 狀態 |
//! |---|---|
//! | CON／ACK 重傳、指數退避（4.2、4.8） | 做了：[`Retransmit`] |
//! | piggybacked response（5.2.1） | 做了；server 一律 piggyback |
//! | 重複偵測（4.5）、`EXCHANGE_LIFETIME` | 做了：同對端同 Message ID 不重複呼叫 handler |
//! | 空 CON（CoAP ping）回 RST（4.3） | 做了 |
//! | 未認得的 critical option → 4.02（5.4.1） | 做了 |
//! | separate response（5.2.2）、Observe、block-wise、Proxy | **沒做**；client 收到空 ACK 回明確錯誤 |
//! | NSTART = 1（4.7） | **沒做**：排隊上報與事件上報會同時有多個 CON 在途 |
//! | 對 NON 請求的重複偵測回應 | NON 重複只丟棄，不重送回應 |

mod client;
mod message;
mod retransmit;
mod server;

use std::fmt;

use crate::dtls::LinkError;

pub use client::{CoapClient, CoapReply};
pub use retransmit::{Retransmit, Schedule};
pub use server::{CoapOutcome, CoapRequest, CoapServer, DedupConfig};

/// 資源路徑：排隊上報（每秒）。
pub const PATH_QUEUE: &str = "sensors/queue";
/// 資源路徑：事件上報（即時）。
pub const PATH_EVENT: &str = "sensors/event";
/// 資源路徑：健康回報（每 10 秒）。
pub const PATH_HEALTH: &str = "sensors/health";

/// Content-Format：`application/cbor`（RFC 7049／8949 登記的編號 60）。
pub const CONTENT_FORMAT_CBOR: u16 = 60;

/// CoAP 回應碼（`class.detail`，原始位元組 `class << 5 | detail`）。
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Code(pub u8);

impl Code {
    /// 2.04 Changed：`POST` 成功的標準回應。
    pub const CHANGED: Code = Code(0x44);
    /// 4.00 Bad Request。
    pub const BAD_REQUEST: Code = Code(0x80);
    /// 4.02 Bad Option。
    pub const BAD_OPTION: Code = Code(0x82);
    /// 4.04 Not Found。
    pub const NOT_FOUND: Code = Code(0x84);
    /// 4.05 Method Not Allowed。
    pub const METHOD_NOT_ALLOWED: Code = Code(0x85);
    /// 4.15 Unsupported Content-Format。
    pub const UNSUPPORTED_CONTENT_FORMAT: Code = Code(0x8F);
    /// 4.29 Too Many Requests（RFC 8516）。
    pub const TOO_MANY_REQUESTS: Code = Code(0x9D);
    /// 5.00 Internal Server Error。
    pub const INTERNAL_SERVER_ERROR: Code = Code(0xA0);

    /// 類別（2 成功、4 用戶端錯誤、5 伺服器錯誤）。
    pub fn class(self) -> u8 {
        self.0 >> 5
    }

    /// 細節碼（`class.detail` 的 detail）。
    pub fn detail(self) -> u8 {
        self.0 & 0x1F
    }

    /// 是否為 2.xx。
    pub fn is_success(self) -> bool {
        self.class() == 2
    }
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{:02}", self.class(), self.detail())
    }
}

impl fmt::Debug for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Code({self})")
    }
}

/// CoAP 層錯誤。
#[derive(Debug, thiserror::Error)]
pub enum CoapError {
    /// 底下的 DTLS 傳輸出錯（握手失敗、連線已關閉、單筆資料過大等）。
    #[error("傳輸錯誤：{0}")]
    Link(#[from] LinkError),
    /// 重傳用盡（或 [`Retransmit::single`] 的期限到了）仍沒收到回應。
    #[error("等不到回應（已傳送 {transmissions} 次）")]
    Timeout {
        /// 總共送出的次數（含第一次）。
        transmissions: u32,
    },
    /// 對端回了非 2.xx 的回應碼。
    #[error("對端回應 {code}")]
    Status {
        /// 回應碼，例如 4.04。
        code: Code,
        /// 回應的 payload（錯誤說明；可能為空）。
        payload: Vec<u8>,
    },
    /// 對端回了 RST：它不認得這個訊息（通常是連線狀態不同步）。
    #[error("對端回了 RST")]
    Reset,
    /// 對端回了空 ACK，表示它要用 separate response 回覆；本實作不支援（我們的 server 一律 piggyback）。
    #[error("對端回了空 ACK（separate response），不支援")]
    SeparateResponseUnsupported,
    /// 編出來的訊息超過單一 datagram 的上限。
    #[error("訊息過長（{len} 位元組，上限 {max}）")]
    TooLarge {
        /// 實際長度（編碼前能算出時才有值，否則為上限加一）。
        len: usize,
        /// 上限（[`crate::dtls::MAX_PAYLOAD`]）。
        max: usize,
    },
    /// 資源路徑不合法（空的、含空段落、或某一段超過 255 位元組）。
    #[error("資源路徑不合法：{0}")]
    InvalidPath(String),
    /// 訊息編碼失敗（不該發生；帶 coap-lite 的錯誤文字）。
    #[error("CoAP 訊息編碼失敗：{0}")]
    Encode(String),
    /// 用戶端已關閉（背景工作結束）。
    #[error("CoAP 用戶端已關閉")]
    Closed,
}

/// 取 N 個隨機位元組。
///
/// Message ID 與 token 不需要密碼學強度（訊息本身由 DTLS 保護），但仍用作業系統亂數來源；
/// 萬一取不到，退而用時間戳混出數值，不 panic。
pub(crate) fn random_bytes<const N: usize>() -> [u8; N] {
    let mut buf = [0u8; N];
    if getrandom::fill(&mut buf).is_err() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        for (i, b) in buf.iter_mut().enumerate() {
            let mixed = nanos
                .wrapping_mul(6364136223846793005)
                .rotate_left(i as u32 * 7 + 13);
            *b = (mixed >> 24) as u8;
        }
    }
    buf
}

/// 0 到 1 之間的隨機小數（含兩端）。
pub(crate) fn random_unit() -> f64 {
    let n = u32::from_le_bytes(random_bytes::<4>());
    f64::from(n) / f64::from(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 回應碼的顯示與分類() {
        assert_eq!(Code::CHANGED.to_string(), "2.04");
        assert_eq!(Code::NOT_FOUND.to_string(), "4.04");
        assert_eq!(Code::METHOD_NOT_ALLOWED.to_string(), "4.05");
        assert_eq!(Code::UNSUPPORTED_CONTENT_FORMAT.to_string(), "4.15");
        assert_eq!(Code::TOO_MANY_REQUESTS.to_string(), "4.29");
        assert_eq!(Code::INTERNAL_SERVER_ERROR.to_string(), "5.00");
        assert!(Code::CHANGED.is_success());
        assert!(!Code::BAD_REQUEST.is_success());
        assert!(!Code::INTERNAL_SERVER_ERROR.is_success());
    }

    #[test]
    fn 隨機小數落在零到一() {
        for _ in 0..1000 {
            let u = random_unit();
            assert!((0.0..=1.0).contains(&u));
        }
    }
}
