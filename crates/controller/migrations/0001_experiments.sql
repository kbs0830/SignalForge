-- 對照實驗：一次實驗一列，每秒時序與逐台紀錄各一張表（兩個模式的資料都在裡面，用 mode 欄位區分）。

CREATE TABLE experiments (
    id                INTEGER PRIMARY KEY AUTOINCREMENT,
    -- 建立時間（Unix 毫秒）
    created_ms        INTEGER NOT NULL,
    scenario          TEXT    NOT NULL,
    -- 種子是 u64，這裡以位元不變的方式存成 i64（超過 2^63 會顯示成負數，讀回時轉回來）
    seed              INTEGER NOT NULL,
    duration_s        INTEGER NOT NULL,
    ambulance_every_s INTEGER NOT NULL,
    -- 實測耗時（毫秒）與加速倍率；summary_json 另存一份完整摘要供列表直接回傳
    simulate_ms       REAL    NOT NULL,
    store_ms          REAL,
    analyze_ms        REAL,
    speedup           REAL    NOT NULL,
    tick_rows         INTEGER NOT NULL,
    vehicle_rows      INTEGER NOT NULL,
    duckdb_version    TEXT,
    -- 分析完成後才寫入；NULL 代表實驗還在跑或中途失敗（啟動時會清掉）
    summary_json      TEXT
);

CREATE INDEX idx_experiments_created ON experiments (created_ms DESC);

CREATE TABLE experiment_ticks (
    experiment_id INTEGER NOT NULL REFERENCES experiments (id) ON DELETE CASCADE,
    mode          TEXT    NOT NULL CHECK (mode IN ('fixed', 'smart')),
    -- 模擬秒（從 0 開始）
    t             INTEGER NOT NULL,
    -- 這一秒開始時的號誌狀態名稱與剩餘秒數
    signal        TEXT    NOT NULL,
    remaining     INTEGER NOT NULL,
    -- 這一秒結束時兩向的排隊（含等待中的救護車）
    queue_ns      INTEGER NOT NULL,
    queue_ew      INTEGER NOT NULL,
    -- 這一秒新到達的一般車輛
    arrivals_ns   INTEGER NOT NULL,
    arrivals_ew   INTEGER NOT NULL,
    -- 累計通過的一般車輛
    passed_ns     INTEGER NOT NULL,
    passed_ew     INTEGER NOT NULL,
    PRIMARY KEY (experiment_id, mode, t)
) WITHOUT ROWID;

CREATE TABLE experiment_vehicles (
    experiment_id INTEGER NOT NULL REFERENCES experiments (id) ON DELETE CASCADE,
    mode          TEXT    NOT NULL CHECK (mode IN ('fixed', 'smart')),
    vehicle_id    INTEGER NOT NULL,
    direction     TEXT    NOT NULL CHECK (direction IN ('north_south', 'east_west')),
    kind          TEXT    NOT NULL CHECK (kind IN ('car', 'ambulance')),
    arrival_s     INTEGER NOT NULL,
    -- 實驗結束時還在排隊的車沒有駛離時間與等待秒數（NULL）
    departure_s   INTEGER,
    wait_s        INTEGER,
    PRIMARY KEY (experiment_id, mode, vehicle_id)
) WITHOUT ROWID;
