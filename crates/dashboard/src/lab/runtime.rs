//! 路口實驗室的即時模擬：在瀏覽器內用 `LabSim` 跑，每個畫面幀推進、取快照、畫到畫布。
//!
//! 動畫狀態放在 `StoredValue`（本機執行緒儲存），不走響應式；只有每 0.4 秒結算一次的文字數據才寫進 signal。

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use leptos::html;
use leptos::prelude::*;
use signalforge_shared::lab::control::Stage;
use signalforge_shared::lab::map::VehicleKind;
use signalforge_shared::lab::micro::LabFrame;
use signalforge_shared::lab::{Demand, LabMap, LabSim};

use super::form::SpecForm;
use super::raf;
use super::render::RScene;
use crate::anim::perf_now;
use crate::gesture::{self, ViewSig};
use crate::gfx::{context_2d, fit_canvas};
use crate::perf::{FpsMeter, FrameStats, FrameSummary};
use crate::viewctl::UserView;

/// 單幀最多推進的真實時間（秒）：分頁在背景再回來時不要一次跳太多。
const MAX_REAL_DT: f64 = 0.1;
/// 文字數據多久結算一次（毫秒）。
const LIVE_EVERY_MS: f64 = 400.0;

pub struct LabRt {
    sim: Option<LabSim>,
    map: Option<LabMap>,
    demand: Option<Demand>,
    scene: Option<RScene>,
    frame: Option<LabFrame>,
    frames: FrameStats,
    step_ms: FrameStats,
    draw_ms: FrameStats,
    fps: FpsMeter,
    last_ts: Option<f64>,
    last_live: f64,
}

impl LabRt {
    pub fn new() -> Self {
        Self {
            sim: None,
            map: None,
            demand: None,
            scene: None,
            frame: None,
            frames: FrameStats::default(),
            step_ms: FrameStats::default(),
            draw_ms: FrameStats::default(),
            fps: FpsMeter::default(),
            last_ts: None,
            last_live: 0.0,
        }
    }

    fn reset_stats(&mut self) {
        self.frames = FrameStats::default();
        self.step_ms = FrameStats::default();
        self.draw_ms = FrameStats::default();
        self.fps.restart();
        self.frame = None;
        self.last_live = 0.0;
    }
}

impl Default for LabRt {
    fn default() -> Self {
        Self::new()
    }
}

pub type RtSv = StoredValue<LabRt, LocalStorage>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Chongzheng,
    Template,
    Custom,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SigLine {
    pub node: String,
    pub phase: String,
    pub stage: &'static str,
    pub t_in: f64,
}

/// 單一車種的即時數據。
#[derive(Debug, Clone, PartialEq)]
pub struct KindLive {
    pub kind: VehicleKind,
    /// 場內車輛數與其中停等的。
    pub on_field: usize,
    pub stopped: usize,
    /// 到目前為止進入系統的輛數與平均延滯（秒）。
    pub entered: f64,
    pub delay: f64,
    /// 涉及這個車種的衝突次數（汽車＝汽車之間；機車＝涉及機車不含自行車；自行車＝涉及自行車）。
    pub conflicts: u32,
}

/// 依快照與指標算出三個車種的即時數據。
pub fn kind_lines(fr: &LabFrame, m: &signalforge_shared::lab::RunMetrics) -> Vec<KindLive> {
    let on = |k: VehicleKind| fr.vehicles.iter().filter(|v| v.kind == k).count();
    let st = |k: VehicleKind| {
        fr.vehicles
            .iter()
            .filter(|v| v.kind == k && v.speed < 0.5)
            .count()
    };
    [
        (VehicleKind::Car, m.n_car, m.delay_car_s, 0),
        (VehicleKind::Motorcycle, m.n_moto, m.delay_moto_s, 1),
        (VehicleKind::Bicycle, m.n_bike, m.delay_bike_s, 2),
    ]
    .into_iter()
    .map(|(kind, entered, delay, i)| KindLive {
        kind,
        on_field: on(kind),
        stopped: st(kind),
        entered,
        delay,
        conflicts: fr.conflicts_by_kind[i],
    })
    .collect()
}

