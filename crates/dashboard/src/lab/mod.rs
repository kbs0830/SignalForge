//! 路口實驗室：在瀏覽器內用 `signalforge_shared::lab` 的微觀模型跑模擬、比較與產生結論。
//!
//! 模型本身（路網、車輛、號誌、指標）在 `crates/shared/src/lab/`，這裡只負責畫面：
//! - `runtime`：即時模擬迴圈與數據；`render`：畫布繪圖；`form`：自訂表單 → `MapSpec`
//! - `job`：比較用的分段批次執行器；`charts`：比較圖（SVG）；`conclusion`：依數字產生結論文字
//! - `sources`：出處、參數表、模型限制（內容照 docs/LAB-MODEL.md）

mod charts;
mod compare_ui;
mod conclusion;
mod facility;
mod fields;
mod form;
mod job;
mod page;
mod raf;
mod render;
mod runtime;
mod sources;

pub use page::{LabPage, NavTabs};
