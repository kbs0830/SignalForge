//! 桌機（controller 所在主機）的數值：背景取樣器，每 2 秒更新一次，`Arc` 共享最新快照。
//!
//! 刻意不回傳：主機名稱、任何路徑與命令列內容。`cloudflared` 只回「有沒有在跑」。
//! 取樣用專屬的 OS 執行緒（不佔 tokio 的 worker），取樣器被丟棄後該執行緒自行結束。

// 尚未接進路由；接線後移除。
#![allow(dead_code)]

use std::sync::{Arc, RwLock, Weak};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use sysinfo::{
    CpuRefreshKind, MemoryRefreshKind, Pid, ProcessRefreshKind, ProcessesToUpdate, System,
    UpdateKind,
};

/// 取樣間隔。
const SAMPLE_EVERY: Duration = Duration::from_secs(2);
/// 掃全部行程找 cloudflared 的間隔（比較貴，所以放慢：每 N 次取樣掃一次）。
const SCAN_EVERY_N_SAMPLES: u32 = 5;
/// 只看命令列含這段的 cloudflared（獨立的 SignalForge 隧道設定）。
const TUNNEL_MARK: &str = r"deploy\tunnel\cloudflared.yml";

/// controller 行程自己的數值。
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct ProcessSnapshot {
    /// CPU 使用率，佔「整台機器」的百分比（已除以邏輯核心數，範圍 0–100）。
    pub cpu_pct: f32,
    /// 常駐記憶體（RSS／工作集），位元組。
    pub rss_bytes: u64,
    /// 執行緒數。Windows 版的 sysinfo 不提供，此時為 `None`。
    pub threads: Option<u32>,
    /// controller 啟動至今（秒）。
    pub uptime_s: u64,
}

/// 一次取樣的結果。
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct HostSnapshot {
    /// 取樣時間（unix 毫秒）。0 表示還沒取樣過。
    pub sampled_at_unix_ms: u64,
    pub os_name: Option<String>,
    pub os_version: Option<String>,
    pub cpu_brand: Option<String>,
    /// 邏輯核心數。
    pub cpu_logical_cores: u32,
    pub cpu_physical_cores: Option<u32>,
    /// 整體 CPU 使用率（0–100）。
    pub cpu_usage_pct: f32,
    pub mem_total_bytes: u64,
    pub mem_used_bytes: u64,
    /// 系統開機時間（unix 秒）。
    pub boot_time_unix: Option<u64>,
    /// 系統開機至今（秒）。
    pub system_uptime_s: Option<u64>,
    pub process: ProcessSnapshot,
    /// 有沒有命令列含 `deploy\tunnel\cloudflared.yml` 的 cloudflared 行程。
    pub cloudflared_running: bool,
}

/// 背景取樣器。
pub struct HostMetrics {
    latest: RwLock<HostSnapshot>,
}

impl HostMetrics {
    /// 啟動取樣器：先同步取樣兩次（CPU 使用率要兩次才有意義，約 0.25 秒），
    /// 之後每 2 秒在背景更新。回傳時 [`Self::snapshot`] 已經有值。
    pub fn start() -> Arc<Self> {
        let started = Instant::now();
        let mut sampler = Sampler::new();
        sampler.sample(started, true);
        thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL + Duration::from_millis(50));
        let first = sampler.sample(started, true);

        let this = Arc::new(Self {
            latest: RwLock::new(first),
        });
        let weak: Weak<Self> = Arc::downgrade(&this);
        let spawned = thread::Builder::new()
            .name("host-metrics".into())
            .spawn(move || {
                let mut n = 0u32;
                loop {
                    thread::sleep(SAMPLE_EVERY);
                    n = n.wrapping_add(1);
                    let Some(me) = weak.upgrade() else { return };
                    let snap = sampler.sample(started, n.is_multiple_of(SCAN_EVERY_N_SAMPLES));
                    if let Ok(mut w) = me.latest.write() {
                        *w = snap;
                    }
                }
            });
        if let Err(e) = spawned {
            tracing::warn!("主機數值取樣執行緒啟動失敗：{e}");
        }
        this
    }

    /// 最新快照（複製一份）。
    pub fn snapshot(&self) -> HostSnapshot {
        self.latest.read().map(|g| g.clone()).unwrap_or_default()
    }
}

struct Sampler {
    sys: System,
    /// 專門掃 cloudflared 用，避免每 2 秒都讀全部行程的命令列。
    scan: System,
    pid: Option<Pid>,
    cloudflared: bool,
}

