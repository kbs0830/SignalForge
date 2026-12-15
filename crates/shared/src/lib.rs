//! SignalForge 共用程式庫：感知層（Pi）、運算層（桌機）、前端（WASM）三邊共用。
//!
//! - [`geo`]：中正路交流道的幾何資料表（路口、來向、車道、時相、連接段）
//! - [`types`]：救護車路線、號誌狀態、模式、情境
//! - [`sim`]：交流道車流模擬核心（即時與實驗批次共用）
//! - [`node`]：感知節點邏輯（不含網路）
//! - [`pi`]：Pi 主機數值（只給後台，經 CBOR 帶回 controller）
//! - [`traffic`]：即時可調的車流設定與配時設定
//! - [`wire`]：Pi ↔ controller 的訊息
//! - [`api`]：controller ↔ 儀表板的 HTTP／SSE 資料格式

pub mod api;
pub mod geo;
pub mod lab;
pub mod node;
pub mod pi;
pub mod rng;
pub mod sim;
pub mod traffic;
pub mod types;
pub mod wire;

pub use geo::{Arm, ArmSet, Dest, Junction, Layout, Link, RouteClass};
pub use types::{Direction, JunctionSignal, Mode, Scenario, SignalState};
