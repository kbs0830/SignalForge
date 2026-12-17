-- 下匝道停等區與「回堵到國道」指標。不改 0001–0003；舊紀錄（沒有這些指標）保留可讀，新欄位是 NULL。

-- 這次實驗採用的下匝道停等區每車道可停台數（依這次的車道配置）
ALTER TABLE experiments ADD COLUMN ramp_storage_per_lane INTEGER;

-- 每秒時序：這一秒結束時各路口的下匝道溢出台數，以及到這一秒為止累計的回堵秒數（溢出台數 > 0 的秒數）。
-- experiment_ticks 是 WITHOUT ROWID 資料表，SQLite 允許 ADD COLUMN（舊列的新欄位是 NULL）。
ALTER TABLE experiment_ticks ADD COLUMN ramp_overflow_w INTEGER;
ALTER TABLE experiment_ticks ADD COLUMN ramp_overflow_e INTEGER;
ALTER TABLE experiment_ticks ADD COLUMN ramp_overflow_s_w INTEGER;
ALTER TABLE experiment_ticks ADD COLUMN ramp_overflow_s_e INTEGER;
