//! 模擬器設定：全部走環境變數（Pi 上由 systemd 的 `EnvironmentFile=` 提供），
//! 開發時可以用 `--env-file <路徑>`（或 `SF_ENV_FILE`）指到同一種格式的檔案。
//!
//! | 變數 | 預設 | 說明 |
//! |---|---|---|
//! | `SF_SIM_SERVER` | `127.0.0.1:5684` | controller 的 CoAP（UDP）位址，`ip:port` |
//! | `SF_SIM_SEED` | `20261222` | 車流亂數種子 |
//! | `SF_SIM_SCENARIO` | `peak_asymmetric` | 啟動時的情境（之後以 controller 下行指令為準） |
//! | `SF_SIM_LAYOUT` | `after` | 啟動時的車道配置：`before`（現況）或 `after`（改善後）；連上 controller 後以它的下行指令為準 |
//! | `SF_SIM_LINK_TRAVEL_S` | `8` | 連接段行駛時間（秒） |
//! | `SF_SIM_LINK_STORAGE` | `9` | 連接段每車道儲車量（台） |
//! | `SF_DTLS_CERT_B64`／`SF_DTLS_KEY_B64`／`SF_DTLS_PEER_SHA256` | 無 | DTLS 身分與 controller 指紋（只讀 env 檔或環境變數，必填） |
//!
//! 其餘模擬參數（放行間隔、去向機率、突發壅塞等）用 [`SimConfig::default`]。車道配置與連接段參數會經健康回報告訴
//! controller，與 controller 自己的 `[sim]` 設定不同時它會記警告（即時模式以這裡的為準）。

use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::{Context, Result, anyhow, bail};
use signalforge_shared::sim::SimConfig;
use signalforge_shared::{Layout, Scenario};

pub const ENV_SERVER: &str = "SF_SIM_SERVER";
pub const ENV_SEED: &str = "SF_SIM_SEED";
pub const ENV_SCENARIO: &str = "SF_SIM_SCENARIO";
pub const ENV_LAYOUT: &str = "SF_SIM_LAYOUT";
pub const ENV_LINK_TRAVEL: &str = "SF_SIM_LINK_TRAVEL_S";
pub const ENV_LINK_STORAGE: &str = "SF_SIM_LINK_STORAGE";

const DEFAULT_SERVER: &str = "127.0.0.1:5684";
const DEFAULT_SEED: u64 = 20_261_222;

#[derive(Debug, Clone, PartialEq)]
pub struct SimulatorConfig {
    /// controller 的 CoAP over DTLS 位址。
    pub server: SocketAddr,
    pub seed: u64,
    /// 啟動時的情境。連上 controller 後它是權威，會經下行指令改過來。
    pub scenario: Scenario,
    pub sim: SimConfig,
}

impl Default for SimulatorConfig {
    fn default() -> Self {
        Self {
            server: DEFAULT_SERVER.parse().expect("預設位址合法"),
            seed: DEFAULT_SEED,
            scenario: Scenario::PeakAsymmetric,
            sim: SimConfig::default(),
        }
    }
}

impl SimulatorConfig {
    /// 由「名稱到值」的查詢函式建立；沒設的用預設值，設了但格式不對就回錯誤（指出是哪個變數）。
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let mut cfg = Self::default();
        if let Some(raw) = get(ENV_SERVER) {
            cfg.server = raw.trim().parse().map_err(|_| {
                anyhow!("{ENV_SERVER} 需為 ip:port（例如 192.168.1.10:5684），目前是 {raw:?}")
            })?;
        }
        if let Some(raw) = get(ENV_SEED) {
            cfg.seed = raw
                .trim()
                .parse()
                .map_err(|_| anyhow!("{ENV_SEED} 需為非負整數，目前是 {raw:?}"))?;
        }
        if let Some(raw) = get(ENV_SCENARIO) {
            cfg.scenario = parse_scenario(raw.trim()).ok_or_else(|| {
                anyhow!(
                    "{ENV_SCENARIO} 需為 peak_asymmetric、off_peak_balanced 或 surge，目前是 {raw:?}"
                )
            })?;
        }
        if let Some(raw) = get(ENV_LAYOUT) {
            cfg.sim.layout = match raw.trim() {
                "before" => Layout::Before,
                "after" => Layout::After,
                _ => bail!("{ENV_LAYOUT} 需為 before 或 after，目前是 {raw:?}"),
            };
        }
        for (name, field) in [
            (ENV_LINK_TRAVEL, &mut cfg.sim.link_travel_s),
            (ENV_LINK_STORAGE, &mut cfg.sim.link_storage_per_lane),
        ] {
            if let Some(raw) = get(name) {
                *field = raw
                    .trim()
                    .parse()
                    .map_err(|_| anyhow!("{name} 需為正整數，目前是 {raw:?}"))?;
            }
        }
        cfg.sim.validate().map_err(|e| {
            anyhow!("模擬設定不合法（{ENV_LAYOUT}、{ENV_LINK_TRAVEL}、{ENV_LINK_STORAGE}）：{e}")
        })?;
        Ok(cfg)
    }
}

