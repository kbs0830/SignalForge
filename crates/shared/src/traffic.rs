//! 即時可調的車流設定與配時設定。
//!
//! - [`TrafficSettings`]：儀表板「車流設定」一次送整組、一起生效；經 CBOR 下行指令送到感知層，
//!   感知層套用後在上報裡回報實際套用中的那一組。
//! - [`TimingSetting`]：controller 號誌狀態機的綠燈秒數，只在 controller 生效，不下行。

use minicbor::{Decode, Encode};
use serde::{Deserialize, Serialize};

use crate::sim::SimConfig;

/// 隨機行人按鈕開啟時，每秒觸發的機率（平均每 90 秒一次）。
pub const RANDOM_PEDESTRIAN_PER_S: f64 = 1.0 / 90.0;
/// 隨機救護車開啟時，每秒出現的機率（平均每 240 秒一台；已有救護車事件時不產生）。
pub const RANDOM_AMBULANCE_PER_S: f64 = 1.0 / 240.0;

/// 車流量倍率（百分比）的範圍與間隔。
pub const VOLUME_PCT_MIN: u16 = 50;
pub const VOLUME_PCT_MAX: u16 = 200;
pub const VOLUME_PCT_STEP: u16 = 25;
/// 左轉、右轉各自的上限，與兩者相加的上限（百分比）。
pub const TURN_PCT_MAX: u8 = 40;
pub const TURN_SUM_PCT_MAX: u8 = 70;

/// 一組車流設定。CBOR 用整數鍵的 map，欄位編號就是線上格式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Encode, Decode)]
#[cbor(map)]
pub struct TrafficSettings {
    /// 車流量倍率，乘在情境的到達率上。50–200，間隔 25（100 = 原本的到達率）。
    #[n(0)]
    pub volume_pct: u16,
    /// 左轉、右轉占比（百分比，各 0–40，相加不超過 70），其餘直行。
    #[n(1)]
    pub turn_left_pct: u8,
    #[n(2)]
    pub turn_right_pct: u8,
    /// 每個來向的車道數，1–3。
    #[n(3)]
    pub lanes_per_approach: u8,
    /// 隨機行人按鈕（開 = 每秒機率 1/90）。
    #[n(4)]
    pub random_pedestrians: bool,
    /// 隨機救護車（開 = 每秒機率 1/240）。
    #[n(5)]
    pub random_ambulances: bool,
}

impl Default for TrafficSettings {
    /// 與 [`SimConfig::default`] 一致：100%、左轉 20%、右轉 15%、2 車道、隨機事件全關。
    fn default() -> Self {
        Self::from_sim(&SimConfig::default())
    }
}

impl TrafficSettings {
    /// 從模擬設定讀出目前的車流設定。
    pub fn from_sim(cfg: &SimConfig) -> Self {
        Self {
            volume_pct: (cfg.volume * 100.0).round().clamp(0.0, f64::from(u16::MAX)) as u16,
            turn_left_pct: (cfg.turn_left * 100.0).round().clamp(0.0, 255.0) as u8,
            turn_right_pct: (cfg.turn_right * 100.0).round().clamp(0.0, 255.0) as u8,
            lanes_per_approach: cfg.lanes_per_approach,
            random_pedestrians: cfg.random_pedestrian_per_s > 0.0,
            random_ambulances: cfg.random_ambulance_per_s > 0.0,
        }
    }

    /// 檢查範圍；錯誤訊息直接給人看（HTTP 400 的 message）。
    pub fn validate(&self) -> Result<(), String> {
        let v = self.volume_pct;
        if !(VOLUME_PCT_MIN..=VOLUME_PCT_MAX).contains(&v) || !v.is_multiple_of(VOLUME_PCT_STEP) {
            return Err(format!(
                "車流量必須在 {VOLUME_PCT_MIN}–{VOLUME_PCT_MAX}% 之間，且以 {VOLUME_PCT_STEP}% 為間隔（目前 {v}%）"
            ));
        }
        for (name, pct) in [("左轉", self.turn_left_pct), ("右轉", self.turn_right_pct)] {
            if pct > TURN_PCT_MAX {
                return Err(format!(
                    "{name}比例必須在 0–{TURN_PCT_MAX}% 之間（目前 {pct}%）"
                ));
            }
        }
        let sum = u16::from(self.turn_left_pct) + u16::from(self.turn_right_pct);
        if sum > u16::from(TURN_SUM_PCT_MAX) {
            return Err(format!(
                "左轉＋右轉不可超過 {TURN_SUM_PCT_MAX}%（目前 {sum}%）"
            ));
        }
        if !(SimConfig::MIN_LANES..=SimConfig::MAX_LANES).contains(&self.lanes_per_approach) {
            return Err(format!(
                "每個來向的車道數必須在 {}–{} 之間（目前 {}）",
                SimConfig::MIN_LANES,
                SimConfig::MAX_LANES,
                self.lanes_per_approach
            ));
        }
        Ok(())
    }

