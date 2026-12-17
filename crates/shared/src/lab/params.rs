//! 路口實驗室的模型參數。每一項的出處、是否查證，記在 `docs/LAB-MODEL.md`。

/// 模擬步長（秒）。
pub const DT: f64 = 0.1;
/// 小客車長度（公尺）。
pub const VEH_LEN: f64 = 4.5;
/// 車道寬（公尺）。《市區道路及附屬工程設計規範》一般路段每車道標準寬 3.25 m（最小 2.80 m），出處見 docs/lab/references-addendum.md §2。
pub const LANE_W: f64 = 3.25;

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
/// 非號誌路口幹道左轉讓對向直行：小型車 3.4 s。《2022 年臺灣公路容量手冊》表 14.5（p.14-14），臺灣實測。
pub const TC_LEFT_MAJOR: f64 = 3.4;
/// 號誌路口許可式左轉：手冊 §13.5.7（p.13-28）建議 3.75 s（臺北觀測約 3.4–4.0 s）。
pub const TC_LEFT_SIGNAL: f64 = 3.75;
/// 非號誌路口支道左轉／直進／右轉：小型車 4.7／4.0／2.5 s。同上，表 14.5（p.14-14），臺灣實測。
pub const TC_MINOR_LEFT: f64 = 4.7;
pub const TC_MINOR_THROUGH: f64 = 4.0;
pub const TC_MINOR_RIGHT: f64 = 2.5;
/// 「停」管制的調整（表 14.5 附註）：支道左轉 +7%、支道直進 +18%、右轉不調。
pub const STOP_ADJ_LEFT: f64 = 1.07;
pub const STOP_ADJ_THROUGH: f64 = 1.18;
/// 同一時相內的匯入（兩動線進同一出口車道）。模型假設。
pub const TC_MERGE: f64 = 2.0;
/// 合流（先到先走）時，排頭車已經等了這麼久、而且比來車等得更久，來車就要讓它先走（防止飽和的車流永遠不讓合流的車進去；
/// 本專題假設 120 秒，約兩個以上的週期，正常車流下的紅燈等待遠小於它；沒有文獻依據）。
pub const STARVE_S: f64 = 120.0;
/// 號誌路口的排頭車在自己的綠燈裡連續等超過這麼久（約兩個以上週期），就當成互等死結，放行這一輛（秒；本專題假設，沒有出處）。
/// 放行次數另外計（`stuck_released`），預設題目 100% 流量下應該是 0，不計入全場死結的 `forced_released`。
pub const SIGNAL_STUCK_S: f64 = 300.0;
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
/// 全紅：清空車長（m）。
pub const ALL_RED_CLEAR_LEN: f64 = 6.0;
/// 固定配時：最短綠燈（s）。
pub const MIN_GREEN_FIXED: f64 = 7.0;

/// 許可式左轉「燈號轉換時段內清出」：黃燈期間，已在停止線等候的左轉車，每個週期每個來向最多這麼多輛，
/// 可用較短的空檔（`SNEAK_TC`）通過。依據《2022 年臺灣公路容量手冊》表 13.15（p.13-26）：
/// 「燈號轉換後左轉 Ny」路口寬 20 m 觀察 2.30–2.47 輛、建議 2.45 輛；本模型取整數 2（保守）。
pub const SNEAK_PER_CYCLE: u8 = 2;
/// 清出時接受的最小空檔（秒）。模型假設。
pub const SNEAK_TC: f64 = 2.0;
/// 讓行時，除了臨界空檔，還要求空檔不小於「自己通過衝突點所需時間」加這個餘裕（秒）。模型假設。
pub const CLEAR_MARGIN_S: f64 = 0.5;

