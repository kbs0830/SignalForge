# 匯出檔大小與實驗耗時（2026-12-15）

方法：用 debug 版 controller（獨立埠與資料夾，不碰正式行程），對 `POST /api/experiments/run` 送
`{"scenario":"peak_asymmetric","seed":20261222,"duration_s":600,"layout":"after"}`，再用
`GET /api/experiments/1/export?format=csv|parquet&table=vehicles|ticks` 下載。機器上同時有別的編譯在跑，debug 版比 release 慢。

| 表 | 列數 | CSV（位元組） | Parquet（位元組） | CSV／Parquet |
|---|---|---|---|---|
| vehicles | 2,216 | 105,170 | 22,404 | 4.7 倍 |
| ticks | 1,200 | 65,473 | 15,756 | 4.2 倍 |

controller 回傳的 `timings`，同一請求連跑 5 次（毫秒）：

| 段 | 5 次原始值 | 中位數 |
|---|---|---|
| 批次模擬（600 秒 × 固定與智慧） | 30.2、47.5、56.0、42.9、28.8 | 42.9 |
| 寫入 SQLite | 23.7、29.4、31.4、20.5、25.5 | 25.5 |
| DuckDB 分析與匯出 | 741.8、646.7、994.9、505.4、669.5 | 669.5 |

`speedup`（模擬時間相對於批次模擬耗時）5 次為 39,710、25,243、21,443、27,988、41,647 倍。

重跑量測：`python3 run_all.py`（Rust／Python 對照與序列化，需先在本目錄 `cargo build --release`）。
