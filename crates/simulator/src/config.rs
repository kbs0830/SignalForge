//! 模擬器設定：全部走環境變數（Pi 上由 systemd 的 `EnvironmentFile=` 提供），
//! 開發時可以用 `--env-file <路徑>`（或 `SF_ENV_FILE`）指到同一種格式的檔案。
//!
//! | 變數 | 預設 | 說明 |
//! |---|---|---|
//! | `SF_SIM_SERVER` | `127.0.0.1:5684` | controller 的 CoAP（UDP）位址，`ip:port` |
//! | `SF_SIM_SEED` | `20261222` | 車流亂數種子 |
//! | `SF_SIM_SCENARIO` | `peak_asymmetric` | 啟動時的情境（之後以 controller 下行指令為準） |
//! | `SF_SIM_LANES` | `2` | 每個來向的車道數（1–3） |
//! | `SF_SIM_TURN_LEFT`／`SF_SIM_TURN_RIGHT` | `0.20`／`0.15` | 左轉、右轉車占比（0–1，相加須小於 1） |
//! | `SF_SIM_LEFT_HEADWAY_S` | `4` | 許可式左轉：對向有直行或右轉車在排隊時，左轉車的放行間隔（秒） |
//! | `SF_DTLS_CERT_B64`／`SF_DTLS_KEY_B64`／`SF_DTLS_PEER_SHA256` | 無 | DTLS 身分與 controller 指紋（只讀 env 檔或環境變數，必填） |
//!
//! 其餘模擬參數（放行間隔、突發壅塞等）用 [`SimConfig::default`]。車道與轉向設定會經健康回報告訴 controller，
//! 與 controller 自己的 `[sim]` 設定不同時它會記警告（即時模式以這裡的為準）。

use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::{Context, Result, anyhow, bail};
use signalforge_shared::Scenario;
use signalforge_shared::sim::SimConfig;

pub const ENV_SERVER: &str = "SF_SIM_SERVER";
pub const ENV_SEED: &str = "SF_SIM_SEED";
pub const ENV_SCENARIO: &str = "SF_SIM_SCENARIO";
pub const ENV_LANES: &str = "SF_SIM_LANES";
pub const ENV_TURN_LEFT: &str = "SF_SIM_TURN_LEFT";
pub const ENV_TURN_RIGHT: &str = "SF_SIM_TURN_RIGHT";
pub const ENV_LEFT_HEADWAY: &str = "SF_SIM_LEFT_HEADWAY_S";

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
        if let Some(raw) = get(ENV_LANES) {
            cfg.sim.lanes_per_approach = raw
                .trim()
                .parse()
                .map_err(|_| anyhow!("{ENV_LANES} 需為 1–3 的整數，目前是 {raw:?}"))?;
        }
        for (name, field) in [
            (ENV_TURN_LEFT, &mut cfg.sim.turn_left),
            (ENV_TURN_RIGHT, &mut cfg.sim.turn_right),
        ] {
            if let Some(raw) = get(name) {
                *field = raw
                    .trim()
                    .parse()
                    .map_err(|_| anyhow!("{name} 需為 0–1 的小數，目前是 {raw:?}"))?;
            }
        }
        if let Some(raw) = get(ENV_LEFT_HEADWAY) {
            cfg.sim.left_turn_headway_s = raw
                .trim()
                .parse()
                .map_err(|_| anyhow!("{ENV_LEFT_HEADWAY} 需為正整數秒，目前是 {raw:?}"))?;
        }
        cfg.sim
            .validate()
            .map_err(|e| anyhow!("車道與轉向設定不合法（{ENV_LANES}、{ENV_TURN_LEFT}、{ENV_TURN_RIGHT}、{ENV_LEFT_HEADWAY}）：{e}"))?;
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
    fn 車道與轉向可以覆寫_不合法的被拒() {
        let cfg = SimulatorConfig::from_lookup(lookup(&[
            (ENV_LANES, "3"),
            (ENV_TURN_LEFT, "0.1"),
            (ENV_TURN_RIGHT, "0.25"),
            (ENV_LEFT_HEADWAY, "5"),
        ]))
        .unwrap();
        assert_eq!(cfg.sim.lanes_per_approach, 3);
        assert_eq!((cfg.sim.turn_left, cfg.sim.turn_right), (0.1, 0.25));
        assert_eq!(cfg.sim.left_turn_headway_s, 5);
        for (name, bad) in [
            (ENV_LANES, "4"),
            (ENV_LANES, "x"),
            (ENV_TURN_LEFT, "1.2"),
            (ENV_TURN_RIGHT, "abc"),
            (ENV_LEFT_HEADWAY, "0"),
        ] {
            let err = SimulatorConfig::from_lookup(lookup(&[(name, bad)]))
                .unwrap_err()
                .to_string();
            assert!(err.contains(name), "{name}={bad} → {err}");
        }
        // 左轉＋右轉不得 ≥ 1
        let err = SimulatorConfig::from_lookup(lookup(&[
            (ENV_TURN_LEFT, "0.6"),
            (ENV_TURN_RIGHT, "0.5"),
        ]))
        .unwrap_err()
        .to_string();
        assert!(err.contains("小於 1"), "{err}");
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