    /// 事件紀錄用的一行文字，例如「流量 150%、左轉 25%、右轉 15%、每向 3 車道」。
    pub fn describe(&self) -> String {
        let mut text = format!(
            "流量 {}%、左轉 {}%、右轉 {}%、每向 {} 車道",
            self.volume_pct, self.turn_left_pct, self.turn_right_pct, self.lanes_per_approach
        );
        if self.random_pedestrians {
            text.push_str("、隨機行人");
        }
        if self.random_ambulances {
            text.push_str("、隨機救護車");
        }
        text
    }
}

impl SimConfig {
    /// 把一組車流設定套到模擬設定上（只改這組設定管的欄位）。
    pub fn apply_traffic(&mut self, t: &TrafficSettings) {
        self.volume = f64::from(t.volume_pct) / 100.0;
        self.turn_left = f64::from(t.turn_left_pct) / 100.0;
        self.turn_right = f64::from(t.turn_right_pct) / 100.0;
        self.lanes_per_approach = t.lanes_per_approach;
        self.random_pedestrian_per_s = if t.random_pedestrians {
            RANDOM_PEDESTRIAN_PER_S
        } else {
            0.0
        };
        self.random_ambulance_per_s = if t.random_ambulances {
            RANDOM_AMBULANCE_PER_S
        } else {
            0.0
        };
    }
}

/// 配時範圍：固定配時每向綠燈、智慧配時最長綠燈（秒）。
pub const FIXED_GREEN_MIN_S: u8 = 15;
pub const FIXED_GREEN_MAX_S: u8 = 60;
pub const FIXED_GREEN_STEP_S: u8 = 5;
pub const SMART_MAX_GREEN_MIN_S: u8 = 30;
pub const SMART_MAX_GREEN_MAX_S: u8 = 90;
pub const SMART_MAX_GREEN_STEP_S: u8 = 10;

/// 目前生效的配時設定（controller 號誌狀態機用，從下一個時相開始生效）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimingSetting {
    /// 固定配時每個方向的綠燈秒數，15–60，間隔 5。
    pub fixed_green_s: u8,
    /// 智慧配時的最長綠燈秒數，30–90，間隔 10，且不得小於智慧配時的最短綠燈。
    pub smart_max_green_s: u8,
}

impl Default for TimingSetting {
    /// 規格定案值：固定 30 秒、智慧最長 60 秒。
    fn default() -> Self {
        Self {
            fixed_green_s: 30,
            smart_max_green_s: 60,
        }
    }
}

impl TimingSetting {
    /// 檢查範圍；`min_green_s` 是智慧配時目前的最短綠燈。
    pub fn validate(&self, min_green_s: u8) -> Result<(), String> {
        let f = self.fixed_green_s;
        if !(FIXED_GREEN_MIN_S..=FIXED_GREEN_MAX_S).contains(&f)
            || !f.is_multiple_of(FIXED_GREEN_STEP_S)
        {
            return Err(format!(
                "固定配時的綠燈必須在 {FIXED_GREEN_MIN_S}–{FIXED_GREEN_MAX_S} 秒之間，且以 {FIXED_GREEN_STEP_S} 秒為間隔（目前 {f} 秒）"
            ));
        }
        let m = self.smart_max_green_s;
        if !(SMART_MAX_GREEN_MIN_S..=SMART_MAX_GREEN_MAX_S).contains(&m)
            || !m.is_multiple_of(SMART_MAX_GREEN_STEP_S)
        {
            return Err(format!(
                "智慧配時的最長綠燈必須在 {SMART_MAX_GREEN_MIN_S}–{SMART_MAX_GREEN_MAX_S} 秒之間，且以 {SMART_MAX_GREEN_STEP_S} 秒為間隔（目前 {m} 秒）"
            ));
        }
        if m < min_green_s {
            return Err(format!(
                "智慧配時的最長綠燈（{m} 秒）不可小於最短綠燈（{min_green_s} 秒）"
            ));
        }
        Ok(())
    }

