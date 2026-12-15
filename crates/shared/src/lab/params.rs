//! 路口實驗室的模型參數。每一項的出處、是否查證，記在 `docs/LAB-MODEL.md`。

/// 模擬步長（秒）。
pub const DT: f64 = 0.1;
/// 小客車長度（公尺）。
pub const VEH_LEN: f64 = 4.5;
/// 車道寬（公尺）。
pub const LANE_W: f64 = 3.5;

// ---- IDM（Treiber, Hennecke, Helbing 2000）----
/// 最大加速度（m/s²）。
pub const IDM_A: f64 = 1.8;
/// 舒適減速度（m/s²）。
pub const IDM_B: f64 = 2.0;
/// 靜止最小間距（m）。
pub const IDM_S0: f64 = 2.0;
/// 期望時間間距（s）。
pub const IDM_T: f64 = 1.1;
/// 物理煞車上限（m/s²），超過就算煞不住。
pub const A_BRAKE_MAX: f64 = 8.0;
/// 黃燈／紅燈時「還煞得住」的減速度門檻（ITE 黃燈公式用 3.05 m/s²＝10 ft/s²）。
pub const B_STOP: f64 = 3.05;

// ---- 起步反應 ----
/// 綠燈亮（或閘門打開）後，停著的第一輛車的反應時間（s）。
pub const REACT_GREEN: f64 = 1.0;
/// 前車起步後，停著的後車的反應時間（s）。
pub const REACT_FOLLOW: f64 = 0.5;

// ---- 速度 ----
/// 路口內各動線的速度上限（m/s）。
pub const SPEED_THROUGH_CAP: f64 = 13.9;
pub const SPEED_LEFT: f64 = 6.0;
pub const SPEED_RIGHT: f64 = 5.0;
/// 圓環環道速度上限（m/s，約 25 km/h）。
pub const SPEED_RING: f64 = 7.0;
/// 無管制路口的警戒速度（m/s，約 29 km/h）。
pub const SPEED_CAUTION: f64 = 8.0;
/// 讓路標誌接近停止線的速度上限（m/s）。
pub const SPEED_YIELD: f64 = 6.0;
/// 期望速度個體差（標準差，倍率）。
pub const V0_SD: f64 = 0.07;

// ---- 空檔接受（秒）----
/// 主道左轉讓對向直行（HCM 非號誌路口表）。
pub const TC_LEFT_MAJOR: f64 = 4.1;
/// 次道左轉／直行／右轉（HCM 非號誌路口表）。
pub const TC_MINOR_LEFT: f64 = 7.1;
pub const TC_MINOR_THROUGH: f64 = 6.5;
pub const TC_MINOR_RIGHT: f64 = 6.2;
/// 同一時相內的匯入（兩動線進同一出口車道）。模型假設。
pub const TC_MERGE: f64 = 2.0;
/// 圓環單車道進口臨界空檔（秒）。
pub const TC_ROUNDABOUT: f64 = 4.9;
/// 讓路標誌（不用完全停下）相對停車標誌的臨界空檔折減（秒）。模型假設。
pub const YIELD_TC_REDUCE: f64 = 1.0;
/// 個別駕駛臨界空檔的變異（標準差，倍率）。模型假設。
pub const TC_SD: f64 = 0.12;
/// 「危險空檔」門檻：接受的空檔小於此值就記一次。模型假設。
pub const SAFE_GAP_S: f64 = 3.0;
/// 等待越久越沒耐心：每秒折減臨界空檔的比例與上限。模型假設。
pub const IMPATIENCE_PER_S: f64 = 0.01;
pub const IMPATIENCE_MAX: f64 = 0.25;
/// 對向左轉車擋視線時，對向直行車被看漏的機率。模型假設。
pub const P_HIDDEN: f64 = 0.35;
/// 偏心式左轉道縮短到衝突點的距離，換算成臨界空檔的折減（秒）。模型假設。
pub const OFFSET_TC_REDUCE: f64 = 0.3;
/// 估算他車到達時間用的最低速度（m/s）。
pub const V_MIN_ARRIVE: f64 = 3.0;
/// 衝突區重疊判定半徑（m）：兩車中心各在衝突點此半徑內。
pub const OVERLAP_R: f64 = 3.25;
/// 偵測他車的範圍（m）。
pub const LOOKAHEAD: f64 = 120.0;

// ---- 號誌 ----
/// 飽和流量（veh/h/車道），對應 2.0 秒飽和車間距。
pub const SAT_FLOW: f64 = 1800.0;
/// 感應式：偵測區長度（停止線往上游，m）。
pub const DET_LEN: f64 = 35.0;
/// 感應式：需求（呼叫）偵測距離（m）。
pub const CALL_LEN: f64 = 150.0;
/// 黃燈（ITE）：駕駛反應時間（s）。
pub const YELLOW_T_REACT: f64 = 1.0;
/// 全紅：清空車長（m）。
pub const ALL_RED_CLEAR_LEN: f64 = 6.0;
/// 固定配時：最短綠燈（s）。
pub const MIN_GREEN_FIXED: f64 = 7.0;

/// 許可式左轉「搶尾」（sneaker）：黃燈開始後多久內、至少要多大的空檔（秒）。模型假設，
/// 現象依據 HCM 號誌路口許可式左轉的「每週期約 1–2 台搶尾」說法（數值未查證）。
pub const SNEAK_WINDOW_S: f64 = 2.0;
pub const SNEAK_TC: f64 = 2.0;
/// 讓行時，除了臨界空檔，還要求空檔不小於「自己通過衝突點所需時間」加這個餘裕（秒）。模型假設。
pub const CLEAR_MARGIN_S: f64 = 0.5;
