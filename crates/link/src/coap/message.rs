//! CoAP 訊息的組裝與檢查（`coap-lite` 只負責位元組編解碼）。

use coap_lite::option_value::OptionValueU16;
use coap_lite::{CoapOption, MessageClass, MessageType, Packet, RequestType};

use super::{CONTENT_FORMAT_CBOR, CoapError, Code};
use crate::dtls::MAX_PAYLOAD;

/// 編碼成位元組；超過單一 datagram 的上限就回錯，不截斷。
pub(crate) fn encode(packet: &Packet) -> Result<Vec<u8>, CoapError> {
    let bytes = packet
        .to_bytes_unlimited()
        .map_err(|e| CoapError::Encode(e.to_string()))?;
    if bytes.len() > MAX_PAYLOAD {
        return Err(CoapError::TooLarge {
            len: bytes.len(),
            max: MAX_PAYLOAD,
        });
    }
    Ok(bytes)
}

/// 解碼；不是合法的 CoAP（含版本不是 1）回 `None`。
pub(crate) fn decode(data: &[u8]) -> Option<Packet> {
    let packet = Packet::from_bytes(data).ok()?;
    (packet.header.get_version() == 1).then_some(packet)
}

/// 訊息的回應碼／請求碼原始位元組。
pub(crate) fn raw_code(packet: &Packet) -> u8 {
    u8::from(packet.header.code)
}

/// 把 `sensors/queue` 這種路徑切成 Uri-Path 的各段；空路徑、空段落、過長的段落回錯。
pub(crate) fn split_path(path: &str) -> Result<Vec<&str>, CoapError> {
    let trimmed = path.strip_prefix('/').unwrap_or(path);
    if trimmed.is_empty() {
        return Err(CoapError::InvalidPath("路徑是空的".into()));
    }
    let segments: Vec<&str> = trimmed.split('/').collect();
    for seg in &segments {
        if seg.is_empty() {
            return Err(CoapError::InvalidPath(format!("含空段落：{path}")));
        }
        if seg.len() > 255 {
            return Err(CoapError::InvalidPath("某一段超過 255 位元組".into()));
        }
    }
    Ok(segments)
}

/// 組一個 CON 的 `POST` 請求（Content-Format 60）。
pub(crate) fn build_post(mid: u16, token: &[u8], segments: &[&str], payload: &[u8]) -> Packet {
    let mut p = Packet::new();
    p.header.set_type(MessageType::Confirmable);
    p.header.code = MessageClass::Request(RequestType::Post);
    p.header.message_id = mid;
    p.set_token(token.to_vec());
    for seg in segments {
        p.add_option(CoapOption::UriPath, seg.as_bytes().to_vec());
    }
    p.add_option_as(
        CoapOption::ContentFormat,
        OptionValueU16(CONTENT_FORMAT_CBOR),
    );
    p.payload = payload.to_vec();
    p
}

/// 組一個回應。payload 非空時帶 Content-Format 60。
pub(crate) fn build_response(
    kind: MessageType,
    mid: u16,
    token: &[u8],
    code: Code,
    payload: &[u8],
) -> Packet {
    let mut p = Packet::new();
    p.header.set_type(kind);
    p.header.code = MessageClass::from(code.0);
    p.header.message_id = mid;
    p.set_token(token.to_vec());
    if !payload.is_empty() {
        p.add_option_as(
            CoapOption::ContentFormat,
            OptionValueU16(CONTENT_FORMAT_CBOR),
        );
        p.payload = payload.to_vec();
    }
    p
}

/// 組一個空訊息（RST 或空 ACK）。
pub(crate) fn build_empty(kind: MessageType, mid: u16) -> Packet {
    let mut p = Packet::new();
    p.header.set_type(kind);
    p.header.code = MessageClass::Empty;
    p.header.message_id = mid;
    p
}

/// 請求的 Content-Format 檢查結果。
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ContentFormatCheck {
    /// 是 60，或沒有 payload 因此不需要。
    Ok,
    /// 不是 60，或有 payload 卻沒標 Content-Format。
    Unsupported,
    /// Content-Format 選項本身格式不對。
    Malformed,
}

pub(crate) fn check_content_format(packet: &Packet) -> ContentFormatCheck {
    match packet.get_first_option_as::<OptionValueU16>(CoapOption::ContentFormat) {
        Some(Ok(OptionValueU16(CONTENT_FORMAT_CBOR))) => ContentFormatCheck::Ok,
        Some(Ok(_)) => ContentFormatCheck::Unsupported,
        Some(Err(_)) => ContentFormatCheck::Malformed,
        None if packet.payload.is_empty() => ContentFormatCheck::Ok,
        None => ContentFormatCheck::Unsupported,
    }
}

/// 有沒有本實作不認得的 critical option（選項編號為奇數即為 critical，RFC 7252 第 5.4.1 節）。
///
/// 認得的只有 Uri-Host(3)、Uri-Port(7)、Uri-Path(11)、Uri-Query(15)；其餘（例如 Block1(27)、
/// Proxy-Uri(35)）一律視為不認得，server 回 4.02。
pub(crate) fn has_unrecognized_critical_option(packet: &Packet) -> bool {
    packet.options().any(|(number, values)| {
        !values.is_empty() && number & 1 == 1 && !matches!(number, 3 | 7 | 11 | 15)
    })
}

