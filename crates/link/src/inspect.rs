//! DTLS 封包檢視：不解密，只看明文可見的部分（RFC 9147）。
//!
//! 用途有兩個：
//! 1. 傳輸層自己判斷 datagram 屬於哪種紀錄（明文握手紀錄或 DTLS 1.3 unified header 密文紀錄）。
//! 2. 驗收證據：從線上封包證明握手選的是 DTLS 1.3（ServerHello 的 `supported_versions`），
//!    握手後的應用資料紀錄是 unified header，且明文內容沒有出現在線上。之後的封包擷取工具沿用同一組函式。
//!
//! 全部是純函式，遇到格式不對一律回傳 `None`／空集合，不會 panic。

/// DTLS 1.3 在 `supported_versions` 擴充裡的版本值。
pub const DTLS_1_3: u16 = 0xFEFC;
/// DTLS 1.2 的版本值（DTLS 1.3 的 `legacy_version` 欄位仍填這個）。
pub const DTLS_1_2: u16 = 0xFEFD;

/// 紀錄層 content type：握手。
pub const CONTENT_HANDSHAKE: u8 = 22;
/// 紀錄層 content type：應用資料（DTLS 1.3 的明文紀錄不會出現，密文紀錄的內層才有）。
pub const CONTENT_APPLICATION_DATA: u8 = 23;

/// 握手訊息類型：ClientHello。
pub const HS_CLIENT_HELLO: u8 = 1;
/// 握手訊息類型：ServerHello（HelloRetryRequest 也用這個類型，靠固定的 random 區分）。
pub const HS_SERVER_HELLO: u8 = 2;

/// `supported_versions` 擴充的 type 值（RFC 8446 §4.2.1）。
pub const EXT_SUPPORTED_VERSIONS: u16 = 43;

/// HelloRetryRequest 的固定 random（RFC 8446 §4.1.3）。
const HRR_RANDOM: [u8; 32] = [
    0xCF, 0x21, 0xAD, 0x74, 0xE5, 0x9A, 0x61, 0x11, 0xBE, 0x1D, 0x8C, 0x02, 0x1E, 0x65, 0xB8, 0x91,
    0xC2, 0xA2, 0x11, 0x16, 0x7A, 0xBB, 0x8C, 0x5E, 0x07, 0x9E, 0x09, 0xE2, 0xC8, 0xA8, 0x33, 0x9C,
];

/// 明文紀錄標頭長度：type(1) + version(2) + epoch(2) + seq(6) + length(2)。
const PLAIN_HEADER_LEN: usize = 13;
/// 握手訊息標頭長度：type(1) + length(3) + message_seq(2) + frag_offset(3) + frag_length(3)。
const HANDSHAKE_HEADER_LEN: usize = 12;

/// 第一個位元組是否為 DTLS 1.3 的 unified header（高三位元為 `001`）。
///
/// 握手完成後的應用資料紀錄都是這種格式；明文紀錄的 content type（20 至 25）不會落在這個範圍。
pub fn is_unified_header(first_byte: u8) -> bool {
    first_byte & 0xE0 == 0x20
}

/// unified header 第一個位元組裡的 epoch 低兩位元（握手 epoch 2、應用資料 epoch 3）。
pub fn unified_epoch_bits(first_byte: u8) -> u8 {
    first_byte & 0x03
}

/// 一筆明文（未加密）DTLS 紀錄。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlainRecord<'a> {
    /// content type（22 為握手）。
    pub content_type: u8,
    /// 紀錄標頭的 legacy_record_version。
    pub legacy_version: u16,
    /// epoch（明文紀錄為 0）。
    pub epoch: u16,
    /// 紀錄序號。
    pub sequence: u64,
    /// 紀錄內容（握手紀錄就是一個或多個握手訊息片段）。
    pub fragment: &'a [u8],
}

/// 把一個 datagram 開頭連續的明文紀錄拆出來；遇到 unified header 或不完整的紀錄就停止。
pub fn parse_plain_records(datagram: &[u8]) -> Vec<PlainRecord<'_>> {
    let mut records = Vec::new();
    let mut rest = datagram;
    while rest.len() >= PLAIN_HEADER_LEN {
        let content_type = rest[0];
        // 明文紀錄的 content type 只有 20 至 25；其他（含 unified header）不在這裡處理。
        if !(20..=25).contains(&content_type) {
            break;
        }
        let legacy_version = u16::from_be_bytes([rest[1], rest[2]]);
        let epoch = u16::from_be_bytes([rest[3], rest[4]]);
        let mut seq_bytes = [0u8; 8];
        seq_bytes[2..].copy_from_slice(&rest[5..11]);
        let sequence = u64::from_be_bytes(seq_bytes);
        let len = u16::from_be_bytes([rest[11], rest[12]]) as usize;
        let Some(fragment) = rest.get(PLAIN_HEADER_LEN..PLAIN_HEADER_LEN + len) else {
            break;
        };
        records.push(PlainRecord {
            content_type,
            legacy_version,
            epoch,
            sequence,
            fragment,
        });
        rest = &rest[PLAIN_HEADER_LEN + len..];
    }
    records
}

