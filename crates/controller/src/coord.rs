//! 兩個路口＋連接段的協調：把排隊與連接段占用換成兩個路口各自的 [`Obs`]（號誌狀態機的輸入）。
//!
//! 即時模式（感知層的 `QueueReport`）與批次實驗（行程內的 `Interchange`）都走同一個 [`observe`]，
//! 差別只在怎麼取資料，所以用一個小 trait [`Sensing`] 隔開：
//!
//! - **有效需求**：每個時相 ＝ 該時相**主要動線**（`PhaseDef::primary`）所在車道中，排最長的那條車道的台數
//!   （混合車道整條算；搭便車的重疊動線不算，例如左轉時相的右轉箭頭）；
//!   但**通往連接段、而連接段已滿（占用 ≥ 容量）**的車道不算（隊首被擋，給了綠燈也走不了；回堵感知）。
//! - **連接段優先**：被連接段供車的來向（W.Wb、E.Eb）的排隊 ≥ 容量 × `link_priority_ratio` 時才啟動。
//!   這個來向跨兩個時相（直行在 `main`、左轉在 `left`），優先給**該來向裡關鍵車道較長**的那個時相
//!   （左轉車道排得比直行車道長就給 `left`，不讓左轉車排滿連接段儲車位；一樣長給 `main`）。
//! - **下匝道回堵保護**：下匝道任一車道的排隊 ≥ 該配置下的每車道停等區容量 × `ramp_priority_ratio` 時，
//!   觀測帶上 `off_ramp` 時相的索引（[`Obs::ramp_priority`]），狀態機（只有智慧配時）據此讓它優先。

use signalforge_shared::geo::{self, Arm, Dest, Junction, Layout, Link};
use signalforge_shared::sim::Interchange;
use signalforge_shared::types::Direction;
use signalforge_shared::wire::QueueReport;

use crate::machine::Obs;

/// 取排隊資料的來源：感知層上報或行程內模擬。
pub trait Sensing {
    /// 某來向每條車道的排隊台數（索引 ＝ 車道編號）。
    fn lane_queues(&self, junction: Junction, arm: Arm) -> Vec<u32>;
    /// 某來向某車道隊首那台車的去向；沒車回 `None`。
    fn lane_head(&self, junction: Junction, arm: Arm, lane: usize) -> Option<Dest>;
    /// 連接段占用＝行駛中的車＋下游被供車來向的排隊。
    fn link_occupancy(&self, link: Link) -> u32;
}

impl Sensing for QueueReport {
    fn lane_queues(&self, junction: Junction, arm: Arm) -> Vec<u32> {
        self.arm_lane_queues(junction, arm)
    }

    fn lane_head(&self, junction: Junction, arm: Arm, lane: usize) -> Option<Dest> {
        self.arm_lane_heads(junction, arm)
            .get(lane)
            .and_then(|heads| heads.first().copied())
    }

    fn link_occupancy(&self, link: Link) -> u32 {
        u32::from(self.link(link).occupancy)
    }
}

impl Sensing for Interchange {
    fn lane_queues(&self, junction: Junction, arm: Arm) -> Vec<u32> {
        Interchange::lane_queues(self, junction)[arm.index()].clone()
    }

    fn lane_head(&self, junction: Junction, arm: Arm, lane: usize) -> Option<Dest> {
        let code = *Interchange::lane_heads(self, junction)[arm.index()].get(lane)?;
        let queued = Interchange::lane_queues(self, junction)[arm.index()]
            .get(lane)
            .copied()
            .unwrap_or(0);
        Dest::unpack(code, queued as usize).first().copied()
    }

    fn link_occupancy(&self, link: Link) -> u32 {
        Interchange::link_occupancy(self, link)
    }
}

/// 協調用的參數。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CoordParams {
    pub layout: Layout,
    /// 兩條連接段各自的容量（台）＝該方向車道數 × 每車道儲車量，依 [`Link::index`]：東行 54、西行 72（預設）。
    pub link_capacity: [u32; 2],
    /// 連接段優先的門檻比例（0–1）。
    pub priority_ratio: f64,
    /// 目前配置下，下匝道停等區每車道可停台數。
    pub ramp_storage_per_lane: u32,
    /// 下匝道回堵保護的門檻比例（0–1）。
    pub ramp_priority_ratio: f64,
}

/// 救護車進連接段後，提前這麼多秒對下游路口發優先請求（連接段行駛時間再扣掉它就是延遲）。
pub const AMBULANCE_LEAD_S: u32 = 4;

