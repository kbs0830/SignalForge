//! 路口實驗室的即時模擬：兩側各一個 `LabSim`，同一個種子、同一組車流倍率、同步的模擬時間；
//! 每個畫面幀推進、取快照、畫到各自的畫布。
//!
//! 動畫狀態放在 `StoredValue`（本機執行緒儲存），不走響應式；只有每 0.4 秒結算一次的數字才寫進 signal。

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use leptos::html;
use leptos::prelude::*;
use signalforge_shared::lab::LabSim;
use signalforge_shared::lab::map::VehicleKind;
use signalforge_shared::lab::micro::{LabFrame, VehFrame};
use signalforge_shared::lab::params::DT;

use super::form::SpecForm;
use super::gap::Tally;
use super::motion::{DrawVeh, Motion, NodeGeo};
use super::pairs::{self, DEFAULT_PRESET, Focus, LIVE_SEED, Peak, Side, pct_factor};
use super::raf;
use super::render::{Dynamic, FLASH_MS, Flash, Present, RScene, conflict_spot};
use crate::anim::perf_now;
use crate::gesture::{self, ViewSig};
use crate::gfx::{context_2d, fit_canvas};
use crate::perf::{FpsMeter, FrameStats, FrameSummary};
use crate::viewctl::UserView;

/// 單幀最多推進的真實時間（秒）：分頁在背景再回來時不要一次跳太多。
const MAX_REAL_DT: f64 = 0.1;
/// 文字數據多久結算一次（毫秒）。
const LIVE_EVERY_MS: f64 = 400.0;

struct One {
    sim: LabSim,
    scene: RScene,
    /// 最新一步的快照；`prev` 是它前一步（0.1 模擬秒前）的車，補間用。
    frame: Option<LabFrame>,
    prev: Vec<VehFrame>,
    /// 到目前為止要求模擬前進的總時間；與模擬時間的差就是還沒湊滿一步的餘數。
    req_t: f64,
    motion: Motion,
    nodes: Vec<NodeGeo>,
    flashes: Vec<Flash>,
    last_conflicts: u32,
    /// 這一幀的時間戳（毫秒），衝突標記的出生時間用。
    now_ms: f64,
}

pub struct LabRt {
    sides: [Option<One>; 2],
    /// 未乘倍率的兩側定義；換車流倍率時用它重建。
    defs: [Option<Side>; 2],
    frames: FrameStats,
    step_ms: FrameStats,
    draw_ms: FrameStats,
    fps: FpsMeter,
    last_ts: Option<f64>,
    last_live: f64,
    /// 上一次結算時的 (真實時間 ms, 模擬時間 s)，算「實際推進幾倍速」用；暫停或重來就清掉。
    eff_ref: Option<(f64, f64)>,
}

impl LabRt {
    pub fn new() -> Self {
        Self {
            sides: [None, None],
            defs: [None, None],
            frames: FrameStats::default(),
            step_ms: FrameStats::default(),
            draw_ms: FrameStats::default(),
            fps: FpsMeter::default(),
            last_ts: None,
            last_live: 0.0,
            eff_ref: None,
        }
    }

    fn reset_stats(&mut self) {
        self.frames = FrameStats::default();
        self.step_ms = FrameStats::default();
        self.draw_ms = FrameStats::default();
        self.fps.restart();
        self.last_live = 0.0;
        self.eff_ref = None;
    }
}

impl One {
    /// 模擬前進 `adv` 秒。步內分兩段，是為了在「最後一步」之前留一張快照給補間用；
    /// 總前進量不變（`LabSim::step` 只看累計時間），模擬結果與一次 `step(adv)` 完全相同。
    fn advance(&mut self, adv: f64) {
        let t0 = self.sim.time();
        let ticks = ((self.req_t + adv - t0 + 1e-9) / DT).floor();
        self.req_t += adv;
        let mut mid: Option<Vec<VehFrame>> = None;
        if ticks >= 2.0 {
            self.sim.step(adv - DT);
            mid = Some(self.sim.snapshot().vehicles);
            self.sim.step(DT);
        } else {
            self.sim.step(adv);
        }
        if self.sim.time() > t0 + 1e-9 {
            let old = self.frame.take().map(|f| f.vehicles);
            self.prev = mid.or(old).unwrap_or_default();
            self.take_frame();
        }
    }

