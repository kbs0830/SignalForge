-- 車道模型：每個來向有 1–3 條車道，車輛有轉向。
-- 舊紀錄（單隊伍模型）這些欄位是 NULL，不改 0001。

-- 這次實驗用的車道與轉向設定
ALTER TABLE experiments ADD COLUMN lanes_per_approach INTEGER;
ALTER TABLE experiments ADD COLUMN turn_left REAL;
ALTER TABLE experiments ADD COLUMN turn_right REAL;
ALTER TABLE experiments ADD COLUMN left_turn_headway_s INTEGER;

-- 逐台紀錄：來向（north/south/east/west）、車道（0 = 最內側）、轉向（left/straight/right）
ALTER TABLE experiment_vehicles ADD COLUMN approach TEXT;
ALTER TABLE experiment_vehicles ADD COLUMN lane INTEGER;
ALTER TABLE experiment_vehicles ADD COLUMN turn TEXT;
