//! 對照實驗（規格 6.5、第 9 節）：固定配時與智慧配時用同一個種子、同一個情境各跑一次。
//!
//! 一次實驗的流程：
//!
//! 1. `spawn_blocking`：跑兩個模式的批次模擬（[`batch`]，虛擬時鐘、不 sleep）。
//! 2. 寫 SQLite（[`store`]，單一 transaction）。
//! 3. `spawn_blocking`：DuckDB 載入同一批資料、用 SQL 算指標、匯出 Parquet 與 CSV（[`analysis`]）。
//! 4. 把含指標的摘要寫回 SQLite，實驗才出現在列表裡。
//!
//! [`ExperimentTimings`] 的四個值全部用 [`Instant`] 實測，沒有任何寫死的數字。
//! 同一時間只允許一個實驗；實驗與即時引擎完全獨立（不碰 `Engine`、不碰即時的 `Machine`）。
//! 整個流程在獨立的 task 裡跑完：呼叫端（HTTP 連線）中途斷掉也不會讓實驗做到一半被丟下。

pub mod analysis;
pub mod auth;
pub mod batch;
#[cfg(test)]
mod overload;
pub mod store;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context, anyhow};
use signalforge_shared::api::{
    ExperimentRequest, ExperimentSummary, ExperimentTimings, ExportFormat, ExportTable,
    MODEL_INTERCHANGE,
};
use signalforge_shared::sim::SimConfig;
use signalforge_shared::traffic::{TimingSetting, TrafficSettings};
use tokio::sync::{Mutex, OwnedMutexGuard};

use self::batch::{BatchResult, InvalidRequest};
use self::store::{NewExperiment, Store};
use crate::engine::now_ms;
use crate::machine::TimingConfig;

/// 實驗失敗的原因。
#[derive(Debug)]
pub enum ExperimentError {
    /// 請求不合法（情境、時長、救護車間隔、車流與配時設定）。
    Invalid(String),
    /// 已經有實驗在跑。
    Busy,
    /// 其他（資料庫、DuckDB、檔案）。細節只進 log，不回給呼叫端。
    Internal(anyhow::Error),
}

impl From<InvalidRequest> for ExperimentError {
    fn from(e: InvalidRequest) -> Self {
        Self::Invalid(e.0)
    }
}

impl From<anyhow::Error> for ExperimentError {
    fn from(e: anyhow::Error) -> Self {
        Self::Internal(e)
    }
}

/// 可以下載的匯出檔。
#[derive(Debug, Clone)]
pub struct ExportFile {
    pub path: PathBuf,
    pub len: u64,
    pub content_type: &'static str,
    /// `Content-Disposition` 的檔名。
    pub filename: String,
}

#[derive(Clone)]
pub struct ExperimentService {
    inner: Arc<Inner>,
}

struct Inner {
    store: Store,
    data_dir: PathBuf,
    timing: TimingConfig,
    /// 去向比例與連接段設定（來自 `[sim]`；配置用每次請求指定的）；每次實驗都記下它。
    sim: SimConfig,
    /// 同一時間只允許一個實驗在跑。
    running: Arc<Mutex<()>>,
}

const fn table_name(table: ExportTable) -> &'static str {
    match table {
        ExportTable::Vehicles => analysis::VEHICLES_FILE,
        ExportTable::Ticks => analysis::TICKS_FILE,
    }
}

const fn format_ext(format: ExportFormat) -> &'static str {
    match format {
        ExportFormat::Csv => "csv",
        ExportFormat::Parquet => "parquet",
    }
}

const fn format_content_type(format: ExportFormat) -> &'static str {
    match format {
        ExportFormat::Csv => "text/csv; charset=utf-8",
        ExportFormat::Parquet => "application/vnd.apache.parquet",
    }
}

impl ExperimentService {
    /// 開啟資料庫（`<data_dir>/signalforge.db`）。批次用的配時設定與即時展示是同一份；
    /// 車流用 `sim` 的去向比例與連接段設定，配置由請求指定。
    pub async fn open(
        data_dir: PathBuf,
        timing: TimingConfig,
        sim: SimConfig,
    ) -> anyhow::Result<Self> {
        let store = Store::open(&data_dir).await?;
        Ok(Self {
            inner: Arc::new(Inner {
                store,
                data_dir,
                timing,
                sim,
                running: Arc::new(Mutex::new(())),
            }),
        })
    }