    /// 取最新快照；衝突次數增加時標出那一刻最像衝突的一對車。
    fn take_frame(&mut self) {
        let fr = self.sim.snapshot();
        if fr.conflicts > self.last_conflicts
            && let Some((x, y)) = conflict_spot(&fr.vehicles)
        {
            self.flashes.push(Flash {
                x,
                y,
                born_ms: self.now_ms,
            });
        }
        self.last_conflicts = fr.conflicts;
        self.frame = Some(fr);
    }

    /// 這一幀要畫的車：兩步之間補間。
    fn draw_vehicles(&mut self) -> Vec<DrawVeh> {
        let Some(fr) = self.frame.as_ref() else {
            return Vec::new();
        };
        let frac = ((self.req_t - self.sim.time()) / DT).clamp(0.0, 1.0);
        let prev: &[VehFrame] = if self.prev.is_empty() {
            &fr.vehicles
        } else {
            &self.prev
        };
        self.motion
            .blend(prev, &fr.vehicles, fr.t, frac, &self.nodes)
    }
}

impl Default for LabRt {
    fn default() -> Self {
        Self::new()
    }
}

pub type RtSv = StoredValue<LabRt, LocalStorage>;

/// 一側目前的數字。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SideLive {
    pub passed: u32,
    pub delay_s: f64,
    pub queue: usize,
    pub conflicts: u32,
    /// 機車：到目前為止進入的車數、平均延滯、目前停著的數量、涉及機車的衝突次數。
    pub moto_n: u32,
    pub moto_delay_s: f64,
    pub moto_queue: usize,
    pub moto_conflicts: u32,
    /// 這次模擬裡，因為互相等待太久、由模型放行的車數（本專題的假設）。
    pub forced: u32,
    /// 路邊臨停題目：到目前為止完成的臨停次數、被臨停車擋住的車數、換車道繞過的次數（其他題目是 0）。
    pub curb_stops: u32,
    pub curb_blocked: u32,
    pub curb_bypass: u32,
    /// 被臨停車擋住的車在連鎖裡停滯的車輛秒數（總和）。
    pub curb_blocked_wait_s: f64,
    /// 圓環題目：到目前為止環道內換車道的次數（其他題目是 0）。
    pub ring_changes: u32,
    /// 智慧號誌題目：左轉車平均延滯、感應式左轉時相被跳過的次數、縮短省下與延長多給的綠燈秒數（固定配時全是 0）。
    pub left_delay_s: f64,
    pub left_skips: u32,
    pub left_saved_s: f64,
    pub left_extra_s: f64,
    /// 十字路口：支道（次要道路）通過的輛數與到目前為止進來的輛數（停車再開、兩向停車題目的白話提醒用）。
    pub minor_passed: u32,
    pub minor_entered: u32,
}

impl SideLive {
    /// 被臨停車擋住的車，平均在臨停車後面停滯幾秒（沒有被擋住的車就是 0）。
    pub fn curb_blocked_mean_wait(&self) -> f64 {
        if self.curb_blocked == 0 {
            0.0
        } else {
            self.curb_blocked_wait_s / f64::from(self.curb_blocked)
        }
    }

    /// 差距句用的累計數字：機車那一組只算機車。
    pub fn tally(&self, focus: Focus) -> Tally {
        match focus {
            Focus::All | Focus::Curb | Focus::Ring | Focus::Timing => Tally {
                passed: self.passed,
                delay_s: self.delay_s,
                conflicts: self.conflicts,
            },
            Focus::Moto => Tally {
                passed: self.moto_n,
                delay_s: self.moto_delay_s,
                conflicts: self.moto_conflicts,
            },
        }
    }
}

/// 每 0.4 秒結算一次的數據（模擬時間兩邊相同）。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Live {
    pub t: f64,
    pub a: SideLive,
    pub b: SideLive,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PerfLine {
    /// 這一段時間模擬時間實際前進的倍數（模擬秒 ÷ 真實秒）；暫停或剛開始量時沒有。
    pub eff_speed: Option<f64>,
    pub fps: Option<f64>,
    pub frame: FrameSummary,
    pub step_p50: f64,
    pub draw_p50: f64,
    pub speed: f64,
}

