//! 即時可調的車流設定與配時設定。
//!
//! - [`TrafficSettings`]：儀表板「車流設定」一次送整組、一起生效；經 CBOR 下行指令送到感知層，
//!   感知層套用後在上報裡回報實際套用中的那一組。
//! - [`TimingSetting`]：controller 號誌狀態機的綠燈秒數與 E 路口相位差，只在 controller 生效，不下行。

use minicbor::{Decode, Encode};
use serde::{Deserialize, Serialize};

use crate::geo::Layout;
use crate::sim::SimConfig;

/// 隨機行人按鈕開啟時，每秒觸發的機率（平均每 90 秒一次）。
pub const RANDOM_PEDESTRIAN_PER_S: f64 = 1.0 / 90.0;
/// 隨機救護車開啟時，每秒出現的機率（平均每 240 秒一台；已有救護車事件時不產生）。
pub const RANDOM_AMBULANCE_PER_S: f64 = 1.0 / 240.0;

/// 車流量倍率（百分比）的範圍與間隔。
pub const VOLUME_PCT_MIN: u16 = 50;
pub const VOLUME_PCT_MAX: u16 = 200;
pub const VOLUME_PCT_STEP: u16 = 25;
/// 去向比例（百分比）的上限。
pub const DEST_PCT_MAX: u8 = 100;

/// 一組車流設定。CBOR 用整數鍵的 map，欄位編號就是線上格式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Encode, Decode)]
#[cbor(map)]
pub struct TrafficSettings {
    /// 車流量倍率，乘在情境的到達率上。50–200，間隔 25（100 = 原本的到達率）。
    #[n(0)]
    pub volume_pct: u16,
    /// 下匝道車輛右轉進中正一路的比例（0–100），其餘往平面道路。
    #[n(1)]
    pub offramp_right_pct: u8,
    /// 平面側車道車輛直行上國道的比例（0–100）；其餘的 20% 右轉、80% 往平面道路。
    #[n(2)]
    pub frontage_onramp_pct: u8,
    /// 車道配置：現況或改善後。
    #[n(3)]
    pub layout: Layout,
    /// 隨機行人按鈕（開 = 每秒機率 1/90）。
    #[n(4)]
    pub random_pedestrians: bool,
    /// 隨機救護車（開 = 每秒機率 1/240）。
    #[n(5)]
    pub random_ambulances: bool,
}

impl Default for TrafficSettings {
    /// 與 [`SimConfig::default`] 一致：100%、下匝道右轉 60%、上國道 75%、改善後、隨機事件全關。
    fn default() -> Self {
        Self::from_sim(&SimConfig::default())
    }
}