/// 一個握手訊息片段。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandshakeFragment<'a> {
    /// 握手訊息類型（1 為 ClientHello，2 為 ServerHello）。
    pub msg_type: u8,
    /// 完整訊息長度（可能大於這個片段）。
    pub total_length: usize,
    /// message_seq。
    pub message_seq: u16,
    /// 片段在完整訊息中的偏移。
    pub fragment_offset: usize,
    /// 這個片段的內容。
    pub body: &'a [u8],
}

fn u24(b: &[u8]) -> usize {
    ((b[0] as usize) << 16) | ((b[1] as usize) << 8) | b[2] as usize
}

/// 把一筆握手紀錄的內容拆成握手訊息片段。
pub fn parse_handshake_fragments(fragment: &[u8]) -> Vec<HandshakeFragment<'_>> {
    let mut out = Vec::new();
    let mut rest = fragment;
    while rest.len() >= HANDSHAKE_HEADER_LEN {
        let frag_len = u24(&rest[9..12]);
        let Some(body) = rest.get(HANDSHAKE_HEADER_LEN..HANDSHAKE_HEADER_LEN + frag_len) else {
            break;
        };
        out.push(HandshakeFragment {
            msg_type: rest[0],
            total_length: u24(&rest[1..4]),
            message_seq: u16::from_be_bytes([rest[4], rest[5]]),
            fragment_offset: u24(&rest[6..9]),
            body,
        });
        rest = &rest[HANDSHAKE_HEADER_LEN + frag_len..];
    }
    out
}

/// 走訪 datagram 內所有明文握手訊息片段。
fn plain_handshake_fragments(datagram: &[u8]) -> Vec<HandshakeFragment<'_>> {
    parse_plain_records(datagram)
        .into_iter()
        .filter(|r| r.content_type == CONTENT_HANDSHAKE)
        .flat_map(|r| parse_handshake_fragments(r.fragment))
        .collect()
}

/// datagram 是否帶有 ClientHello（明文握手紀錄，epoch 0，完整訊息的第一個片段）。
pub fn is_client_hello(datagram: &[u8]) -> bool {
    parse_plain_records(datagram)
        .into_iter()
        .filter(|r| r.content_type == CONTENT_HANDSHAKE && r.epoch == 0)
        .flat_map(|r| parse_handshake_fragments(r.fragment))
        .any(|h| h.msg_type == HS_CLIENT_HELLO && h.fragment_offset == 0)
}

/// 從 ServerHello（或 HelloRetryRequest）解析出的資訊。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerHelloInfo {
    /// ServerHello 的 legacy_version（DTLS 1.3 固定填 0xFEFD）。
    pub legacy_version: u16,
    /// 是否為 HelloRetryRequest（random 為固定值）。
    pub is_hello_retry_request: bool,
    /// 選定的 cipher suite。
    pub cipher_suite: u16,
    /// `supported_versions` 擴充（type 43）裡選定的版本；沒有這個擴充時為 `None`。
    pub selected_version: Option<u16>,
}

/// 解析 ServerHello 本體（不含握手標頭）。
fn parse_server_hello_body(body: &[u8]) -> Option<ServerHelloInfo> {
    // legacy_version(2) + random(32) + session_id(1+n) + cipher_suite(2) + compression(1) + extensions(2+n)
    let legacy_version = u16::from_be_bytes([*body.first()?, *body.get(1)?]);
    let random = body.get(2..34)?;
    let is_hello_retry_request = random == HRR_RANDOM;
    let sid_len = *body.get(34)? as usize;
    let mut pos = 35 + sid_len;
    let cipher_suite = u16::from_be_bytes([*body.get(pos)?, *body.get(pos + 1)?]);
    pos += 2;
    pos += 1; // legacy_compression_method
    let ext_len = u16::from_be_bytes([*body.get(pos)?, *body.get(pos + 1)?]) as usize;
    pos += 2;
    let mut exts = body.get(pos..pos + ext_len)?;

    let mut selected_version = None;
    while exts.len() >= 4 {
        let ext_type = u16::from_be_bytes([exts[0], exts[1]]);
        let len = u16::from_be_bytes([exts[2], exts[3]]) as usize;
        let data = exts.get(4..4 + len)?;
        if ext_type == EXT_SUPPORTED_VERSIONS && data.len() == 2 {
            selected_version = Some(u16::from_be_bytes([data[0], data[1]]));
        }
        exts = &exts[4 + len..];
    }

    Some(ServerHelloInfo {
        legacy_version,
        is_hello_retry_request,
        cipher_suite,
        selected_version,
    })
}

