//! 設定：TOML 檔＋環境變數覆寫。
//!
//! - 設定檔路徑：環境變數 `SF_CONFIG`，沒設就找 `config/signalforge.toml`，都沒有就用預設值。
//! - 環境變數覆寫：`SF__區段__欄位=值`，例如 `SF__SERVER__BIND=0.0.0.0:8787`、`SF__COAP__BIND=0.0.0.0:5684`。
//! - 管理 token 與 DTLS 金鑰不在這裡：由 `main.rs` 用 `--env-file`／`SF_ENV_FILE` 或環境變數 `SF_DTLS_*` 載入。

use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::Deserialize;
use signalforge_shared::sim::SimConfig;
use signalforge_shared::{Mode, Scenario};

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

/// controller 這一側還用得到的展示設定。車流模擬本身（種子、放行間隔等）在感知層模擬器那邊；
/// 這裡的車道與轉向設定給**對照實驗的批次模擬**用，即時模式以感知層回報的為準（不一致時記警告）。
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct SimSection {
    /// 期望的情境；controller 是情境的權威，感知層回報的不同時會經下行指令改過來。
    pub scenario: Scenario,
    /// 啟動時的配時模式。
    pub mode: Mode,
    /// 每個來向有幾條車道（1–3）。每軸車道數 = 2 × 這個值。
    pub lanes_per_approach: u8,
    /// 左轉、右轉車占比（0–1，相加須小於 1），其餘直行。
    pub turn_left: f64,
    pub turn_right: f64,
    /// 許可式左轉：對向還有直行或右轉車在排隊時，左轉車的放行間隔（秒）。
    pub left_turn_headway_s: u32,
}

impl Default for SimSection {
    fn default() -> Self {
        let sim = SimConfig::default();
        Self {
            scenario: Scenario::PeakAsymmetric,
            mode: Mode::Smart,
            lanes_per_approach: sim.lanes_per_approach,
            turn_left: sim.turn_left,
            turn_right: sim.turn_right,
            left_turn_headway_s: sim.left_turn_headway_s,
        }
    }
}

impl SimSection {
    /// 批次實驗用的車流設定：車道與轉向用這裡的值，其餘用預設。
    pub fn sim_config(&self) -> SimConfig {
        SimConfig {
            lanes_per_approach: self.lanes_per_approach,
            turn_left: self.turn_left,
            turn_right: self.turn_right,
            left_turn_headway_s: self.left_turn_headway_s,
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
        assert_eq!(c.limits.cooldown_s, 20);
        assert_eq!(c.storage.data_dir, PathBuf::from("data"));
        assert_eq!(c.sim.lanes_per_approach, 2);
        assert_eq!((c.sim.turn_left, c.sim.turn_right), (0.20, 0.15));
        assert_eq!(c.sim.left_turn_headway_s, 4);
    }

    #[test]
    fn 車道與轉向設定要通過驗證() {
        let ok = Config::from_toml(
            "[sim]\nlanes_per_approach = 3\nturn_left = 0.1\nturn_right = 0.3",
            env(&[]),
        )
        .unwrap();
        assert_eq!(ok.sim.sim_config().lanes_per_approach, 3);
        for bad in [
            "[sim]\nlanes_per_approach = 4",
            "[sim]\nlanes_per_approach = 0",
            "[sim]\nturn_left = 0.7\nturn_right = 0.3",
            "[sim]\nturn_left = -0.1",
            "[sim]\nturn_right = 1.5",
        ] {
            let err = Config::from_toml(bad, env(&[])).unwrap_err().to_string();
            assert!(err.contains("[sim]"), "{bad} → {err}");
        }
        // 環境變數覆寫同樣要驗證
        assert!(Config::from_toml("", env(&[("SF__SIM__LANES_PER_APPROACH", "9")])).is_err());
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
