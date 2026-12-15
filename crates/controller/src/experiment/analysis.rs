//! DuckDB 分析與匯出。
//!
//! 每次實驗開一個 in-memory DuckDB，用 Appender 把同一批每秒時序與逐台紀錄載入，
//! 用 SQL 算出兩個模式的 [`ModeMetrics`]，再用 `COPY ... TO` 匯出 Parquet 與 CSV。
//!
//! - **DuckDB 是同步 API**：呼叫端要放在 `spawn_blocking` 裡跑（見 `mod.rs`），不可卡住 async runtime。
//! - **不在執行期下載 extension**：用 `bundled` 從原始碼編進來，Parquet 是靜態連結的
//!   （`parquet` feature，見 [`parquet_is_static`]）；連線另外關掉 extension 的自動安裝與自動載入，
//!   萬一缺了什麼會直接報錯，不會偷偷連外網。
//! - 百分位數用 `quantile_cont`（線性內插）；純 Rust 版在 `batch::compute_metrics`，
//!   測試比對兩邊結果一致。
//! - 為了不跟即時號誌搶 CPU，DuckDB 只用 2 條執行緒、記憶體上限 256 MB。

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use duckdb::{Config, Connection, params};
use signalforge_shared::Mode;
use signalforge_shared::api::{HistogramBin, ModeMetrics, TurnWaits, WAIT_HISTOGRAM_BIN_S};
use signalforge_shared::sim::VehicleKind;

use super::batch::{BatchResult, approach_name, direction_name, kind_name, mode_name, turn_name};
use signalforge_shared::PerDir;

/// 匯出檔的基本檔名（不含副檔名）。
pub const VEHICLES_FILE: &str = "vehicles";
pub const TICKS_FILE: &str = "ticks";

/// 分析結果。
#[derive(Debug, Clone, PartialEq)]
pub struct Analysis {
    pub fixed: ModeMetrics,
    pub smart: ModeMetrics,
    /// `SELECT version()` 的實際值。
    pub duckdb_version: String,
}

/// 載入資料、用 SQL 算指標、匯出 Parquet 與 CSV 到 `export_dir`（會建立資料夾）。
pub fn analyze(batch: &BatchResult, export_dir: &Path) -> Result<Analysis> {
    let conn = open()?;
    load(&conn, batch)?;
    let duckdb_version: String = conn
        .query_row("SELECT version()", [], |r| r.get(0))
        .context("查詢 DuckDB 版本")?;
    let fixed = metrics(&conn, Mode::Fixed)?;
    let smart = metrics(&conn, Mode::Smart)?;
    export(&conn, export_dir)?;
    Ok(Analysis {
        fixed,
        smart,
        duckdb_version,
    })
}

/// 開 in-memory DuckDB，關掉 extension 的自動安裝與載入。
fn open() -> Result<Connection> {
    let config = Config::default()
        .enable_autoload_extension(false)?
        .with("autoinstall_known_extensions", "false")?
        .with("autoload_known_extensions", "false")?
        .threads(2)?
        .max_memory("256MB")?;
    Connection::open_in_memory_with_flags(config).context("開啟 DuckDB")
}