/// 每 0.4 秒結算一次的數據。
#[derive(Debug, Clone, PartialEq)]
pub struct Live {
    pub t: f64,
    pub vehicles: usize,
    pub stopped: usize,
    pub delay: f64,
    pub p95: f64,
    pub throughput: f64,
    pub queue_max: f64,
    pub conflicts: u32,
    pub red: u32,
    pub risky: u32,
    pub sigs: Vec<SigLine>,
    /// 分車種的數據；這個路口沒有機車也沒有自行車時是空的（不顯示）。
    pub kinds: Vec<KindLive>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PerfLine {
    pub fps: Option<f64>,
    pub frame: FrameSummary,
    pub step_p50: f64,
    pub draw_p50: f64,
}

/// 頁面上所有與模擬有關的 signal 與執行期狀態（全部 `Copy`，可直接搬進閉包）。
#[derive(Clone, Copy)]
pub struct SimCtl {
    pub rt: RtSv,
    pub mode: RwSignal<Mode>,
    pub cz_id: RwSignal<&'static str>,
    pub tpl_id: RwSignal<String>,
    pub form: RwSignal<SpecForm>,
    pub seed: RwSignal<u64>,
    pub speed: RwSignal<f64>,
    pub paused: RwSignal<bool>,
    pub view: ViewSig,
    pub canvas: NodeRef<html::Canvas>,
    /// 載入地圖或啟動模擬失敗的訊息。
    pub err: RwSignal<Option<String>>,
    pub live: RwSignal<Option<Live>>,
    pub perf: RwSignal<Option<PerfLine>>,
    /// 目前畫面上是哪張地圖（標題用）。
    pub title: RwSignal<String>,
}

impl SimCtl {
    pub fn new() -> Self {
        Self {
            rt: StoredValue::new_local(LabRt::new()),
            mode: RwSignal::new(Mode::Chongzheng),
            cz_id: RwSignal::new("chongzheng"),
            tpl_id: RwSignal::new("cross".to_string()),
            form: RwSignal::new(SpecForm::default()),
            seed: RwSignal::new(1),
            speed: RwSignal::new(1.0),
            paused: RwSignal::new(false),
            view: RwSignal::new(UserView::RESET),
            canvas: NodeRef::new(),
            err: RwSignal::new(None),
            live: RwSignal::new(None),
            perf: RwSignal::new(None),
            title: RwSignal::new(String::new()),
        }
    }

    /// 依目前的模式（現成中正路／模板／自訂）取得地圖與車流，載入並重新開始。
    pub fn apply(self) {
        let built: Result<(LabMap, Demand), String> = match self.mode.get_untracked() {
            Mode::Chongzheng => LabMap::template(self.cz_id.get_untracked())
                .map(|p| (p.map, p.demand))
                .map_err(|e| e.0),
            Mode::Template => LabMap::template(&self.tpl_id.get_untracked())
                .map(|p| (p.map, p.demand))
                .map_err(|e| e.0),
            Mode::Custom => self.form.get_untracked().build(),
        };
        let seed = self.seed.get_untracked();
        match built.and_then(|(m, d)| self.load(m, d, seed)) {
            Ok(()) => {
                self.err.set(None);
                gesture::reset(self.canvas.get_untracked(), self.view);
            }
            Err(e) => self.err.set(Some(e)),
        }
    }

    fn load(self, map: LabMap, demand: Demand, seed: u64) -> Result<(), String> {
        let sim = LabSim::new(&map, &demand, seed).map_err(|e| e.0)?;
        let scene = RScene::new(&map, &demand, sim.layout());
        self.title.set(map.name.clone());
        self.rt.update_value(|r| {
            r.sim = Some(sim);
            r.scene = Some(scene);
            r.map = Some(map);
            r.demand = Some(demand);
            r.reset_stats();
        });
        self.live.set(None);
        self.perf.set(None);
        Ok(())
    }

    /// 同一張地圖、用目前的種子重來（不重建畫面幾何，鏡頭也不動）。
    pub fn restart(self) {
        let seed = self.seed.get_untracked();
        let res = self.rt.try_update_value(|r| match (&r.map, &r.demand) {
            (Some(m), Some(d)) => LabSim::new(m, d, seed)
                .map(|s| {
                    r.sim = Some(s);
                    r.reset_stats();
                })
                .map_err(|e| e.0),
            _ => Ok(()),
        });
        match res {
            Some(Err(e)) => self.err.set(Some(e)),
            _ => self.err.set(None),
        }
        self.live.set(None);
        self.perf.set(None);
    }

    /// 換一個亂數種子並重來。
    pub fn reseed(self) {
        let s = (js_sys::Math::random() * 1_000_000.0) as u64 + 1;
        self.seed.set(s);
        self.restart();
    }

    /// 啟動畫面迴圈，直到 `alive` 變成 `false`。
    pub fn start_loop(self, alive: Arc<AtomicBool>) {
        raf::run(alive, move |ts| {
            self.frame_tick(ts);
            true
        });
    }

