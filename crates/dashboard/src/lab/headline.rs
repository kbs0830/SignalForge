//! 各題目結論用的資料型別：一句大字結論（`Claim`）與成對長條圖的一列（`BarRow`）。
//!
//! 頁面下方原本有一塊通用的「結論」（標誌標線、燈號控制兩句），不管選哪一題都出現、內容和當下題目無關，
//! 2026-12-17 依使用者要求整塊刪掉；每一題自己的結論由 `topics.rs` 與各題目檔產生。

/// 成對長條圖的一列：同一個指標，左右兩個做法。
#[derive(Debug, Clone, PartialEq)]
pub struct BarRow {
    pub metric: &'static str,
    pub a_name: &'static str,
    pub a: f64,
    pub b_name: &'static str,
    pub b: f64,
}

/// 一句結論：大字只放一個發現（`text`），其餘發現與代價放 `details`，用正常大小的字列在下面。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Claim {
    pub text: String,
    pub details: Vec<String>,
    pub rows: Vec<BarRow>,
    /// 沒有優勢、不穩定、在雜訊內的地方照實寫在這裡。
    pub notes: Vec<String>,
}
