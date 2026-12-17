//! 全站共用的狀態：給畫面用的 signal（文字數據），以及不走響應式的動畫狀態。
//!
//! 動畫狀態（車輛、折線資料、畫布）放在 `Rt`（`Rc<RefCell<..>>`）裡，每幀直接讀寫，
//! 不會觸發 Leptos 的響應式更新；只有文字數據才用 signal。

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use leptos::html;
use leptos::prelude::*;
use signalforge_shared::api::{ExperimentList, GeometryResponse, Health, LiveEvent, LiveState};
use web_sys::CanvasRenderingContext2d;

use crate::chart::ChartData;
use crate::draw::SceneRenderer;
use crate::net::{ConnStatus, Stream};
use crate::perf::{ClockSample, ClockSync, FpsMeter, FrameStats, FrameSummary, LatencyStats};
use crate::scene::Scene;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Ok,
    Err,
    /// 控制已鎖定（HTTP 423）：照後端訊息顯示，不當成一般錯誤。
    Locked,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toast {
    pub id: u64,
    pub kind: ToastKind,
    pub text: String,
}

/// 場景鏡頭：全景或放大某個路口（手機上看得比較清楚）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Full,
    West,
    East,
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
    pub fps: RwSignal<Option<crate::perf::FpsSummary>>,
    pub frame: RwSignal<Option<FrameSummary>>,
    pub geometry: RwSignal<Option<GeometryResponse>>,
    /// 有控制請求正在送，避免連按。
    pub busy: RwSignal<bool>,
    /// 曾經連上過（用來區分「連線中」與「重連中」）。
    pub ever_connected: RwSignal<bool>,
    /// 後端回過 423：控制已鎖定（之後 `LiveState` 會直接帶這個欄位）。成功送出任何控制後解除。
    pub locked: RwSignal<Option<String>>,
    /// 本機端記的冷卻結束時間（`performance.now()` 毫秒）：429 的剩餘秒數，各端點一格。
    pub local_cd: RwSignal<[f64; 7]>,
    /// 倒數用的時鐘：每 250 ms 更新一次的 `performance.now()`。
    pub tick_ms: RwSignal<f64>,
    pub view: RwSignal<View>,
    /// 最近一次切換情境的累計基準；`None` 表示開頁後還沒切換過（顯示全部累計）。
    pub epoch: RwSignal<Option<crate::epoch::Epoch>>,
    /// 使用者在場景上的縮放與平移（拖曳、滾輪、雙指）。
    pub user_view: RwSignal<crate::viewctl::UserView>,
    /// 對照實驗列表（`GET /api/experiments`）；`None` 表示還沒讀到。
    pub experiments: RwSignal<Option<ExperimentList>>,
    pub exp_error: RwSignal<Option<String>>,
    pub exp_busy: RwSignal<bool>,
    /// 登入狀態；還沒查到之前是訪客。
    pub session: RwSignal<crate::session::Session>,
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
            frame: RwSignal::new(None),
            geometry: RwSignal::new(None),
            busy: RwSignal::new(false),
            ever_connected: RwSignal::new(false),
            locked: RwSignal::new(None),
            local_cd: RwSignal::new([0.0; 7]),
            tick_ms: RwSignal::new(0.0),
            view: RwSignal::new(View::Full),
            epoch: RwSignal::new(None),
            user_view: RwSignal::new(crate::viewctl::UserView::RESET),
            experiments: RwSignal::new(None),
            exp_error: RwSignal::new(None),
            exp_busy: RwSignal::new(false),
            session: RwSignal::new(crate::session::Session::CHECKING),
        }
    }
}

impl Sig {
    /// 目前的倍速（1、2、4、8、16、32，轉成 `f64`）；還沒收到狀態就是 1。
    /// 倍速 k：每一步仍是模擬的 1 秒，只是現實時間每 1000/k 毫秒走一步。
    /// 動畫與「每秒」這類以現實時間推進的東西，要把模擬秒換算成現實秒時用它（現實秒 ＝ 模擬秒 ÷ k）。
    /// 會追蹤（在 Effect、Memo、視圖裡讀會隨倍速重算）。
    pub fn speed(&self) -> f64 {
        self.live
            .with(|l| l.as_ref().map_or(1.0, |s| speed_of(s.speed)))
    }

    /// 同 [`Sig::speed`]，但不追蹤：每幀的 requestAnimationFrame 迴圈裡讀這個。
    pub fn speed_untracked(&self) -> f64 {
        self.live
            .with_untracked(|l| l.as_ref().map_or(1.0, |s| speed_of(s.speed)))
    }
}

/// 後端的倍速欄位轉成 `f64`；非法值當 1（與後端、感知層一致）。
pub fn speed_of(raw: u8) -> f64 {
    f64::from(signalforge_shared::types::normalize_speed(raw))
}

impl Default for Sig {
    fn default() -> Self {
        Self::new()
    }
}

/// 畫布的 DOM 參照。
#[derive(Clone, Copy)]
pub struct Refs {
    pub scene: NodeRef<html::Canvas>,
    pub chart: NodeRef<html::Canvas>,
}

impl Refs {
    pub fn new() -> Self {
        Self {
            scene: NodeRef::new(),
            chart: NodeRef::new(),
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
    pub frames: FrameStats,
    pub stream: Option<Stream>,
    /// 收到最近一筆 `state` 時的 `performance.now()`；0 表示還沒收過。
    pub state_recv_ms: f64,
    /// 上一筆狀態的情境，偵測切換用。
    pub last_scenario: Option<signalforge_shared::types::Scenario>,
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
            frames: FrameStats::default(),
            stream: None,
            state_recv_ms: 0.0,
            last_scenario: None,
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
    let ms = if kind == ToastKind::Ok { 3200 } else { 6000 };
    set_timeout(
        move || sig.toasts.update(|v| v.retain(|t| t.id != id)),
        Duration::from_millis(ms),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 倍速轉成浮點數_非法值當一倍() {
        for (raw, want) in [
            (1u8, 1.0),
            (2, 2.0),
            (4, 4.0),
            (8, 8.0),
            (16, 16.0),
            (32, 32.0),
        ] {
            assert!((speed_of(raw) - want).abs() < f64::EPSILON);
        }
        for bad in [0u8, 3, 5, 12, 64, 255] {
            assert!((speed_of(bad) - 1.0).abs() < f64::EPSILON, "{bad}");
        }
    }
}