/// 解析 datagram 內的 ServerHello 或 HelloRetryRequest；沒有（或被分片、格式不對）時回傳 `None`。
pub fn parse_server_hello(datagram: &[u8]) -> Option<ServerHelloInfo> {
    plain_handshake_fragments(datagram)
        .into_iter()
        .find(|h| {
            h.msg_type == HS_SERVER_HELLO
                && h.fragment_offset == 0
                && h.body.len() == h.total_length
        })
        .and_then(|h| parse_server_hello_body(h.body))
}

/// 從 ClientHello 解析出的資訊。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientHelloInfo {
    /// ClientHello 的 legacy_version（DTLS 1.3 固定填 0xFEFD）。
    pub legacy_version: u16,
    /// 提供的 cipher suite 清單。
    pub cipher_suites: Vec<u16>,
    /// `supported_versions` 擴充（type 43）提供的版本清單；沒有這個擴充時為空。
    pub supported_versions: Vec<u16>,
}

fn parse_client_hello_body(body: &[u8]) -> Option<ClientHelloInfo> {
    // legacy_version(2) + random(32) + session_id(1+n) + cookie(1+n) + cipher_suites(2+n)
    // + compression(1+n) + extensions(2+n)
    let legacy_version = u16::from_be_bytes([*body.first()?, *body.get(1)?]);
    let mut pos = 34;
    pos += 1 + *body.get(pos)? as usize; // session_id
    pos += 1 + *body.get(pos)? as usize; // cookie
    let suites_len = u16::from_be_bytes([*body.get(pos)?, *body.get(pos + 1)?]) as usize;
    pos += 2;
    let cipher_suites = body
        .get(pos..pos + suites_len)?
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_be_bytes(*c))
        .collect();
    pos += suites_len;
    pos += 1 + *body.get(pos)? as usize; // compression methods
    let ext_len = u16::from_be_bytes([*body.get(pos)?, *body.get(pos + 1)?]) as usize;
    pos += 2;
    let mut exts = body.get(pos..pos + ext_len)?;

    let mut supported_versions = Vec::new();
    while exts.len() >= 4 {
        let ext_type = u16::from_be_bytes([exts[0], exts[1]]);
        let len = u16::from_be_bytes([exts[2], exts[3]]) as usize;
        let data = exts.get(4..4 + len)?;
        if ext_type == EXT_SUPPORTED_VERSIONS && !data.is_empty() {
            let list_len = data[0] as usize;
            supported_versions = data
                .get(1..1 + list_len)?
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_be_bytes(*c))
                .collect();
        }
        exts = &exts[4 + len..];
    }

    Some(ClientHelloInfo {
        legacy_version,
        cipher_suites,
        supported_versions,
    })
}