fn load(conn: &Connection, batch: &BatchResult) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE ticks (
            mode VARCHAR NOT NULL, t INTEGER NOT NULL, signal VARCHAR NOT NULL, remaining INTEGER NOT NULL,
            queue_ns INTEGER NOT NULL, queue_ew INTEGER NOT NULL,
            arrivals_ns INTEGER NOT NULL, arrivals_ew INTEGER NOT NULL,
            passed_ns BIGINT NOT NULL, passed_ew BIGINT NOT NULL
        );
        CREATE TABLE vehicles (
            mode VARCHAR NOT NULL, vehicle_id BIGINT NOT NULL, direction VARCHAR NOT NULL,
            approach VARCHAR NOT NULL, lane INTEGER NOT NULL, turn VARCHAR NOT NULL, kind VARCHAR NOT NULL,
            arrival_s INTEGER NOT NULL, departure_s INTEGER, wait_s INTEGER
        );",
    )
    .context("建立 DuckDB 資料表")?;

    let mut ticks = conn.appender("ticks").context("開啟 ticks appender")?;
    let mut vehicles = conn
        .appender("vehicles")
        .context("開啟 vehicles appender")?;
    for run in batch.modes() {
        let mode = mode_name(run.mode);
        for r in &run.ticks {
            ticks
                .append_row(params![
                    mode,
                    r.t as i32,
                    r.signal,
                    i32::from(r.remaining),
                    r.queue.ns as i32,
                    r.queue.ew as i32,
                    r.arrivals.ns as i32,
                    r.arrivals.ew as i32,
                    r.passed.ns as i64,
                    r.passed.ew as i64,
                ])
                .context("載入 ticks")?;
        }
        for v in &run.vehicles {
            vehicles
                .append_row(params![
                    mode,
                    v.vehicle_id as i64,
                    direction_name(v.direction),
                    approach_name(v.approach),
                    i32::from(v.lane),
                    turn_name(v.turn),
                    kind_name(v.kind),
                    v.arrival_s as i32,
                    v.departure_s.map(|d| d as i32),
                    v.wait_s().map(|w| w as i32),
                ])
                .context("載入 vehicles")?;
        }
    }
    ticks.flush().context("送出 ticks")?;
    vehicles.flush().context("送出 vehicles")?;
    Ok(())
}

/// 一個模式的指標，全部由 SQL 算出。
fn metrics(conn: &Connection, mode: Mode) -> Result<ModeMetrics> {
    let name = mode_name(mode);
    let car = kind_name(VehicleKind::Car);
    let amb = kind_name(VehicleKind::Ambulance);

    // 一般車輛的等待：avg、quantile_cont、max 都忽略 NULL（沒駛離的車）
    let sql = format!(
        "SELECT
            count(*) FILTER (WHERE kind = '{car}'),
            count(*) FILTER (WHERE kind = '{car}' AND departure_s IS NOT NULL),
            count(*) FILTER (WHERE kind = '{car}' AND departure_s IS NULL),
            avg(wait_s) FILTER (WHERE kind = '{car}'),
            quantile_cont(wait_s::DOUBLE, 0.5) FILTER (WHERE kind = '{car}'),
            quantile_cont(wait_s::DOUBLE, 0.9) FILTER (WHERE kind = '{car}'),
            quantile_cont(wait_s::DOUBLE, 0.99) FILTER (WHERE kind = '{car}'),
            max(wait_s) FILTER (WHERE kind = '{car}'),
            count(*) FILTER (WHERE kind = '{amb}'),
            count(*) FILTER (WHERE kind = '{amb}' AND departure_s IS NOT NULL),
            avg(wait_s) FILTER (WHERE kind = '{amb}'),
            max(wait_s) FILTER (WHERE kind = '{amb}'),
            avg(wait_s) FILTER (WHERE kind = '{car}' AND turn = 'left'),
            avg(wait_s) FILTER (WHERE kind = '{car}' AND turn = 'straight'),
            avg(wait_s) FILTER (WHERE kind = '{car}' AND turn = 'right')
         FROM vehicles WHERE mode = ?"
    );
    let (
        arrived,
        passed,
        unfinished,
        avg_wait_s,
        p50_wait_s,
        p90_wait_s,
        p99_wait_s,
        max_wait_s,
        ambulances,
        ambulances_passed,
        ambulance_avg_s,
        ambulance_max_s,
        wait_left,
        wait_straight,
        wait_right,
    ) = conn
        .query_row(&sql, [name], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, Option<f64>>(3)?,
                r.get::<_, Option<f64>>(4)?,
                r.get::<_, Option<f64>>(5)?,
                r.get::<_, Option<f64>>(6)?,
                r.get::<_, Option<i32>>(7)?,
                r.get::<_, i64>(8)?,
                r.get::<_, i64>(9)?,
                r.get::<_, Option<f64>>(10)?,
                r.get::<_, Option<i32>>(11)?,
                r.get::<_, Option<f64>>(12)?,
                r.get::<_, Option<f64>>(13)?,
                r.get::<_, Option<f64>>(14)?,
            ))
        })
        .with_context(|| format!("計算 {name} 的等待指標"))?;

    // 等待分布：從 0 連續到最大等待所在的那一格，空格補 0
    let bin = WAIT_HISTOGRAM_BIN_S;
    let hist_sql = format!(
        "WITH h AS (
            SELECT (wait_s // {bin})::BIGINT AS bin, count(*) AS n FROM vehicles
            WHERE mode = ? AND kind = '{car}' AND wait_s IS NOT NULL GROUP BY 1
         )
         SELECT b.bin, coalesce(h.n, 0)
         FROM generate_series(0::BIGINT, (SELECT coalesce(max(bin), -1) FROM h)) AS b(bin)
         LEFT JOIN h ON h.bin = b.bin
         ORDER BY b.bin"
    );
    let mut stmt = conn.prepare(&hist_sql).context("準備直方圖查詢")?;
    let wait_histogram = stmt
        .query_map([name], |r| {
            let from = r.get::<_, i64>(0)? as u32 * bin;
            Ok(HistogramBin {
                from_s: from,
                to_s: from + bin,
                count: r.get::<_, i64>(1)? as u64,
            })
        })
        .with_context(|| format!("計算 {name} 的等待分布"))?
        .collect::<std::result::Result<Vec<_>, _>>()
        .context("讀取等待分布")?;

    let (q_ns, q_ew) = conn
        .query_row(
            "SELECT max(queue_ns), max(queue_ew) FROM ticks WHERE mode = ?",
            [name],
            |r| Ok((r.get::<_, Option<i32>>(0)?, r.get::<_, Option<i32>>(1)?)),
        )
        .with_context(|| format!("計算 {name} 的最大排隊"))?;

    Ok(ModeMetrics {
        mode,
        arrived: arrived as u64,
        passed: passed as u64,
        unfinished: unfinished as u64,
        avg_wait_s,
        p50_wait_s,
        p90_wait_s,
        p99_wait_s,
        max_wait_s: max_wait_s.map(|w| w as u32),
        wait_histogram,
        max_queue: PerDir::new(q_ns.unwrap_or(0) as u32, q_ew.unwrap_or(0) as u32),
        ambulances: ambulances as u32,
        ambulances_passed: ambulances_passed as u32,
        ambulance_avg_s,
        ambulance_max_s: ambulance_max_s.map(|w| w as u32),
        avg_wait_by_turn: TurnWaits {
            left: wait_left,
            straight: wait_straight,
            right: wait_right,
        },
    })
}