    fn frame_tick(self, ts: f64) {
        let t0 = perf_now();
        let speed = self.speed.get_untracked();
        let paused = self.paused.get_untracked();
        let uv = self.view.get_untracked();
        let canvas = self.canvas.get_untracked();
        let mut out: Option<(Live, Option<PerfLine>)> = None;

        self.rt.update_value(|r| {
            let raw = r.last_ts.map_or(0.0, |l| (ts - l) / 1000.0);
            r.last_ts = Some(ts);
            if raw > 1.0 {
                // 分頁在背景之後回來，重新起算
                r.fps.restart();
            }
            let dt = raw.clamp(0.0, MAX_REAL_DT);

            let s0 = perf_now();
            if !paused && let Some(sim) = r.sim.as_mut() {
                sim.step(dt * speed);
            }
            let s1 = perf_now();
            if let Some(sim) = r.sim.as_ref()
                && (!paused || r.frame.is_none())
            {
                r.frame = Some(sim.snapshot());
            }
            if let (Some(c), Some(sc), Some(fr)) =
                (canvas.as_ref(), r.scene.as_ref(), r.frame.as_ref())
                && let (Some(ctx), Some(fit)) = (context_2d(c), fit_canvas(c))
            {
                sc.draw(&ctx, fit, uv, fr);
            }
            let s2 = perf_now();

            let fps = r.fps.frame(ts);
            if !paused && r.sim.is_some() {
                r.step_ms.push(s1 - s0);
                r.draw_ms.push(s2 - s1);
                r.frames.push(s2 - t0);
            }

            if ts - r.last_live >= LIVE_EVERY_MS
                && let (Some(sim), Some(fr)) = (r.sim.as_ref(), r.frame.as_ref())
            {
                r.last_live = ts;
                let m = sim.metrics();
                let has_light = r
                    .demand
                    .as_ref()
                    .is_some_and(|d| d.moto_share > 0.0 || d.bike_share > 0.0);
                let layout_phases = r.scene.as_ref().map(|s| &s.layout.phases);
                let node_labels: Vec<String> = r
                    .map
                    .as_ref()
                    .map(|m| m.nodes.iter().map(|n| n.label.clone()).collect())
                    .unwrap_or_default();
                let sigs = fr
                    .signals
                    .iter()
                    .map(|s| SigLine {
                        node: node_labels.get(s.node).cloned().unwrap_or_default(),
                        phase: layout_phases
                            .and_then(|p| p.get(s.node))
                            .and_then(|p| p.get(s.phase))
                            .map(|p| p.label.clone())
                            .unwrap_or_default(),
                        stage: match s.stage {
                            Stage::Green => "綠燈",
                            Stage::Yellow => "黃燈",
                            Stage::AllRed => "全紅",
                        },
                        t_in: s.t_in_stage,
                    })
                    .collect();
                let live = Live {
                    t: fr.t,
                    vehicles: fr.vehicles.len(),
                    stopped: fr.vehicles.iter().filter(|v| v.speed < 0.5).count(),
                    delay: m.mean_delay_s,
                    p95: m.p95_delay_s,
                    throughput: m.throughput_vph,
                    queue_max: m.max_queue_veh,
                    conflicts: fr.conflicts,
                    red: fr.red_entries,
                    risky: fr.risky_gaps,
                    sigs,
                    kinds: if has_light {
                        kind_lines(fr, &m)
                    } else {
                        Vec::new()
                    },
                };
                let perf = r.frames.summary().map(|frame| PerfLine {
                    fps: fps.map(|f| f.median_fps),
                    frame,
                    step_p50: r.step_ms.summary().map_or(0.0, |s| s.p50_ms),
                    draw_p50: r.draw_ms.summary().map_or(0.0, |s| s.p50_ms),
                });
                out = Some((live, perf));
            }
        });

        if let Some((live, perf)) = out {
            self.live.set(Some(live));
            if let Some(p) = perf {
                self.perf.set(Some(p));
            }
        }
    }
}

impl Default for SimCtl {
    fn default() -> Self {
        Self::new()
    }
}

/// 離開頁面時放掉模擬（車輛與紀錄不小）。
pub fn drop_sim(ctl: SimCtl) {
    let _ = ctl.rt.try_update_value(|r| {
        r.sim = None;
        r.scene = None;
        r.frame = None;
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use signalforge_shared::lab::{LabMap, LabSim};

    #[test]
    fn 分車種數據加總等於總數() {
        let p = LabMap::template("tw_moto_two_stage").unwrap();
        let mut sim = LabSim::new(&p.map, &p.demand, 3).unwrap();
        sim.run(120.0);
        let (fr, m) = (sim.snapshot(), sim.metrics());
        let ks = kind_lines(&fr, &m);
        assert_eq!(ks.len(), 3);
        assert_eq!(
            ks.iter().map(|k| k.on_field).sum::<usize>(),
            fr.vehicles.len()
        );
        assert_eq!(ks.iter().map(|k| k.conflicts).sum::<u32>(), fr.conflicts);
        assert!(ks[1].on_field > 0 && ks[1].entered > 0.0, "有機車");
        assert_eq!(ks[2].entered, 0.0, "沒有自行車");
    }
}
