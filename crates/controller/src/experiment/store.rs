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
use signalforge_shared::api::{ExperimentRequest, ExperimentSummary};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{QueryBuilder, Row, Sqlite, SqlitePool};

use super::batch::{BatchResult, approach_name, direction_name, kind_name, mode_name, turn_name};

/// 資料庫檔名（在 `[storage] data_dir` 底下）。
pub const DB_FILE: &str = "signalforge.db";

/// 一次 INSERT 最多幾列。SQLite 的變數上限是 32766，tick 一列 11 個變數，留足餘裕。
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
    /// 這次實驗用的車道與轉向設定（寫進 `experiments` 表，方便事後用 SQL 篩選）。
    pub lanes_per_approach: u8,
    pub turn_left: f64,
    pub turn_right: f64,
    pub left_turn_headway_s: u32,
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

    /// 在同一個 transaction 寫入實驗列、每秒時序與逐台紀錄，回傳新實驗的編號。
    pub async fn insert_batch(&self, meta: &NewExperiment, batch: &BatchResult) -> Result<u64> {
        let req = &meta.request;
        let mut tx = self.pool.begin().await.context("開始 transaction")?;
        let id: i64 = sqlx::query(
            "INSERT INTO experiments \
             (created_ms, scenario, seed, duration_s, ambulance_every_s, simulate_ms, speedup, tick_rows, vehicle_rows, \
              lanes_per_approach, turn_left, turn_right, left_turn_headway_s) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING id",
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
        .bind(i64::from(meta.lanes_per_approach))
        .bind(meta.turn_left)
        .bind(meta.turn_right)
        .bind(i64::from(meta.left_turn_headway_s))
        .fetch_one(&mut *tx)
        .await
        .context("寫入 experiments")?
        .get(0);

        for run in batch.modes() {
            let mode = mode_name(run.mode);
            for chunk in run.ticks.chunks(INSERT_CHUNK) {
                let mut qb: QueryBuilder<Sqlite> = QueryBuilder::new(
                    "INSERT INTO experiment_ticks (experiment_id, mode, t, signal, remaining, \
                     queue_ns, queue_ew, arrivals_ns, arrivals_ew, passed_ns, passed_ew) ",
                );
                qb.push_values(chunk, |mut b, row| {
                    b.push_bind(id)
                        .push_bind(mode)
                        .push_bind(i64::from(row.t))
                        .push_bind(row.signal)
                        .push_bind(i64::from(row.remaining))
                        .push_bind(i64::from(row.queue.ns))
                        .push_bind(i64::from(row.queue.ew))
                        .push_bind(i64::from(row.arrivals.ns))
                        .push_bind(i64::from(row.arrivals.ew))
                        .push_bind(row.passed.ns as i64)
                        .push_bind(row.passed.ew as i64);
                });
                qb.build()
                    .execute(&mut *tx)
                    .await
                    .context("寫入 experiment_ticks")?;
            }
            for chunk in run.vehicles.chunks(INSERT_CHUNK) {
                let mut qb: QueryBuilder<Sqlite> = QueryBuilder::new(
                    "INSERT INTO experiment_vehicles (experiment_id, mode, vehicle_id, direction, \
                     kind, arrival_s, departure_s, wait_s, approach, lane, turn) ",
                );
                qb.push_values(chunk, |mut b, v| {
                    b.push_bind(id)
                        .push_bind(mode)
                        .push_bind(v.vehicle_id as i64)
                        .push_bind(direction_name(v.direction))
                        .push_bind(kind_name(v.kind))
                        .push_bind(i64::from(v.arrival_s))
                        .push_bind(v.departure_s.map(i64::from))
                        .push_bind(v.wait_s().map(i64::from))
                        .push_bind(approach_name(v.approach))
                        .push_bind(i64::from(v.lane))
                        .push_bind(turn_name(v.turn));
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
    use signalforge_shared::api::{ExperimentSummary, ExperimentTimings, ModeMetrics};
    use signalforge_shared::{Mode, Scenario};

    use super::super::batch::{compute_metrics, run_batch};
    use super::super::test_support::temp_dir;
    use super::*;
    use crate::machine::TimingConfig;
    use signalforge_shared::sim::SimConfig;

    fn request(seed: u64) -> ExperimentRequest {
        ExperimentRequest {
            scenario: Scenario::PeakAsymmetric,
            seed,
            duration_s: 120,
            ambulance_every_s: 60,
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
            lanes_per_approach: Some(2),
            turn_left: Some(0.2),
            turn_right: Some(0.15),
            left_turn_headway_s: Some(4),
        }
    }

    fn meta(req: ExperimentRequest) -> NewExperiment {
        NewExperiment {
            created_ms: 1_700_000_000_000,
            request: req,
            simulate_ms: 1.5,
            speedup: 800.0,
            lanes_per_approach: 2,
            turn_left: 0.2,
            turn_right: 0.15,
            left_turn_headway_s: 4,
        }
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
    async fn 寫入_列表_重開後還在() {
        let dir = temp_dir("persist");
        let req = request(20261222);
        let batch = run_batch(&req, &TimingConfig::default(), &SimConfig::default()).unwrap();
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
        assert_eq!(list[0].fixed.mode, Mode::Fixed);
        assert_eq!(list[0].smart, metrics[1]);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 列表新的在前() {
        let dir = temp_dir("order");
        let store = Store::open(&dir).await.unwrap();
        for seed in [1, 2, 3] {
            let req = request(seed);
            let batch = run_batch(&req, &TimingConfig::default(), &SimConfig::default()).unwrap();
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
        let batch = run_batch(&req, &TimingConfig::default(), &SimConfig::default()).unwrap();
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
        let batch = run_batch(&req, &TimingConfig::default(), &SimConfig::default()).unwrap();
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
        let batch = run_batch(&req, &TimingConfig::default(), &SimConfig::default()).unwrap();
        let id = store.insert_batch(&meta(req), &batch).await.unwrap();
        assert_eq!(store.seed_of(id).await.unwrap(), seed);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 逐台紀錄與實驗列都有車道欄位_舊摘要沒有車道欄位也讀得回來() {
        let dir = temp_dir("lanes");
        let store = Store::open(&dir).await.unwrap();
        let req = request(3);
        let batch = run_batch(&req, &TimingConfig::default(), &SimConfig::default()).unwrap();
        let id = store.insert_batch(&meta(req), &batch).await.unwrap();

        let (lanes, left, headway): (i64, f64, i64) = {
            let row = sqlx::query(
                "SELECT lanes_per_approach, turn_left, left_turn_headway_s FROM experiments WHERE id = ?",
            )
            .bind(id as i64)
            .fetch_one(store.pool())
            .await
            .unwrap();
            (row.get(0), row.get(1), row.get(2))
        };
        assert_eq!((lanes, left, headway), (2, 0.2, 4));

        // 每台車都有來向、車道、轉向，且與記憶體裡的逐台紀錄一致
        let bad: i64 = sqlx::query(
            "SELECT count(*) FROM experiment_vehicles WHERE experiment_id = ? \
             AND (approach IS NULL OR lane IS NULL OR turn IS NULL \
                  OR approach NOT IN ('north','south','east','west') \
                  OR turn NOT IN ('left','straight','right') OR lane NOT BETWEEN 0 AND 1)",
        )
        .bind(id as i64)
        .fetch_one(store.pool())
        .await
        .unwrap()
        .get(0);
        assert_eq!(bad, 0);
        let lefts: i64 = sqlx::query(
            "SELECT count(*) FROM experiment_vehicles WHERE experiment_id = ? AND turn = 'left'",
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
            .filter(|v| v.turn == signalforge_shared::Turn::Left)
            .count() as i64;
        assert_eq!(lefts, expected);
        assert!(lefts > 0);

        // 舊紀錄（單隊伍模型）的摘要 JSON 沒有車道欄位與依轉向的等待：讀回來是 None
        let old = {
            let mut v = serde_json::to_value(summary(
                id,
                &req,
                [compute_metrics(&batch.fixed), compute_metrics(&batch.smart)],
            ))
            .unwrap();
            let o = v.as_object_mut().unwrap();
            for k in [
                "lanes_per_approach",
                "turn_left",
                "turn_right",
                "left_turn_headway_s",
            ] {
                o.remove(k);
            }
            for mode in ["fixed", "smart"] {
                o.get_mut(mode)
                    .unwrap()
                    .as_object_mut()
                    .unwrap()
                    .remove("avg_wait_by_turn");
            }
            v
        };
        let parsed: ExperimentSummary = serde_json::from_value(old).unwrap();
        assert_eq!(parsed.lanes_per_approach, None);
        assert_eq!(parsed.turn_left, None);
        assert_eq!(parsed.left_turn_headway_s, None);
        assert_eq!(parsed.fixed.avg_wait_by_turn, Default::default());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn 未完成實驗的明細可用_sql_交叉驗證_未駛離的車列出且沒有等待時間() {
        let dir = temp_dir("sql");
        let store = Store::open(&dir).await.unwrap();
        let req = request(77);
        let batch = run_batch(&req, &TimingConfig::default(), &SimConfig::default()).unwrap();
        let id = store.insert_batch(&meta(req), &batch).await.unwrap();
        for run in batch.modes() {
            let mode = mode_name(run.mode);
            let unfinished: i64 = sqlx::query(
                "SELECT count(*) FROM experiment_vehicles \
                 WHERE experiment_id = ? AND mode = ? AND kind = 'car' \
                 AND departure_s IS NULL AND wait_s IS NULL",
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
}