// ---- 機車與自行車（出處與查證結果見 docs/LAB-MODEL.md §9）----
/// 機車車長（m）。模型假設，未查證。
pub const MOTO_LEN: f64 = 2.0;
/// 機車最大加速度（m/s²）。模型假設，未查證（沒有找到可引用的台灣量測值）。
pub const MOTO_A: f64 = 3.0;
/// 機車靜止最小間距（m）。模型假設。
pub const MOTO_S0: f64 = 1.0;
/// 自行車車長（m）。模型假設，未查證。
pub const BIKE_LEN: f64 = 1.8;
/// 自行車最大加速度（m/s²）。文獻區間 0.23–1.07（Twaddle & Grigoropoulos 2016 回顧），取設計值 1.0。
pub const BIKE_A: f64 = 1.0;
/// 自行車靜止最小間距（m）。模型假設。
pub const BIKE_S0: f64 = 1.0;
/// 自行車期望速度上限（m/s，18 km/h）。模型假設（Parkin & Rotheram 2010 平路 85 百分位為 22 km/h，僅供對照）。
pub const BIKE_VMAX: f64 = 5.0;
/// 右轉／左轉汽車讓直行自行車的臨界空檔（s）。模型假設。
pub const TC_BIKE_YIELD: f64 = 3.0;
/// 一般路口右轉車「沒看到」直行自行車的機率（右轉死角）。模型假設；護島＋退縮路口設為 0。
pub const P_BIKE_BLIND: f64 = 0.2;
/// 二段式左轉待轉區：機車等待位置在該路進口停止線前方的距離（m）。
/// 條文只說待轉區劃設於停止線前端，沒有給固定值，此為模型假設。
pub const TWO_STAGE_BOX_S: f64 = 2.0;
/// 自行車道中心線在最外側車道外緣再往外的距離（m）。模型假設。
pub const BIKE_LANE_EXTRA: f64 = 1.0;
/// 畫面：機車與自行車往車道右緣偏移的距離（m），純顯示。
pub const LATERAL_DRAW_M: f64 = 1.0;

// ---- 幾何（階段一：車道、路口、標線的畫面與路網幾何；出處或假設都標在各項）----
/// 行人穿越道寬度（m）。模型假設：設置規則的穿越道最小寬度未逐條核對，取 3 m。
pub const CROSSWALK_W: f64 = 3.0;
/// 路口方框邊緣到穿越道的距離（m）。模型假設。
pub const CROSSWALK_GAP: f64 = 0.5;
/// 穿越道外緣到停止線的距離（m）。模型假設。
pub const STOP_AFTER_CROSSWALK: f64 = 1.0;
/// 沒有穿越道的路口：停止線到路口方框的距離（m）。模型假設。
pub const STOP_GAP_NO_CROSSWALK: f64 = 2.5;
/// 出口側的漸變段長度（m）：進口左轉專用道讓路面變寬後，出口車道從路口端的位置平順回到中線旁。模型假設。
pub const TAPER_M: f64 = 40.0;
/// 偏心式左轉專用道：停止線處往分向線（對向）方向偏移的距離（m）。模型假設（沒有查到台灣的標準值）。
pub const OFFSET_BAY_SHIFT_M: f64 = 1.0;
/// 路緣轉彎半徑（m）。模型假設。
pub const CURB_R: f64 = 6.0;
/// 近路口「禁止變換車道線」（白實線）的長度（m）。模型假設，條文長度未逐條核對。
pub const NO_LANE_CHANGE_M: f64 = 30.0;
/// 車道指向箭頭離停止線的距離（m）。模型假設。
pub const ARROW_DIST_M: f64 = 12.0;
/// 圓環畫面：進環與環內換道時，從上一段車道平順換到這一段車道所用的長度（m）。純顯示，不影響模擬。
pub const RING_BLEND_M: f64 = 8.0;
/// 渦輪式圓環的實體車道分隔（示意）：進口、出口各畫多長（m），與進口預告箭頭離停止線的距離（m）。模型假設。
pub const TURBO_DIVIDER_IN_M: f64 = 30.0;
pub const TURBO_DIVIDER_OUT_M: f64 = 20.0;
pub const TURBO_ARROW_FAR_M: f64 = 40.0;
/// 畫面預設視角：路口中心往四周各取的距離（m）。
pub const FOCUS_R_M: f64 = 60.0;

