//! 實驗原始紀錄的 SQLite 儲存（WAL）。
//!
//! - 用 `sqlx` 的執行期查詢（不用編譯期檢查的 `query!`，免去 `DATABASE_URL` 與離線資料）。
//! - schema 在 `migrations/`，由 `sqlx::migrate!` 內嵌進執行檔，開檔時自動套用。
//! - 開檔設定：`journal_mode=WAL`、`synchronous=NORMAL`、`foreign_keys=ON`，檔案不存在就建立。
//! - 一次實驗的所有列在**同一個 transaction** 寫入；中途失敗整批回滾。
//! - 摘要（含 DuckDB 算的指標）要等分析完才寫回；`summary_json` 為 `NULL` 的列代表沒完成，
//!   列表不會出現，啟動時會被清掉。

use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result};
use signalforge_shared::api::{ExperimentRequest, ExperimentSummary, MODEL_INTERCHANGE};
use signalforge_shared::traffic::{TimingSetting, TrafficSettings};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{QueryBuilder, Row, Sqlite, SqlitePool};

use super::batch::{BatchResult, dest_name, kind_name, layout_name, mode_name};

/// 資料庫檔名（在 `[storage] data_dir` 底下）。
pub const DB_FILE: &str = "signalforge.db";

/// 一次 INSERT 最多幾列。SQLite 的變數上限是 32766，tick 一列 22 個變數、一次 500 列約 1 萬個，留足餘裕。
const INSERT_CHUNK: usize = 500;
/// 列表最多回傳幾筆（新的在前）。
const LIST_LIMIT: i64 = 200;

#[derive(Clone)]
pub struct Store {
    pool: SqlitePool,
}

/// 開始寫入一次實驗時已知的資訊。
#[derive(Debug, Clone, Copy)]
pub struct NewExperiment {
    pub created_ms: u64,
    pub request: ExperimentRequest,
    pub simulate_ms: f64,
    pub speedup: f64,
    /// 連接段參數（寫進 `experiments` 表，方便事後用 SQL 篩選）。
    pub link_travel_s: u32,
    pub link_storage_per_lane: u32,
    /// 下匝道停等區每車道可停台數（這次實驗的車道配置下的值）。
    pub ramp_storage_per_lane: u32,
    /// 這次實驗用的車流設定與配時設定。
    pub traffic: TrafficSettings,
    pub timing: TimingSetting,
}

/// 種子是 `u64`，SQLite 的整數是 `i64`：位元不變地轉換（超過 2^63 會變負數，讀回時轉回來）。
const fn seed_to_db(seed: u64) -> i64 {
    seed as i64
}

fn scenario_name(s: signalforge_shared::Scenario) -> &'static str {
    use signalforge_shared::Scenario;
    match s {
        Scenario::PeakAsymmetric => "peak_asymmetric",
        Scenario::OffPeakBalanced => "off_peak_balanced",
        Scenario::Surge => "surge",
    }
}

impl Store {
    /// 開啟（必要時建立）`<data_dir>/signalforge.db`，套用 migrations，並清掉上次中途失敗留下的未完成實驗。
    pub async fn open(data_dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(data_dir)
            .with_context(|| format!("無法建立資料夾 {}", data_dir.display()))?;
        let path = data_dir.join(DB_FILE);
        let store = Self::open_file(&path).await?;
        let purged = store.purge_incomplete().await?;
        if purged > 0 {
            tracing::warn!(purged, "清掉上次沒有跑完的實驗");
        }
        Ok(store)
    }