/// 實際推進的倍速：兩次結算之間，模擬時間前進多少、真實時間過了多少。
/// 每幀真實時間最多算 `MAX_REAL_DT`，所以裝置算不過來（幀率低於 10 fps）時，這個數字會低於按鈕上的倍速。
pub fn effective_speed(prev: (f64, f64), now: (f64, f64)) -> Option<f64> {
    let real_s = (now.0 - prev.0) / 1000.0;
    (real_s > 0.05).then(|| ((now.1 - prev.1) / real_s).max(0.0))
}

/// 兩側的名牌與是否可以直接比。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Titles {
    pub names: [String; 2],
    pub same_flow: bool,
    pub present: [Present; 2],
    /// 這一組主要看哪一類車（決定數字列與差距句看什麼）。
    pub focus: Focus,
    /// 兩側路口的號誌是哪一種（畫面上名牌旁邊的標示）；沒有號誌的路口是 `None`。
    pub signal: [Option<&'static str>; 2],
}

/// 頁面上所有與模擬有關的 signal 與執行期狀態（全部 `Copy`，可直接搬進閉包）。
#[derive(Clone, Copy)]
pub struct SimCtl {
    pub rt: RtSv,
    /// 目前選的比較組；`form` 表示 B 側是自己設計的路口。
    pub preset: RwSignal<&'static str>,
    pub pick_a: RwSignal<String>,
    pub pick_b: RwSignal<String>,
    /// 車流量（百分比，100＝模板的流量）；離峰／平常／尖峰三顆鈕只是把它設成 50／100／130。
    pub flow_pct: RwSignal<u32>,
    pub form: RwSignal<SpecForm>,
    pub speed: RwSignal<f64>,
    pub paused: RwSignal<bool>,
    pub view: ViewSig,
    pub canvas_a: NodeRef<html::Canvas>,
    pub canvas_b: NodeRef<html::Canvas>,
    /// 載入地圖或啟動模擬失敗的訊息。
    pub err: RwSignal<Option<String>>,
    pub live: RwSignal<Option<Live>>,
    pub perf: RwSignal<Option<PerfLine>>,
    pub titles: RwSignal<Titles>,
}

impl SimCtl {
    pub fn new() -> Self {
        Self {
            rt: StoredValue::new_local(LabRt::new()),
            preset: RwSignal::new(DEFAULT_PRESET),
            pick_a: RwSignal::new("simple_cross".to_string()),
            pick_b: RwSignal::new("cross".to_string()),
            flow_pct: RwSignal::new(Peak::Normal.pct()),
            form: RwSignal::new(SpecForm::default()),
            speed: RwSignal::new(1.0),
            paused: RwSignal::new(false),
            view: RwSignal::new(UserView::RESET),
            canvas_a: NodeRef::new(),
            canvas_b: NodeRef::new(),
            err: RwSignal::new(None),
            live: RwSignal::new(None),
            perf: RwSignal::new(None),
            titles: RwSignal::new(Titles::default()),
        }
    }

    /// 依目前選的比較組（或自己選的兩個模板）建兩側，載入並重新開始。
    pub fn select(self) {
        let id = self.preset.get_untracked();
        let built = if id == "custom" {
            pairs::pick_side(&self.pick_a.get_untracked())
                .and_then(|a| pairs::pick_side(&self.pick_b.get_untracked()).map(|b| (a, b)))
        } else {
            pairs::build_preset(id)
        };
        match built {
            Ok((a, b)) => {
                self.rt.update_value(|r| r.defs = [Some(a), Some(b)]);
                self.reload();
            }
            Err(e) => self.err.set(Some(e)),
        }
    }

    /// 自己設計的路口放到 B 側，A 側維持原樣。
    pub fn apply_form(self) {
        match self.form.get_untracked().build() {
            Ok((mut map, demand)) => {
                let label = "自己設計的路口".to_string();
                map.name = label.clone();
                let side = Side { label, map, demand };
                self.rt.update_value(|r| r.defs[1] = Some(side));
                self.preset.set("form");
                self.reload();
            }
            Err(e) => self.err.set(Some(e)),
        }
    }

