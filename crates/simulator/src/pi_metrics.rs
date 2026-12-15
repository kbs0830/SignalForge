//! Raspberry Pi 的主機數值：只讀 sysfs／procfs 與 fr24feed 的本機監看頁，**不呼叫 `vcgencmd`**
//! （systemd 服務有沙箱，也不該 fork 外部程式）。
//!
//! - 每個讀取都容錯：檔案不存在、格式不對就是 `None`，不 panic。
//! - 路徑掛在可注入的根目錄底下（正式用 `/`），測試用暫存資料夾假造內容。
//! - 全部是阻塞式 I/O，在 tokio 裡請用 `spawn_blocking` 呼叫。
//! - 欄位都是整數（溫度用 0.1°C、記憶體用 MB、負載乘 100），方便之後直接放進 CBOR。

use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::Value;
use signalforge_shared::pi::{PiHealth, RadarHealth};

/// fr24feed 本機監看頁的位址（只在本機）。
pub const RADAR_MONITOR_ADDR: &str = "127.0.0.1:8754";
/// 讀雷達監看頁的整體逾時。
const RADAR_TIMEOUT: Duration = Duration::from_secs(1);
/// 監看頁回應的上限（位元組），避免被灌爆。
const RADAR_MAX_BYTES: usize = 64 * 1024;

/// 一次讀取的結果。每個欄位讀不到就是 `None`。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PiMetrics {
    /// SoC 溫度，單位 0.1°C（`thermal_zone0`）。
    pub temp_c10: Option<i32>,
    /// `get_throttled` 位元旗標（原始值）。
    pub throttled: Option<u32>,
    /// `rpi_volt` 的欠壓警報（`in0_lcrit_alarm`）。
    pub undervolt_alarm: Option<bool>,
    /// ARM 目前時脈，MHz。
    pub arm_mhz: Option<u32>,
    /// 1／5／15 分鐘平均負載乘 100（`0.52` → 52）。
    pub load_x100: Option<[u32; 3]>,
    /// 記憶體總量，MB。
    pub mem_total_mb: Option<u32>,
    /// 可用記憶體（`MemAvailable`），MB。
    pub mem_avail_mb: Option<u32>,
    /// 開機至今，秒。
    pub uptime_s: Option<u32>,
    /// wlan0 的 link quality（驅動回報的原始值，通常 0–70）。
    pub wifi_link: Option<u32>,
    /// wlan0 的訊號強度，dBm（負值）。
    pub wifi_dbm: Option<i32>,
    /// fr24feed 的狀態；連不上監看頁就是 `None`。
    pub radar: Option<RadarStatus>,
}

/// fr24feed `monitor.json` 的精簡摘要。**不含 `fr24key` 等任何識別資訊**。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RadarStatus {
    /// `feed_status == "connected"`。
    pub feed_connected: bool,
    /// 接收器（DVB-T 棒）是否連著：`rx_connected` 不是 0。
    pub rx_connected: Option<bool>,
    /// 目前追蹤的飛機數（`feed_num_ac_tracked`）。
    pub aircraft_tracked: Option<u32>,
    /// 卡在關機中（`shutdown == "yes"`）。
    pub shutdown_stuck: Option<bool>,
}

/// `get_throttled` 的位元定義：解碼與中文說明在 `signalforge-shared`（controller 端的後台也要用）。
pub use signalforge_shared::pi::ThrottleFlags;

impl PiMetrics {
    /// 轉成 CBOR 上報用的 [`PiHealth`]（欄位一一對應，缺值照舊是 `None`）。
    pub fn to_wire(&self) -> PiHealth {
        PiHealth {
            temp_c10: self.temp_c10,
            throttled: self.throttled,
            undervolt_alarm: self.undervolt_alarm,
            arm_mhz: self.arm_mhz,
            load_x100: self.load_x100,
            mem_total_mb: self.mem_total_mb,
            mem_avail_mb: self.mem_avail_mb,
            uptime_s: self.uptime_s,
            wifi_link: self.wifi_link,
            wifi_dbm: self.wifi_dbm,
            radar: self.radar.as_ref().map(|r| RadarHealth {
                feed_connected: r.feed_connected,
                rx_connected: r.rx_connected,
                aircraft_tracked: r.aircraft_tracked,
                shutdown_stuck: r.shutdown_stuck,
            }),
        }
    }
}