/// 解析 datagram 內的 ClientHello（需為未分片的完整訊息）；沒有或格式不對時回傳 `None`。
pub fn parse_client_hello(datagram: &[u8]) -> Option<ClientHelloInfo> {
    plain_handshake_fragments(datagram)
        .into_iter()
        .find(|h| {
            h.msg_type == HS_CLIENT_HELLO
                && h.fragment_offset == 0
                && h.body.len() == h.total_length
        })
        .and_then(|h| parse_client_hello_body(h.body))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 組一筆明文握手紀錄（測試用）。
    fn handshake_record(msg_type: u8, body: &[u8]) -> Vec<u8> {
        let mut hs = vec![msg_type];
        hs.extend_from_slice(&(body.len() as u32).to_be_bytes()[1..]);
        hs.extend_from_slice(&0u16.to_be_bytes()); // message_seq
        hs.extend_from_slice(&[0, 0, 0]); // fragment_offset
        hs.extend_from_slice(&(body.len() as u32).to_be_bytes()[1..]);
        hs.extend_from_slice(body);
        let mut rec = vec![CONTENT_HANDSHAKE];
        rec.extend_from_slice(&DTLS_1_2.to_be_bytes());
        rec.extend_from_slice(&0u16.to_be_bytes()); // epoch
        rec.extend_from_slice(&[0, 0, 0, 0, 0, 1]); // sequence
        rec.extend_from_slice(&(hs.len() as u16).to_be_bytes());
        rec.extend_from_slice(&hs);
        rec
    }

    fn server_hello_body(random: [u8; 32], version: u16) -> Vec<u8> {
        let mut b = DTLS_1_2.to_be_bytes().to_vec();
        b.extend_from_slice(&random);
        b.push(0); // session_id 長度
        b.extend_from_slice(&0x1301u16.to_be_bytes());
        b.push(0); // compression
        let mut exts = Vec::new();
        exts.extend_from_slice(&EXT_SUPPORTED_VERSIONS.to_be_bytes());
        exts.extend_from_slice(&2u16.to_be_bytes());
        exts.extend_from_slice(&version.to_be_bytes());
        b.extend_from_slice(&(exts.len() as u16).to_be_bytes());
        b.extend_from_slice(&exts);
        b
    }

    #[test]
    fn 解析_serverhello_的_supported_versions() {
        let dg = handshake_record(HS_SERVER_HELLO, &server_hello_body([7; 32], DTLS_1_3));
        let info = parse_server_hello(&dg).expect("應解析出 ServerHello");
        assert_eq!(info.selected_version, Some(DTLS_1_3));
        assert_eq!(info.legacy_version, DTLS_1_2);
        assert_eq!(info.cipher_suite, 0x1301);
        assert!(!info.is_hello_retry_request);
    }

    #[test]
    fn 認得_hello_retry_request() {
        let dg = handshake_record(HS_SERVER_HELLO, &server_hello_body(HRR_RANDOM, DTLS_1_3));
        assert!(parse_server_hello(&dg).unwrap().is_hello_retry_request);
    }

    #[test]
    fn 認得_clienthello_但不把_serverhello_當成它() {
        let ch = handshake_record(HS_CLIENT_HELLO, &[0u8; 40]);
        assert!(is_client_hello(&ch));
        let sh = handshake_record(HS_SERVER_HELLO, &server_hello_body([1; 32], DTLS_1_3));
        assert!(!is_client_hello(&sh));
    }

    #[test]
    fn 解析_clienthello_的_supported_versions() {
        let mut b = DTLS_1_2.to_be_bytes().to_vec();
        b.extend_from_slice(&[9; 32]);
        b.push(0); // session_id
        b.push(0); // cookie
        b.extend_from_slice(&4u16.to_be_bytes());
        b.extend_from_slice(&0x1301u16.to_be_bytes());
        b.extend_from_slice(&0x1302u16.to_be_bytes());
        b.extend_from_slice(&[1, 0]); // compression
        let mut exts = Vec::new();
        exts.extend_from_slice(&EXT_SUPPORTED_VERSIONS.to_be_bytes());
        exts.extend_from_slice(&3u16.to_be_bytes());
        exts.push(2);
        exts.extend_from_slice(&DTLS_1_3.to_be_bytes());
        b.extend_from_slice(&(exts.len() as u16).to_be_bytes());
        b.extend_from_slice(&exts);
        let dg = handshake_record(HS_CLIENT_HELLO, &b);
        let info = parse_client_hello(&dg).expect("應解析出 ClientHello");
        assert_eq!(info.supported_versions, vec![DTLS_1_3]);
        assert_eq!(info.cipher_suites, vec![0x1301, 0x1302]);
        assert_eq!(info.legacy_version, DTLS_1_2);
    }

    #[test]
    fn unified_header_判斷() {
        // 0x20 至 0x3F 是 unified header；明文握手紀錄（0x16）不是
        assert!(is_unified_header(0x2C));
        assert!(is_unified_header(0x3F));
        assert!(!is_unified_header(0x16));
        assert!(!is_unified_header(0x40));
        assert_eq!(unified_epoch_bits(0x2F), 3);
    }

    #[test]
    fn 殘缺或亂碼不會_panic() {
        assert!(parse_server_hello(&[]).is_none());
        assert!(parse_server_hello(&[0x16, 0xFE]).is_none());
        let mut dg = handshake_record(HS_SERVER_HELLO, &server_hello_body([1; 32], DTLS_1_3));
        dg.truncate(dg.len() - 3);
        assert!(parse_server_hello(&dg).is_none());
        assert!(!is_client_hello(&[0xFF; 64]));
    }
}
