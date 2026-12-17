//! 路口實驗室：在瀏覽器內用 `signalforge_shared::lab` 的微觀模型跑模擬、比較與產生結論。
//!
//! 模型本身（路網、車輛、號誌、指標）在 `crates/shared/src/lab/`，這裡只負責畫面：
//! - `pairs`：要比什麼（預設組、車流倍率）；`gap`：「目前差距」那一句話
//! - `runtime`：兩側同步的即時模擬迴圈與數字；`render`：平面圖繪製（用核心的標線幾何）
//! - `runner`、`job`：背景分批跑 5 個種子 × 600 秒；`headline`：兩句結論；`charts`、`conclusion`：全部比較的圖與文字
//! - `form`、`form_ui`、`fields`：自己設計一個路口；`sources`：出處、參數表、模型限制（內容照 docs/LAB-MODEL.md）

mod charts;
mod compare_ui;
mod conclusion;
mod curb;
mod fields;
mod form;
mod form_ui;
mod gap;
mod headline;
mod job;
mod motion;
mod oplog;
mod page;
mod pairs;
mod raf;
mod render;
mod ring;
mod runner;
mod runtime;
mod six;
mod sources;
mod timing;
mod topics;
mod verdict;
mod wide;

pub use page::LabPage;
