//! 路口實驗室：通用路網、微觀車輛模型、號誌控制與比較。
//!
//! - [`map`]：路網描述、模板、自訂生成
//! - [`micro`]：微觀模擬（IDM 跟車、空檔接受、圓環、停車再開）與逐步執行 API
//! - [`control`]：時相計畫、固定配時與感應式智慧配時
//! - [`metrics`]：延滯、停車、衝突與安全替代指標
//! - [`compare`]：批次比較與 A／B 兩組預設情境
//!
//! 全部決定性（同種子同結果），不用執行緒、系統時間、檔案 I/O，可編成 wasm。

#![allow(
    clippy::too_many_arguments,
    clippy::type_complexity,
    clippy::needless_range_loop,
    clippy::needless_late_init
)]

pub mod compare;
pub mod control;
pub mod curb;
pub(crate) mod geom;
pub mod layout;
pub mod map;
pub mod metrics;
pub mod micro;
pub mod params;
pub mod six;
pub mod stress;
pub mod timing;

pub(crate) mod net;

pub use compare::{Scenario, ScenarioResult, run_batch};
pub use map::{Demand, LabError, LabMap, MapSpec};
pub use metrics::RunMetrics;
pub use micro::{LabFrame, LabSim};

#[cfg(test)]
mod tests;

#[cfg(test)]
mod geom_tests;

#[cfg(test)]
mod scan;
