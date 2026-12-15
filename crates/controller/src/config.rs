//! 設定：TOML 檔＋環境變數覆寫。
//!
//! - 設定檔路徑：環境變數 `SF_CONFIG`，沒設就找 `config/signalforge.toml`，都沒有就用預設值。
//! - 環境變數覆寫：`SF__區段__欄位=值`，例如 `SF__SERVER__BIND=0.0.0.0:8787`、`SF__SIM__SEED=42`。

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
    pub timing: TimingConfig,
    pub sim: SimSection,
    pub limits: LimitsConfig,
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
pub struct SimSection {
    /// 即時展示用的亂數種子。reset 後從同一顆種子重跑，彩排每次看到的車流都一樣。
    pub seed: u64,
    pub scenario: Scenario,
    pub mode: Mode,
    #[serde(flatten)]
    pub core: SimConfig,
}

impl Default for SimSection {
    fn default() -> Self {
        Self {
            seed: 20_261_222,
            scenario: Scenario::PeakAsymmetric,
            mode: Mode::Smart,
            core: SimConfig::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct LimitsConfig {
    /// 控制端點每個 IP 每分鐘可用的次數與瞬間上限。
    pub per_ip_per_minute: u32,
    pub per_ip_burst: u32,
    /// 救護車與情境切換的全站冷卻秒數。
    pub cooldown_s: u32,
    /// 保留多少秒的排隊歷史給折線圖。
    pub history_len: usize,
}

impl Default for LimitsConfig {
    fn default() -> Self {
        Self {
            per_ip_per_minute: 60,
            per_ip_burst: 10,
            cooldown_s: 20,
            history_len: 300,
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
        toml::Value::Table(table)
            .try_into()
            .context("設定內容不符合格式")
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
        assert_eq!(c.timing, TimingConfig::default());
        assert_eq!(c.timing.yellow_s, 3);
        assert_eq!(c.timing.all_red_s, 1);
        assert_eq!(c.timing.fixed_green_s, 30);
        assert_eq!(c.sim.core.discharge_headway_s, 2);
        assert_eq!(c.limits.cooldown_s, 20);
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
            [timing]
            fixed_green_s = 25
            [sim]
            seed = 7
            scenario = "off_peak_balanced"
            surge_duration_s = 45
        "#;
        let c = Config::from_toml(
            text,
            env(&[
                ("SF__SERVER__BIND", "0.0.0.0:8787"),
                ("SF__SIM__SEED", "42"),
                ("SF__TIMING__FIXED_MODE_AMBULANCE_PRIORITY", "true"),
                ("PATH", "不相干的變數"),
            ]),
        )
        .unwrap();
        assert_eq!(c.server.bind, "0.0.0.0:8787");
        assert_eq!(c.sim.seed, 42);
        assert_eq!(c.sim.scenario, Scenario::OffPeakBalanced);
        assert_eq!(c.sim.core.surge_duration_s, 45);
        assert_eq!(c.timing.fixed_green_s, 25);
        assert!(c.timing.fixed_mode_ambulance_priority);
    }
}