    /// 用目前的車流倍率重建兩側的模擬（兩邊同種子、同倍率），時間歸零。
    pub fn reload(self) {
        let k = pct_factor(self.flow_pct.get_untracked());
        let mut err: Option<String> = None;
        let mut titles = Titles::default();
        self.rt.update_value(|r| {
            let mut vph = [0.0; 2];
            for i in 0..2 {
                r.sides[i] = None;
                let Some(def) = r.defs[i].as_ref() else {
                    continue;
                };
                let demand = pairs::scale_demand(&def.demand, k);
                vph[i] = pairs::total_vph(&demand);
                match LabSim::new(&def.map, &demand, LIVE_SEED) {
                    Ok(sim) => {
                        let scene = RScene::new(&demand, sim.layout());
                        let scene_nodes = scene.node_geos();
                        titles.names[i].clone_from(&def.label);
                        titles.signal[i] = pairs::signal_tag(&def.map);
                        titles.present[i] = scene.present;
                        r.sides[i] = Some(One {
                            sim,
                            scene,
                            frame: None,
                            prev: Vec::new(),
                            req_t: 0.0,
                            motion: Motion::default(),
                            nodes: scene_nodes,
                            flashes: Vec::new(),
                            last_conflicts: 0,
                            now_ms: 0.0,
                        });
                    }
                    Err(e) => err = Some(e.0),
                }
            }
            titles.same_flow = (vph[0] - vph[1]).abs() < 1e-6;
            titles.focus =
                pairs::preset(self.preset.get_untracked()).map_or(Focus::All, |p| p.focus);
            r.reset_stats();
        });
        self.err.set(err);
        self.titles.set(titles);
        self.live.set(None);
        self.perf.set(None);
        gesture::reset(self.canvas_a.get_untracked(), self.view);
    }