/// 讀全部數值（含雷達）。`root` 正式用 `/`；`radar` 為 `None` 就不讀雷達。
pub fn read_all(root: &Path, radar: Option<SocketAddr>) -> PiMetrics {
    let mut m = read_system(root);
    if let Some(addr) = radar {
        m.radar = read_radar(addr, RADAR_TIMEOUT);
    }
    m
}

/// 只讀 sysfs／procfs（不含雷達）。
pub fn read_system(root: &Path) -> PiMetrics {
    let p = |rel: &str| root.join(rel);
    let text = |rel: &str| fs::read_to_string(p(rel)).ok();

    let (wifi_link, wifi_dbm) = text("proc/net/wireless")
        .and_then(|t| parse_wireless(&t, "wlan0"))
        .map_or((None, None), |(l, d)| (Some(l), d));
    let (mem_total_mb, mem_avail_mb) = text("proc/meminfo")
        .map(|t| parse_meminfo(&t))
        .unwrap_or_default();

    PiMetrics {
        temp_c10: text("sys/class/thermal/thermal_zone0/temp").and_then(|t| parse_temp_c10(&t)),
        throttled: text("sys/devices/platform/soc/soc:firmware/get_throttled")
            .and_then(|t| parse_hex_u32(&t)),
        undervolt_alarm: read_undervolt_alarm(root),
        arm_mhz: text("sys/devices/system/cpu/cpu0/cpufreq/scaling_cur_freq")
            .and_then(|t| t.trim().parse::<u64>().ok())
            .and_then(|khz| u32::try_from(khz / 1000).ok()),
        load_x100: text("proc/loadavg").and_then(|t| parse_loadavg(&t)),
        mem_total_mb,
        mem_avail_mb,
        uptime_s: text("proc/uptime").and_then(|t| parse_uptime(&t)),
        wifi_link,
        wifi_dbm,
        radar: None,
    }
}

/// `/sys/class/hwmon/hwmon*/` 裡 `name` 為 `rpi_volt` 的那個的 `in0_lcrit_alarm`。
fn read_undervolt_alarm(root: &Path) -> Option<bool> {
    let dir = root.join("sys/class/hwmon");
    for entry in fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        let is_volt = fs::read_to_string(path.join("name")).is_ok_and(|n| n.trim() == "rpi_volt");
        if !is_volt {
            continue;
        }
        let v = fs::read_to_string(path.join("in0_lcrit_alarm")).ok()?;
        return match v.trim() {
            "0" => Some(false),
            "1" => Some(true),
            _ => None,
        };
    }
    None
}

fn parse_temp_c10(s: &str) -> Option<i32> {
    // 內容是毫度（52300 = 52.3°C）
    let milli: i64 = s.trim().parse().ok()?;
    i32::try_from(milli / 100).ok()
}

fn parse_hex_u32(s: &str) -> Option<u32> {
    let t = s.trim();
    let t = t
        .strip_prefix("0x")
        .or_else(|| t.strip_prefix("0X"))
        .unwrap_or(t);
    u32::from_str_radix(t, 16).ok()
}

fn parse_loadavg(s: &str) -> Option<[u32; 3]> {
    let mut it = s.split_whitespace();
    let mut out = [0u32; 3];
    for slot in &mut out {
        let v: f64 = it.next()?.parse().ok()?;
        if !v.is_finite() || v < 0.0 {
            return None;
        }
        *slot = (v * 100.0).round() as u32;
    }
    Some(out)
}

/// 回 (MemTotal MB, MemAvailable MB)。
fn parse_meminfo(s: &str) -> (Option<u32>, Option<u32>) {
    let field = |name: &str| -> Option<u32> {
        let line = s.lines().find(|l| l.starts_with(name))?;
        let kb: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
        u32::try_from(kb / 1024).ok()
    };
    (field("MemTotal:"), field("MemAvailable:"))
}

fn parse_uptime(s: &str) -> Option<u32> {
    let secs: f64 = s.split_whitespace().next()?.parse().ok()?;
    (secs.is_finite() && secs >= 0.0).then_some(secs as u32)
}

