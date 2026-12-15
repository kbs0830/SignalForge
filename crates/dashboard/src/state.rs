//! 全站共用的狀態：給畫面用的 signal（文字數據），以及不走響應式的執行期狀態。

use std::cell::RefCell;
use std::rc::Rc;

use leptos::prelude::*;
use signalforge_shared::api::{Health, LiveEvent, LiveState};

use crate::net::{ConnStatus, Stream};
use crate::perf::{ClockSample, ClockSync, LatencyStats};

/// 畫面用的 signal 集合（全部是 `Copy`，可以直接搬進閉包）。
#[derive(Clone, Copy)]
pub struct Sig {
    pub live: RwSignal<Option<LiveState>>,
    pub health: RwSignal<Option<Health>>,
    pub conn: RwSignal<ConnStatus>,
    pub events: RwSignal<Vec<LiveEvent>>,
    pub latency_last: RwSignal<Option<f64>>,
    pub latency_avg: RwSignal<Option<f64>>,
    pub latency_n: RwSignal<usize>,
    pub clock: RwSignal<Option<ClockSample>>,
    /// 曾經連上過（用來區分「連線中」與「重連中」）。
    pub ever_connected: RwSignal<bool>,
}

impl Sig {
    pub fn new() -> Self {
        Self {
            live: RwSignal::new(None),
            health: RwSignal::new(None),
            conn: RwSignal::new(ConnStatus::Connecting),
            events: RwSignal::new(Vec::new()),
            latency_last: RwSignal::new(None),
            latency_avg: RwSignal::new(None),
            latency_n: RwSignal::new(0),
            clock: RwSignal::new(None),
            ever_connected: RwSignal::new(false),
        }
    }
}

impl Default for Sig {
    fn default() -> Self {
        Self::new()
    }
}

/// 不走響應式的執行期狀態。
#[derive(Default)]
pub struct Rt {
    pub clock: ClockSync,
    pub lat: LatencyStats,
    pub stream: Option<Stream>,
    /// 收到最近一筆 `state` 時的 `performance.now()`；0 表示還沒收過。
    pub state_recv_ms: f64,
}

pub type RtRef = Rc<RefCell<Rt>>;
