//! 在背景分批跑一批情境（不卡動畫）：結論自動算與「全部比較」共用。
//!
//! 已經算過的情境（名稱相同）直接略過，結果放進共用的 `results`。

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use leptos::prelude::*;
use signalforge_shared::lab::{Scenario, ScenarioResult};

use super::job::{DURATION_S, Job, SEEDS};
use super::raf;
use crate::anim::perf_now;

#[derive(Debug, Clone, PartialEq)]
pub enum Cmp {
    Idle,
    /// `done`：已算完幾組；`total`：這一批共幾組（已算過的不計）。
    Running {
        p: f64,
        done: usize,
        total: usize,
    },
    /// `secs`：瀏覽器實際花的秒數；`runs`：模擬次數（情境 × 種子）。
    Done {
        secs: f64,
        runs: usize,
    },
}

pub type AliveSv = StoredValue<Arc<AtomicBool>, LocalStorage>;

/// 去掉已經有結果的情境。
pub fn pending(all: Vec<Scenario>, results: &[ScenarioResult]) -> Vec<Scenario> {
    all.into_iter()
        .filter(|s| !results.iter().any(|r| r.name == s.name))
        .collect()
}

pub fn run_scenarios(
    all: Vec<Scenario>,
    results: RwSignal<Vec<ScenarioResult>>,
    status: RwSignal<Cmp>,
    alive_sv: AliveSv,
) {
    if matches!(status.get_untracked(), Cmp::Running { .. }) {
        return;
    }
    let scenarios = results.with_untracked(|r| pending(all, r));
    if scenarios.is_empty() {
        status.set(Cmp::Done { secs: 0.0, runs: 0 });
        return;
    }
    let total = scenarios.len();
    let total_runs = total * SEEDS.len();
    let mut job = Job::new(scenarios, &SEEDS, DURATION_S);
    let flag = Arc::new(AtomicBool::new(true));
    alive_sv.update_value(|a| {
        a.store(false, Ordering::Relaxed);
        *a = flag.clone();
    });
    let t_start = perf_now();
    status.set(Cmp::Running {
        p: 0.0,
        done: 0,
        total,
    });
    // 每幀大約跑 8 ms，其餘時間留給動畫
    let mut chunk: u32 = 300;
    raf::run(flag, move |_| {
        let t = perf_now();
        let fin = job.advance(chunk);
        let ms = perf_now() - t;
        chunk = if ms > 0.5 {
            (f64::from(chunk) * (8.0 / ms)).clamp(60.0, 4000.0) as u32
        } else {
            (chunk * 2).min(4000)
        };
        if !fin.is_empty() {
            results.update(|v| v.extend(fin));
        }
        if job.is_done() {
            status.set(Cmp::Done {
                secs: (perf_now() - t_start) / 1000.0,
                runs: total_runs,
            });
            false
        } else {
            status.set(Cmp::Running {
                p: job.progress(),
                done: job.scenario_index(),
                total,
            });
            true
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use signalforge_shared::lab::compare::preset_group_b;

    #[test]
    fn 算過的情境不重算() {
        let all = preset_group_b();
        let n = all.len();
        let mut job = Job::new(all.iter().take(2).cloned().collect(), &[1], 10.0);
        let mut done = Vec::new();
        while !job.is_done() {
            done.extend(job.advance(1000));
        }
        let left = pending(all, &done);
        assert_eq!(left.len(), n - 2);
        assert!(left.iter().all(|s| done.iter().all(|r| r.name != s.name)));
    }
}