impl Sampler {
    fn new() -> Self {
        Self {
            sys: System::new().expect("sysinfo 初始化"),
            scan: System::new().expect("sysinfo 初始化"),
            pid: sysinfo::get_current_pid().ok(),
            cloudflared: false,
        }
    }

    fn sample(&mut self, started: Instant, scan_processes: bool) -> HostSnapshot {
        self.sys
            .refresh_cpu_specifics(CpuRefreshKind::nothing().with_usage());
        self.sys
            .refresh_memory_specifics(MemoryRefreshKind::nothing().with_ram());
        let logical = self.sys.cpus().len().max(1) as f32;

        let mut process = ProcessSnapshot {
            uptime_s: started.elapsed().as_secs(),
            ..ProcessSnapshot::default()
        };
        if let Some(pid) = self.pid {
            self.sys.refresh_processes_specifics(
                ProcessesToUpdate::Some(&[pid]),
                true,
                ProcessRefreshKind::nothing()
                    .with_cpu()
                    .with_memory()
                    .with_tasks(),
            );
            if let Some(p) = self.sys.process(pid) {
                process.cpu_pct = (p.cpu_usage() / logical).clamp(0.0, 100.0);
                process.rss_bytes = p.memory();
                process.threads = p.tasks().map(|t| t.len() as u32);
            }
        }

        if scan_processes {
            self.cloudflared = self.scan_cloudflared();
        }

        HostSnapshot {
            sampled_at_unix_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as u64),
            os_name: System::name().ok(),
            os_version: System::long_os_version()
                .or_else(|_| System::os_version())
                .ok(),
            cpu_brand: self
                .sys
                .cpus()
                .first()
                .map(|c| c.brand().trim().to_string())
                .filter(|b| !b.is_empty()),
            cpu_logical_cores: self.sys.cpus().len() as u32,
            cpu_physical_cores: System::physical_core_count().ok().map(|n| n as u32),
            cpu_usage_pct: self.sys.global_cpu_usage().clamp(0.0, 100.0),
            mem_total_bytes: self.sys.total_memory(),
            mem_used_bytes: self.sys.used_memory(),
            boot_time_unix: System::boot_time().ok(),
            system_uptime_s: System::uptime().ok(),
            process,
            cloudflared_running: self.cloudflared,
        }
    }

    fn scan_cloudflared(&mut self) -> bool {
        self.scan.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().with_cmd(UpdateKind::OnlyIfNotSet),
        );
        let mark = TUNNEL_MARK.to_ascii_lowercase();
        self.scan.processes().values().any(|p| {
            p.cmd().iter().any(|a| {
                a.to_string_lossy()
                    .to_ascii_lowercase()
                    .replace('/', "\\")
                    .contains(&mark)
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sampler_produces_sane_values() {
        let m = HostMetrics::start();
        let s = m.snapshot();
        assert!(s.sampled_at_unix_ms > 1_700_000_000_000, "取樣時間");
        assert!(s.cpu_logical_cores >= 1);
        assert!(s.mem_total_bytes > 0);
        assert!(s.mem_used_bytes > 0 && s.mem_used_bytes <= s.mem_total_bytes);
        assert!((0.0..=100.0).contains(&s.cpu_usage_pct));
        assert!((0.0..=100.0).contains(&s.process.cpu_pct));
        // 測試行程自己一定佔用記憶體
        assert!(
            s.process.rss_bytes > 1024 * 1024,
            "rss={}",
            s.process.rss_bytes
        );
        assert!(s.system_uptime_s.is_some_and(|u| u > 0));
        assert!(s.boot_time_unix.is_some_and(|b| b > 1_600_000_000));
        assert!(s.os_name.is_some());
    }

    #[test]
    fn snapshot_serializes_without_hostname_or_paths() {
        let m = HostMetrics::start();
        let json = serde_json::to_string(&m.snapshot()).unwrap();
        assert!(!json.contains("hostname"));
        assert!(!json.contains("cloudflared.yml"));
        assert!(json.contains("cloudflared_running"));
    }

    #[test]
    fn background_thread_refreshes() {
        let m = HostMetrics::start();
        let first = m.snapshot().sampled_at_unix_ms;
        let deadline = Instant::now() + Duration::from_secs(8);
        while Instant::now() < deadline {
            thread::sleep(Duration::from_millis(250));
            if m.snapshot().sampled_at_unix_ms > first {
                return;
            }
        }
        panic!("8 秒內沒有更新快照");
    }
}
