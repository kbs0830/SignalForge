//! 比較頁的批次執行器：把「情境 × 種子」切成小段，一次只跑一點，讓畫面不卡。
//!
//! 結果與 `signalforge_shared::lab::run_batch` 完全相同（同樣的 0.1 s 步長、同樣的平均與標準差公式），
//! 單元測試會比對。純計算，不碰瀏覽器。

use signalforge_shared::lab::{LabSim, RunMetrics, Scenario, ScenarioResult};

/// 與 docs/LAB-MODEL.md §6 同一組：5 個連續種子、每個 600 秒。
pub const SEEDS: [u64; 5] = [1, 2, 3, 4, 5];
pub const DURATION_S: f64 = 600.0;
/// 模型內部步長（秒）。
const DT: f64 = 0.1;

pub struct Job {
    scenarios: Vec<Scenario>,
    seeds: Vec<u64>,
    ticks_per_run: u32,
    si: usize,
    ki: usize,
    ticks: u32,
    sim: Option<LabSim>,
    runs: Vec<RunMetrics>,
    error: Option<String>,
}

impl Job {
    pub fn new(scenarios: Vec<Scenario>, seeds: &[u64], duration_s: f64) -> Self {
        Self {
            scenarios,
            seeds: seeds.to_vec(),
            ticks_per_run: (duration_s / DT).round() as u32,
            si: 0,
            ki: 0,
            ticks: 0,
            sim: None,
            runs: Vec::new(),
            error: None,
        }
    }

    /// 正在算第幾個情境（從 0 起算）與情境總數，畫面顯示「第 3／11 組」用。
    pub fn scenario_index(&self) -> usize {
        self.si.min(self.scenarios.len().saturating_sub(1))
    }

    pub fn total_runs(&self) -> usize {
        self.scenarios.len() * self.seeds.len()
    }

    /// 已經完整跑完的次數（目前這一次不算）。
    pub fn done_runs(&self) -> usize {
        (self.si * self.seeds.len() + self.ki).min(self.total_runs())
    }

    /// 0.0–1.0，含目前這一次跑到一半的部分。
    pub fn progress(&self) -> f64 {
        let total = self.total_runs();
        if total == 0 {
            return 1.0;
        }
        let part = f64::from(self.ticks) / f64::from(self.ticks_per_run.max(1));
        ((self.done_runs() as f64 + part) / total as f64).min(1.0)
    }

    pub fn is_done(&self) -> bool {
        self.si >= self.scenarios.len()
    }

    /// 最多前進 `max_ticks` 步（每步 0.1 秒模擬時間），回傳這次新跑完的情境結果。
    pub fn advance(&mut self, max_ticks: u32) -> Vec<ScenarioResult> {
        let mut finished = Vec::new();
        let mut budget = max_ticks.max(1);
        while budget > 0 && !self.is_done() {
            if self.sim.is_none() {
                let sc = &self.scenarios[self.si];
                match LabSim::new(&sc.map, &sc.demand, self.seeds[self.ki]) {
                    Ok(s) => {
                        self.sim = Some(s);
                        self.ticks = 0;
                    }
                    Err(e) => {
                        self.error = Some(e.0);
                        finished.push(self.finish_scenario());
                        continue;
                    }
                }
            }
            let n = budget.min(self.ticks_per_run - self.ticks);
            if let Some(sim) = self.sim.as_mut() {
                for _ in 0..n {
                    sim.step(DT);
                }
            }
            self.ticks += n;
            budget -= n;
            if self.ticks >= self.ticks_per_run {
                if let Some(sim) = self.sim.take() {
                    self.runs.push(sim.metrics());
                }
                self.ki += 1;
                if self.ki >= self.seeds.len() {
                    finished.push(self.finish_scenario());
                }
            }
        }
        finished
    }

    fn finish_scenario(&mut self) -> ScenarioResult {
        let sc = &self.scenarios[self.si];
        let runs = std::mem::take(&mut self.runs);
        let mean = RunMetrics::mean_of(&runs);
        let n = runs.len() as f64;
        // 與 run_batch 同一個公式（樣本標準差）
        let sd = if runs.len() > 1 {
            (runs
                .iter()
                .map(|r| (r.mean_delay_s - mean.mean_delay_s).powi(2))
                .sum::<f64>()
                / (n - 1.0))
                .sqrt()
        } else {
            0.0
        };
        let res = ScenarioResult {
            name: sc.name.clone(),
            group: sc.group.clone(),
            subgroup: sc.subgroup.clone(),
            label: sc.label.clone(),
            seeds: self.seeds.clone(),
            runs,
            mean,
            mean_delay_sd_s: sd,
            error: self.error.take(),
        };
        self.si += 1;
        self.ki = 0;
        self.ticks = 0;
        self.sim = None;
        res
    }
}

/// 各個種子的平均延滯的最小與最大（誤差線用）。
pub fn delay_range(r: &ScenarioResult) -> (f64, f64) {
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for run in &r.runs {
        lo = lo.min(run.mean_delay_s);
        hi = hi.max(run.mean_delay_s);
    }
    if lo.is_finite() { (lo, hi) } else { (0.0, 0.0) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use signalforge_shared::lab::compare::{preset_group_a, preset_group_b, preset_group_c};
    use signalforge_shared::lab::run_batch;

    fn run_all(mut job: Job, chunk: u32) -> Vec<ScenarioResult> {
        let mut out = Vec::new();
        while !job.is_done() {
            out.extend(job.advance(chunk));
        }
        out
    }

    #[test]
    fn 分段執行的結果與_run_batch_完全相同() {
        let sc: Vec<Scenario> = preset_group_a().into_iter().take(3).collect();
        let seeds = [1u64, 2];
        let want = run_batch(&sc, &seeds, 40.0);
        // 故意用不是整除的段長，確認跨種子與跨情境的邊界沒有漏步
        let got = run_all(Job::new(sc, &seeds, 40.0), 37);
        assert_eq!(got, want);
    }

    #[test]
    fn 進度從零走到一() {
        let sc: Vec<Scenario> = preset_group_b().into_iter().take(2).collect();
        let mut job = Job::new(sc, &[1, 2], 20.0);
        assert_eq!(job.total_runs(), 4);
        assert_eq!(job.progress(), 0.0);
        job.advance(100);
        assert!(job.progress() > 0.0 && job.progress() < 1.0);
        while !job.is_done() {
            job.advance(1000);
        }
        assert_eq!(job.progress(), 1.0);
        assert_eq!(job.done_runs(), 4);
    }

    #[test]
    fn 預設情境的數量() {
        // 比較頁的總數：A 13（8＋機車設施 3＋自行車設施 2）、B 13、C 15（11＋light_vehicle 4）
        assert_eq!(preset_group_a().len(), 13);
        assert_eq!(preset_group_b().len(), 13);
        assert_eq!(preset_group_c().len(), 15);
    }

    #[test]
    fn 延滯範圍包住平均() {
        let sc: Vec<Scenario> = preset_group_a().into_iter().take(1).collect();
        let r = run_all(Job::new(sc, &[1, 2, 3], 30.0), 500);
        let (lo, hi) = delay_range(&r[0]);
        assert!(lo <= r[0].mean.mean_delay_s && r[0].mean.mean_delay_s <= hi);
    }
}