/// 已接受空檔、正在起步的許可式左轉車，繼續走完所需的最小空檔（秒）：對向車比我晚到這麼久以上就不反悔。模型假設。
pub const ROLLING_MIN_GAP_S: f64 = 0.5;

// ---- 全場死結的處理（見 `LabSim::break_gridlock`；全部是模型假設，沒有出處）----
/// 場內有車、這麼多秒沒有任何車通過整條路網，才算死結。正常運作時從不發生（一般車流下每幾秒就有車通過；
/// 預設情境全部跑過、放行次數為 0，由測試鎖住）。
pub const GRIDLOCK_S: f64 = 35.0;
/// 場內至少要有這麼多輛車才算死結（剛開始、車少的空檔不算）。
pub const GRIDLOCK_MIN_VEH: usize = 20;
/// 只放行已經在停止線等了這麼久的排頭車（秒）。
pub const GRIDLOCK_WAIT_S: f64 = 30.0;
/// 已經發生過一次死結的那一趟模擬，後面的判斷放寬到這個秒數（同一個擁塞狀態很容易再塞住，不必每次都等滿 45 秒）。
pub const GRIDLOCK_S_AGAIN: f64 = 15.0;
pub const GRIDLOCK_WAIT_S_AGAIN: f64 = 10.0;
/// 放行一輛之後，再等這麼久還沒有車通過才放下一輛（秒）。
pub const GRIDLOCK_RETRY_S: f64 = 4.0;

// ---- 路邊臨停與避車灣（見 LAB-MODEL.md §15；全部是本專題的假設，沒有出處）----
/// 避車灣入口的漸變段長度（m）：臨停車到了停位上游這麼遠、而且避車灣前方沒有車擋著，就開始往旁邊移；
/// 完全移出車道（橫向 `BAY_W`）以後才不影響後車。50 km/h 約 2.3 秒走完這段橫移，所以取 30 m。
pub const BAY_TAPER_M: f64 = 30.0;
/// 避車灣寬度（m），同車道寬。
pub const BAY_W: f64 = LANE_W;
/// 避車灣直線段的長度：車長加前後各留一些（m）。
pub const BAY_FRONT_M: f64 = 1.5;
pub const BAY_BACK_M: f64 = 2.5;
/// 避車灣出口的漸變段長度（m）。
pub const BAY_EXIT_TAPER_M: f64 = 10.0;
/// 從避車灣匯回車道：車道上最近的後車，車頭離臨停車車尾至少 `BAY_MERGE_MIN_M` 加上 `BAY_MERGE_T_S` 秒的車程；
/// 前方在車長範圍內也不能有車。
pub const BAY_MERGE_MIN_M: f64 = 8.0;
/// 避車灣一格的長度（公尺）：車長 4.5 加前後各約 1.25 的間隙。本專題假設。
pub const BAY_SLOT_M: f64 = 7.0;
/// 灣內的車停留結束後，等不到空檔超過這個秒數，車道上後面的車會減速讓它進來（禮讓）。本專題假設。
pub const BAY_YIELD_AFTER_S: f64 = 3.0;
pub const BAY_MERGE_T_S: f64 = 1.5;
/// 被臨停車擋住的車換到旁邊車道繞過：前方車與自己車頭的距離至少 `LANE_CHANGE_AHEAD_M`（再加相對速度 1 秒），
/// 後車車頭離自己車尾至少 `LANE_CHANGE_BEHIND_M` 加後車 1 秒的車程。
pub const LANE_CHANGE_AHEAD_M: f64 = 6.0;
pub const LANE_CHANGE_BEHIND_M: f64 = 6.0;
/// 排隊中的車（速度低於這個值、離前車不到 `STOP_CHAIN_GAP_M`）算「被臨停車擋住」連鎖的一員。
pub const STOP_CHAIN_V: f64 = 3.0;
pub const STOP_CHAIN_GAP_M: f64 = 20.0;
/// 畫面：換車道或匯回車道時，橫向位置回到車道中心的速度（m/s，純顯示）。
pub const LANE_SHIFT_MPS: f64 = 1.5;