    /// 速度改了，每幀耗時從頭量（不同倍速不混在一起）。
    pub fn set_speed(self, v: f64) {
        self.speed.set(v);
        self.rt.update_value(LabRt::reset_stats);
        self.perf.set(None);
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
        let canvases = [self.canvas_a.get_untracked(), self.canvas_b.get_untracked()];
        let mut out: Option<(Live, Option<PerfLine>)> = None;

        self.rt.update_value(|r| {
            let raw = r.last_ts.map_or(0.0, |l| (ts - l) / 1000.0);
            r.last_ts = Some(ts);
            if raw > 1.0 {
                // 分頁在背景之後回來，重新起算
                r.fps.restart();
                r.eff_ref = None;
            }
            let dt = raw.clamp(0.0, MAX_REAL_DT);

            let s0 = perf_now();
            if !paused {
                for one in r.sides.iter_mut().flatten() {
                    one.now_ms = ts;
                    one.advance(dt * speed);
                }
            }
            let s1 = perf_now();
            for one in r.sides.iter_mut().flatten() {
                // 還沒有快照（剛載入、或暫停時才載入）先取一張
                if one.frame.is_none() {
                    one.take_frame();
                }
                one.flashes.retain(|f| ts - f.born_ms < FLASH_MS);
            }
            for (one, canvas) in r.sides.iter_mut().zip(&canvases) {
                if let (Some(one), Some(c)) = (one.as_mut(), canvas.as_ref())
                    && let (Some(ctx), Some(fit)) = (context_2d(c), fit_canvas(c))
                {
                    let vehs = one.draw_vehicles();
                    if let Some(fr) = one.frame.as_ref() {
                        let dynamic = Dynamic {
                            frame: fr,
                            vehs: &vehs,
                            flashes: &one.flashes,
                            now_ms: ts,
                        };
                        one.scene.draw(&ctx, fit, uv, &dynamic);
                    }
                }
            }
            let s2 = perf_now();

            let fps = r.fps.frame(ts);
            if !paused && r.sides.iter().any(Option::is_some) {
                r.step_ms.push(s1 - s0);
                r.draw_ms.push(s2 - s1);
                r.frames.push(s2 - t0);
            }

            if paused {
                r.eff_ref = None;
            }
            if ts - r.last_live >= LIVE_EVERY_MS
                && let (Some(a), Some(b)) = (r.sides[0].as_ref(), r.sides[1].as_ref())
                && let (Some(fa), Some(fb)) = (a.frame.as_ref(), b.frame.as_ref())
            {
                r.last_live = ts;
                let side = |o: &One, fr: &LabFrame| {
                    let m = o.sim.metrics();
                    SideLive {
                        passed: fr.finished,
                        delay_s: m.mean_delay_s,
                        queue: fr.vehicles.iter().filter(|v| v.speed < 0.5).count(),
                        conflicts: fr.conflicts,
                        moto_n: m.n_moto as u32,
                        moto_delay_s: m.delay_moto_s,
                        moto_queue: fr
                            .vehicles
                            .iter()
                            .filter(|v| v.kind == VehicleKind::Motorcycle && v.speed < 0.5)
                            .count(),
                        moto_conflicts: fr.conflicts_by_kind[1],
                        forced: o.sim.forced_released(),
                        curb_stops: m.curb_stops as u32,
                        curb_blocked: m.blocked_by_stop as u32,
                        curb_bypass: m.bypass_changes as u32,
                        curb_blocked_wait_s: m.blocked_wait_s,
                        ring_changes: m.ring_changes as u32,
                        left_delay_s: m.delay_left_s,
                        left_skips: m.left_skips as u32,
                        left_saved_s: m.left_saved_s,
                        left_extra_s: m.left_extra_s,
                        minor_passed: m.finished_minor as u32,
                        minor_entered: m.entered_minor as u32,
                    }
                };
                let live = Live {
                    t: fa.t,
                    a: side(a, fa),
                    b: side(b, fb),
                };
                let eff_speed = r.eff_ref.and_then(|prev| effective_speed(prev, (ts, fa.t)));
                r.eff_ref = (!paused).then_some((ts, fa.t));
                let perf = r.frames.summary().map(|frame| PerfLine {
                    eff_speed,
                    fps: fps.map(|f| f.avg_fps),
                    frame,
                    step_p50: r.step_ms.summary().map_or(0.0, |s| s.p50_ms),
                    draw_p50: r.draw_ms.summary().map_or(0.0, |s| s.p50_ms),
                    speed,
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
        r.sides = [None, None];
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lab::pairs::{PRESETS, build_preset, scale_demand};

    /// 兩邊同種子同倍率：模擬時間同步前進，快照時間一致；車流倍率會讓進場車輛變多。
    #[test]
    fn 兩邊同步前進而且尖峰比離峰車多() {
        let (a, b) = build_preset("left_lane").unwrap();
        let run = |k: f64| {
            let mut sa = LabSim::new(&a.map, &scale_demand(&a.demand, k), LIVE_SEED).unwrap();
            let mut sb = LabSim::new(&b.map, &scale_demand(&b.demand, k), LIVE_SEED).unwrap();
            for _ in 0..600 {
                sa.step(0.1);
                sb.step(0.1);
            }
            assert!((sa.snapshot().t - sb.snapshot().t).abs() < 1e-9);
            sa.metrics().spawned
        };
        let (off, peak) = (
            run(pct_factor(Peak::Off.pct())),
            run(pct_factor(Peak::Rush.pct())),
        );
        assert!(peak > off, "尖峰 {peak} 離峰 {off}");
    }

    /// 補間用的分段前進不能改變模擬：同樣的前進量序列，`One::advance` 與直接 `LabSim::step` 的結果完全一樣。
    #[test]
    fn 分段前進與直接前進的模擬結果完全相同() {
        for id in ["left_lane", "moto", "chongzheng"] {
            let (a, _) = build_preset(id).unwrap();
            let sim = LabSim::new(&a.map, &a.demand, LIVE_SEED).unwrap();
            let scene = RScene::new(&a.demand, sim.layout());
            let nodes = scene.node_geos();
            let mut one = One {
                sim,
                scene,
                frame: None,
                prev: Vec::new(),
                req_t: 0.0,
                motion: Motion::default(),
                nodes,
                flashes: Vec::new(),
                last_conflicts: 0,
                now_ms: 0.0,
            };
            let mut plain = LabSim::new(&a.map, &a.demand, LIVE_SEED).unwrap();
            // 各種每幀前進量：1×、4×、16×，加上不整除 0.1 的零頭
            let advs = [
                0.016, 0.0167, 0.064, 0.0671, 0.27, 0.2713, 0.0999, 0.1, 0.35,
            ];
            for k in 0..4000 {
                let adv = advs[k % advs.len()];
                one.advance(adv);
                plain.step(adv);
                assert!(
                    (one.sim.time() - plain.time()).abs() < 1e-12,
                    "{id} 第 {k} 幀"
                );
                if k % 400 == 399 {
                    assert_eq!(one.sim.snapshot(), plain.snapshot(), "{id} 第 {k} 幀");
                    assert_eq!(one.sim.metrics(), plain.metrics(), "{id} 第 {k} 幀");
                }
            }
            let frac = (one.req_t - one.sim.time()) / DT;
            assert!((0.0..1.0 + 1e-6).contains(&frac), "{id} frac={frac}");
        }
    }

    /// 32× 時每幀前進量：真實幀間隔最多 `MAX_REAL_DT`（0.1 s）× 32 ＝ 3.2 模擬秒（32 步），
    /// 分段前進（補間）的結果仍與直接前進逐位相同；每幀前進的步數不超過 32，所以裝置算不過來時是「幀變慢」，
    /// 不是偷偷少算（模擬時間永遠等於累計的真實時間 × 倍速）。
    #[test]
    fn 三十二倍速每幀前進量正確且結果相同() {
        assert_eq!((MAX_REAL_DT * 32.0 / DT).round() as u32, 32);
        for id in ["left_lane", "moto", super::super::wide::PRESET_ID] {
            let (a, _) = build_preset(id).unwrap();
            let sim = LabSim::new(&a.map, &a.demand, LIVE_SEED).unwrap();
            let scene = RScene::new(&a.demand, sim.layout());
            let nodes = scene.node_geos();
            let mut one = One {
                sim,
                scene,
                frame: None,
                prev: Vec::new(),
                req_t: 0.0,
                motion: Motion::default(),
                nodes,
                flashes: Vec::new(),
                last_conflicts: 0,
                now_ms: 0.0,
            };
            let mut plain = LabSim::new(&a.map, &a.demand, LIVE_SEED).unwrap();
            // 60 fps、30 fps、被壓到 10 fps（超過上限被截成 0.1 s）的真實幀間隔 × 32，加不整除 0.1 的零頭
            let advs = [
                0.016_67 * 32.0,
                0.033_33 * 32.0,
                MAX_REAL_DT * 32.0,
                0.0071 * 32.0,
                0.0499 * 32.0,
            ];
            let mut total = 0.0;
            for k in 0..300 {
                let adv = advs[k % advs.len()];
                total += adv;
                one.advance(adv);
                plain.step(adv);
                assert!(
                    (one.sim.time() - plain.time()).abs() < 1e-12,
                    "{id} 第 {k} 幀"
                );
                // 模擬時間不會落後累計要求超過一步（沒有偷偷少算）
                assert!(
                    (total - one.sim.time()).abs() < DT + 1e-9,
                    "{id} 第 {k} 幀：要求 {total} 實際 {}",
                    one.sim.time()
                );
                if k % 100 == 99 {
                    assert_eq!(one.sim.snapshot(), plain.snapshot(), "{id} 第 {k} 幀");
                    assert_eq!(one.sim.metrics(), plain.metrics(), "{id} 第 {k} 幀");
                }
            }
            let frac = (one.req_t - one.sim.time()) / DT;
            assert!((0.0..1.0 + 1e-6).contains(&frac), "{id} frac={frac}");
        }
    }

    #[test]
    fn 實際倍速由模擬時間除以真實時間() {
        // 真實 1 秒、模擬前進 32 秒 ＝ 32×；算不過來時（每幀被截成 0.1 s）低於按鈕上的倍速
        assert_eq!(effective_speed((1000.0, 10.0), (2000.0, 42.0)), Some(32.0));
        let slow = effective_speed((0.0, 0.0), (400.0, 3.2)).unwrap();
        assert!((slow - 8.0).abs() < 1e-9, "{slow}");
        // 兩次結算太近（不到 50 毫秒）不算
        assert_eq!(effective_speed((0.0, 0.0), (10.0, 1.0)), None);
    }

    #[test]
    fn 全部預設組跑二十秒不出錯() {
        for id in PRESETS.iter().map(|p| p.id).filter(|i| *i != "custom") {
            let (a, b) = build_preset(id).unwrap();
            for s in [a, b] {
                let mut sim = LabSim::new(&s.map, &s.demand, LIVE_SEED).unwrap();
                sim.run(20.0);
                let _ = sim.snapshot();
            }
        }
    }
}
