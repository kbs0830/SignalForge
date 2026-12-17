//! 路口實驗室的操作紀錄：請求內容的白名單驗證與紀錄文字（登入者與訪客共用）。
//!
//! - 只收「動作種類＋題目 id＋數值」，不收自由文字；多出來的欄位一律拒絕（`deny_unknown_fields`）。
//! - 題目 id 只准小寫英數與底線、最長 32 字；數值有範圍（車流量 30–300、速度 0.25–64）。
//! - 紀錄文字由這裡組，格式固定：`實驗室：選題目 路邊臨停`、`實驗室：速度 32×`。
//! - 這些端點只寫紀錄，不改任何系統狀態。

use serde::Deserialize;

/// 公開端點（訪客）要帶的標頭（值固定為 `1`），擋掉跨站表單。登入者走後台端點，用後台既有的標頭。
pub const PUBLIC_CSRF_HEADER: &str = "x-signalforge-lab";
/// 請求本文上限（位元組）。
pub const MAX_BODY: usize = 512;
/// 每個來源位址每分鐘最多幾筆、突發幾筆（訪客端點）。
pub const VISITOR_PER_MINUTE: u32 = 30;
pub const VISITOR_BURST: u32 = 10;

const TOPIC_MAX_LEN: usize = 32;
const FLOW_PCT: std::ops::RangeInclusive<f64> = 30.0..=300.0;
const SPEED: std::ops::RangeInclusive<f64> = 0.25..=64.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    /// 選題目（要帶 `topic`）。
    Topic,
    FlowOffPeak,
    FlowNormal,
    FlowPeak,
    /// 調車流量百分比（要帶 `value`）。
    FlowPct,
    /// 調速度（要帶 `value`）。
    Speed,
    Pause,
    Resume,
    Restart,
    /// 自訂題目改設定。
    Custom,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LabLogRequest {
    action: Action,
    #[serde(default)]
    topic: Option<String>,
    #[serde(default)]
    value: Option<f64>,
}

/// 題目 id 對應的中文名（沒有收錄的照 id 寫）。
fn topic_label(id: &str) -> &str {
    match id {
        "timing" => "智慧號誌",
        "curb_bay" => "路邊臨停",
        "left_lane" => "左轉車道",
        "ring_turbo" => "圓環",
        "phasing" => "左轉時相",
        "stop_signal" => "要不要號誌",
        "moto" => "機車左轉",
        "six_leg" => "六岔路口",
        "wide_stop_signal" => "八車道幹道",
        "chongzheng" => "中正路交流道",
        "custom" => "自己選",
        "form" => "自己設計的路口",
        other => other,
    }
}

fn fmt_num(v: f64) -> String {
    if (v - v.round()).abs() < 1e-9 {
        format!("{}", v.round() as i64)
    } else {
        format!("{v}")
    }
}

impl LabLogRequest {
    /// 驗證並組出紀錄文字；不合法回人看得懂的原因。
    pub fn detail(&self) -> Result<String, &'static str> {
        if let Some(t) = &self.topic
            && (t.is_empty()
                || t.len() > TOPIC_MAX_LEN
                || !t
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'))
        {
            return Err("題目 id 不合法");
        }
        if self.value.is_some_and(|v| !v.is_finite()) {
            return Err("數值不合法");
        }
        let need_topic = self.action == Action::Topic;
        let need_value = matches!(self.action, Action::FlowPct | Action::Speed);
        if self.topic.is_some() != need_topic {
            return Err(if need_topic {
                "選題目要帶題目 id"
            } else {
                "這個動作不收題目 id"
            });
        }
        if self.value.is_some() != need_value {
            return Err(if need_value {
                "這個動作要帶數值"
            } else {
                "這個動作不收數值"
            });
        }
        let text = match (self.action, self.topic.as_deref(), self.value) {
            (Action::Topic, Some(t), _) => format!("選題目 {}", topic_label(t)),
            (Action::FlowOffPeak, ..) => "車流 離峰".to_owned(),
            (Action::FlowNormal, ..) => "車流 平常".to_owned(),
            (Action::FlowPeak, ..) => "車流 尖峰".to_owned(),
            (Action::FlowPct, _, Some(v)) if FLOW_PCT.contains(&v) => {
                format!("車流量 {}%", fmt_num(v))
            }
            (Action::Speed, _, Some(v)) if SPEED.contains(&v) => format!("速度 {}×", fmt_num(v)),
            (Action::FlowPct | Action::Speed, ..) => return Err("數值超出範圍"),
            (Action::Pause, ..) => "暫停".to_owned(),
            (Action::Resume, ..) => "繼續".to_owned(),
            (Action::Restart, ..) => "重來".to_owned(),
            (Action::Custom, ..) => "自訂題目改設定".to_owned(),
            (Action::Topic, None, _) => return Err("選題目要帶題目 id"),
        };
        Ok(format!("實驗室：{text}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(json: &str) -> Result<String, String> {
        let r: LabLogRequest = serde_json::from_str(json).map_err(|e| e.to_string())?;
        r.detail().map_err(str::to_owned)
    }

    #[test]
    fn 合法內容組出固定格式的文字() {
        assert_eq!(
            d(r#"{"action":"topic","topic":"curb_bay"}"#).unwrap(),
            "實驗室：選題目 路邊臨停"
        );
        assert_eq!(
            d(r#"{"action":"speed","value":32}"#).unwrap(),
            "實驗室：速度 32×"
        );
        assert_eq!(
            d(r#"{"action":"flow_pct","value":130}"#).unwrap(),
            "實驗室：車流量 130%"
        );
        assert_eq!(d(r#"{"action":"flow_peak"}"#).unwrap(), "實驗室：車流 尖峰");
        assert_eq!(d(r#"{"action":"pause"}"#).unwrap(), "實驗室：暫停");
        assert_eq!(d(r#"{"action":"restart"}"#).unwrap(), "實驗室：重來");
        // 沒收錄的題目照 id 寫
        assert_eq!(
            d(r#"{"action":"topic","topic":"new_one"}"#).unwrap(),
            "實驗室：選題目 new_one"
        );
    }

    #[test]
    fn 不合法的內容都被拒絕() {
        for bad in [
            r#"{"action":"hack"}"#,
            r#"{"action":"pause","note":"自由文字"}"#,
            r#"{"action":"topic"}"#,
            r#"{"action":"topic","topic":"Has Space"}"#,
            r#"{"action":"topic","topic":"路邊臨停"}"#,
            r#"{"action":"topic","topic":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#,
            r#"{"action":"topic","topic":""}"#,
            r#"{"action":"speed"}"#,
            r#"{"action":"speed","value":1000}"#,
            r#"{"action":"speed","value":0}"#,
            r#"{"action":"speed","value":-4}"#,
            r#"{"action":"flow_pct","value":5}"#,
            r#"{"action":"flow_pct","value":301}"#,
            r#"{"action":"pause","value":1}"#,
            r#"{"action":"pause","topic":"timing"}"#,
            r#"{"action":"speed","value":"fast"}"#,
            r#"{"value":1}"#,
            r#"[]"#,
        ] {
            assert!(d(bad).is_err(), "應該拒絕：{bad}");
        }
    }
}