    async fn open_file(path: &Path) -> Result<Self> {
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal)
            .foreign_keys(true)
            .busy_timeout(Duration::from_secs(5));
        let pool = SqlitePoolOptions::new()
            .max_connections(4)
            .connect_with(options)
            .await
            .with_context(|| format!("無法開啟 SQLite 資料庫 {}", path.display()))?;
        sqlx::migrate!("./migrations")
            .run(&pool)
            .await
            .context("套用資料庫 migrations 失敗")?;
        Ok(Self { pool })
    }

    /// 在同一個 transaction 寫入實驗列、每秒時序與逐台紀錄，回傳新實驗的編號。新紀錄的 `model` 是 `interchange`。
    pub async fn insert_batch(&self, meta: &NewExperiment, batch: &BatchResult) -> Result<u64> {
        let req = &meta.request;
        let mut tx = self.pool.begin().await.context("開始 transaction")?;
        let id: i64 = sqlx::query(
            "INSERT INTO experiments \
             (created_ms, scenario, seed, duration_s, ambulance_every_s, simulate_ms, speedup, tick_rows, vehicle_rows, \
              model, layout, link_travel_s, link_storage_per_lane, volume_pct, offramp_right_pct, frontage_onramp_pct, \
              fixed_green_s, smart_max_green_s, fixed_offset_s, ramp_storage_per_lane) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING id",
        )
        .bind(meta.created_ms as i64)
        .bind(scenario_name(req.scenario))
        .bind(seed_to_db(req.seed))
        .bind(i64::from(req.duration_s))
        .bind(i64::from(req.ambulance_every_s))
        .bind(meta.simulate_ms)
        .bind(meta.speedup)
        .bind(batch.tick_rows() as i64)
        .bind(batch.vehicle_rows() as i64)
        .bind(MODEL_INTERCHANGE)
        .bind(layout_name(req.layout))
        .bind(i64::from(meta.link_travel_s))
        .bind(i64::from(meta.link_storage_per_lane))
        .bind(i64::from(meta.traffic.volume_pct))
        .bind(i64::from(meta.traffic.offramp_right_pct))
        .bind(i64::from(meta.traffic.frontage_onramp_pct))
        .bind(i64::from(meta.timing.fixed_green_s))
        .bind(i64::from(meta.timing.smart_max_green_s))
        .bind(i64::from(meta.timing.fixed_offset_s))
        .bind(i64::from(meta.ramp_storage_per_lane))
        .fetch_one(&mut *tx)
        .await
        .context("寫入 experiments")?
        .get(0);

        for run in batch.modes() {
            let mode = mode_name(run.mode);
            for chunk in run.ticks.chunks(INSERT_CHUNK) {
                let mut qb: QueryBuilder<Sqlite> = QueryBuilder::new(
                    "INSERT INTO experiment_ticks (experiment_id, mode, t, \
                     signal_w, remaining_w, phase_w, signal_e, remaining_e, phase_e, queue_w, queue_e, \
                     link_eb_occupancy, link_wb_occupancy, link_eb_full_s, link_wb_full_s, \
                     weaving_conflicts, arrivals, passed, \
                     ramp_overflow_w, ramp_overflow_e, ramp_overflow_s_w, ramp_overflow_s_e) ",
                );
                qb.push_values(chunk, |mut b, r| {
                    b.push_bind(id)
                        .push_bind(mode)
                        .push_bind(i64::from(r.t))
                        .push_bind(r.signal.w)
                        .push_bind(i64::from(r.remaining.w))
                        .push_bind(r.phase.w.map(i64::from))
                        .push_bind(r.signal.e)
                        .push_bind(i64::from(r.remaining.e))
                        .push_bind(r.phase.e.map(i64::from))
                        .push_bind(i64::from(r.queue.w))
                        .push_bind(i64::from(r.queue.e))
                        .push_bind(i64::from(r.link_occupancy.eastbound))
                        .push_bind(i64::from(r.link_occupancy.westbound))
                        .push_bind(i64::from(r.link_full_s.eastbound))
                        .push_bind(i64::from(r.link_full_s.westbound))
                        .push_bind(r.weaving_conflicts as i64)
                        .push_bind(i64::from(r.arrivals))
                        .push_bind(r.passed as i64)
                        .push_bind(i64::from(r.ramp_overflow.w))
                        .push_bind(i64::from(r.ramp_overflow.e))
                        .push_bind(i64::from(r.ramp_overflow_s.w))
                        .push_bind(i64::from(r.ramp_overflow_s.e));
                });
                qb.build()
                    .execute(&mut *tx)
                    .await
                    .context("寫入 experiment_ticks")?;
            }
            for chunk in run.vehicles.chunks(INSERT_CHUNK) {
                let mut qb: QueryBuilder<Sqlite> = QueryBuilder::new(
                    "INSERT INTO experiment_vehicles (experiment_id, mode, vehicle_id, kind, \
                     arrival_s, departure_s, wait_s, route_class, wait_w_s, wait_e_s, final_dest) ",
                );
                qb.push_values(chunk, |mut b, v| {
                    b.push_bind(id)
                        .push_bind(mode)
                        .push_bind(v.vehicle_id as i64)
                        .push_bind(kind_name(v.kind))
                        .push_bind(i64::from(v.arrival_s))
                        .push_bind(v.departure_s.map(i64::from))
                        .push_bind(v.wait_s().map(i64::from))
                        .push_bind(v.class.key())
                        .push_bind(v.wait_w_s.map(i64::from))
                        .push_bind(v.wait_e_s.map(i64::from))
                        .push_bind(v.final_dest.map(dest_name));
                });
                qb.build()
                    .execute(&mut *tx)
                    .await
                    .context("寫入 experiment_vehicles")?;
            }
        }
        tx.commit().await.context("提交 transaction")?;
        Ok(id as u64)
    }

    /// 分析完成：把完整摘要寫回，實驗從此出現在列表裡。
    pub async fn complete(&self, summary: &ExperimentSummary) -> Result<()> {
        let json = serde_json::to_string(summary).context("摘要轉 JSON")?;
        let done = sqlx::query(
            "UPDATE experiments SET store_ms = ?, analyze_ms = ?, duckdb_version = ?, summary_json = ? \
             WHERE id = ?",
        )
        .bind(summary.timings.store_ms)
        .bind(summary.timings.analyze_ms)
        .bind(&summary.duckdb_version)
        .bind(json)
        .bind(summary.id as i64)
        .execute(&self.pool)
        .await
        .context("寫回摘要")?;
        anyhow::ensure!(
            done.rows_affected() == 1,
            "找不到要更新的實驗 {}",
            summary.id
        );
        Ok(())
    }

    /// 所有已完成實驗的摘要，新的在前。讀不回來的列（格式不符）略過並記 log。
    pub async fn list(&self) -> Result<Vec<ExperimentSummary>> {
        let rows = sqlx::query(
            "SELECT id, summary_json FROM experiments \
             WHERE summary_json IS NOT NULL ORDER BY id DESC LIMIT ?",
        )
        .bind(LIST_LIMIT)
        .fetch_all(&self.pool)
        .await
        .context("讀取實驗列表")?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let id: i64 = row.get("id");
            let json: String = row.get("summary_json");
            match serde_json::from_str::<ExperimentSummary>(&json) {
                Ok(s) => out.push(s),
                Err(e) => tracing::warn!(id, error = %e, "實驗摘要格式不符，略過"),
            }
        }
        Ok(out)
    }

    /// 這個編號是否為已完成的實驗。
    pub async fn is_complete(&self, id: u64) -> Result<bool> {
        let row =
            sqlx::query("SELECT 1 FROM experiments WHERE id = ? AND summary_json IS NOT NULL")
                .bind(id as i64)
                .fetch_optional(&self.pool)
                .await
                .context("查詢實驗")?;
        Ok(row.is_some())
    }

    /// 刪除一次實驗（連同它的時序與逐台紀錄，靠外鍵 `ON DELETE CASCADE`）。
    pub async fn delete(&self, id: u64) -> Result<()> {
        sqlx::query("DELETE FROM experiments WHERE id = ?")
            .bind(id as i64)
            .execute(&self.pool)
            .await
            .context("刪除實驗")?;
        Ok(())
    }

    /// 刪除沒有摘要的實驗，回傳刪了幾筆。
    async fn purge_incomplete(&self) -> Result<u64> {
        let done = sqlx::query("DELETE FROM experiments WHERE summary_json IS NULL")
            .execute(&self.pool)
            .await
            .context("清除未完成的實驗")?;
        Ok(done.rows_affected())
    }

    #[cfg(test)]
    /// 某次實驗在資料庫裡實際有幾列時序與逐台紀錄（驗證用：與摘要、匯出檔的筆數對照）。
    pub async fn row_counts(&self, id: u64) -> Result<(u64, u64)> {
        let ticks: i64 =
            sqlx::query("SELECT count(*) FROM experiment_ticks WHERE experiment_id = ?")
                .bind(id as i64)
                .fetch_one(&self.pool)
                .await
                .context("數時序列數")?
                .get(0);
        let vehicles: i64 =
            sqlx::query("SELECT count(*) FROM experiment_vehicles WHERE experiment_id = ?")
                .bind(id as i64)
                .fetch_one(&self.pool)
                .await
                .context("數逐台列數")?
                .get(0);
        Ok((ticks as u64, vehicles as u64))
    }

    /// 取回某次實驗的種子（驗證位元不變轉換用）。
    #[cfg(test)]
    async fn seed_of(&self, id: u64) -> Result<u64> {
        let seed: i64 = sqlx::query("SELECT seed FROM experiments WHERE id = ?")
            .bind(id as i64)
            .fetch_one(&self.pool)
            .await?
            .get(0);
        Ok(seed as u64)
    }

    #[cfg(test)]
    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }
}

