//! DuckDB 分析與匯出。
//!
//! 每次實驗開一個 in-memory DuckDB，用 Appender 把同一批每秒時序與逐台紀錄載入（欄位同 SQLite 的新欄位，
//! 舊模型的欄位不存在），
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
use signalforge_shared::api::{
    HistogramBin, ModeMetrics, PerJunction, PerLink, RouteWait, WAIT_HISTOGRAM_BIN_S,
};
use signalforge_shared::geo::RouteClass;
use signalforge_shared::sim::VehicleKind;

use super::batch::{BatchResult, dest_name, kind_name, mode_name};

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
            mode VARCHAR NOT NULL, t INTEGER NOT NULL,
            signal_w VARCHAR NOT NULL, remaining_w INTEGER NOT NULL, phase_w INTEGER,
            signal_e VARCHAR NOT NULL, remaining_e INTEGER NOT NULL, phase_e INTEGER,
            queue_w INTEGER NOT NULL, queue_e INTEGER NOT NULL,
            link_eb_occupancy INTEGER NOT NULL, link_wb_occupancy INTEGER NOT NULL,
            link_eb_full_s INTEGER NOT NULL, link_wb_full_s INTEGER NOT NULL,
            weaving_conflicts BIGINT NOT NULL, arrivals INTEGER NOT NULL, passed BIGINT NOT NULL,
            ramp_overflow_w INTEGER NOT NULL, ramp_overflow_e INTEGER NOT NULL,
            ramp_overflow_s_w INTEGER NOT NULL, ramp_overflow_s_e INTEGER NOT NULL
        );
        CREATE TABLE vehicles (
            mode VARCHAR NOT NULL, vehicle_id BIGINT NOT NULL, route_class VARCHAR NOT NULL,
            kind VARCHAR NOT NULL, arrival_s INTEGER NOT NULL, departure_s INTEGER,
            wait_w_s INTEGER, wait_e_s INTEGER, wait_s INTEGER, final_dest VARCHAR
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
                    r.signal.w,
                    i32::from(r.remaining.w),
                    r.phase.w.map(i32::from),
                    r.signal.e,
                    i32::from(r.remaining.e),
                    r.phase.e.map(i32::from),
                    r.queue.w as i32,
                    r.queue.e as i32,
                    r.link_occupancy.eastbound as i32,
                    r.link_occupancy.westbound as i32,
                    r.link_full_s.eastbound as i32,
                    r.link_full_s.westbound as i32,
                    r.weaving_conflicts as i64,
                    r.arrivals as i32,
                    r.passed as i64,
                    r.ramp_overflow.w as i32,
                    r.ramp_overflow.e as i32,
                    r.ramp_overflow_s.w as i32,
                    r.ramp_overflow_s.e as i32,
                ])
                .context("載入 ticks")?;
        }
        for v in &run.vehicles {
            vehicles
                .append_row(params![
                    mode,
                    v.vehicle_id as i64,
                    v.class.key(),
                    kind_name(v.kind),
                    v.arrival_s as i32,
                    v.departure_s.map(|d| d as i32),
                    v.wait_w_s.map(|w| w as i32),
                    v.wait_e_s.map(|w| w as i32),
                    v.wait_s().map(|w| w as i32),
                    v.final_dest.map(dest_name),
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

    // 一般車輛的等待（各停止線排隊秒數的總和）：avg、quantile_cont、max 都忽略 NULL（沒離開系統的車）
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
            max(wait_s) FILTER (WHERE kind = '{amb}')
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

    // 依路線類別的平均等待（只算已離開系統的一般車輛）；14 類都列，沒有車的 n = 0、平均 None
    let mut stmt = conn
        .prepare(&format!(
            "SELECT route_class, count(wait_s), avg(wait_s) FROM vehicles
             WHERE mode = ? AND kind = '{car}' GROUP BY route_class"
        ))
        .context("準備路線類別查詢")?;
    let by_class: Vec<(String, i64, Option<f64>)> = stmt
        .query_map([name], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .with_context(|| format!("計算 {name} 的各路線平均等待"))?
        .collect::<std::result::Result<_, _>>()
        .context("讀取各路線平均等待")?;
    let avg_wait_by_route = RouteClass::ALL
        .iter()
        .map(|&class| {
            let found = by_class.iter().find(|(key, _, _)| key == class.key());
            RouteWait::new(
                class,
                found.map_or(0, |(_, n, _)| *n as u64),
                found.and_then(|(_, _, avg)| *avg),
            )
        })
        .collect();

    // 最大排隊、連接段累計滿載秒數、交織衝突、匝道回堵秒數（累計值取最大＝最後一秒）與最大溢出台數
    let (q_w, q_e, full_eb, full_wb, weaving, ramp_s_w, ramp_s_e, ramp_max_w, ramp_max_e) = conn
        .query_row(
            "SELECT max(queue_w), max(queue_e), max(link_eb_full_s), max(link_wb_full_s), max(weaving_conflicts),
                    max(ramp_overflow_s_w), max(ramp_overflow_s_e),
                    max(ramp_overflow_w), max(ramp_overflow_e)
             FROM ticks WHERE mode = ?",
            [name],
            |r| {
                Ok((
                    r.get::<_, Option<i32>>(0)?,
                    r.get::<_, Option<i32>>(1)?,
                    r.get::<_, Option<i32>>(2)?,
                    r.get::<_, Option<i32>>(3)?,
                    r.get::<_, Option<i64>>(4)?,
                    r.get::<_, Option<i32>>(5)?,
                    r.get::<_, Option<i32>>(6)?,
                    r.get::<_, Option<i32>>(7)?,
                    r.get::<_, Option<i32>>(8)?,
                ))
            },
        )
        .with_context(|| format!("計算 {name} 的排隊與連接段指標"))?;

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
        max_queue: Default::default(),
        ambulances: ambulances as u32,
        ambulances_passed: ambulances_passed as u32,
        ambulance_avg_s,
        ambulance_max_s: ambulance_max_s.map(|w| w as u32),
        avg_wait_by_turn: Default::default(),
        max_queue_by_junction: PerJunction {
            w: q_w.unwrap_or(0) as u32,
            e: q_e.unwrap_or(0) as u32,
        },
        link_full_s: PerLink {
            eastbound: full_eb.unwrap_or(0) as u32,
            westbound: full_wb.unwrap_or(0) as u32,
        },
        weaving_conflicts: weaving.unwrap_or(0) as u64,
        ramp_overflow_s: PerJunction {
            w: ramp_s_w.unwrap_or(0) as u32,
            e: ramp_s_e.unwrap_or(0) as u32,
        },
        max_ramp_overflow: PerJunction {
            w: ramp_max_w.unwrap_or(0) as u32,
            e: ramp_max_e.unwrap_or(0) as u32,
        },
        avg_wait_by_route,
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
    use signalforge_shared::geo::Layout;

    use super::super::batch::{compute_metrics, run_batch};
    use super::super::test_support::temp_dir;
    use super::*;
    use crate::machine::TimingConfig;
    use signalforge_shared::sim::SimConfig;

    fn batch(scenario: Scenario, seed: u64, duration_s: u32) -> BatchResult {
        batch_with(scenario, seed, duration_s, Layout::After)
    }

    fn batch_with(scenario: Scenario, seed: u64, duration_s: u32, layout: Layout) -> BatchResult {
        run_batch(
            &ExperimentRequest {
                scenario,
                seed,
                duration_s,
                ambulance_every_s: 120,
                layout,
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
        assert_eq!(sql.max_queue_by_junction, rust.max_queue_by_junction);
        assert_eq!(sql.link_full_s, rust.link_full_s);
        assert_eq!(sql.weaving_conflicts, rust.weaving_conflicts);
        assert_eq!(sql.ambulances, rust.ambulances);
        assert_eq!(sql.ambulances_passed, rust.ambulances_passed);
        assert_close(sql.ambulance_avg_s, rust.ambulance_avg_s, "救護車平均");
        assert_eq!(sql.ambulance_max_s, rust.ambulance_max_s);
        assert_eq!(sql.avg_wait_by_route.len(), 14);
        assert_eq!(sql.avg_wait_by_route.len(), rust.avg_wait_by_route.len());
        for (a, b) in sql.avg_wait_by_route.iter().zip(&rust.avg_wait_by_route) {
            assert_eq!((a.class, a.n, &a.label), (b.class, b.n, &b.label));
            assert_close(a.avg_wait_s, b.avg_wait_s, a.class.key());
        }
    }

    #[test]
    fn duckdb_算的指標與_rust_算的一致() {
        for (scenario, seed, layout) in [
            (Scenario::PeakAsymmetric, 20261222, Layout::Before),
            (Scenario::PeakAsymmetric, 20261222, Layout::After),
            (Scenario::OffPeakBalanced, 20261222, Layout::After),
            (Scenario::PeakAsymmetric, 1, Layout::After),
        ] {
            let b = batch_with(scenario, seed, 600, layout);
            let dir = temp_dir("analysis");
            let a = analyze(&b, &dir).unwrap();
            assert_same_metrics(&a.fixed, &compute_metrics(&b.fixed));
            assert_same_metrics(&a.smart, &compute_metrics(&b.smart));
            assert!(a.duckdb_version.starts_with('v'), "{}", a.duckdb_version);
        }
    }

    #[test]
    fn 長時間的指標也一致_含沒離開系統的車() {
        let b = batch_with(Scenario::PeakAsymmetric, 42, 3600, Layout::Before);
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
    fn 匯出的_csv_有表頭_欄位與筆數一致() {
        let b = batch(Scenario::OffPeakBalanced, 9, 300);
        let dir = temp_dir("export-csv");
        analyze(&b, &dir).unwrap();

        let ticks = std::fs::read_to_string(export_path(&dir, TICKS_FILE, "csv")).unwrap();
        let mut lines = ticks.lines();
        assert_eq!(
            lines.next().unwrap(),
            "mode,t,signal_w,remaining_w,phase_w,signal_e,remaining_e,phase_e,queue_w,queue_e,\
             link_eb_occupancy,link_wb_occupancy,link_eb_full_s,link_wb_full_s,weaving_conflicts,arrivals,passed,\
             ramp_overflow_w,ramp_overflow_e,ramp_overflow_s_w,ramp_overflow_s_e"
        );
        assert_eq!(lines.count() as u64, b.tick_rows());

        let vehicles = std::fs::read_to_string(export_path(&dir, VEHICLES_FILE, "csv")).unwrap();
        let mut lines = vehicles.lines();
        assert_eq!(
            lines.next().unwrap(),
            "mode,vehicle_id,route_class,kind,arrival_s,departure_s,wait_w_s,wait_e_s,wait_s,final_dest"
        );
        let rows: Vec<_> = lines.collect();
        assert_eq!(rows.len() as u64, b.vehicle_rows());
        // 還沒離開系統的車：離開時間、總等待、去向是空值（CSV 的空欄位）；總等待與去向是最後兩欄；只數一般車輛（救護車另計）
        let unfinished = rows
            .iter()
            .filter(|l| l.contains(",car,") && l.ends_with(",,"))
            .count() as u64;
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