/// 匯出檔的路徑：只由資料夾與列舉組出，不接受任何外部給的路徑字串。
pub fn export_path(export_dir: &Path, table: &str, ext: &str) -> PathBuf {
    export_dir.join(format!("{table}.{ext}"))
}

/// DuckDB 字串常值裡的路徑：反斜線換成斜線，單引號加倍。
fn sql_path(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "/")
        .replace('\'', "''")
}

fn export(conn: &Connection, dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)
        .with_context(|| format!("無法建立匯出資料夾 {}", dir.display()))?;
    let tables = [
        (
            VEHICLES_FILE,
            "SELECT * FROM vehicles ORDER BY mode, vehicle_id",
        ),
        (TICKS_FILE, "SELECT * FROM ticks ORDER BY mode, t"),
    ];
    for (table, select) in tables {
        let parquet = sql_path(&export_path(dir, table, "parquet"));
        let csv = sql_path(&export_path(dir, table, "csv"));
        conn.execute_batch(&format!(
            "COPY ({select}) TO '{parquet}' (FORMAT parquet);
             COPY ({select}) TO '{csv}' (FORMAT csv, HEADER true);"
        ))
        .with_context(|| format!("匯出 {table}"))?;
    }
    Ok(())
}

#[cfg(test)]
/// Parquet 是否靜態編進這個執行檔（不是執行期從網路裝的）。
///
/// 看 `duckdb_extensions()`：靜態連結的 extension `install_mode` 為 `STATICALLY_LINKED` 且已載入。
pub fn parquet_is_static() -> Result<bool> {
    let conn = open()?;
    let row: Option<(bool, String)> = conn
        .query_row(
            "SELECT loaded, install_mode FROM duckdb_extensions() WHERE extension_name = 'parquet'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .ok();
    Ok(matches!(row, Some((true, mode)) if mode == "STATICALLY_LINKED"))
}

#[cfg(test)]
/// 用 DuckDB 讀回 Parquet 檔，回傳筆數（驗證用）。
pub fn parquet_row_count(path: &Path) -> Result<u64> {
    let conn = open()?;
    let n: i64 = conn
        .query_row(
            &format!("SELECT count(*) FROM read_parquet('{}')", sql_path(path)),
            [],
            |r| r.get(0),
        )
        .with_context(|| format!("讀取 {}", path.display()))?;
    Ok(n as u64)
}

#[cfg(test)]
mod tests {
    use signalforge_shared::Scenario;
    use signalforge_shared::api::ExperimentRequest;

    use super::super::batch::{compute_metrics, run_batch};
    use super::super::test_support::temp_dir;
    use super::*;
    use crate::machine::TimingConfig;
    use signalforge_shared::sim::SimConfig;

    fn batch(scenario: Scenario, seed: u64, duration_s: u32) -> BatchResult {
        run_batch(
            &ExperimentRequest {
                scenario,
                seed,
                duration_s,
                ambulance_every_s: 120,
            },
            &TimingConfig::default(),
            &SimConfig::default(),
        )
        .unwrap()
    }

    fn assert_close(a: Option<f64>, b: Option<f64>, what: &str) {
        match (a, b) {
            (None, None) => {}
            (Some(x), Some(y)) => assert!((x - y).abs() < 1e-9, "{what}: {x} vs {y}"),
            _ => panic!("{what}: {a:?} vs {b:?}"),
        }
    }

    fn assert_same_metrics(sql: &ModeMetrics, rust: &ModeMetrics) {
        assert_eq!(sql.mode, rust.mode);
        assert_eq!(sql.arrived, rust.arrived);
        assert_eq!(sql.passed, rust.passed);
        assert_eq!(sql.unfinished, rust.unfinished);
        assert_close(sql.avg_wait_s, rust.avg_wait_s, "avg");
        assert_close(sql.p50_wait_s, rust.p50_wait_s, "p50");
        assert_close(sql.p90_wait_s, rust.p90_wait_s, "p90");
        assert_close(sql.p99_wait_s, rust.p99_wait_s, "p99");
        assert_eq!(sql.max_wait_s, rust.max_wait_s);
        assert_eq!(sql.wait_histogram, rust.wait_histogram);
        assert_eq!(sql.max_queue, rust.max_queue);
        assert_eq!(sql.ambulances, rust.ambulances);
        assert_eq!(sql.ambulances_passed, rust.ambulances_passed);
        assert_close(sql.ambulance_avg_s, rust.ambulance_avg_s, "救護車平均");
        assert_eq!(sql.ambulance_max_s, rust.ambulance_max_s);
        assert_close(
            sql.avg_wait_by_turn.left,
            rust.avg_wait_by_turn.left,
            "左轉",
        );
        assert_close(
            sql.avg_wait_by_turn.straight,
            rust.avg_wait_by_turn.straight,
            "直行",
        );
        assert_close(
            sql.avg_wait_by_turn.right,
            rust.avg_wait_by_turn.right,
            "右轉",
        );
    }

    #[test]
    fn duckdb_算的指標與_rust_算的一致() {
        for (scenario, seed) in [
            (Scenario::PeakAsymmetric, 20261222),
            (Scenario::OffPeakBalanced, 20261222),
            (Scenario::PeakAsymmetric, 1),
        ] {
            let b = batch(scenario, seed, 600);
            let dir = temp_dir("analysis");
            let a = analyze(&b, &dir).unwrap();
            assert_same_metrics(&a.fixed, &compute_metrics(&b.fixed));
            assert_same_metrics(&a.smart, &compute_metrics(&b.smart));
            assert!(a.duckdb_version.starts_with('v'), "{}", a.duckdb_version);
        }
    }

    #[test]
    fn 長時間的指標也一致_含未駛離的車() {
        let b = batch(Scenario::PeakAsymmetric, 42, 3600);
        let dir = temp_dir("analysis-long");
        let a = analyze(&b, &dir).unwrap();
        assert_same_metrics(&a.fixed, &compute_metrics(&b.fixed));
        assert_same_metrics(&a.smart, &compute_metrics(&b.smart));
    }

    #[test]
    fn 匯出的_parquet_讀回筆數一致() {
        let b = batch(Scenario::OffPeakBalanced, 9, 300);
        let dir = temp_dir("export-parquet");
        analyze(&b, &dir).unwrap();
        assert_eq!(
            parquet_row_count(&export_path(&dir, TICKS_FILE, "parquet")).unwrap(),
            b.tick_rows()
        );
        assert_eq!(
            parquet_row_count(&export_path(&dir, VEHICLES_FILE, "parquet")).unwrap(),
            b.vehicle_rows()
        );
    }

    #[test]
    fn 匯出的_csv_有表頭_筆數一致() {
        let b = batch(Scenario::OffPeakBalanced, 9, 300);
        let dir = temp_dir("export-csv");
        analyze(&b, &dir).unwrap();

        let ticks = std::fs::read_to_string(export_path(&dir, TICKS_FILE, "csv")).unwrap();
        let mut lines = ticks.lines();
        assert_eq!(
            lines.next().unwrap(),
            "mode,t,signal,remaining,queue_ns,queue_ew,arrivals_ns,arrivals_ew,passed_ns,passed_ew"
        );
        assert_eq!(lines.count() as u64, b.tick_rows());

        let vehicles = std::fs::read_to_string(export_path(&dir, VEHICLES_FILE, "csv")).unwrap();
        let mut lines = vehicles.lines();
        assert_eq!(
            lines.next().unwrap(),
            "mode,vehicle_id,direction,approach,lane,turn,kind,arrival_s,departure_s,wait_s"
        );
        let rows: Vec<_> = lines.collect();
        assert_eq!(rows.len() as u64, b.vehicle_rows());
        // 還沒駛離的車：departure_s 與 wait_s 是空值（CSV 的空欄位）
        let unfinished = rows.iter().filter(|l| l.ends_with(",,")).count() as u64;
        assert_eq!(
            unfinished,
            compute_metrics(&b.fixed).unfinished + compute_metrics(&b.smart).unfinished
        );
    }

    #[test]
    fn 同一批資料重複分析結果完全相同() {
        let b = batch(Scenario::PeakAsymmetric, 20261222, 600);
        let (d1, d2) = (temp_dir("again-a"), temp_dir("again-b"));
        let a1 = analyze(&b, &d1).unwrap();
        let a2 = analyze(&b, &d2).unwrap();
        assert_eq!(a1, a2);
        // 匯出的 CSV 逐位元組相同
        for table in [TICKS_FILE, VEHICLES_FILE] {
            assert_eq!(
                std::fs::read(export_path(&d1, table, "csv")).unwrap(),
                std::fs::read(export_path(&d2, table, "csv")).unwrap()
            );
        }
    }

    #[test]
    fn parquet_是靜態編進來的_沒有執行期下載() {
        assert!(
            parquet_is_static().unwrap(),
            "duckdb_extensions() 沒顯示 parquet 為靜態連結"
        );
        // 自動安裝／載入已關閉：要求載入不在清單的 extension 會直接失敗，而不是去下載
        let conn = open().unwrap();
        let err = conn.execute_batch("LOAD httpfs").unwrap_err().to_string();
        assert!(!err.is_empty());
    }

    #[test]
    fn 路徑中的單引號與反斜線被正確處理() {
        assert_eq!(sql_path(Path::new(r"C:\a\b'c.csv")), "C:/a/b''c.csv");
    }
}
