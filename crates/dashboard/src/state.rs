//! 全站共用的狀態：給畫面用的 signal（文字數據），以及不走響應式的動畫狀態。
//!
//! 動畫狀態（車輛、折線資料、畫布）放在 `Rt`（`Rc<RefCell<..>>`）裡，每幀直接讀寫，
//! 不會觸發 Leptos 的響應式更新；只有文字數據才用 signal。

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use leptos::html;
use leptos::prelude::*;
use signalforge_shared::api::{ExperimentList, Health, LiveEvent, LiveState};
use web_sys::CanvasRenderingContext2d;

use crate::chart::ChartData;
use crate::draw::SceneRenderer;
use crate::net::{ConnStatus, Stream, TransportInfo};
use crate::perf::{ClockSample, ClockSync, FpsMeter, LatencyStats};
use crate::scene::Scene;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Ok,
    Err,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toast {
    pub id: u64,
    pub kind: ToastKind,
    pub text: String,
}

/// 畫面用的 signal 集合（全部是 `Copy`，可以直接搬進閉包）。
#[derive(Clone, Copy)]
pub struct Sig {
    pub live: RwSignal<Option<LiveState>>,
    pub health: RwSignal<Option<Health>>,
    pub conn: RwSignal<ConnStatus>,
    pub events: RwSignal<Vec<LiveEvent>>,
    pub toasts: RwSignal<Vec<Toast>>,
    pub latency_last: RwSignal<Option<f64>>,
    pub latency_avg: RwSignal<Option<f64>>,
    pub latency_n: RwSignal<usize>,
    pub clock: RwSignal<Option<ClockSample>>,
    pub fps: RwSignal<Option<f64>>,
    pub draw_ms: RwSignal<Option<f64>>,
    pub transport: RwSignal<TransportInfo>,
    /// 有控制請求正在送，避免連按。
    pub busy: RwSignal<bool>,
    /// 曾經連上過（用來區分「連線中」與「重連中」）。
    pub ever_connected: RwSignal<bool>,
    /// 對照實驗列表（`GET /api/experiments`）；`None` 表示還沒讀到。
    pub experiments: RwSignal<Option<ExperimentList>>,
    /// 最近一次讀取實驗列表失敗的訊息。
    pub exp_error: RwSignal<Option<String>>,
    /// 正在讀取實驗列表。
    pub exp_busy: RwSignal<bool>,
}

impl Sig {
    pub fn new() -> Self {
        Self {
            live: RwSignal::new(None),
            health: RwSignal::new(None),
            conn: RwSignal::new(ConnStatus::Connecting),
            events: RwSignal::new(Vec::new()),
            toasts: RwSignal::new(Vec::new()),
            latency_last: RwSignal::new(None),
            latency_avg: RwSignal::new(None),
            latency_n: RwSignal::new(0),
            clock: RwSignal::new(None),
            fps: RwSignal::new(None),
            draw_ms: RwSignal::new(None),
            transport: RwSignal::new(TransportInfo::default()),
            busy: RwSignal::new(false),
            ever_connected: RwSignal::new(false),
            experiments: RwSignal::new(None),
            exp_error: RwSignal::new(None),
            exp_busy: RwSignal::new(false),
        }
    }
}

impl Default for Sig {
    fn default() -> Self {
        Self::new()
    }
}

/// 畫布與進度條的 DOM 參照。
#[derive(Clone, Copy)]
pub struct Refs {
    pub scene: NodeRef<html::Canvas>,
    pub chart: NodeRef<html::Canvas>,
    pub bar: NodeRef<html::Div>,
}

impl Refs {
    pub fn new() -> Self {
        Self {
            scene: NodeRef::new(),
            chart: NodeRef::new(),
            bar: NodeRef::new(),
        }
    }
}

impl Default for Refs {
    fn default() -> Self {
        Self::new()
    }
}

/// 不走響應式的執行期狀態。
pub struct Rt {
    pub scene: Scene,
    pub renderer: SceneRenderer,
    pub chart: ChartData,
    pub chart_ctx: Option<CanvasRenderingContext2d>,
    pub clock: ClockSync,
    pub lat: LatencyStats,
    pub fps: FpsMeter,
    pub stream: Option<Stream>,
    /// 收到最近一筆 `state` 時的 `performance.now()`；0 表示還沒收過。
    pub state_recv_ms: f64,
    /// 那筆狀態當時的剩餘秒數與時相總長，用來算連續的進度條。
    pub remaining: f64,
    pub total: f64,
}

impl Rt {
    pub fn new() -> Self {
        let mut scene = Scene::new();
        scene.reduced_motion = crate::anim::prefers_reduced_motion();
        Self {
            scene,
            renderer: SceneRenderer::new(),
            chart: ChartData::default(),
            chart_ctx: None,
            clock: ClockSync::default(),
            lat: LatencyStats::default(),
            fps: FpsMeter::default(),
            stream: None,
            state_recv_ms: 0.0,
            remaining: 0.0,
            total: 0.0,
        }
    }
}

impl Default for Rt {
    fn default() -> Self {
        Self::new()
    }
}

pub type RtRef = Rc<RefCell<Rt>>;

thread_local! {
    static NEXT_TOAST: Cell<u64> = const { Cell::new(1) };
}

/// 跳一則通知，幾秒後自動消失。
pub fn toast(sig: Sig, kind: ToastKind, text: impl Into<String>) {
    let id = NEXT_TOAST.with(|c| {
        let v = c.get();
        c.set(v + 1);
        v
    });
    sig.toasts.update(|v| {
        v.push(Toast {
            id,
            kind,
            text: text.into(),
        });
        // 最多同時顯示 4 則
        let extra = v.len().saturating_sub(4);
        v.drain(..extra);
    });
    let ms = if kind == ToastKind::Err { 6000 } else { 3200 };
    set_timeout(
        move || sig.toasts.update(|v| v.retain(|t| t.id != id)),
        Duration::from_millis(ms),
    );
}