    pub fn describe(&self) -> String {
        format!(
            "固定配時每向綠燈 {} 秒、智慧配時最長綠燈 {} 秒",
            self.fixed_green_s, self.smart_max_green_s
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok() -> TrafficSettings {
        TrafficSettings {
            volume_pct: 150,
            turn_left_pct: 25,
            turn_right_pct: 15,
            lanes_per_approach: 3,
            random_pedestrians: true,
            random_ambulances: false,
        }
    }

    #[test]
    fn 預設值與模擬設定的預設一致() {
        let d = TrafficSettings::default();
        assert_eq!(
            d,
            TrafficSettings {
                volume_pct: 100,
                turn_left_pct: 20,
                turn_right_pct: 15,
                lanes_per_approach: 2,
                random_pedestrians: false,
                random_ambulances: false,
            }
        );
        d.validate().unwrap();
        // 套回去再讀出來不變
        let mut cfg = SimConfig::default();
        cfg.apply_traffic(&ok());
        assert_eq!(TrafficSettings::from_sim(&cfg), ok());
        assert!(cfg.random_pedestrian_per_s > 0.0 && cfg.random_ambulance_per_s == 0.0);
        cfg.validate().unwrap();
    }

    #[test]
    fn 車流設定的合法與不合法範圍() {
        ok().validate().unwrap();
        for (mutate, expect) in [
            (
                (|t: &mut TrafficSettings| t.volume_pct = 40) as fn(&mut TrafficSettings),
                "車流量",
            ),
            (|t| t.volume_pct = 210, "車流量"),
            (|t| t.volume_pct = 130, "25%"),
            (|t| t.turn_left_pct = 41, "左轉比例"),
            (|t| t.turn_right_pct = 41, "右轉比例"),
            (
                |t| {
                    t.turn_left_pct = 40;
                    t.turn_right_pct = 40;
                },
                "左轉＋右轉不可超過 70%",
            ),
            (|t| t.lanes_per_approach = 0, "車道數"),
            (|t| t.lanes_per_approach = 4, "車道數"),
        ] {
            let mut t = ok();
            mutate(&mut t);
            let err = t.validate().unwrap_err();
            assert!(err.contains(expect), "{err}");
        }
        // 邊界
        for v in [50, 75, 100, 125, 150, 175, 200] {
            let mut t = ok();
            t.volume_pct = v;
            t.validate().unwrap();
        }
        let mut t = ok();
        (t.turn_left_pct, t.turn_right_pct) = (40, 30);
        t.validate().unwrap();
    }

    #[test]
    fn 事件紀錄文字() {
        assert_eq!(
            TrafficSettings {
                random_pedestrians: false,
                ..ok()
            }
            .describe(),
            "流量 150%、左轉 25%、右轉 15%、每向 3 車道"
        );
        assert!(ok().describe().ends_with("、隨機行人"));
    }

    #[test]
    fn 配時設定的合法與不合法範圍() {
        TimingSetting::default().validate(10).unwrap();
        for (f, m, expect) in [
            (10, 60, "固定配時"),
            (65, 60, "固定配時"),
            (32, 60, "5 秒"),
            (30, 20, "智慧配時"),
            (30, 95, "智慧配時"),
            (30, 65, "10 秒"),
        ] {
            let err = TimingSetting {
                fixed_green_s: f,
                smart_max_green_s: m,
            }
            .validate(10)
            .unwrap_err();
            assert!(err.contains(expect), "{err}");
        }
        let err = TimingSetting {
            fixed_green_s: 30,
            smart_max_green_s: 30,
        }
        .validate(40)
        .unwrap_err();
        assert!(err.contains("最短綠燈"), "{err}");
    }
}