#[cfg(test)]
mod tests {
    use signalforge_shared::api::{ExperimentTimings, MODEL_INTERSECTION, ModeMetrics};
    use signalforge_shared::geo::Layout;
    use signalforge_shared::sim::SimConfig;
    use signalforge_shared::{Mode, Scenario};

    use super::super::batch::{compute_metrics, run_batch};
    use super::super::test_support::temp_dir;
    use super::*;
    use crate::machine::TimingConfig;

    fn request(seed: u64) -> ExperimentRequest {
        ExperimentRequest {
            scenario: Scenario::PeakAsymmetric,
            seed,
            duration_s: 120,
            ambulance_every_s: 60,
            layout: Layout::Before,
        }
    }

    fn summary(id: u64, req: &ExperimentRequest, metrics: [ModeMetrics; 2]) -> ExperimentSummary {
        let [fixed, smart] = metrics;
        ExperimentSummary {
            id,
            created_ms: 1,
            scenario: req.scenario,
            seed: req.seed,
            duration_s: req.duration_s,
            ambulance_every_s: req.ambulance_every_s,
            fixed,
            smart,
            timings: ExperimentTimings {
                simulate_ms: 1.0,
                store_ms: 2.0,
                analyze_ms: 3.0,
                speedup: 4.0,
            },
            tick_rows: 0,
            vehicle_rows: 0,
            duckdb_version: "測試".to_owned(),
            model: MODEL_INTERCHANGE.to_owned(),
            layout: Some(req.layout),
            traffic: Some(TrafficSettings::default()),
            timing: Some(TimingSetting::default()),
            link_travel_s: Some(8),
            link_storage_per_lane: Some(9),
            ramp_storage_per_lane: Some(9),
            lanes_per_approach: None,
            turn_left: None,
            turn_right: None,
            left_turn_headway_s: None,
        }
    }