/// 把 Uri-Path 各段接成 `a/b`；不是 UTF-8 回 `None`。
pub(crate) fn request_path(packet: &Packet) -> Option<String> {
    let mut path = String::new();
    if let Some(list) = packet.get_option(CoapOption::UriPath) {
        for (i, seg) in list.iter().enumerate() {
            if i > 0 {
                path.push('/');
            }
            path.push_str(std::str::from_utf8(seg).ok()?);
        }
    }
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 路徑切段() {
        assert_eq!(split_path("sensors/queue").unwrap(), ["sensors", "queue"]);
        assert_eq!(split_path("/sensors/event").unwrap(), ["sensors", "event"]);
        assert!(split_path("").is_err());
        assert!(split_path("/").is_err());
        assert!(split_path("a//b").is_err());
        assert!(split_path("a/").is_err());
        assert!(split_path(&"x".repeat(256)).is_err());
        assert!(split_path(&"x".repeat(255)).is_ok());
    }

    #[test]
    fn post_編碼後解碼得到相同內容() {
        let p = build_post(
            0x1234,
            &[1, 2, 3, 4],
            &["sensors", "queue"],
            b"\xA1\x01\x02",
        );
        let bytes = encode(&p).unwrap();
        let back = decode(&bytes).unwrap();
        assert_eq!(back.header.message_id, 0x1234);
        assert_eq!(back.header.get_type(), MessageType::Confirmable);
        assert_eq!(back.header.code, MessageClass::Request(RequestType::Post));
        assert_eq!(back.get_token(), [1, 2, 3, 4]);
        assert_eq!(request_path(&back).as_deref(), Some("sensors/queue"));
        assert_eq!(check_content_format(&back), ContentFormatCheck::Ok);
        assert_eq!(back.payload, b"\xA1\x01\x02");
    }

    #[test]
    fn 過長的訊息編碼時回錯而不是截斷() {
        let p = build_post(1, &[0; 4], &["a"], &vec![0u8; MAX_PAYLOAD]);
        match encode(&p) {
            Err(CoapError::TooLarge { len, max }) => {
                assert!(len > MAX_PAYLOAD);
                assert_eq!(max, MAX_PAYLOAD);
            }
            other => panic!("應回 TooLarge，實際：{other:?}"),
        }
        // 剛好放得下
        let p = build_post(1, &[0; 4], &["a"], &vec![0u8; 1000]);
        assert!(encode(&p).unwrap().len() <= MAX_PAYLOAD);
    }

    #[test]
    fn content_format_檢查() {
        let mut p = build_post(1, &[0; 4], &["a"], b"x");
        assert_eq!(check_content_format(&p), ContentFormatCheck::Ok);
        p.clear_option(CoapOption::ContentFormat);
        assert_eq!(check_content_format(&p), ContentFormatCheck::Unsupported);
        p.payload.clear();
        assert_eq!(check_content_format(&p), ContentFormatCheck::Ok);
        p.add_option_as(CoapOption::ContentFormat, OptionValueU16(50));
        assert_eq!(check_content_format(&p), ContentFormatCheck::Unsupported);
        p.clear_option(CoapOption::ContentFormat);
        p.add_option(CoapOption::ContentFormat, vec![0, 0, 60]);
        assert_eq!(check_content_format(&p), ContentFormatCheck::Malformed);
    }

    #[test]
    fn critical_option_判斷() {
        let mut p = build_post(1, &[0; 4], &["a"], b"x");
        assert!(!has_unrecognized_critical_option(&p));
        // Block1(27) 是 critical 且不支援
        p.add_option(CoapOption::Block1, vec![0]);
        assert!(has_unrecognized_critical_option(&p));
        // 偶數編號（elective），例如 Size1(60)，可以忽略
        let mut q = build_post(1, &[0; 4], &["a"], b"x");
        q.add_option(CoapOption::Size1, vec![1]);
        assert!(!has_unrecognized_critical_option(&q));
    }

    #[test]
    fn 亂數與殘缺的輸入不會讓解碼_panic() {
        // 固定的偽隨機序列（不依賴外部亂數，結果可重現）
        let mut state = 0x9E3779B97F4A7C15u64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for _ in 0..20_000 {
            let len = (next() % 64) as usize;
            let mut buf: Vec<u8> = (0..len).map(|_| next() as u8).collect();
            // 讓一部分輸入有合法的版本與 token 長度，才會走進選項解析
            if let Some(first) = buf.first_mut()
                && next() % 2 == 0
            {
                *first = 0x40 | ((*first & 0x3F) % 9);
            }
            let _ = decode(&buf);
        }
        // 幾個手工的邊界
        for case in [
            &[][..],
            &[0x40][..],
            &[0x40, 0x02, 0x00, 0x01, 0xFF][..],
            &[0x48, 0x02, 0x00, 0x01][..],
            &[0x40, 0x02, 0x00, 0x01, 0xDE][..],
            &[0x40, 0x02, 0x00, 0x01, 0xE0, 0xFF][..],
            &[0x40, 0x02, 0x00, 0x01, 0xFD][..],
            &[0x40, 0x02, 0x00, 0x01, 0xBF, 0xFF][..],
        ] {
            let _ = decode(case);
        }
    }
}