/// `/proc/net/wireless`：每行 `wlan0: 0000   54.  -56.  -256 ...`。
/// 回 (link quality, 訊號 dBm)。訊號欄位若不是負值（部分驅動回 0–255 的原始值）就當作沒有。
fn parse_wireless(s: &str, iface: &str) -> Option<(u32, Option<i32>)> {
    for line in s.lines() {
        let Some((name, rest)) = line.split_once(':') else {
            continue;
        };
        if name.trim() != iface {
            continue;
        }
        let mut it = rest.split_whitespace();
        let _status = it.next()?;
        let num = |t: &str| t.trim_end_matches('.').parse::<i32>().ok();
        let link = u32::try_from(num(it.next()?)?).ok()?;
        let dbm = it.next().and_then(num).filter(|d| *d < 0);
        return Some((link, dbm));
    }
    None
}

/// 讀 fr24feed 的 `monitor.json`：手寫 HTTP/1.0 GET，整體逾時 `timeout`。連不上或格式不對回 `None`。
pub fn read_radar(addr: SocketAddr, timeout: Duration) -> Option<RadarStatus> {
    let deadline = Instant::now() + timeout;
    let mut stream = TcpStream::connect_timeout(&addr, timeout).ok()?;
    stream.set_write_timeout(Some(timeout)).ok()?;
    stream
        .write_all(b"GET /monitor.json HTTP/1.0\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
        .ok()?;

    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let left = deadline.checked_duration_since(Instant::now())?;
        stream
            .set_read_timeout(Some(left.max(Duration::from_millis(1))))
            .ok()?;
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() > RADAR_MAX_BYTES {
                    return None;
                }
            }
            Err(_) => return None,
        }
    }
    parse_radar_response(&buf)
}

fn parse_radar_response(raw: &[u8]) -> Option<RadarStatus> {
    let sep = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&raw[..sep]).ok()?;
    let status_ok = head
        .lines()
        .next()
        .is_some_and(|l| l.split_whitespace().nth(1) == Some("200"));
    if !status_ok {
        return None;
    }
    let v: Value = serde_json::from_slice(&raw[sep + 4..]).ok()?;
    parse_monitor_json(&v)
}

