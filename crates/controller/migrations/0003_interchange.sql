-- 中正路交流道模型（兩個路口＋連接段）。不改 0001、0002；舊紀錄（單一路口模型，#1–#4）保留可讀，新欄位是 NULL。
-- 新紀錄的 experiments.model 是 'interchange'，舊紀錄是 'intersection'。

-- ---------- experiments ----------

-- 模型：舊紀錄用預設值 'intersection'
ALTER TABLE experiments ADD COLUMN model TEXT NOT NULL DEFAULT 'intersection';
-- 車道配置：before（現況）／after（改善後）
ALTER TABLE experiments ADD COLUMN layout TEXT;
-- 連接段參數
ALTER TABLE experiments ADD COLUMN link_travel_s INTEGER;
ALTER TABLE experiments ADD COLUMN link_storage_per_lane INTEGER;
-- 這次實驗的車流設定
ALTER TABLE experiments ADD COLUMN volume_pct INTEGER;
ALTER TABLE experiments ADD COLUMN offramp_right_pct INTEGER;
ALTER TABLE experiments ADD COLUMN frontage_onramp_pct INTEGER;
-- 這次實驗的配時設定
ALTER TABLE experiments ADD COLUMN fixed_green_s INTEGER;
ALTER TABLE experiments ADD COLUMN smart_max_green_s INTEGER;
ALTER TABLE experiments ADD COLUMN fixed_offset_s INTEGER;

-- ---------- experiment_ticks ----------
-- 舊表的 signal、remaining、queue_*、arrivals_*、passed_* 都是 NOT NULL，新紀錄沒有這些欄位；
-- SQLite 不能改欄位的 NOT NULL，所以重建資料表：舊欄位全部放寬成可為 NULL，舊列原封不動複製。

CREATE TABLE experiment_ticks_new (
    experiment_id INTEGER NOT NULL REFERENCES experiments (id) ON DELETE CASCADE,
    mode          TEXT    NOT NULL CHECK (mode IN ('fixed', 'smart')),
    t             INTEGER NOT NULL,
    -- 舊模型（單一路口）：號誌、兩向排隊、兩向到達與累計通過。新紀錄是 NULL
    signal        TEXT,
    remaining     INTEGER,
    queue_ns      INTEGER,
    queue_ew      INTEGER,
    arrivals_ns   INTEGER,
    arrivals_ew   INTEGER,
    passed_ns     INTEGER,
    passed_ew     INTEGER,
    -- 交流道模型：這一秒開始時兩個路口（w 西側、e 東側）的號誌狀態、剩餘秒數、所屬時相（全紅與行人時相沒有）
    signal_w      TEXT,
    remaining_w   INTEGER,
    phase_w       INTEGER,
    signal_e      TEXT,
    remaining_e   INTEGER,
    phase_e       INTEGER,
    -- 這一秒結束時兩個路口各車道排隊總和
    queue_w       INTEGER,
    queue_e       INTEGER,
    -- 這一秒結束時兩條連接段的占用（行駛中＋下游被供車來向的排隊）與累計滿載秒數
    link_eb_occupancy INTEGER,
    link_wb_occupancy INTEGER,
    link_eb_full_s    INTEGER,
    link_wb_full_s    INTEGER,
    -- 累計交織衝突次數
    weaving_conflicts INTEGER,
    -- 這一秒新到達的一般車輛與累計離開系統的一般車輛
    arrivals      INTEGER,
    passed        INTEGER,
    PRIMARY KEY (experiment_id, mode, t)
) WITHOUT ROWID;

INSERT INTO experiment_ticks_new
    (experiment_id, mode, t, signal, remaining, queue_ns, queue_ew, arrivals_ns, arrivals_ew, passed_ns, passed_ew)
SELECT experiment_id, mode, t, signal, remaining, queue_ns, queue_ew, arrivals_ns, arrivals_ew, passed_ns, passed_ew
FROM experiment_ticks;

DROP TABLE experiment_ticks;
ALTER TABLE experiment_ticks_new RENAME TO experiment_ticks;

-- ---------- experiment_vehicles ----------
-- 舊表的 direction 是 NOT NULL 且只允許 north_south／east_west；新紀錄沒有它，同樣重建。

CREATE TABLE experiment_vehicles_new (
    experiment_id INTEGER NOT NULL REFERENCES experiments (id) ON DELETE CASCADE,
    mode          TEXT    NOT NULL CHECK (mode IN ('fixed', 'smart')),
    vehicle_id    INTEGER NOT NULL,
    kind          TEXT    NOT NULL CHECK (kind IN ('car', 'ambulance')),
    -- 新模型：進入整個系統的秒數。舊模型：到達停止線的秒數
    arrival_s     INTEGER NOT NULL,
    -- 離開整個系統的秒數；實驗結束時還在系統內（排隊中或在連接段上）為 NULL
    departure_s   INTEGER,
    -- 總排隊秒數（新模型：各停止線排隊秒數的總和，連接段行駛時間不算）；沒離開為 NULL
    wait_s        INTEGER,
    -- 舊模型（單一路口）才有：方向、來向、車道、轉向。新紀錄是 NULL
    direction     TEXT,
    approach      TEXT,
    lane          INTEGER,
    turn          TEXT,
    -- 交流道模型：路線類別（12 種）、在西側／東側停止線排隊的秒數、離開時的去向
    route_class   TEXT,
    wait_w_s      INTEGER,
    wait_e_s      INTEGER,
    final_dest    TEXT,
    PRIMARY KEY (experiment_id, mode, vehicle_id)
) WITHOUT ROWID;

INSERT INTO experiment_vehicles_new
    (experiment_id, mode, vehicle_id, kind, arrival_s, departure_s, wait_s, direction, approach, lane, turn)
SELECT experiment_id, mode, vehicle_id, kind, arrival_s, departure_s, wait_s, direction, approach, lane, turn
FROM experiment_vehicles;

DROP TABLE experiment_vehicles;
ALTER TABLE experiment_vehicles_new RENAME TO experiment_vehicles;