    /// 某次實驗的匯出資料夾：`<data_dir>/experiments/<id>`。只由數字編號組出。
    fn export_dir(&self, id: u64) -> PathBuf {
        self.inner.data_dir.join("experiments").join(id.to_string())
    }

    pub fn data_dir(&self) -> &Path {
        &self.inner.data_dir
    }

    #[cfg(test)]
    pub fn store(&self) -> &Store {
        &self.inner.store
    }

    /// 搶「同一時間只有一個實驗」的名額。拿不到代表已有實驗在跑。
    pub fn try_begin(&self) -> Result<OwnedMutexGuard<()>, ExperimentError> {
        Arc::clone(&self.inner.running)
            .try_lock_owned()
            .map_err(|_| ExperimentError::Busy)
    }

    /// 執行一次對照實驗。已有實驗在跑回 [`ExperimentError::Busy`]。
    pub async fn run(&self, req: ExperimentRequest) -> Result<ExperimentSummary, ExperimentError> {
        batch::validate(&req)?;
        let guard = self.try_begin()?;
        let this = self.clone();
        // 獨立 task：呼叫端斷線也要跑完，名額由 task 持有到結束才釋放
        tokio::spawn(async move {
            let _guard = guard;
            this.run_locked(req).await
        })
        .await
        .map_err(|e| ExperimentError::Internal(anyhow!("實驗 task 異常結束：{e}")))?
    }

    async fn run_locked(
        &self,
        req: ExperimentRequest,
    ) -> Result<ExperimentSummary, ExperimentError> {
        let created_ms = now_ms();

        // 1. 批次模擬
        let started = Instant::now();
        let timing = self.inner.timing.clone();
        let sim = self.inner.sim.clone();
        // 這次實驗實際用的車流設定與配時設定（寫進紀錄）
        let sim_used = batch::experiment_sim_config(&sim, req.layout);
        let traffic = TrafficSettings::from_sim(&sim_used);
        let timing_used = TimingSetting {
            fixed_green_s: timing.fixed_green_s,
            smart_max_green_s: timing.smart_max_green_s,
            fixed_offset_s: timing.fixed_offset_s,
        };
        let batch: Arc<BatchResult> = Arc::new(
            tokio::task::spawn_blocking(move || batch::run_batch(&req, &timing, &sim))
                .await
                .context("批次模擬 task 異常結束")??,
        );
        let simulate = started.elapsed();
        let simulated_s = f64::from(req.duration_s) * 2.0;
        let speedup = simulated_s / simulate.as_secs_f64().max(1e-9);

        // 2. 寫 SQLite
        let started = Instant::now();
        let id = self
            .inner
            .store
            .insert_batch(
                &NewExperiment {
                    created_ms,
                    request: req,
                    simulate_ms: simulate.as_secs_f64() * 1000.0,
                    speedup,
                    link_travel_s: sim_used.link_travel_s,
                    link_storage_per_lane: sim_used.link_storage_per_lane,
                    ramp_storage_per_lane: sim_used.ramp_storage_per_lane(),
                    traffic,
                    timing: timing_used,
                },
                &batch,
            )
            .await?;
        let store = started.elapsed();

        // 3. DuckDB 分析與匯出；失敗就把這次實驗整個清掉，不留半成品
        let started = Instant::now();
        let dir = self.export_dir(id);
        let analyzed = {
            let batch = Arc::clone(&batch);
            let dir = dir.clone();
            tokio::task::spawn_blocking(move || analysis::analyze(&batch, &dir))
                .await
                .context("DuckDB 分析 task 異常結束")
                .and_then(|r| r)
        };
        let analysis = match analyzed {
            Ok(a) => a,
            Err(e) => {
                self.discard(id, &dir).await;
                return Err(e.into());
            }
        };
        let analyze = started.elapsed();

        // 4. 摘要寫回
        let summary = ExperimentSummary {
            id,
            created_ms,
            scenario: req.scenario,
            seed: req.seed,
            duration_s: req.duration_s,
            ambulance_every_s: req.ambulance_every_s,
            fixed: analysis.fixed,
            smart: analysis.smart,
            timings: ExperimentTimings {
                simulate_ms: simulate.as_secs_f64() * 1000.0,
                store_ms: store.as_secs_f64() * 1000.0,
                analyze_ms: analyze.as_secs_f64() * 1000.0,
                speedup,
            },
            tick_rows: batch.tick_rows(),
            vehicle_rows: batch.vehicle_rows(),
            duckdb_version: analysis.duckdb_version,
            model: MODEL_INTERCHANGE.to_owned(),
            layout: Some(req.layout),
            traffic: Some(traffic),
            timing: Some(timing_used),
            link_travel_s: Some(sim_used.link_travel_s),
            link_storage_per_lane: Some(sim_used.link_storage_per_lane),
            ramp_storage_per_lane: Some(sim_used.ramp_storage_per_lane()),
            lanes_per_approach: None,
            turn_left: None,
            turn_right: None,
            left_turn_headway_s: None,
        };
        if let Err(e) = self.inner.store.complete(&summary).await {
            self.discard(id, &dir).await;
            return Err(e.into());
        }
        tracing::info!(
            id,
            scenario = ?req.scenario,
            layout = ?req.layout,
            seed = req.seed,
            duration_s = req.duration_s,
            simulate_ms = summary.timings.simulate_ms,
            store_ms = summary.timings.store_ms,
            analyze_ms = summary.timings.analyze_ms,
            speedup = summary.timings.speedup,
            "實驗完成"
        );
        Ok(summary)
    }

