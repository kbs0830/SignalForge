//! 有自己結論區塊的題目清單：選到那一題時，頁面在背景用 5 個固定種子算結論，並顯示對應的結論文字。

use signalforge_shared::lab::ScenarioResult;
use signalforge_shared::lab::compare::Scenario;

use super::headline::Claim;

/// 一個有自己結論的題目。
pub struct Topic {
    /// 對應 `pairs::PRESETS` 的題目編號。
    pub id: &'static str,
    /// 結論區塊的標題。
    pub heading: &'static str,
    /// 結論卡的小標題。
    pub claim_title: &'static str,
    /// 要算的情境（每個流量檔的兩邊）。
    pub scenarios: fn() -> Vec<Scenario>,
    /// 由算出來的結果產生結論文字。
    pub claim: fn(&[ScenarioResult]) -> Option<Claim>,
}

pub const TOPICS: &[Topic] = &[super::wide::TOPIC, super::six::TOPIC];
