//! Raspberry Pi 的主機數值：感知層經 `sensors/health`（CoAP over DTLS 1.3 ＋ CBOR）帶給 controller，
//! 只給後台看（不出現在任何公開 API）。
//!
//! 全部是整數、全部是 `Option`：讀不到就是 `None`，CBOR 不編碼這個欄位（map 裡缺值）。
//! 溫度用 0.1°C、記憶體用 MB、負載乘 100，與 `signalforge-simulator` 的 `pi_metrics` 一致。
//!
//! 欄位編號就是線上格式：只能往後加，不可重用或改號（見 [`crate::wire`]）。

use minicbor::{Decode, Encode};
use serde::{Deserialize, Serialize};

/// Pi 的主機數值（`HealthReport.pi`）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Encode, Decode)]
#[cbor(map)]
pub struct PiHealth {
    /// SoC 溫度，單位 0.1°C。
    #[n(0)]
    #[serde(default)]
    pub temp_c10: Option<i32>,
    /// `get_throttled` 位元旗標（原始值）；這台 Pi 沒有該檔時為 `None`（**不是 0**）。
    #[n(1)]
    #[serde(default)]
    pub throttled: Option<u32>,
    /// 欠壓警報（`rpi_volt` 的 `in0_lcrit_alarm`）。
    #[n(2)]
    #[serde(default)]
    pub undervolt_alarm: Option<bool>,
    /// ARM 目前時脈，MHz。
    #[n(3)]
    #[serde(default)]
    pub arm_mhz: Option<u32>,
    /// 1／5／15 分鐘平均負載乘 100。
    #[n(4)]
    #[serde(default)]
    pub load_x100: Option<[u32; 3]>,
    #[n(5)]
    #[serde(default)]
    pub mem_total_mb: Option<u32>,
    /// 可用記憶體（`MemAvailable`），MB。
    #[n(6)]
    #[serde(default)]
    pub mem_avail_mb: Option<u32>,
    /// 開機至今，秒。
    #[n(7)]
    #[serde(default)]
    pub uptime_s: Option<u32>,
    /// wlan0 的 link quality（驅動回報的原始值，通常 0–70）。
    #[n(8)]
    #[serde(default)]
    pub wifi_link: Option<u32>,
    /// wlan0 的訊號強度，dBm（負值）。
    #[n(9)]
    #[serde(default)]
    pub wifi_dbm: Option<i32>,
    /// FR24 雷達（fr24feed）的狀態；讀不到監看頁為 `None`。
    #[n(10)]
    #[serde(default)]
    pub radar: Option<RadarHealth>,
}

/// fr24feed 的精簡摘要。**不含 `fr24key` 等任何識別資訊**。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Encode, Decode)]
#[cbor(map)]
pub struct RadarHealth {
    /// feed 是否連線（`feed_status == "connected"`）。
    #[n(0)]
    pub feed_connected: bool,
    /// 接收器（DVB-T 棒）是否連著。
    #[n(1)]
    #[serde(default)]
    pub rx_connected: Option<bool>,
    /// 目前追蹤的飛機數。
    #[n(2)]
    #[serde(default)]
    pub aircraft_tracked: Option<u32>,
    /// 卡在關機中。
    #[n(3)]
    #[serde(default)]
    pub shutdown_stuck: Option<bool>,
}

/// `get_throttled` 的位元定義（Raspberry Pi 官方）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThrottleFlags {
    /// bit0：目前欠壓。
    pub under_voltage_now: bool,
    /// bit1：目前頻率被限制。
    pub freq_capped_now: bool,
    /// bit2：目前降頻。
    pub throttled_now: bool,
    /// bit3：目前達軟溫度上限。
    pub soft_temp_limit_now: bool,
    /// bit16：開機後曾欠壓。
    pub under_voltage_past: bool,
    /// bit17：開機後曾被限制頻率。
    pub freq_capped_past: bool,
    /// bit18：開機後曾降頻。
    pub throttled_past: bool,
    /// bit19：開機後曾達軟溫度上限。
    pub soft_temp_limit_past: bool,
}

impl ThrottleFlags {
    /// 解 `get_throttled` 的值。
    pub fn decode(raw: u32) -> Self {
        let bit = |n: u32| raw & (1 << n) != 0;
        Self {
            under_voltage_now: bit(0),
            freq_capped_now: bit(1),
            throttled_now: bit(2),
            soft_temp_limit_now: bit(3),
            under_voltage_past: bit(16),
            freq_capped_past: bit(17),
            throttled_past: bit(18),
            soft_temp_limit_past: bit(19),
        }
    }

    /// 中文說明，一個旗標一句；全部正常回空陣列。
    pub fn describe(&self) -> Vec<&'static str> {
        [
            (self.under_voltage_now, "目前欠壓"),
            (self.freq_capped_now, "目前頻率受限"),
            (self.throttled_now, "目前降頻"),
            (self.soft_temp_limit_now, "目前達軟溫度上限"),
            (self.under_voltage_past, "曾經欠壓"),
            (self.freq_capped_past, "曾經頻率受限"),
            (self.throttled_past, "曾經降頻"),
            (self.soft_temp_limit_past, "曾經達軟溫度上限"),
        ]
        .into_iter()
        .filter_map(|(on, text)| on.then_some(text))
        .collect()
    }

    /// 現在有沒有任何問題（bit0–3）。
    pub fn any_now(&self) -> bool {
        self.under_voltage_now
            || self.freq_capped_now
            || self.throttled_now
            || self.soft_temp_limit_now
    }
}