/// 數字或字串都吃（fr24feed 的值常是字串）。
fn as_u32(v: &Value) -> Option<u32> {
    match v {
        Value::Number(n) => n.as_u64().and_then(|n| u32::try_from(n).ok()),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn parse_monitor_json(v: &Value) -> Option<RadarStatus> {
    let feed_status = v.get("feed_status")?.as_str()?;
    Some(RadarStatus {
        feed_connected: feed_status.eq_ignore_ascii_case("connected"),
        rx_connected: v.get("rx_connected").and_then(as_u32).map(|n| n != 0),
        aircraft_tracked: v.get("feed_num_ac_tracked").and_then(as_u32),
        shutdown_stuck: v
            .get("shutdown")
            .and_then(Value::as_str)
            .map(|s| s.eq_ignore_ascii_case("yes")),
    })
}

/// 預設根目錄（`/`）。
pub fn default_root() -> PathBuf {
    PathBuf::from("/")
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::thread;

    use super::*;

    /// 暫存資料夾（測試結束自動刪）。
    struct Tmp(PathBuf);

    impl Tmp {
        fn new() -> Self {
            static N: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "sf-pi-metrics-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::SeqCst)
            ));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        /// Windows 的檔名不能有 `:`（`soc:firmware`），那條路徑只在 Unix 上假造，Windows 上略過。
        fn write(&self, rel: &str, content: &str) {
            if cfg!(windows) && rel.contains(':') {
                return;
            }
            let p = self.0.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, content).unwrap();
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn reads_everything_from_fake_root() {
        let t = Tmp::new();
        t.write("sys/class/thermal/thermal_zone0/temp", "55832\n");
        t.write(
            "sys/devices/platform/soc/soc:firmware/get_throttled",
            "50005\n",
        );
        t.write("sys/class/hwmon/hwmon0/name", "cpu_thermal\n");
        t.write("sys/class/hwmon/hwmon1/name", "rpi_volt\n");
        t.write("sys/class/hwmon/hwmon1/in0_lcrit_alarm", "1\n");
        t.write(
            "sys/devices/system/cpu/cpu0/cpufreq/scaling_cur_freq",
            "1200000\n",
        );
        t.write("proc/loadavg", "1.15 0.98 0.70 2/150 4321\n");
        t.write(
            "proc/meminfo",
            "MemTotal:         947460 kB\nMemFree:          100000 kB\nMemAvailable:     512000 kB\n",
        );
        t.write("proc/uptime", "3600.55 7000.10\n");
        t.write(
            "proc/net/wireless",
            "Inter-| sta-|   Quality        |   Discarded packets               | Missed | WE\n \
             face | tus | link level noise |  nwid  crypt   frag  retry   misc | beacon | 22\n \
             wlan0: 0000   54.  -56.  -256        0      0      0      0      0        0\n",
        );
        let m = read_system(&t.0);
        assert_eq!(m.temp_c10, Some(558));
        assert_eq!(m.throttled, cfg!(unix).then_some(0x50005));
        assert_eq!(m.undervolt_alarm, Some(true));
        assert_eq!(m.arm_mhz, Some(1200));
        assert_eq!(m.load_x100, Some([115, 98, 70]));
        assert_eq!(m.mem_total_mb, Some(925));
        assert_eq!(m.mem_avail_mb, Some(500));
        assert_eq!(m.uptime_s, Some(3600));
        assert_eq!(m.wifi_link, Some(54));
        assert_eq!(m.wifi_dbm, Some(-56));
        assert_eq!(m.radar, None);
    }

    #[test]
    fn missing_files_give_none_without_panic() {
        let t = Tmp::new();
        assert_eq!(read_system(&t.0), PiMetrics::default());
        // 根目錄不存在也一樣
        assert_eq!(
            read_system(Path::new("/definitely/not/here/sf")),
            PiMetrics::default()
        );
    }

    #[test]
    fn garbage_content_gives_none() {
        let t = Tmp::new();
        t.write("sys/class/thermal/thermal_zone0/temp", "hot\n");
        t.write("sys/devices/platform/soc/soc:firmware/get_throttled", "zzz");
        t.write("sys/class/hwmon/hwmon0/name", "rpi_volt");
        t.write("sys/class/hwmon/hwmon0/in0_lcrit_alarm", "maybe");
        t.write("sys/devices/system/cpu/cpu0/cpufreq/scaling_cur_freq", "");
        t.write("proc/loadavg", "x y");
        t.write("proc/meminfo", "MemTotal: lots kB\n");
        t.write("proc/uptime", "-5 0");
        t.write("proc/net/wireless", "wlan0: oops\n");
        assert_eq!(read_system(&t.0), PiMetrics::default());
    }

    #[test]
    fn undervolt_alarm_needs_rpi_volt_hwmon() {
        let t = Tmp::new();
        t.write("sys/class/hwmon/hwmon0/name", "cpu_thermal\n");
        t.write("sys/class/hwmon/hwmon0/in0_lcrit_alarm", "1\n");
        assert_eq!(read_undervolt_alarm(&t.0), None);
        t.write("sys/class/hwmon/hwmon3/name", "rpi_volt\n");
        t.write("sys/class/hwmon/hwmon3/in0_lcrit_alarm", "0\n");
        assert_eq!(read_undervolt_alarm(&t.0), Some(false));
    }

    #[test]
    fn throttle_flags_decode() {
        let f = ThrottleFlags::decode(0x50005);
        assert!(f.under_voltage_now && f.throttled_now);
        assert!(f.under_voltage_past && f.throttled_past);
        assert!(!f.freq_capped_now && !f.soft_temp_limit_now);
        assert!(!f.freq_capped_past && !f.soft_temp_limit_past);
        assert!(f.any_now());
        assert_eq!(
            f.describe(),
            vec!["目前欠壓", "目前降頻", "曾經欠壓", "曾經降頻"]
        );

        // 只有「曾經降頻」（例如 0x20000 是曾被限制頻率）
        let f = ThrottleFlags::decode(0x20000);
        assert!(f.freq_capped_past && !f.any_now());
        assert_eq!(f.describe(), vec!["曾經頻率受限"]);

        let f = ThrottleFlags::decode(0x8);
        assert!(f.soft_temp_limit_now);
        let f = ThrottleFlags::decode(0x80000);
        assert!(f.soft_temp_limit_past);

        assert_eq!(ThrottleFlags::decode(0), ThrottleFlags::default());
        assert!(ThrottleFlags::decode(0).describe().is_empty());
    }

    #[test]
    fn hex_parsing_accepts_prefix() {
        assert_eq!(parse_hex_u32("0x50005\n"), Some(0x50005));
        assert_eq!(parse_hex_u32("0"), Some(0));
        assert_eq!(parse_hex_u32(""), None);
    }

    #[test]
    fn wireless_ignores_other_interfaces_and_raw_signal() {
        let s = " wlan1: 0000   10.  -40.  -256\n wlan0: 0000   30.  200.  -256\n";
        assert_eq!(parse_wireless(s, "wlan0"), Some((30, None)));
        assert_eq!(parse_wireless(s, "wlan1"), Some((10, Some(-40))));
        assert_eq!(parse_wireless(s, "eth0"), None);
    }

    #[test]
    fn monitor_json_accepts_strings_and_numbers_and_hides_key() {
        let v: Value = serde_json::from_str(
            r#"{"feed_status":"connected","rx_connected":"1","feed_num_ac_tracked":"12",
                "shutdown":"no","fr24key":"SECRET"}"#,
        )
        .unwrap();
        let s = parse_monitor_json(&v).unwrap();
        assert_eq!(
            s,
            RadarStatus {
                feed_connected: true,
                rx_connected: Some(true),
                aircraft_tracked: Some(12),
                shutdown_stuck: Some(false),
            }
        );
        assert!(!format!("{s:?}").contains("SECRET"));

        let v: Value = serde_json::from_str(
            r#"{"feed_status":"disconnected","rx_connected":0,"feed_num_ac_tracked":0,"shutdown":"yes"}"#,
        )
        .unwrap();
        let s = parse_monitor_json(&v).unwrap();
        assert!(!s.feed_connected);
        assert_eq!(s.rx_connected, Some(false));
        assert_eq!(s.shutdown_stuck, Some(true));

        // 沒有 feed_status 就視為格式不對
        assert!(parse_monitor_json(&serde_json::json!({"a": 1})).is_none());
    }

    /// 起一個假的監看頁，回傳位址。
    fn fake_server(response: &'static [u8], delay: Duration) -> SocketAddr {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        thread::spawn(move || {
            if let Ok((mut s, _)) = l.accept() {
                let mut req = [0u8; 512];
                let _ = s.read(&mut req);
                thread::sleep(delay);
                let _ = s.write_all(response);
            }
        });
        addr
    }

    #[test]
    fn reads_radar_over_tcp() {
        let body = r#"{"feed_status":"connected","rx_connected":"1","feed_num_ac_tracked":"7"}"#;
        let resp: &'static [u8] = Box::leak(
            format!("HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n{body}")
                .into_bytes()
                .into_boxed_slice(),
        );
        let addr = fake_server(resp, Duration::ZERO);
        let r = read_radar(addr, Duration::from_secs(1)).unwrap();
        assert!(r.feed_connected);
        assert_eq!(r.aircraft_tracked, Some(7));
    }

    #[test]
    fn radar_failures_give_none() {
        // 連不上
        let closed = {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap()
        };
        assert_eq!(read_radar(closed, Duration::from_millis(300)), None);
        // 非 200
        let addr = fake_server(b"HTTP/1.0 404 Not Found\r\n\r\n{}", Duration::ZERO);
        assert_eq!(read_radar(addr, Duration::from_secs(1)), None);
        // 不是 JSON
        let addr = fake_server(b"HTTP/1.0 200 OK\r\n\r\nhello", Duration::ZERO);
        assert_eq!(read_radar(addr, Duration::from_secs(1)), None);
    }

    #[test]
    fn radar_slow_server_times_out() {
        let addr = fake_server(
            b"HTTP/1.0 200 OK\r\n\r\n{\"feed_status\":\"connected\"}",
            Duration::from_secs(3),
        );
        let t = Instant::now();
        assert_eq!(read_radar(addr, Duration::from_millis(400)), None);
        assert!(t.elapsed() < Duration::from_secs(2), "逾時要準時放棄");
    }

    #[test]
    fn 轉成上報用的欄位時缺值照舊是_none() {
        let empty = PiMetrics::default().to_wire();
        assert_eq!(empty, PiHealth::default());
        let m = PiMetrics {
            temp_c10: Some(523),
            throttled: None,
            load_x100: Some([52, 40, 31]),
            radar: Some(RadarStatus {
                feed_connected: true,
                rx_connected: Some(true),
                aircraft_tracked: Some(7),
                shutdown_stuck: None,
            }),
            ..Default::default()
        };
        let w = m.to_wire();
        assert_eq!(w.temp_c10, Some(523));
        assert_eq!(w.throttled, None, "沒有 get_throttled 檔就是 None，不是 0");
        assert_eq!(w.load_x100, Some([52, 40, 31]));
        let radar = w.radar.unwrap();
        assert!(radar.feed_connected);
        assert_eq!(radar.aircraft_tracked, Some(7));
    }
}