    fn meta(req: ExperimentRequest) -> NewExperiment {
        NewExperiment {
            created_ms: 1_700_000_000_000,
            request: req,
            simulate_ms: 1.5,
            speedup: 800.0,
            link_travel_s: 8,
            link_storage_per_lane: 9,
            ramp_storage_per_lane: 9,
            traffic: TrafficSettings {
                layout: req.layout,
                ..TrafficSettings::default()
            },
            timing: TimingSetting::default(),
        }
    }

    fn batch_of(req: &ExperimentRequest) -> BatchResult {
        run_batch(req, &TimingConfig::default(), &SimConfig::default()).unwrap()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 開檔設定_wal_外鍵_建檔() {
        let dir = temp_dir("open");
        let store = Store::open(&dir).await.unwrap();
        assert!(dir.join(DB_FILE).exists());
        let mode: String = sqlx::query("PRAGMA journal_mode")
            .fetch_one(store.pool())
            .await
            .unwrap()
            .get(0);
        assert_eq!(mode.to_lowercase(), "wal");
        let fk: i64 = sqlx::query("PRAGMA foreign_keys")
            .fetch_one(store.pool())
            .await
            .unwrap()
            .get(0);
        assert_eq!(fk, 1);
        let sync: i64 = sqlx::query("PRAGMA synchronous")
            .fetch_one(store.pool())
            .await
            .unwrap()
            .get(0);
        assert_eq!(sync, 1, "NORMAL = 1");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 寫入_列表_重開後還在_model_是_interchange() {
        let dir = temp_dir("persist");
        let req = request(20261222);
        let batch = batch_of(&req);
        let metrics = [compute_metrics(&batch.fixed), compute_metrics(&batch.smart)];
        let id;
        {
            let store = Store::open(&dir).await.unwrap();
            id = store.insert_batch(&meta(req), &batch).await.unwrap();
            // 還沒完成：不在列表
            assert!(store.list().await.unwrap().is_empty());
            assert!(!store.is_complete(id).await.unwrap());
            let mut s = summary(id, &req, metrics.clone());
            s.tick_rows = batch.tick_rows();
            s.vehicle_rows = batch.vehicle_rows();
            store.complete(&s).await.unwrap();
            assert!(store.is_complete(id).await.unwrap());

            let (ticks, vehicles) = store.row_counts(id).await.unwrap();
            assert_eq!(ticks, 240, "兩模式各 120 秒");
            assert_eq!(ticks, batch.tick_rows());
            assert_eq!(vehicles, batch.vehicle_rows());
        }
        // 重開（模擬 controller 重啟）
        let store = Store::open(&dir).await.unwrap();
        let list = store.list().await.unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, id);
        assert_eq!(list[0].seed, 20261222);
        assert_eq!(list[0].model, MODEL_INTERCHANGE);
        assert_eq!(list[0].layout, Some(Layout::Before));
        assert_eq!(list[0].fixed.mode, Mode::Fixed);
        assert_eq!(list[0].smart, metrics[1]);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 實驗列與明細都有交流道欄位() {
        let dir = temp_dir("columns");
        let store = Store::open(&dir).await.unwrap();
        let req = request(3);
        let batch = batch_of(&req);
        let id = store.insert_batch(&meta(req), &batch).await.unwrap();

        let row = sqlx::query(
            "SELECT model, layout, link_travel_s, link_storage_per_lane, volume_pct, offramp_right_pct, \
             frontage_onramp_pct, fixed_green_s, smart_max_green_s, fixed_offset_s FROM experiments WHERE id = ?",
        )
        .bind(id as i64)
        .fetch_one(store.pool())
        .await
        .unwrap();
        assert_eq!(row.get::<String, _>(0), "interchange");
        assert_eq!(row.get::<String, _>(1), "before");
        let nums: Vec<i64> = (2..10).map(|i| row.get(i)).collect();
        assert_eq!(nums, vec![8, 9, 100, 60, 75, 30, 60, 10]);

        // 每台車都有路線類別，且與記憶體裡的逐台紀錄一致；舊模型欄位是 NULL
        let bad: i64 = sqlx::query(
            "SELECT count(*) FROM experiment_vehicles WHERE experiment_id = ? \
             AND (route_class IS NULL OR direction IS NOT NULL OR approach IS NOT NULL \
                  OR lane IS NOT NULL OR turn IS NOT NULL)",
        )
        .bind(id as i64)
        .fetch_one(store.pool())
        .await
        .unwrap()
        .get(0);
        assert_eq!(bad, 0);
        let ambulances: i64 = sqlx::query(
            "SELECT count(*) FROM experiment_vehicles WHERE experiment_id = ? AND kind = 'ambulance'",
        )
        .bind(id as i64)
        .fetch_one(store.pool())
        .await
        .unwrap()
        .get(0);
        let expected = batch
            .modes()
            .iter()
            .flat_map(|m| m.vehicles.iter())
            .filter(|v| v.kind == signalforge_shared::sim::VehicleKind::Ambulance)
            .count() as i64;
        assert_eq!(ambulances, expected);
        assert!(ambulances > 0);

        // 逐台的總排隊秒數 = 西側＋東側
        let mismatched: i64 = sqlx::query(
            "SELECT count(*) FROM experiment_vehicles WHERE experiment_id = ? AND departure_s IS NOT NULL \
             AND wait_s <> coalesce(wait_w_s, 0) + coalesce(wait_e_s, 0)",
        )
        .bind(id as i64)
        .fetch_one(store.pool())
        .await
        .unwrap()
        .get(0);
        assert_eq!(mismatched, 0);

        // 每秒時序：新欄位有值、舊欄位是 NULL
        let bad_ticks: i64 = sqlx::query(
            "SELECT count(*) FROM experiment_ticks WHERE experiment_id = ? \
             AND (signal_w IS NULL OR queue_w IS NULL OR link_eb_full_s IS NULL OR weaving_conflicts IS NULL \
                  OR signal IS NOT NULL OR queue_ns IS NOT NULL)",
        )
        .bind(id as i64)
        .fetch_one(store.pool())
        .await
        .unwrap()
        .get(0);
        assert_eq!(bad_ticks, 0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 列表新的在前() {
        let dir = temp_dir("order");
        let store = Store::open(&dir).await.unwrap();
        for seed in [1, 2, 3] {
            let req = request(seed);
            let batch = batch_of(&req);
            let id = store.insert_batch(&meta(req), &batch).await.unwrap();
            let m = [compute_metrics(&batch.fixed), compute_metrics(&batch.smart)];
            store.complete(&summary(id, &req, m)).await.unwrap();
        }
        let list = store.list().await.unwrap();
        assert_eq!(
            list.iter().map(|s| s.seed).collect::<Vec<_>>(),
            vec![3, 2, 1]
        );
        assert!(list[0].id > list[1].id && list[1].id > list[2].id);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 啟動時清掉未完成的實驗與它的明細() {
        let dir = temp_dir("purge");
        let req = request(5);
        let batch = batch_of(&req);
        let id;
        {
            let store = Store::open(&dir).await.unwrap();
            id = store.insert_batch(&meta(req), &batch).await.unwrap();
            // 沒有 complete：模擬分析中途當掉
            assert_eq!(store.row_counts(id).await.unwrap().0, 240);
        }
        let store = Store::open(&dir).await.unwrap();
        assert_eq!(store.row_counts(id).await.unwrap(), (0, 0), "外鍵串聯刪除");
        assert!(store.list().await.unwrap().is_empty());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 刪除實驗_串聯刪明細() {
        let dir = temp_dir("delete");
        let store = Store::open(&dir).await.unwrap();
        let req = request(5);
        let batch = batch_of(&req);
        let id = store.insert_batch(&meta(req), &batch).await.unwrap();
        store.delete(id).await.unwrap();
        assert_eq!(store.row_counts(id).await.unwrap(), (0, 0));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 大種子位元不變地存取() {
        let dir = temp_dir("seed");
        let store = Store::open(&dir).await.unwrap();
        let seed = u64::MAX - 12345;
        let req = request(seed);
        let batch = batch_of(&req);
        let id = store.insert_batch(&meta(req), &batch).await.unwrap();
        assert_eq!(store.seed_of(id).await.unwrap(), seed);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 未完成實驗的明細可用_sql_交叉驗證_沒離開系統的車列出且沒有等待時間() {
        let dir = temp_dir("sql");
        let store = Store::open(&dir).await.unwrap();
        let req = request(77);
        let batch = batch_of(&req);
        let id = store.insert_batch(&meta(req), &batch).await.unwrap();
        for run in batch.modes() {
            let mode = mode_name(run.mode);
            let unfinished: i64 = sqlx::query(
                "SELECT count(*) FROM experiment_vehicles \
                 WHERE experiment_id = ? AND mode = ? AND kind = 'car' \
                 AND departure_s IS NULL AND wait_s IS NULL AND final_dest IS NULL",
            )
            .bind(id as i64)
            .bind(mode)
            .fetch_one(store.pool())
            .await
            .unwrap()
            .get(0);
            assert_eq!(unfinished as u64, compute_metrics(run).unfinished);
        }
    }

    /// 舊紀錄 #1–#4 的摘要 JSON（單一路口模型：沒有 model、layout，且有 `max_queue: {ns, ew}`）。
    fn legacy_summary_json(id: u64) -> String {
        let mode = |name: &str| {
            format!(
                r#"{{"mode":"{name}","arrived":370,"passed":360,"unfinished":10,
                "avg_wait_s":12.5,"p50_wait_s":9.0,"p90_wait_s":30.0,"p99_wait_s":44.0,"max_wait_s":51,
                "wait_histogram":[{{"from_s":0,"to_s":10,"count":200}}],
                "max_queue":{{"ns":17,"ew":9}},
                "ambulances":5,"ambulances_passed":5,"ambulance_avg_s":8.4,"ambulance_max_s":15,
                "avg_wait_by_turn":{{"left":20.0,"straight":11.0,"right":null}}}}"#
            )
        };
        format!(
            r#"{{"id":{id},"created_ms":1765000000000,"scenario":"peak_asymmetric","seed":42,
            "duration_s":600,"ambulance_every_s":120,"fixed":{},"smart":{},
            "timings":{{"simulate_ms":10.0,"store_ms":5.0,"analyze_ms":20.0,"speedup":120.0}},
            "tick_rows":2,"vehicle_rows":2,"duckdb_version":"v1.4.0",
            "lanes_per_approach":2,"turn_left":0.2,"turn_right":0.15,"left_turn_headway_s":4}}"#,
            mode("fixed"),
            mode("smart")
        )
    }

    /// 只套用 0001、0002 建出「升級前」的資料庫，並塞進一次舊格式的實驗（單一路口模型）。
    async fn make_legacy_db(dir: &Path) {
        let options = SqliteConnectOptions::new()
            .filename(dir.join(DB_FILE))
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .unwrap();
        let mut migrator = sqlx::migrate!("./migrations");
        migrator.migrations = migrator
            .migrations
            .iter()
            .filter(|m| m.version <= 2)
            .cloned()
            .collect::<Vec<_>>()
            .into();
        assert_eq!(migrator.migrations.len(), 2);
        migrator.run(&pool).await.unwrap();

        sqlx::query(
            "INSERT INTO experiments (id, created_ms, scenario, seed, duration_s, ambulance_every_s, simulate_ms, \
             speedup, tick_rows, vehicle_rows, lanes_per_approach, turn_left, turn_right, left_turn_headway_s, \
             store_ms, analyze_ms, duckdb_version, summary_json) \
             VALUES (1, 1765000000000, 'peak_asymmetric', 42, 600, 120, 10.0, 120.0, 2, 2, 2, 0.2, 0.15, 4, \
             5.0, 20.0, 'v1.4.0', ?)",
        )
        .bind(legacy_summary_json(1))
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO experiment_ticks VALUES (1, 'fixed', 0, 'north_south_green', 30, 3, 1, 2, 1, 0, 0), \
             (1, 'smart', 0, 'east_west_green', 12, 0, 4, 1, 2, 5, 6)",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO experiment_vehicles VALUES (1, 'fixed', 1, 'north_south', 'car', 0, 7, 7, 'north', 1, 'left'), \
             (1, 'smart', 2, 'east_west', 'ambulance', 120, NULL, NULL, 'east', 0, 'straight')",
        )
        .execute(&pool)
        .await
        .unwrap();
        pool.close().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 升級_舊紀錄套用_0003_後可讀_新舊紀錄並存() {
        let dir = temp_dir("legacy");
        make_legacy_db(&dir).await;

        // 開檔 ＝ 套用 0003、0004（0001、0002 的檢查碼也要驗過）
        let store = Store::open(&dir).await.unwrap();
        let versions: Vec<i64> =
            sqlx::query("SELECT version FROM _sqlx_migrations ORDER BY version")
                .fetch_all(store.pool())
                .await
                .unwrap()
                .iter()
                .map(|r| r.get(0))
                .collect();
        assert_eq!(versions, vec![1, 2, 3, 4]);

        // 舊列：model 是預設的 intersection，新欄位 NULL，明細原封不動
        let row = sqlx::query(
            "SELECT model, layout, link_travel_s, fixed_green_s, lanes_per_approach FROM experiments WHERE id = 1",
        )
        .fetch_one(store.pool())
        .await
        .unwrap();
        assert_eq!(row.get::<String, _>(0), MODEL_INTERSECTION);
        assert_eq!(row.get::<Option<String>, _>(1), None);
        assert_eq!(row.get::<Option<i64>, _>(2), None);
        assert_eq!(row.get::<Option<i64>, _>(3), None);
        assert_eq!(row.get::<Option<i64>, _>(4), Some(2));
        assert_eq!(store.row_counts(1).await.unwrap(), (2, 2));
        let t = sqlx::query(
            "SELECT signal, remaining, queue_ns, passed_ew, signal_w, queue_w, weaving_conflicts \
             FROM experiment_ticks WHERE experiment_id = 1 AND mode = 'smart' AND t = 0",
        )
        .fetch_one(store.pool())
        .await
        .unwrap();
        assert_eq!(t.get::<String, _>(0), "east_west_green");
        assert_eq!(t.get::<i64, _>(1), 12);
        assert_eq!(t.get::<i64, _>(2), 0);
        assert_eq!(t.get::<i64, _>(3), 6);
        assert_eq!(t.get::<Option<String>, _>(4), None);
        assert_eq!(t.get::<Option<i64>, _>(5), None);
        assert_eq!(t.get::<Option<i64>, _>(6), None);
        let v = sqlx::query(
            "SELECT direction, approach, lane, turn, wait_s, route_class FROM experiment_vehicles \
             WHERE experiment_id = 1 AND vehicle_id = 1",
        )
        .fetch_one(store.pool())
        .await
        .unwrap();
        assert_eq!(v.get::<String, _>(0), "north_south");
        assert_eq!(v.get::<String, _>(1), "north");
        assert_eq!(v.get::<i64, _>(2), 1);
        assert_eq!(v.get::<String, _>(3), "left");
        assert_eq!(v.get::<i64, _>(4), 7);
        assert_eq!(v.get::<Option<String>, _>(5), None);

        // 摘要照樣讀得出來：model 預設 intersection，新欄位是預設值
        let list = store.list().await.unwrap();
        assert_eq!(list.len(), 1);
        let old = &list[0];
        assert_eq!(old.id, 1);
        assert_eq!(old.model, MODEL_INTERSECTION);
        assert_eq!(old.layout, None);
        assert_eq!(old.traffic, None);
        assert_eq!(old.lanes_per_approach, Some(2));
        assert_eq!(old.fixed.max_queue.ns, 17);
        assert!(old.fixed.avg_wait_by_route.is_empty());
        assert_eq!(old.smart.avg_wait_by_turn.left, Some(20.0));

        // 新紀錄接著寫：編號續編、model 是 interchange，兩種紀錄並存且互不影響
        let req = request(9);
        let batch = batch_of(&req);
        let id = store.insert_batch(&meta(req), &batch).await.unwrap();
        assert_eq!(id, 2);
        let m = [compute_metrics(&batch.fixed), compute_metrics(&batch.smart)];
        store.complete(&summary(id, &req, m)).await.unwrap();
        let list = store.list().await.unwrap();
        assert_eq!(
            list.iter()
                .map(|s| (s.id, s.model.as_str()))
                .collect::<Vec<_>>(),
            vec![(2, MODEL_INTERCHANGE), (1, MODEL_INTERSECTION)]
        );
        assert_eq!(store.row_counts(1).await.unwrap(), (2, 2));

        // 刪掉新的不影響舊的；刪掉舊的也能串聯刪明細（外鍵還在）
        store.delete(2).await.unwrap();
        assert_eq!(store.row_counts(2).await.unwrap(), (0, 0));
        assert_eq!(store.row_counts(1).await.unwrap(), (2, 2));
        store.delete(1).await.unwrap();
        assert_eq!(store.row_counts(1).await.unwrap(), (0, 0));
    }
    /// 套用到 0003 為止的資料庫（匝道回堵指標出現前）塞一筆交流道實驗，再開檔升級到 0004：
    /// 舊列照常讀得出來，新欄位是 NULL，摘要裡沒有的匝道指標用預設值 0，新紀錄接著寫。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 升級_匝道回堵指標之前的交流道紀錄套用_0004_後可讀() {
        let dir = temp_dir("legacy-ramp");
        {
            let options = SqliteConnectOptions::new()
                .filename(dir.join(DB_FILE))
                .create_if_missing(true)
                .journal_mode(SqliteJournalMode::Wal)
                .foreign_keys(true);
            let pool = SqlitePoolOptions::new()
                .max_connections(1)
                .connect_with(options)
                .await
                .unwrap();
            let mut migrator = sqlx::migrate!("./migrations");
            migrator.migrations = migrator
                .migrations
                .iter()
                .filter(|m| m.version <= 3)
                .cloned()
                .collect::<Vec<_>>()
                .into();
            assert_eq!(migrator.migrations.len(), 3);
            migrator.run(&pool).await.unwrap();

            // 這筆摘要是用「現在的」格式序列化後，把 0004 才有的欄位拿掉，模擬舊版寫出來的 JSON
            let req = request(11);
            let batch = batch_of(&req);
            let m = [compute_metrics(&batch.fixed), compute_metrics(&batch.smart)];
            let mut json = serde_json::to_value(summary(1, &req, m)).unwrap();
            json.as_object_mut()
                .unwrap()
                .remove("ramp_storage_per_lane");
            for mode in ["fixed", "smart"] {
                let o = json[mode].as_object_mut().unwrap();
                o.remove("ramp_overflow_s");
                o.remove("max_ramp_overflow");
            }
            sqlx::query(
                "INSERT INTO experiments (id, created_ms, scenario, seed, duration_s, ambulance_every_s, simulate_ms, \
                 speedup, tick_rows, vehicle_rows, model, layout, link_travel_s, link_storage_per_lane, summary_json) \
                 VALUES (1, 1765000000000, 'peak_asymmetric', 11, 120, 60, 10.0, 120.0, 1, 0, 'interchange', 'before', \
                 8, 9, ?)",
            )
            .bind(json.to_string())
            .execute(&pool)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO experiment_ticks (experiment_id, mode, t, signal_w, remaining_w, signal_e, remaining_e, \
                 queue_w, queue_e, link_eb_occupancy, link_wb_occupancy, link_eb_full_s, link_wb_full_s, \
                 weaving_conflicts, arrivals, passed) \
                 VALUES (1, 'fixed', 0, 'green', 5, 'all_red', 1, 3, 1, 0, 0, 0, 0, 0, 0, 0)",
            )
            .execute(&pool)
            .await
            .unwrap();
            pool.close().await;
        }

        let store = Store::open(&dir).await.unwrap();
        let versions: Vec<i64> =
            sqlx::query("SELECT version FROM _sqlx_migrations ORDER BY version")
                .fetch_all(store.pool())
                .await
                .unwrap()
                .iter()
                .map(|r| r.get(0))
                .collect();
        assert_eq!(versions, vec![1, 2, 3, 4]);

        // 舊列：新欄位是 NULL，舊欄位原封不動
        let t = sqlx::query(
            "SELECT queue_w, ramp_overflow_w, ramp_overflow_s_e FROM experiment_ticks WHERE experiment_id = 1",
        )
        .fetch_one(store.pool())
        .await
        .unwrap();
        assert_eq!(t.get::<i64, _>(0), 3);
        assert_eq!(t.get::<Option<i64>, _>(1), None);
        assert_eq!(t.get::<Option<i64>, _>(2), None);
        let r = sqlx::query("SELECT ramp_storage_per_lane FROM experiments WHERE id = 1")
            .fetch_one(store.pool())
            .await
            .unwrap();
        assert_eq!(r.get::<Option<i64>, _>(0), None);

        // 摘要照樣讀得出來：沒有的匝道指標是預設值，摘要的停等區容量是 None（舊紀錄沒量過）
        let list = store.list().await.unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].ramp_storage_per_lane, None);
        assert_eq!(list[0].fixed.ramp_overflow_s, Default::default());
        assert_eq!(list[0].smart.max_ramp_overflow, Default::default());

        // 新紀錄接著寫，兩種紀錄並存
        let req = request(12);
        let batch = batch_of(&req);
        let id = store.insert_batch(&meta(req), &batch).await.unwrap();
        assert_eq!(id, 2);
        let m = [compute_metrics(&batch.fixed), compute_metrics(&batch.smart)];
        store.complete(&summary(id, &req, m)).await.unwrap();
        let list = store.list().await.unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].ramp_storage_per_lane, Some(9));
    }
}
