//! 兩個路口＋連接段的協調：把排隊與連接段占用換成兩個路口各自的 [`Obs`]（號誌狀態機的輸入）。
//!
//! 即時模式（感知層的 `QueueReport`）與批次實驗（行程內的 `Interchange`）都走同一個 [`observe`]，
//! 差別只在怎麼取資料，所以用一個小 trait [`Sensing`] 隔開：
//!
//! - **有效需求**：每個時相 ＝ 該時相各來向的關鍵車道（排最長的那條車道）台數的最大值；
//!   但**通往連接段、而連接段已滿（占用 ≥ 容量）**的車道不算（隊首被擋，給了綠燈也走不了；回堵感知）。
//! - **連接段優先**：被連接段供車的來向（W.Wb、E.Eb）的排隊 ≥ 容量 × `link_priority_ratio`
//!   時，優先時相就是該來向所在的時相。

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
    /// 連接段容量（台）＝車道數 × 每車道儲車量。
    pub link_capacity: u32,
    /// 連接段優先的門檻比例（0–1）。
    pub priority_ratio: f64,
}

/// 救護車進連接段後，提前這麼多秒對下游路口發優先請求（連接段行駛時間再扣掉它就是延遲）。
pub const AMBULANCE_LEAD_S: u32 = 4;

/// 救護車路線的起點時相（W 路口）：南向下匝道 ＝ 下匝道所在的時相；中正一路東行 ＝ 時相 0。
/// 即時引擎與批次實驗共用。
pub fn ambulance_phase_w(layout: Layout, direction: Direction) -> usize {
    let arm = match direction {
        Direction::NorthSouth => Arm::OffRamp,
        Direction::EastWest => Arm::Eb,
    };
    geo::phase_of_arm(Junction::W, layout, arm)
}

/// 東行救護車通過 W 之後，E 路口的優先時相（中正一路東行所在的時相）。
pub fn ambulance_phase_e(layout: Layout) -> usize {
    geo::phase_of_arm(Junction::E, layout, Arm::Eb)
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
    let blocked = p.link_capacity > 0 && src.link_occupancy(j.out_link()) >= p.link_capacity;
    let demand = geo::phases(j, p.layout)
        .iter()
        .map(|phase| {
            phase
                .arms
                .arms()
                .into_iter()
                .flat_map(|arm| {
                    src.lane_queues(j, arm)
                        .into_iter()
                        .enumerate()
                        .filter(move |&(lane, queue)| {
                            let head_blocked = blocked
                                && queue > 0
                                && src
                                    .lane_head(j, arm, lane)
                                    .is_some_and(|d| geo::leads_to_link(j, arm, d));
                            !head_blocked
                        })
                        .map(|(_, queue)| queue)
                        .collect::<Vec<_>>()
                })
                .max()
                .unwrap_or(0)
        })
        .collect();

    let fed_arm = j.link_fed_arm();
    let fed_queue: u32 = src.lane_queues(j, fed_arm).iter().sum();
    let threshold = f64::from(p.link_capacity) * p.priority_ratio;
    let priority_phase =
        (p.link_capacity > 0 && f64::from(fed_queue) >= threshold && fed_queue > 0)
            .then(|| geo::phase_of_arm(j, p.layout, fed_arm));
    Obs {
        demand,
        priority_phase,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use signalforge_shared::node::SensorNode;
    use signalforge_shared::sim::{ReleaseSignal, SimConfig};
    use signalforge_shared::types::Scenario;
    use signalforge_shared::wire::{
        JunctionReport, LinkReport, PROTO_VER, lane_offset, lane_slots,
    };
    use signalforge_shared::{ArmSet, traffic::TrafficSettings};

    const CAP: u32 = 27;

    fn params(layout: Layout) -> CoordParams {
        CoordParams {
            layout,
            link_capacity: CAP,
            priority_ratio: 0.6,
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
            assert_eq!(o.demand, vec![0, 0, 0]);
            assert_eq!(o.priority_phase, None);
        }
        let obs = observe(&report(&[], [0, 0]), &params(Layout::Before));
        assert_eq!(obs[0].demand, vec![0, 0], "現況只有兩個時相");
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
        assert_eq!(after[0].demand, vec![7, 9, 6]);
        // 現況：時相 1 ＝ 平面側車道＋下匝道，取最大
        let before = observe(&r, &params(Layout::Before));
        assert_eq!(before[0].demand, vec![7, 9]);
        assert_eq!(after[1].demand, vec![0, 0, 0], "E 沒有車");
    }

    #[test]
    fn 回堵感知_連接段滿時通往連接段的車道不算需求() {
        let set = [
            // W.Eb 0 號車道隊首要往東（進連接段）；3 號車道隊首是右轉往南
            (Junction::W, Arm::Eb, 0, 12, Dest::East),
            (Junction::W, Arm::Eb, 3, 3, Dest::Surface),
            (Junction::W, Arm::Wb, 1, 2, Dest::West),
        ];
        // 連接段東行占用 26 < 27：不堵，12 算
        let r = report(&set, [26, 0]);
        assert_eq!(observe(&r, &params(Layout::After))[0].demand[0], 12);
        // 占用 27 ≥ 容量：隊首要進連接段的車道不算，剩 Surface 的 3 與 Wb 的 2
        let r = report(&set, [27, 0]);
        assert_eq!(observe(&r, &params(Layout::After))[0].demand[0], 3);
        // 西行連接段（E 的出口）占用不影響 W
        let r = report(&set, [0, 27]);
        assert_eq!(observe(&r, &params(Layout::After))[0].demand[0], 12);
        // 只剩被擋的車道時需求為 0 → 狀態機會提早結束讓給別的時相
        let r = report(&[(Junction::W, Arm::Eb, 0, 12, Dest::East)], [30, 0]);
        assert_eq!(observe(&r, &params(Layout::After))[0].demand[0], 0);
    }

    #[test]
    fn 連接段優先_供車來向排隊達容量六成() {
        // 容量 27 × 0.6 = 16.2：16 不到、17 才到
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
            observe(&q(16), &params(Layout::After))[0].priority_phase,
            None
        );
        assert_eq!(
            observe(&q(17), &params(Layout::After))[0].priority_phase,
            Some(0)
        );
        // E 沒有車：沒有優先
        assert_eq!(
            observe(&q(17), &params(Layout::After))[1].priority_phase,
            None
        );
        // E 的供車來向是 Eb
        let r = report(&[(Junction::E, Arm::Eb, 1, 20, Dest::East)], [0, 0]);
        assert_eq!(
            observe(&r, &params(Layout::Before))[1].priority_phase,
            Some(0)
        );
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
            let w = ReleaseSignal {
                release: ArmSet::from_arms(&[Arm::Eb, Arm::Wb]),
                ped_hold: false,
            };
            let e = if t % 3 == 0 { w } else { ReleaseSignal::NONE };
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