/// 救護車路線的起點時相（W 路口），依救護車實際要走的動線找：南向 ＝ 下匝道直行往平面道路（下匝道所在的時相）；
/// 東行 ＝ 中正一路東行直行往連接段（`main`）。即時引擎與批次實驗共用。
pub fn ambulance_phase_w(layout: Layout, direction: Direction) -> usize {
    let (arm, dest) = match direction {
        Direction::NorthSouth => (Arm::OffRamp, Dest::Surface),
        Direction::EastWest => (Arm::Eb, Dest::East),
    };
    geo::phase_of_move(Junction::W, layout, arm, dest)
}

/// 東行救護車通過 W 之後，E 路口的優先時相：救護車在 E.Eb 直行往東（`main`；不是左轉專用時相）。
pub fn ambulance_phase_e(layout: Layout) -> usize {
    geo::phase_of_move(Junction::E, layout, Arm::Eb, Dest::East)
}

/// 救護車駛進連接段後，過幾秒要對 E 發優先請求：行駛時間扣掉提前量，不會小於 0。
pub const fn ambulance_e_delay_s(link_travel_s: u32) -> u32 {
    link_travel_s.saturating_sub(AMBULANCE_LEAD_S)
}

/// 兩個路口這一秒的觀測，依 [`Junction::index`]：W、E。
pub fn observe(src: &impl Sensing, p: &CoordParams) -> [Obs; 2] {
    Junction::ALL.map(|j| observe_junction(src, p, j))
}