impl TrafficSettings {
    /// 從模擬設定讀出目前的車流設定。
    pub fn from_sim(cfg: &SimConfig) -> Self {
        Self {
            volume_pct: (cfg.volume * 100.0).round().clamp(0.0, f64::from(u16::MAX)) as u16,
            offramp_right_pct: cfg.offramp_right_pct,
            frontage_onramp_pct: cfg.frontage_onramp_pct,
            layout: cfg.layout,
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
        for (name, pct) in [
            ("下匝道右轉", self.offramp_right_pct),
            ("平面側車道直行上國道", self.frontage_onramp_pct),
        ] {
            if pct > DEST_PCT_MAX {
                return Err(format!(
                    "{name}比例必須在 0–{DEST_PCT_MAX}% 之間（目前 {pct}%）"
                ));
            }
        }
        Ok(())
    }

    /// 事件紀錄用的一行文字，例如「現況、流量 150%、下匝道右轉 60%、平面側車道上國道 75%」。
    pub fn describe(&self) -> String {
        let mut text = format!(
            "{}、流量 {}%、下匝道右轉 {}%、平面側車道上國道 {}%",
            self.layout.label(),
            self.volume_pct,
            self.offramp_right_pct,
            self.frontage_onramp_pct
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
        self.offramp_right_pct = t.offramp_right_pct;
        self.frontage_onramp_pct = t.frontage_onramp_pct;
        self.layout = t.layout;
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

/// 配時範圍：固定配時每時相綠燈、智慧配時最長綠燈、E 路口相位差（秒）。
pub const FIXED_GREEN_MIN_S: u8 = 15;
pub const FIXED_GREEN_MAX_S: u8 = 60;
pub const FIXED_GREEN_STEP_S: u8 = 5;
pub const SMART_MAX_GREEN_MIN_S: u8 = 30;
pub const SMART_MAX_GREEN_MAX_S: u8 = 90;
pub const SMART_MAX_GREEN_STEP_S: u8 = 10;
pub const FIXED_OFFSET_MIN_S: u8 = 0;
pub const FIXED_OFFSET_MAX_S: u8 = 60;
pub const FIXED_OFFSET_STEP_S: u8 = 5;

const fn default_fixed_offset_s() -> u8 {
    10
}

/// 目前生效的配時設定（controller 號誌狀態機用，從下一個時相開始生效）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimingSetting {
    /// 固定配時每個時相的綠燈秒數，15–60，間隔 5。
    pub fixed_green_s: u8,
    /// 智慧配時的最長綠燈秒數，30–90，間隔 10，且不得小於智慧配時的最短綠燈。
    pub smart_max_green_s: u8,
    /// 固定配時時 E 路口比 W 路口晚幾秒（連動），0–60，間隔 5；預設 10 ≈ 連接段行駛時間。
    #[serde(default = "default_fixed_offset_s")]
    pub fixed_offset_s: u8,
}

impl Default for TimingSetting {
    /// 定案值：固定 30 秒、智慧最長 60 秒、相位差 10 秒。
    fn default() -> Self {
        Self {
            fixed_green_s: 30,
            smart_max_green_s: 60,
            fixed_offset_s: default_fixed_offset_s(),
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
        let o = self.fixed_offset_s;
        if !(FIXED_OFFSET_MIN_S..=FIXED_OFFSET_MAX_S).contains(&o)
            || !o.is_multiple_of(FIXED_OFFSET_STEP_S)
        {
            return Err(format!(
                "東側路口的相位差必須在 {FIXED_OFFSET_MIN_S}–{FIXED_OFFSET_MAX_S} 秒之間，且以 {FIXED_OFFSET_STEP_S} 秒為間隔（目前 {o} 秒）"
            ));
        }
        Ok(())
    }

    pub fn describe(&self) -> String {
        format!(
            "固定配時每時相綠燈 {} 秒、智慧配時最長綠燈 {} 秒、東側路口相位差 {} 秒",
            self.fixed_green_s, self.smart_max_green_s, self.fixed_offset_s
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok() -> TrafficSettings {
        TrafficSettings {
            volume_pct: 150,
            offramp_right_pct: 40,
            frontage_onramp_pct: 90,
            layout: Layout::Before,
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
                offramp_right_pct: 60,
                frontage_onramp_pct: 75,
                layout: Layout::After,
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
            (|t| t.offramp_right_pct = 101, "下匝道右轉比例必須在 0–100%"),
            (|t| t.frontage_onramp_pct = 101, "平面側車道直行上國道比例"),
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
        for p in [0, 100] {
            let mut t = ok();
            (t.offramp_right_pct, t.frontage_onramp_pct) = (p, p);
            t.validate().unwrap();
        }
    }

    #[test]
    fn 事件紀錄文字() {
        assert_eq!(
            TrafficSettings {
                random_pedestrians: false,
                ..ok()
            }
            .describe(),
            "現況、流量 150%、下匝道右轉 40%、平面側車道上國道 90%"
        );
        assert!(ok().describe().ends_with("、隨機行人"));
    }

    #[test]
    fn 車流設定_json_與_cbor_往返() {
        let json = serde_json::to_string(&ok()).unwrap();
        assert!(json.contains(r#""layout":"before""#), "{json}");
        assert_eq!(
            serde_json::from_str::<TrafficSettings>(&json).unwrap(),
            ok()
        );
        let mut buf = Vec::new();
        minicbor::encode(ok(), &mut buf).unwrap();
        assert_eq!(minicbor::decode::<TrafficSettings>(&buf).unwrap(), ok());
    }

    #[test]
    fn 配時設定的合法與不合法範圍() {
        TimingSetting::default().validate(10).unwrap();
        let base = TimingSetting::default();
        for (t, expect) in [
            (
                TimingSetting {
                    fixed_green_s: 10,
                    ..base
                },
                "固定配時",
            ),
            (
                TimingSetting {
                    fixed_green_s: 65,
                    ..base
                },
                "固定配時",
            ),
            (
                TimingSetting {
                    fixed_green_s: 32,
                    ..base
                },
                "5 秒",
            ),
            (
                TimingSetting {
                    smart_max_green_s: 20,
                    ..base
                },
                "智慧配時",
            ),
            (
                TimingSetting {
                    smart_max_green_s: 95,
                    ..base
                },
                "智慧配時",
            ),
            (
                TimingSetting {
                    smart_max_green_s: 65,
                    ..base
                },
                "10 秒",
            ),
            (
                TimingSetting {
                    fixed_offset_s: 65,
                    ..base
                },
                "相位差必須在 0–60 秒",
            ),
            (
                TimingSetting {
                    fixed_offset_s: 12,
                    ..base
                },
                "5 秒為間隔",
            ),
        ] {
            let err = t.validate(10).unwrap_err();
            assert!(err.contains(expect), "{err}");
        }
        for o in [0, 5, 10, 60] {
            TimingSetting {
                fixed_offset_s: o,
                ..base
            }
            .validate(10)
            .unwrap();
        }
        let err = TimingSetting {
            smart_max_green_s: 30,
            ..base
        }
        .validate(40)
        .unwrap_err();
        assert!(err.contains("最短綠燈"), "{err}");
    }

    #[test]
    fn 配時設定缺相位差欄位時用預設值() {
        let t: TimingSetting =
            serde_json::from_str(r#"{"fixed_green_s":30,"smart_max_green_s":60}"#).unwrap();
        assert_eq!(t.fixed_offset_s, 10);
        assert!(t.describe().contains("相位差 10 秒"));
    }
}
