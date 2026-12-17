//! 設定：TOML 檔＋環境變數覆寫。
//!
//! - 設定檔路徑：環境變數 `SF_CONFIG`，沒設就找 `config/signalforge.toml`，都沒有就用預設值。
//! - 環境變數覆寫：`SF__區段__欄位=值`，例如 `SF__SERVER__BIND=0.0.0.0:8787`、`SF__COAP__BIND=0.0.0.0:5684`。
//! - 管理 token 與 DTLS 金鑰不在這裡：由 `main.rs` 用 `--env-file`／`SF_ENV_FILE` 或環境變數 `SF_DTLS_*` 載入。

use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::Deserialize;
use signalforge_shared::sim::SimConfig;
use signalforge_shared::{Layout, Mode, Scenario};

use crate::machine::TimingConfig;

const ENV_PREFIX: &str = "SF__";

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Config {
    pub server: ServerConfig,
    pub coap: CoapConfig,
    pub timing: TimingConfig,
    pub sim: SimSection,
    pub limits: LimitsConfig,
    pub storage: StorageConfig,
    pub admin: AdminSection,
}

/// 本機存取被當成什麼身分。**只能降權不能升權**（預設就是最高的站長）：
/// 用來在測試站上實測操作員與訪客看到的畫面。環境變數：`SF__ADMIN__LOCAL_ROLE=operator`。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalRole {
    /// 站長（預設）。
    #[default]
    Owner,
    /// 操作員：本機也要當操作員看待。
    Operator,
    /// 訪客：本機也當成沒登入（`/api/control/*` 回 401、後台 404）。
    Anonymous,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct AdminSection {
    pub local_role: LocalRole,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct ServerConfig {
    /// 只綁本機：對外一律經 Cloudflare Tunnel，不直接開放區網。
    pub bind: String,
    /// 儀表板靜態檔（Trunk 的輸出目錄）。
    pub static_dir: PathBuf,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            bind: "127.0.0.1:8787".to_owned(),
            static_dir: PathBuf::from("crates/dashboard/dist"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct CoapConfig {
    /// 收感知層上報的 CoAP over DTLS 1.3（UDP）位址。
    ///
    /// 預設只綁本機，同一台電腦上的模擬器才連得進來。要讓區網裡的 Raspberry Pi 連進來，
    /// 由使用者改成 `0.0.0.0:5684`（並放行防火牆的 UDP 5684）；DTLS 雙向憑證指紋釘選仍然有效。
    pub bind: String,
}

impl Default for CoapConfig {
    fn default() -> Self {
        Self {
            bind: "127.0.0.1:5684".to_owned(),
        }
    }
}

/// controller 這一側的車流與幾何設定：啟動時的情境、模式、車道配置，以及模擬參數。
///
/// 即時模式的車流由感知層（Pi）模擬，這裡的參數給**對照實驗的批次模擬**與 `GET /api/geometry`
/// 用；即時模式以感知層回報的為準，兩邊不一致時 controller 記警告。
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct SimSection {
    /// 期望的情境；controller 是情境的權威，感知層回報的不同時會經下行指令改過來。
    pub scenario: Scenario,
    /// 啟動時的配時模式。
    pub mode: Mode,
    /// 啟動時的車道配置：現況（before）或改善後（after）。
    pub layout: Layout,
    /// 下匝道車輛右轉進中正一路的比例（0–100），其餘往平面道路。
    pub offramp_right_pct: u8,
    /// 平面側車道車輛直行上國道的比例（0–100）。
    pub frontage_onramp_pct: u8,
    /// 平面側車道不上國道的車裡，右轉的占比（0–1），其餘往平面道路。
    pub frontage_rest_right_share: f64,
    /// 中正一路進入與連接段過來的車，轉向平面道路的比例（0–1），其餘直行。
    pub eb_turn_share: f64,
    /// 下匝道直左車道的左轉比例（0–1，假設值，從直行的部分扣）。
    pub offramp_left_share: f64,
    /// 綠燈時每條車道每幾秒放行一輛。
    pub discharge_headway_s: u32,
    /// 右轉匯入動線的放行間隔：現況（匯入段短）與改善後（匯入段加長）。
    pub right_merge_headway_before_s: u32,
    pub right_merge_headway_after_s: u32,
    /// 現況：交織動線在對手來向也放行且有車時的放行間隔。
    pub weave_headway_s: u32,
    /// 改善後的行人觸動：右轉動線停止秒數（也給號誌狀態機用）。
    pub ped_hold_s: u8,
    /// 連接段行駛時間（秒）與每車道儲車量（台）。
    pub link_travel_s: u32,
    pub link_storage_per_lane: u32,
    /// 下匝道停等區每車道可停台數：現況（短）與改善後（加長）。**假設值**，沒有現場量測。
    pub ramp_storage_per_lane_before: u32,
    pub ramp_storage_per_lane_after: u32,
    /// 救護車從路線起點開到停止線的秒數（**假設值**，與連接段行駛時間同值）。
    pub ambulance_approach_s: u32,
    /// 突發壅塞的持續秒數與壅塞期間 W 下匝道每條車道的到達率（輛/秒）。
    pub surge_duration_s: u32,
    pub surge_lambda: f64,
}

impl Default for SimSection {
    fn default() -> Self {
        let sim = SimConfig::default();
        Self {
            scenario: Scenario::PeakAsymmetric,
            mode: Mode::Smart,
            layout: sim.layout,
            offramp_right_pct: sim.offramp_right_pct,
            frontage_onramp_pct: sim.frontage_onramp_pct,
            frontage_rest_right_share: sim.frontage_rest_right_share,
            eb_turn_share: sim.eb_turn_share,
            offramp_left_share: sim.offramp_left_share,
            discharge_headway_s: sim.discharge_headway_s,
            right_merge_headway_before_s: sim.right_merge_headway_before_s,
            right_merge_headway_after_s: sim.right_merge_headway_after_s,
            weave_headway_s: sim.weave_headway_s,
            ped_hold_s: sim.ped_hold_s,
            link_travel_s: sim.link_travel_s,
            link_storage_per_lane: sim.link_storage_per_lane,
            ramp_storage_per_lane_before: sim.ramp_storage_per_lane_before,
            ramp_storage_per_lane_after: sim.ramp_storage_per_lane_after,
            ambulance_approach_s: sim.ambulance_approach_s,
            surge_duration_s: sim.surge_duration_s,
            surge_lambda: sim.surge_lambda,
        }
    }
}

impl SimSection {
    /// 批次實驗與幾何用的模擬設定：這裡列的欄位用這裡的值，其餘（流量、隨機事件）用預設。
    pub fn sim_config(&self) -> SimConfig {
        SimConfig {
            layout: self.layout,
            offramp_right_pct: self.offramp_right_pct,
            frontage_onramp_pct: self.frontage_onramp_pct,
            frontage_rest_right_share: self.frontage_rest_right_share,
            eb_turn_share: self.eb_turn_share,
            offramp_left_share: self.offramp_left_share,
            discharge_headway_s: self.discharge_headway_s,
            right_merge_headway_before_s: self.right_merge_headway_before_s,
            right_merge_headway_after_s: self.right_merge_headway_after_s,
            weave_headway_s: self.weave_headway_s,
            ped_hold_s: self.ped_hold_s,
            link_travel_s: self.link_travel_s,
            link_storage_per_lane: self.link_storage_per_lane,
            ramp_storage_per_lane_before: self.ramp_storage_per_lane_before,
            ramp_storage_per_lane_after: self.ramp_storage_per_lane_after,
            ambulance_approach_s: self.ambulance_approach_s,
            surge_duration_s: self.surge_duration_s,
            surge_lambda: self.surge_lambda,
            ..SimConfig::default()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct StorageConfig {
    /// 實驗資料夾：`signalforge.db`（SQLite，WAL）與 `experiments/<編號>/` 匯出檔都放在這裡。
    /// 相對路徑以 controller 的工作目錄為準（在 repo 根目錄啟動時就是 `data/`，已被 gitignore）。
    pub data_dir: PathBuf,
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            data_dir: PathBuf::from("data"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct LimitsConfig {
    /// 控制端點每個 IP 每分鐘可用的次數與瞬間上限。
    pub per_ip_per_minute: u32,
    pub per_ip_burst: u32,
    /// 救護車、情境切換、重置、車流設定、配時設定的全站冷卻秒數（各自獨立計算）。
    pub cooldown_s: u32,
    /// 保留多少秒的排隊歷史給折線圖。
    pub history_len: usize,
    /// 模擬感知層斷線：持續秒數與全站冷卻秒數。
    pub outage_s: u32,
    pub outage_cooldown_s: u32,
}

impl Default for LimitsConfig {
    fn default() -> Self {
        Self {
            per_ip_per_minute: 60,
            per_ip_burst: 10,
            cooldown_s: 20,
            history_len: 300,
            outage_s: 10,
            outage_cooldown_s: 60,
        }
    }
}

impl Config {
    /// 號誌狀態機用的配時參數：`ped_hold_s` 以 `[sim]` 的為準（與感知層同一個值）。
    pub fn machine_timing(&self) -> TimingConfig {
        TimingConfig {
            ped_hold_s: self.sim.ped_hold_s,
            ..self.timing.clone()
        }
    }

    pub fn load() -> Result<Self> {
        let path = std::env::var_os("SF_CONFIG")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("config/signalforge.toml"));
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => {
                tracing::info!(path = %path.display(), "讀取設定檔");
                text
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                tracing::info!(path = %path.display(), "找不到設定檔，使用預設值");
                String::new()
            }
            Err(e) => return Err(e).with_context(|| format!("讀取 {}", path.display())),
        };
        Self::from_toml(&text, std::env::vars())
    }

    fn from_toml(text: &str, env: impl Iterator<Item = (String, String)>) -> Result<Self> {
        let mut table: toml::Table = text.parse().context("設定檔不是合法的 TOML")?;
        for (key, value) in env {
            let Some(rest) = key.strip_prefix(ENV_PREFIX) else {
                continue;
            };
            let path: Vec<String> = rest.split("__").map(str::to_lowercase).collect();
            set_path(&mut table, &path, parse_value(&value));
        }
        let cfg: Self = toml::Value::Table(table)
            .try_into()
            .context("設定內容不符合格式")?;
        cfg.sim
            .sim_config()
            .validate()
            .map_err(|e| anyhow::anyhow!("[sim] 設定不合法：{e}"))?;
        cfg.timing
            .validate()
            .map_err(|e| anyhow::anyhow!("[timing] 設定不合法：{e}"))?;
        Ok(cfg)
    }
}

/// 環境變數的值先當 TOML 解析（數字、布林），解析不了就當字串。
fn parse_value(raw: &str) -> toml::Value {
    format!("v = {raw}")
        .parse::<toml::Table>()
        .ok()
        .and_then(|mut t| t.remove("v"))
        .unwrap_or_else(|| toml::Value::String(raw.to_owned()))
}

fn set_path(table: &mut toml::Table, path: &[String], value: toml::Value) {
    match path {
        [] => {}
        [leaf] => {
            table.insert(leaf.clone(), value);
        }
        [head, rest @ ..] => {
            let entry = table
                .entry(head.clone())
                .or_insert_with(|| toml::Value::Table(toml::Table::new()));
            if let toml::Value::Table(inner) = entry {
                set_path(inner, rest, value);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> impl Iterator<Item = (String, String)> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect::<Vec<_>>()
            .into_iter()
    }

    #[test]
    fn 空設定用預設值_即規格定案值() {
        let c = Config::from_toml("", env(&[])).unwrap();
        assert_eq!(c.server.bind, "127.0.0.1:8787");
        assert_eq!(c.coap.bind, "127.0.0.1:5684", "CoAP 預設只綁本機");
        assert_eq!(c.sim.scenario, Scenario::PeakAsymmetric);
        assert_eq!(c.sim.mode, Mode::Smart);
        assert_eq!(c.timing, TimingConfig::default());
        assert_eq!(c.timing.yellow_s, 3);
        assert_eq!(c.timing.all_red_s, 1);
        assert_eq!(c.timing.fixed_green_s, 30);
        assert_eq!(c.timing.fixed_left_green_s, 15);
        assert_eq!(c.limits.cooldown_s, 20);
        assert_eq!(c.storage.data_dir, PathBuf::from("data"));
        assert_eq!(c.sim.layout, Layout::After);
        assert_eq!(
            (c.sim.offramp_right_pct, c.sim.frontage_onramp_pct),
            (60, 75)
        );
        assert_eq!((c.sim.link_travel_s, c.sim.link_storage_per_lane), (8, 18));
        assert_eq!(c.timing.fixed_offset_s, 10);
        assert_eq!(c.timing.link_priority_ratio, 0.6);
        assert_eq!(c.timing.ramp_priority_ratio, 0.7);
        assert_eq!(
            (
                c.sim.ramp_storage_per_lane_before,
                c.sim.ramp_storage_per_lane_after,
                c.sim.ambulance_approach_s
            ),
            (9, 18, 8)
        );
        assert_eq!(c.timing.smart_max_green_s, 60);
    }

    #[test]
    fn 幾何與去向設定要通過驗證() {
        let ok = Config::from_toml(
            "[sim]\nlayout = \"before\"\nofframp_right_pct = 40\nlink_travel_s = 12\nlink_storage_per_lane = 6",
            env(&[]),
        )
        .unwrap();
        assert_eq!(ok.sim.sim_config().layout, Layout::Before);
        assert_eq!(ok.sim.sim_config().link_travel_s, 12);
        for bad in [
            "[sim]\nofframp_right_pct = 101",
            "[sim]\nfrontage_rest_right_share = 1.5",
            "[sim]\neb_turn_share = -0.1",
            "[sim]\nlink_travel_s = 0",
            "[sim]\nlink_storage_per_lane = 0",
            "[sim]\nweave_headway_s = 0",
            "[sim]\nramp_storage_per_lane_before = 0",
            "[sim]\nramp_storage_per_lane_after = 0",
            "[sim]\nambulance_approach_s = 500",
        ] {
            let err = Config::from_toml(bad, env(&[])).unwrap_err().to_string();
            assert!(err.contains("[sim]"), "{bad} → {err}");
        }
        for bad in [
            "[timing]\nsmart_max_green_s = 5",
            "[timing]\nlink_priority_ratio = 2.0",
            "[timing]\nramp_priority_ratio = 1.5",
            "[timing]\nfixed_green_s = 0",
        ] {
            let err = Config::from_toml(bad, env(&[])).unwrap_err().to_string();
            assert!(err.contains("[timing]"), "{bad} → {err}");
        }
        // 環境變數覆寫同樣要驗證
        assert!(Config::from_toml("", env(&[("SF__SIM__LINK_TRAVEL_S", "0")])).is_err());
        assert!(Config::from_toml("", env(&[("SF__SIM__LAYOUT", "\"middle\"")])).is_err());
        assert!(Config::from_toml("", env(&[("SF__SIM__LAYOUT", "before")])).is_ok());
    }

    #[test]
    fn 狀態機的行人停止秒數以_sim_為準() {
        let c = Config::from_toml("[sim]\nped_hold_s = 20", env(&[])).unwrap();
        assert_eq!(c.machine_timing().ped_hold_s, 20);
        assert_eq!(Config::default().machine_timing(), Config::default().timing);
    }

    #[test]
    fn 內附設定檔與程式預設值一致() {
        let shipped = include_str!("../../../config/signalforge.toml");
        let c = Config::from_toml(shipped, env(&[])).unwrap();
        assert_eq!(c, Config::default());
    }

    #[test]
    fn toml_與環境變數覆寫() {
        let text = r#"
            [server]
            bind = "127.0.0.1:9000"
            [coap]
            bind = "127.0.0.1:6000"
            [timing]
            fixed_green_s = 25
            [sim]
            scenario = "off_peak_balanced"
            mode = "fixed"
        "#;
        let c = Config::from_toml(
            text,
            env(&[
                ("SF__SERVER__BIND", "0.0.0.0:8787"),
                ("SF__COAP__BIND", "0.0.0.0:5684"),
                ("SF__TIMING__FIXED_MODE_AMBULANCE_PRIORITY", "true"),
                ("SF__STORAGE__DATA_DIR", "D:/tmp/sf-data"),
                ("PATH", "不相干的變數"),
            ]),
        )
        .unwrap();
        assert_eq!(c.server.bind, "0.0.0.0:8787");
        assert_eq!(c.coap.bind, "0.0.0.0:5684", "環境變數蓋過設定檔");
        assert_eq!(c.sim.scenario, Scenario::OffPeakBalanced);
        assert_eq!(c.sim.mode, Mode::Fixed);
        assert_eq!(c.timing.fixed_green_s, 25);
        assert!(c.timing.fixed_mode_ambulance_priority);
        assert_eq!(c.storage.data_dir, PathBuf::from("D:/tmp/sf-data"));
    }
}