fn parse_scenario(text: &str) -> Option<Scenario> {
    match text {
        "peak_asymmetric" => Some(Scenario::PeakAsymmetric),
        "off_peak_balanced" => Some(Scenario::OffPeakBalanced),
        "surge" => Some(Scenario::Surge),
        _ => None,
    }
}

/// 從命令列與 `SF_ENV_FILE` 找出環境檔路徑。命令列優先。
pub fn env_file_arg(
    args: impl IntoIterator<Item = String>,
    env_value: Option<&str>,
) -> Result<Option<PathBuf>> {
    let mut path = None;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == "--env-file" {
            let value = args.next().context("--env-file 後面要接檔案路徑")?;
            path = Some(PathBuf::from(value));
        } else if let Some(value) = arg.strip_prefix("--env-file=") {
            path = Some(PathBuf::from(value));
        } else {
            bail!("不認得的參數：{arg}（用法：signalforge-simulator [--env-file <路徑>]）");
        }
    }
    Ok(path.or_else(|| env_value.filter(|v| !v.is_empty()).map(PathBuf::from)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lookup<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| {
            pairs
                .iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| (*v).to_owned())
        }
    }

    #[test]
    fn 全部沒設就用預設值() {
        let cfg = SimulatorConfig::from_lookup(lookup(&[])).unwrap();
        assert_eq!(cfg, SimulatorConfig::default());
        assert_eq!(cfg.server, "127.0.0.1:5684".parse().unwrap());
        assert_eq!(cfg.seed, 20_261_222);
        assert_eq!(cfg.scenario, Scenario::PeakAsymmetric);
        assert_eq!(cfg.sim, SimConfig::default());
    }

    #[test]
    fn 三個變數都能覆寫() {
        let cfg = SimulatorConfig::from_lookup(lookup(&[
            (ENV_SERVER, "192.168.1.10:5684"),
            (ENV_SEED, " 42 "),
            (ENV_SCENARIO, "surge"),
        ]))
        .unwrap();
        assert_eq!(cfg.server, "192.168.1.10:5684".parse().unwrap());
        assert_eq!(cfg.seed, 42);
        assert_eq!(cfg.scenario, Scenario::Surge);
        let cfg =
            SimulatorConfig::from_lookup(lookup(&[(ENV_SCENARIO, "off_peak_balanced")])).unwrap();
        assert_eq!(cfg.scenario, Scenario::OffPeakBalanced);
    }

    #[test]
    fn 配置與連接段參數可以覆寫_不合法的被拒() {
        let cfg = SimulatorConfig::from_lookup(lookup(&[
            (ENV_LAYOUT, "before"),
            (ENV_LINK_TRAVEL, "12"),
            (ENV_LINK_STORAGE, "6"),
        ]))
        .unwrap();
        assert_eq!(cfg.sim.layout, Layout::Before);
        assert_eq!(cfg.sim.link_travel_s, 12);
        assert_eq!(cfg.sim.link_storage_per_lane, 6);
        for (name, bad) in [
            (ENV_LAYOUT, "middle"),
            (ENV_LINK_TRAVEL, "0"),
            (ENV_LINK_TRAVEL, "x"),
            (ENV_LINK_STORAGE, "0"),
            (ENV_LINK_STORAGE, "-3"),
        ] {
            let err = SimulatorConfig::from_lookup(lookup(&[(name, bad)]))
                .unwrap_err()
                .to_string();
            assert!(err.contains(name), "{name}={bad} → {err}");
        }
    }

    #[test]
    fn 格式不對的錯誤指出是哪個變數() {
        for (name, bad) in [
            (ENV_SERVER, "不是位址"),
            (ENV_SERVER, "192.168.1.10"),
            (ENV_SEED, "-1"),
            (ENV_SEED, "abc"),
            (ENV_SCENARIO, "rush_hour"),
        ] {
            let err = SimulatorConfig::from_lookup(lookup(&[(name, bad)]))
                .unwrap_err()
                .to_string();
            assert!(err.contains(name), "{err}");
        }
    }

    #[test]
    fn 環境檔參數_命令列優先_其次環境變數() {
        let args = |list: &[&str]| list.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(env_file_arg(args(&[]), None).unwrap(), None);
        assert_eq!(
            env_file_arg(args(&["--env-file", "a.env"]), Some("z.env")).unwrap(),
            Some(PathBuf::from("a.env"))
        );
        assert_eq!(
            env_file_arg(args(&["--env-file=b.env"]), None).unwrap(),
            Some(PathBuf::from("b.env"))
        );
        assert_eq!(
            env_file_arg(args(&[]), Some("c.env")).unwrap(),
            Some(PathBuf::from("c.env"))
        );
        assert!(env_file_arg(args(&["--env-file"]), None).is_err());
        assert!(env_file_arg(args(&["--nope"]), None).is_err());
    }
}