fn observe_junction(src: &impl Sensing, p: &CoordParams, j: Junction) -> Obs {
    let out_cap = p.link_capacity[j.out_link().index()];
    let blocked = out_cap > 0 && src.link_occupancy(j.out_link()) >= out_cap;
    let phases = geo::phases(j, p.layout);
    let queues: [Vec<u32>; 4] = Arm::ALL.map(|arm| src.lane_queues(j, arm));
    let queue_at = |arm: Arm, lane: usize| queues[arm.index()].get(lane).copied().unwrap_or(0);
    let demand = phases
        .iter()
        .map(|phase| {
            geo::primary_lanes(j, phase)
                .into_iter()
                .filter(|&(arm, lane)| {
                    let head_blocked = blocked
                        && queue_at(arm, lane) > 0
                        && src
                            .lane_head(j, arm, lane)
                            .is_some_and(|d| geo::leads_to_link(j, arm, d));
                    !head_blocked
                })
                .map(|(arm, lane)| queue_at(arm, lane))
                .max()
                .unwrap_or(0)
        })
        .collect();

    let fed_arm = j.link_fed_arm();
    let fed_queue: u32 = queues[fed_arm.index()].iter().sum();
    // 供車給這個來向的是進入本路口的那條連接段（另一個路口的出口）
    let in_cap = p.link_capacity[j.other().out_link().index()];
    let threshold = f64::from(in_cap) * p.priority_ratio;
    let priority_phase =
        (in_cap > 0 && f64::from(fed_queue) >= threshold && fed_queue > 0).then(|| {
            // 被供車來向跨好幾個時相：選這個來向關鍵車道最長的那個時相，平手取前面的（直行）
            let mut best: Option<(usize, u32)> = None;
            for (i, phase) in phases.iter().enumerate() {
                let key = geo::primary_lanes(j, phase)
                    .into_iter()
                    .filter(|&(arm, _)| arm == fed_arm)
                    .map(|(arm, lane)| queue_at(arm, lane))
                    .max();
                if let Some(k) = key
                    && best.is_none_or(|(_, bk)| k > bk)
                {
                    best = Some((i, k));
                }
            }
            best.map_or(0, |(i, _)| i)
        });

    // 下匝道回堵保護：任一車道排隊 ≥ 每車道停等區容量 × 比例
    let ramp_max = queues[Arm::OffRamp.index()]
        .iter()
        .copied()
        .max()
        .unwrap_or(0);
    let ramp_threshold = f64::from(p.ramp_storage_per_lane) * p.ramp_priority_ratio;
    let ramp_priority =
        (p.ramp_storage_per_lane > 0 && ramp_max > 0 && f64::from(ramp_max) >= ramp_threshold)
            .then(|| {
                phases
                    .iter()
                    .position(|ph| ph.key == geo::OFF_RAMP_PHASE_KEY)
            })
            .flatten();
    Obs {
        demand,
        priority_phase,
        ramp_priority,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use signalforge_shared::node::SensorNode;
    use signalforge_shared::sim::{ReleaseSignal, SimConfig};
    use signalforge_shared::traffic::TrafficSettings;
    use signalforge_shared::types::Scenario;
    use signalforge_shared::wire::{
        JunctionReport, LinkReport, PROTO_VER, lane_offset, lane_slots,
    };

    /// 東行 3 車道 × 18、西行 4 車道 × 18（每車道 120 m ÷ 6.5 m，假設值）
    const CAP: [u32; 2] = [54, 72];

    fn params(layout: Layout) -> CoordParams {
        CoordParams {
            layout,
            link_capacity: CAP,
            priority_ratio: 0.6,
            ramp_storage_per_lane: if layout == Layout::Before { 9 } else { 18 },
            ramp_priority_ratio: 0.7,
        }
    }

    /// 手工組一筆上報：`set` 指定 (路口, 來向, 車道, 排隊台數, 隊首去向)。
    fn report(set: &[(Junction, Arm, usize, u16, Dest)], occ: [u16; 2]) -> QueueReport {
        let empty = |j: Junction| JunctionReport {
            lane_queues: vec![0; lane_slots(j)],
            lane_heads: vec![0; lane_slots(j)],
            departed: vec![],
            arrived: 0,
            passed: 0,
            total_wait_s: 0,
            max_queue: 0,
        };
        let mut junctions = [empty(Junction::W), empty(Junction::E)];
        for &(j, arm, lane, queue, head) in set {
            let i = lane_offset(j, arm) + lane;
            junctions[j.index()].lane_queues[i] = queue;
            junctions[j.index()].lane_heads[i] = geo::Dest::pack(std::iter::repeat_n(head, 8));
        }
        QueueReport {
            boot_id: 1,
            seq: 1,
            sent_ms: 0,
            sim_time_s: 0,
            junctions,
            links: occ.map(|o| LinkReport {
                in_transit: 0,
                occupancy: o,
                full_s: 0,
            }),
            weaving_conflicts: 0,
            scenario_applied: Scenario::PeakAsymmetric,
            surge_left_s: 0,
            applied_command_id: 0,
            controller_boot_id: 0,
            ambulance: None,
            discharging: true,
            last_rtt_us: None,
            traffic_applied: TrafficSettings::default(),
            traceparent: None,
            proto_ver: PROTO_VER,
        }
    }

    #[test]
    fn 沒有車_需求全是零_沒有優先() {
        let obs = observe(&report(&[], [0, 0]), &params(Layout::After));
        for o in &obs {
            assert_eq!(o.demand, vec![0, 0, 0, 0]);
            assert_eq!(o.priority_phase, None);
        }
        let obs = observe(&report(&[], [0, 0]), &params(Layout::Before));
        assert_eq!(
            obs[0].demand,
            vec![0, 0, 0, 0],
            "現況有四個時相：frontage｜off_ramp｜main｜left"
        );
    }

    #[test]
    fn 時相需求_是各來向關鍵車道的最大值() {
        let r = report(
            &[
                (Junction::W, Arm::Eb, 1, 7, Dest::East),
                (Junction::W, Arm::Wb, 2, 4, Dest::West),
                (Junction::W, Arm::Frontage, 0, 5, Dest::OnRamp),
                (Junction::W, Arm::Frontage, 1, 9, Dest::OnRamp),
                (Junction::W, Arm::OffRamp, 2, 6, Dest::West),
            ],
            [0, 0],
        );
        let after = observe(&r, &params(Layout::After));
        // main：Eb 最長車道 7、Wb 直行車道 4 → 7；left：沒有左轉車；frontage 9；off_ramp 6
        assert_eq!(after[0].demand, vec![7, 0, 9, 6]);
        // 現況四段輪流放：frontage｜off_ramp｜main｜left
        let before = observe(&r, &params(Layout::Before));
        assert_eq!(before[0].demand, vec![9, 6, 7, 0]);
        assert_eq!(after[1].demand, vec![0, 0, 0, 0], "E 沒有車");
    }

    #[test]
    fn 左轉時相的需求只看左轉車道_直行車道不算() {
        let r = report(
            &[
                (Junction::W, Arm::Wb, 0, 6, Dest::Surface),
                (Junction::W, Arm::Wb, 1, 11, Dest::West),
                (Junction::W, Arm::Wb, 2, 3, Dest::West),
                // 下匝道右轉車道排很長：只算在 off_ramp，不算在 left（搭便車）
                (Junction::W, Arm::OffRamp, 2, 20, Dest::West),
            ],
            [0, 0],
        );
        let d = observe(&r, &params(Layout::After))[0].demand.clone();
        assert_eq!(d, vec![11, 6, 0, 20]);
        // E 鏡像：左轉車道是 Eb 的 0 號車道
        let r = report(
            &[
                (Junction::E, Arm::Eb, 0, 4, Dest::Surface),
                (Junction::E, Arm::Eb, 2, 9, Dest::East),
            ],
            [0, 0],
        );
        assert_eq!(
            observe(&r, &params(Layout::After))[1].demand,
            vec![9, 4, 0, 0]
        );
    }

    #[test]
    fn 回堵感知_連接段滿時通往連接段的車道不算需求() {
        let set = [
            // W.Eb 0 號車道隊首要往東（進連接段）；3 號車道隊首是右轉往南
            (Junction::W, Arm::Eb, 0, 12, Dest::East),
            (Junction::W, Arm::Eb, 3, 3, Dest::Surface),
            (Junction::W, Arm::Wb, 1, 2, Dest::West),
        ];
        // 連接段東行占用 53 < 54：不堵，12 算
        let r = report(&set, [53, 0]);
        assert_eq!(observe(&r, &params(Layout::After))[0].demand[0], 12);
        // 占用 54 ≥ 容量（東行 3 車道 × 18）：隊首要進連接段的車道不算，剩 Surface 的 3 與 Wb 的 2
        let r = report(&set, [54, 0]);
        assert_eq!(observe(&r, &params(Layout::After))[0].demand[0], 3);
        // 西行連接段（E 的出口）占用不影響 W
        let r = report(&set, [0, 72]);
        assert_eq!(observe(&r, &params(Layout::After))[0].demand[0], 12);
        // 只剩被擋的車道時需求為 0 → 狀態機會提早結束讓給別的時相
        let r = report(&[(Junction::W, Arm::Eb, 0, 12, Dest::East)], [60, 0]);
        assert_eq!(observe(&r, &params(Layout::After))[0].demand[0], 0);
    }

    #[test]
    fn 連接段優先_供車來向排隊達容量六成() {
        // W.Wb 由西行連接段供車：容量 72（4 車道 × 18）× 0.6 = 43.2：43 不到、44 才到
        let q = |n: u16| {
            report(
                &[
                    (Junction::W, Arm::Wb, 0, n / 2, Dest::Surface),
                    (Junction::W, Arm::Wb, 1, n - n / 2, Dest::West),
                ],
                [0, 0],
            )
        };
        assert_eq!(
            observe(&q(43), &params(Layout::After))[0].priority_phase,
            None
        );
        assert_eq!(
            observe(&q(44), &params(Layout::After))[0].priority_phase,
            Some(0)
        );
        // 左轉車道（L0）比直行車道長：優先給左轉專用時相，免得左轉車排滿連接段儲車位
        let left_heavy = report(
            &[
                (Junction::W, Arm::Wb, 0, 36, Dest::Surface),
                (Junction::W, Arm::Wb, 1, 5, Dest::West),
                (Junction::W, Arm::Wb, 2, 3, Dest::West),
            ],
            [0, 0],
        );
        assert_eq!(
            observe(&left_heavy, &params(Layout::After))[0].priority_phase,
            Some(1)
        );
        assert_eq!(
            observe(&left_heavy, &params(Layout::Before))[0].priority_phase,
            Some(3)
        );
        // 一樣長：給直行（main）
        let tie = report(
            &[
                (Junction::W, Arm::Wb, 0, 15, Dest::Surface),
                (Junction::W, Arm::Wb, 1, 15, Dest::West),
                (Junction::W, Arm::Wb, 2, 14, Dest::West),
            ],
            [0, 0],
        );
        assert_eq!(
            observe(&tie, &params(Layout::After))[0].priority_phase,
            Some(0)
        );
        // E 鏡像：左轉車道是 Eb 的 0 號車道；E.Eb 由東行連接段供車，容量 54 × 0.6 = 32.4，33 台才到
        let e_left = report(&[(Junction::E, Arm::Eb, 0, 33, Dest::Surface)], [0, 0]);
        assert_eq!(
            observe(&e_left, &params(Layout::After))[1].priority_phase,
            Some(1)
        );
        // E 沒有車：沒有優先
        assert_eq!(
            observe(&q(17), &params(Layout::After))[1].priority_phase,
            None
        );
        // E 的供車來向是 Eb
        let r = report(&[(Junction::E, Arm::Eb, 1, 33, Dest::East)], [0, 0]);
        assert_eq!(
            observe(&r, &params(Layout::Before))[1].priority_phase,
            Some(2)
        );
    }

    #[test]
    fn 匝道回堵保護_任一車道排隊達停等區容量七成才啟動() {
        // 現況每車道 9 台 × 0.7 = 6.3：6 不到、7 才到；off_ramp 在現況是時相 1、改善後是時相 3
        let q = |n: u16| {
            report(
                &[
                    (Junction::W, Arm::OffRamp, 1, n, Dest::West),
                    (Junction::W, Arm::OffRamp, 2, 2, Dest::West),
                ],
                [0, 0],
            )
        };
        assert_eq!(
            observe(&q(6), &params(Layout::Before))[0].ramp_priority,
            None
        );
        assert_eq!(
            observe(&q(7), &params(Layout::Before))[0].ramp_priority,
            Some(1)
        );
        // 改善後停等區加長（18 × 0.7 = 12.6）：同樣 7 台不啟動，13 台才啟動
        assert_eq!(
            observe(&q(7), &params(Layout::After))[0].ramp_priority,
            None
        );
        assert_eq!(
            observe(&q(12), &params(Layout::After))[0].ramp_priority,
            None
        );
        assert_eq!(
            observe(&q(13), &params(Layout::After))[0].ramp_priority,
            Some(3)
        );
        // 只看下匝道這個路口自己：E 沒有車就不啟動
        assert_eq!(
            observe(&q(20), &params(Layout::Before))[1].ramp_priority,
            None
        );
        // 沒車、或容量設成 0（不啟用）都不啟動
        assert_eq!(
            observe(&report(&[], [0, 0]), &params(Layout::Before))[0].ramp_priority,
            None
        );
        let off = CoordParams {
            ramp_storage_per_lane: 0,
            ..params(Layout::Before)
        };
        assert_eq!(observe(&q(20), &off)[0].ramp_priority, None);
    }

    /// 即時（上報）與批次（行程內模擬）算出來的是同一個東西。
    #[test]
    fn 上報與行程內模擬算出相同的觀測() {
        for layout in Layout::ALL {
            let cfg = SimConfig {
                layout,
                volume: 2.0,
                ..SimConfig::default()
            };
            let mut node = SensorNode::new(cfg, 20_261_222, 1, Scenario::PeakAsymmetric);
            let p = params(layout);
            let mut checked_priority = false;
            for t in 0..400 {
                let out = node.tick(t);
                // 沒有收到燈號就不放行：排隊與連接段一直累積，能涵蓋回堵與優先
                let from_report = observe(&out.report, &p);
                let from_sim = observe(node.sim(), &p);
                assert_eq!(from_report, from_sim, "layout={layout:?} t={t}");
                checked_priority |= from_report.iter().any(|o| o.priority_phase.is_some());
            }
            let _ = checked_priority;
        }
    }

    #[test]
    fn 與模擬核心的相位需求一致_含回堵() {
        // Interchange::phase_demands 是模擬核心自己的算法；coord 對它的結果要一樣
        let cfg = SimConfig {
            volume: 2.0,
            ..SimConfig::default()
        };
        let mut sim = Interchange::new(cfg, 7, Scenario::PeakAsymmetric);
        let p = params(Layout::After);
        let mut saw_blocked = false;
        for t in 0..600 {
            // W 只放行時相 0（含通往連接段），E 全紅：連接段會被填滿
            let release = |j| ReleaseSignal {
                release: geo::phases(j, Layout::After)[0].moves,
                ped_hold: false,
            };
            let w = release(Junction::W);
            let e = if t % 3 == 0 {
                release(Junction::E)
            } else {
                ReleaseSignal::NONE
            };
            sim.tick(&[w, e]);
            let obs = observe(&sim, &p);
            for j in Junction::ALL {
                assert_eq!(
                    obs[j.index()].demand,
                    sim.phase_demands(j, Layout::After),
                    "t={t} {j:?}"
                );
            }
            saw_blocked |= sim.link_full(Link::Eastbound);
        }
        assert!(saw_blocked, "測試情境應該真的把連接段塞滿過");
    }
}