    /// 清掉失敗的實驗（資料庫列與匯出資料夾），盡力而為。
    async fn discard(&self, id: u64, dir: &Path) {
        if let Err(e) = self.inner.store.delete(id).await {
            tracing::warn!(id, error = %e, "清除失敗實驗的資料庫列時出錯");
        }
        if let Err(e) = tokio::fs::remove_dir_all(dir).await
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(id, error = %e, "清除失敗實驗的匯出資料夾時出錯");
        }
    }

    /// 已完成的實驗摘要，新的在前。
    pub async fn list(&self) -> anyhow::Result<Vec<ExperimentSummary>> {
        self.inner.store.list().await
    }

    /// 找匯出檔。實驗不存在或檔案不在回 `None`。
    ///
    /// 路徑一律由「編號＋列舉」組出，不接受任何使用者給的路徑字串。
    pub async fn export_file(
        &self,
        id: u64,
        format: ExportFormat,
        table: ExportTable,
    ) -> anyhow::Result<Option<ExportFile>> {
        if !self.inner.store.is_complete(id).await? {
            return Ok(None);
        }
        let ext = format_ext(format);
        let name = table_name(table);
        let path = analysis::export_path(&self.export_dir(id), name, ext);
        let len = match tokio::fs::metadata(&path).await {
            Ok(m) if m.is_file() => m.len(),
            Ok(_) => return Ok(None),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e).with_context(|| format!("讀取 {}", path.display())),
        };
        Ok(Some(ExportFile {
            path,
            len,
            content_type: format_content_type(format),
            filename: format!("signalforge-exp{id}-{name}.{ext}"),
        }))
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::ops::Deref;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

    /// 測試用暫存資料夾：離開作用域時刪掉。
    ///
    /// SQLite 的連線執行緒在 pool 被丟掉後才會非同步關檔，Windows 上檔案還開著就刪不掉，
    /// 所以刪除會重試一小段時間。用到資料庫的測試要用 `multi_thread` 的 tokio runtime
    /// （關檔工作要在別的執行緒跑，目前的執行緒才能睡著等它）；宣告要放在使用它的
    /// service／store 之前（變數反向釋放，這個守衛才會最後才動手）。
    pub struct TempDir(PathBuf);

    impl Deref for TempDir {
        type Target = Path;

        fn deref(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            for _ in 0..40 {
                if std::fs::remove_dir_all(&self.0).is_ok() || !self.0.exists() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }

    /// 每個測試各自的暫存資料夾（行程編號＋遞增序號，不會互撞）。
    pub fn temp_dir(tag: &str) -> TempDir {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "sf-exp-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
}

#[cfg(test)]
mod tests {
    use signalforge_shared::Scenario;
    use signalforge_shared::geo::Layout;

    use super::test_support::{TempDir, temp_dir};
    use super::*;

    fn req(scenario: Scenario, seed: u64, duration_s: u32) -> ExperimentRequest {
        ExperimentRequest {
            scenario,
            seed,
            duration_s,
            ambulance_every_s: 120,
            layout: Layout::After,
        }
    }

    async fn service(tag: &str) -> (TempDir, ExperimentService) {
        let dir = temp_dir(tag);
        let s = ExperimentService::open(
            dir.to_path_buf(),
            TimingConfig::default(),
            SimConfig::default(),
        )
        .await
        .unwrap();
        (dir, s)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 跑一次實驗_摘要_資料庫_匯出檔的筆數一致() {
        let (dir, s) = service("flow").await;
        let sum = s
            .run(req(Scenario::PeakAsymmetric, 20261222, 600))
            .await
            .unwrap();
        assert_eq!(sum.id, 1);
        assert_eq!(sum.tick_rows, 1200);
        assert!(sum.duckdb_version.starts_with('v'));
        assert_eq!(sum.fixed.mode, signalforge_shared::Mode::Fixed);
        assert_eq!(sum.smart.mode, signalforge_shared::Mode::Smart);
        assert_eq!(sum.model, MODEL_INTERCHANGE);
        assert_eq!(sum.layout, Some(Layout::After));
        assert_eq!(sum.traffic, Some(TrafficSettings::default()));
        assert_eq!(sum.timing, Some(TimingSetting::default()));
        assert_eq!(
            (sum.link_travel_s, sum.link_storage_per_lane),
            (Some(8), Some(18))
        );
        assert_eq!(sum.lanes_per_approach, None, "舊模型的欄位不填");

        // 實測的時間：都是正的有限數，加速倍率與模擬時間對得上
        let t = sum.timings;
        for v in [t.simulate_ms, t.store_ms, t.analyze_ms, t.speedup] {
            assert!(v.is_finite() && v > 0.0, "{t:?}");
        }
        let expect = 1200.0 / (t.simulate_ms / 1000.0);
        assert!((t.speedup - expect).abs() / expect < 1e-9, "{t:?}");

        // SQLite 的列數 = 摘要 = Parquet 讀回的筆數
        let (ticks, vehicles) = s.store().row_counts(sum.id).await.unwrap();
        assert_eq!((ticks, vehicles), (sum.tick_rows, sum.vehicle_rows));
        let base = dir.join("experiments").join(sum.id.to_string());
        assert_eq!(
            analysis::parquet_row_count(&base.join("ticks.parquet")).unwrap(),
            ticks
        );
        assert_eq!(
            analysis::parquet_row_count(&base.join("vehicles.parquet")).unwrap(),
            vehicles
        );

        // 列表與重開後
        assert_eq!(s.list().await.unwrap(), vec![sum.clone()]);
        let s2 = ExperimentService::open(
            dir.to_path_buf(),
            TimingConfig::default(),
            SimConfig::default(),
        )
        .await
        .unwrap();
        assert_eq!(s2.list().await.unwrap(), vec![sum]);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 現況與改善後_停等區容量與配置記在摘要裡() {
        let (_dir, s) = service("layout").await;
        let run = |layout| {
            s.run(ExperimentRequest {
                layout,
                ..req(Scenario::PeakAsymmetric, 20261222, 600)
            })
        };
        let before = run(Layout::Before).await.unwrap();
        let after = run(Layout::After).await.unwrap();
        assert_eq!(before.layout, Some(Layout::Before));
        assert_eq!(after.layout, Some(Layout::After));
        assert_eq!(
            before.traffic.map(|t| t.layout),
            Some(Layout::Before),
            "紀錄的車流設定帶這次的配置"
        );
        // 現況改成四個時相輪流放行之後，兩種配置都沒有交織衝突
        assert_eq!(before.fixed.weaving_conflicts, 0);
        assert_eq!(before.smart.weaving_conflicts, 0);
        assert_eq!(after.fixed.weaving_conflicts, 0);
        assert_eq!(after.smart.weaving_conflicts, 0);
        assert_eq!(
            before.ramp_storage_per_lane,
            Some(9),
            "現況：停等區每車道 9 台"
        );
        assert_eq!(
            after.ramp_storage_per_lane,
            Some(18),
            "改善後：拉長成 18 台"
        );
        assert_eq!(before.fixed.avg_wait_by_route.len(), 14);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 同參數再跑一次_指標完全相同() {
        let (dir, s) = service("repeat").await;
        let a = s
            .run(req(Scenario::OffPeakBalanced, 20261222, 600))
            .await
            .unwrap();
        let b = s
            .run(req(Scenario::OffPeakBalanced, 20261222, 600))
            .await
            .unwrap();
        assert_ne!(a.id, b.id);
        assert_eq!(a.fixed, b.fixed);
        assert_eq!(a.smart, b.smart);
        assert_eq!((a.tick_rows, a.vehicle_rows), (b.tick_rows, b.vehicle_rows));
        // 兩次匯出的 CSV 逐位元組相同
        let read = |id: u64, f: &str| {
            std::fs::read(dir.join("experiments").join(id.to_string()).join(f)).unwrap()
        };
        for f in ["ticks.csv", "vehicles.csv"] {
            assert_eq!(read(a.id, f), read(b.id, f), "{f}");
        }
        // 列表新的在前
        let ids: Vec<_> = s.list().await.unwrap().iter().map(|x| x.id).collect();
        assert_eq!(ids, vec![b.id, a.id]);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 不合法的請求被拒_而且不留任何紀錄() {
        let (_dir, s) = service("invalid").await;
        let e = s.run(req(Scenario::Surge, 1, 600)).await.unwrap_err();
        assert!(
            matches!(e, ExperimentError::Invalid(ref m) if m.contains("暫態")),
            "{e:?}"
        );
        let e = s
            .run(req(Scenario::PeakAsymmetric, 1, 59))
            .await
            .unwrap_err();
        assert!(matches!(e, ExperimentError::Invalid(_)));
        assert!(s.list().await.unwrap().is_empty());
        assert_eq!(s.store().row_counts(1).await.unwrap(), (0, 0));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 已有實驗在跑時回_busy_結束後恢復() {
        let (_dir, s) = service("busy").await;
        let guard = s.try_begin().unwrap();
        assert!(matches!(s.try_begin(), Err(ExperimentError::Busy)));
        let e = s
            .run(req(Scenario::PeakAsymmetric, 1, 60))
            .await
            .unwrap_err();
        assert!(matches!(e, ExperimentError::Busy), "{e:?}");
        drop(guard);
        s.run(req(Scenario::PeakAsymmetric, 1, 60)).await.unwrap();
        // 跑完名額也釋放了
        assert!(s.try_begin().is_ok());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 並行的兩個請求_只有一個跑_另一個_busy() {
        let (_dir, s) = service("parallel").await;
        let (a, b) = tokio::join!(
            s.run(req(Scenario::PeakAsymmetric, 1, 600)),
            s.run(req(Scenario::PeakAsymmetric, 2, 600)),
        );
        let results = [a, b];
        assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
        assert_eq!(
            results
                .iter()
                .filter(|r| matches!(r, Err(ExperimentError::Busy)))
                .count(),
            1
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 匯出檔路徑與標頭資訊_不存在回_none() {
        let (dir, s) = service("export").await;
        let sum = s.run(req(Scenario::PeakAsymmetric, 3, 120)).await.unwrap();

        let f = s
            .export_file(sum.id, ExportFormat::Csv, ExportTable::Vehicles)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(f.content_type, "text/csv; charset=utf-8");
        assert_eq!(f.filename, "signalforge-exp1-vehicles.csv");
        assert_eq!(f.len, std::fs::metadata(&f.path).unwrap().len());
        assert!(f.path.starts_with(dir.join("experiments").join("1")));

        let f = s
            .export_file(sum.id, ExportFormat::Parquet, ExportTable::Ticks)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(f.content_type, "application/vnd.apache.parquet");
        assert_eq!(f.filename, "signalforge-exp1-ticks.parquet");

        // 不存在的編號
        assert!(
            s.export_file(999, ExportFormat::Csv, ExportTable::Ticks)
                .await
                .unwrap()
                .is_none()
        );
        // 實驗存在但檔案被刪了
        std::fs::remove_file(&f.path).unwrap();
        assert!(
            s.export_file(sum.id, ExportFormat::Parquet, ExportTable::Ticks)
                .await
                .unwrap()
                .is_none()
        );
    }
}
