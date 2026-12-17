//! 感知節點：把交流道模擬核心包成「每秒上報一次、套用回應」的邏輯，不含任何網路程式碼。
//!
//! 一個節點（Pi）模擬整座交流道（兩個路口＋連接段）。Pi 模擬器把它接在 CoAP 上；傳輸怎麼做與這裡無關。

use crate::geo::{Junction, Link};
use crate::sim::{Interchange, ReleaseSignal, SimConfig, SimEvent};
use crate::types::{JunctionSignal, Scenario};
use crate::wire::{
    AmbulanceWaiting, CommandKind, DepartedVehicle, HealthReport, JunctionReport, LinkReport,
    PROTO_VER, QueueReport, ReportAck, SensorEvent,
};

/// 超過這麼多秒沒收到 controller 回應就視為失聯，停止放行（規格第 5 節）。
pub const OFFLINE_AFTER_S: u32 = 5;

/// 一個 tick 的產出：一筆排隊上報，以及要即時送出的事件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeTick {
    pub report: QueueReport,
    pub events: Vec<SensorEvent>,
}

#[derive(Debug, Clone)]
pub struct SensorNode {
    cfg: SimConfig,
    seed: u64,
    boot_id: u32,
    sim: Interchange,
    seq: u32,
    signals: Option<[JunctionSignal; 2]>,
    last_ack_seq: u32,
    ticks_since_ack: u32,
    applied_command_id: u32,
    controller_boot_id: u32,
    reports_sent: u64,
    acks_received: u64,
}

fn clamp_u16(n: u32) -> u16 {
    u16::try_from(n).unwrap_or(u16::MAX)
}

impl SensorNode {
    pub fn new(cfg: SimConfig, seed: u64, boot_id: u32, scenario: Scenario) -> Self {
        Self {
            sim: Interchange::new(cfg.clone(), seed, scenario),
            cfg,
            seed,
            boot_id,
            seq: 0,
            signals: None,
            last_ack_seq: 0,
            ticks_since_ack: 0,
            applied_command_id: 0,
            controller_boot_id: 0,
            reports_sent: 0,
            acks_received: 0,
        }
    }

    /// 是否仍與 controller 保持聯繫（知道目前燈號）。
    pub fn controller_online(&self) -> bool {
        // ticks_since_ack 是「上次回應之後已經跑過幾個 tick」；
        // 下一個 tick 距離上次回應就是 ticks_since_ack + 1 秒
        self.signals.is_some() && self.ticks_since_ack < OFFLINE_AFTER_S
    }

    pub const fn sim(&self) -> &Interchange {
        &self.sim
    }

    /// 最近一次收到的兩個路口燈號；還沒收過為 `None`。
    pub const fn signals(&self) -> Option<&[JunctionSignal; 2]> {
        self.signals.as_ref()
    }

    /// 每秒呼叫一次：推進模擬並產生上報。
    pub fn tick(&mut self, now_ms: u64) -> NodeTick {
        // 不知道燈號就不能假設綠燈：失聯時全部不放行，車照樣到達
        let discharging = self.controller_online();
        let release = match (discharging, &self.signals) {
            (true, Some(sigs)) => sigs.map(|s| ReleaseSignal {
                release: s.release,
                ped_hold: s.ped_hold_s > 0,
            }),
            _ => [ReleaseSignal::NONE; 2],
        };
        let out = self.sim.tick(&release);
        self.ticks_since_ack = self.ticks_since_ack.saturating_add(1);
        self.seq = self.seq.wrapping_add(1);
        self.reports_sent += 1;

        let events = out
            .events
            .iter()
            .filter_map(|e| match *e {
                SimEvent::PedestrianButton => Some(SensorEvent::PedestrianButton),
                SimEvent::AmbulanceApproaching { direction, .. } => {
                    Some(SensorEvent::AmbulanceApproaching { direction })
                }
                SimEvent::AmbulancePassed {
                    direction,
                    junction,
                    waited_s,
                    is_final,
                    ..
                } => Some(SensorEvent::AmbulancePassed {
                    direction,
                    junction,
                    waited_s,
                    is_final,
                }),
                SimEvent::SurgeEnded => None,
            })
            .collect::<Vec<_>>();

        let junctions = Junction::ALL.map(|j| {
            let stats = self.sim.stats(j);
            JunctionReport {
                lane_queues: self
                    .sim
                    .lane_queues(j)
                    .into_iter()
                    .flatten()
                    .map(clamp_u16)
                    .collect(),
                lane_heads: self.sim.lane_heads(j).into_iter().flatten().collect(),
                departed: out
                    .departures
                    .iter()
                    .filter(|d| d.junction == j)
                    .map(|d| DepartedVehicle {
                        arm: d.arm,
                        lane: d.lane,
                        dest: d.dest,
                    })
                    .collect(),
                arrived: stats.arrived,
                passed: stats.passed,
                total_wait_s: stats.total_wait_s,
                max_queue: stats.max_queue,
            }
        });
        let links = Link::ALL.map(|l| LinkReport {
            in_transit: clamp_u16(self.sim.link_in_transit(l)),
            occupancy: clamp_u16(self.sim.link_occupancy(l)),
            full_s: self.sim.link_full_seconds(l),
        });
        let report = QueueReport {
            boot_id: self.boot_id,
            seq: self.seq,
            sent_ms: now_ms,
            sim_time_s: out.time_s,
            junctions,
            links,
            weaving_conflicts: self.sim.weaving_conflicts(),
            scenario_applied: self.sim.scenario(),
            surge_left_s: self.sim.surge_left_s(),
            applied_command_id: self.applied_command_id,
            controller_boot_id: self.controller_boot_id,
            ambulance: self.sim.ambulance().map(|a| AmbulanceWaiting {
                direction: a.direction,
                waited_s: a.elapsed_s,
                junction: a.junction,
                approach_s: a.approach_s,
            }),
            discharging,
            last_rtt_us: None,
            traffic_applied: self.sim.traffic_settings(),
            traceparent: None,
            proto_ver: PROTO_VER,
        };
        NodeTick { report, events }
    }

    /// 套用 controller 的回應：更新燈號，依序執行還沒套用過的指令。
    pub fn apply_ack(&mut self, ack: &ReportAck) {
        if ack.controller_boot_id != self.controller_boot_id {
            // controller 重啟過，指令編號重新算
            self.controller_boot_id = ack.controller_boot_id;
            self.applied_command_id = 0;
            self.last_ack_seq = 0;
        }
        self.acks_received += 1;
        // 遲到的舊回應不能蓋掉較新的燈號
        if ack.ack_seq >= self.last_ack_seq {
            self.last_ack_seq = ack.ack_seq;
            self.signals = Some(ack.signals);
            self.ticks_since_ack = 0;
        }
        for cmd in &ack.commands {
            if cmd.id <= self.applied_command_id {
                continue;
            }
            match cmd.kind {
                CommandKind::Reset => {
                    let scenario = self.sim.scenario();
                    self.sim = Interchange::new(self.cfg.clone(), self.seed, scenario);
                }
                CommandKind::SetScenario(s) => self.sim.set_scenario(s),
                CommandKind::SpawnAmbulance(dir) => {
                    self.sim.spawn_ambulance(dir);
                }
                CommandKind::SetTraffic(t) => {
                    // 同步更新基準設定：之後 Reset 重建模擬時沿用目前的車流設定
                    self.cfg.apply_traffic(&t);
                    self.sim.set_traffic(&t);
                }
            }
            self.applied_command_id = cmd.id;
        }
    }

    pub fn health(&self, now_ms: u64, uptime_s: u64, version: &str) -> HealthReport {
        let c = self.sim.config();
        let small = |n: u32| u8::try_from(n).unwrap_or(u8::MAX);
        HealthReport {
            boot_id: self.boot_id,
            sent_ms: now_ms,
            uptime_s,
            version: version.to_owned(),
            reports_sent: self.reports_sent,
            reports_unanswered: self.reports_sent.saturating_sub(self.acks_received),
            layout: c.layout,
            link_travel_s: clamp_u16(c.link_travel_s),
            link_storage_per_lane: clamp_u16(c.link_storage_per_lane),
            discharge_headway_s: small(c.discharge_headway_s),
            right_merge_headway_before_s: small(c.right_merge_headway_before_s),
            right_merge_headway_after_s: small(c.right_merge_headway_after_s),
            weave_headway_s: small(c.weave_headway_s),
            ped_hold_s: c.ped_hold_s,
            ramp_storage_per_lane_before: clamp_u16(c.ramp_storage_per_lane_before),
            ramp_storage_per_lane_after: clamp_u16(c.ramp_storage_per_lane_after),
            ambulance_approach_s: small(c.ambulance_approach_s),
            pi: None,
            max_speed: Some(crate::types::MAX_SPEED),
            proto_ver: PROTO_VER,
        }
    }
}

/// 兩個路口都不放行、行人不觸動的燈號（全紅）。
pub fn all_red_signals(layout: crate::geo::Layout) -> [JunctionSignal; 2] {
    Junction::ALL.map(|j| {
        JunctionSignal::new(
            j,
            layout,
            crate::types::SignalState::AllRed { remaining: 1 },
            0,
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geo::{Arm, Layout, MoveSet};
    use crate::traffic::TrafficSettings;
    use crate::types::{Direction, SignalState};
    use crate::wire::DownCommand;

    fn node() -> SensorNode {
        SensorNode::new(SimConfig::default(), 2026, 1, Scenario::PeakAsymmetric)
    }

    fn ack(seq: u32, signals: [JunctionSignal; 2], commands: Vec<DownCommand>) -> ReportAck {
        ReportAck {
            controller_boot_id: 77,
            ack_seq: seq,
            server_ms: 0,
            signals,
            commands,
            speed: 1,
            proto_ver: PROTO_VER,
        }
    }

    fn red() -> [JunctionSignal; 2] {
        all_red_signals(Layout::After)
    }

    /// 兩個路口都給時相 0（中正一路東西向）綠燈。
    fn main_green() -> [JunctionSignal; 2] {
        Junction::ALL.map(|j| JunctionSignal::new(j, Layout::After, SignalState::green(0, 30), 0))
    }

    fn total_passed(n: &SensorNode) -> u64 {
        Junction::ALL.iter().map(|&j| n.sim().stats(j).passed).sum()
    }

    fn queues(t: &NodeTick) -> Vec<Vec<u16>> {
        t.report
            .junctions
            .iter()
            .map(|j| j.lane_queues.clone())
            .collect()
    }

    #[test]
    fn 沒收過燈號之前不放行() {
        let mut n = node();
        for _ in 0..30 {
            let t = n.tick(0);
            assert!(!t.report.discharging);
            assert!(t.report.junctions.iter().all(|j| j.passed == 0));
        }
        assert!(n.sim().queue_len(Junction::W) > 0);
    }

    #[test]
    fn 失聯超過五秒停止放行_恢復後繼續() {
        let mut n = node();
        for i in 1..=10 {
            n.tick(0);
            n.apply_ack(&ack(i, red(), vec![]));
        }
        let mut seq = 10;
        for _ in 0..8 {
            seq += 1;
            let t = n.tick(0);
            assert!(t.report.discharging);
            n.apply_ack(&ack(seq, main_green(), vec![]));
        }
        let passed_online = total_passed(&n);
        assert!(passed_online > 0);

        // 斷線：前 5 秒還照最後的燈號放行，之後停止
        let mut flags = Vec::new();
        for _ in 0..10 {
            flags.push(n.tick(0).report.discharging);
        }
        assert_eq!(
            flags,
            [
                true, true, true, true, true, false, false, false, false, false
            ]
        );
        let passed_frozen = total_passed(&n);
        n.tick(0);
        assert_eq!(total_passed(&n), passed_frozen);

        // 恢復：以 controller 回應的燈號為準繼續
        n.apply_ack(&ack(seq + 20, main_green(), vec![]));
        assert!(n.controller_online());
        for _ in 0..5 {
            n.tick(0);
            n.apply_ack(&ack(seq + 30, main_green(), vec![]));
        }
        assert!(total_passed(&n) > passed_frozen);
    }

    #[test]
    fn 兩個路口各自吃到自己的號誌() {
        // W 放行主線、E 全紅：只有 W 有車駛離
        let signals = [
            JunctionSignal::new(Junction::W, Layout::After, SignalState::green(0, 30), 0),
            JunctionSignal::new(
                Junction::E,
                Layout::After,
                SignalState::AllRed { remaining: 1 },
                0,
            ),
        ];
        let mut n = node();
        for _ in 0..20 {
            n.tick(0);
        }
        let mut departed = [0usize; 2];
        for i in 1..=40 {
            n.apply_ack(&ack(i, signals, vec![]));
            let t = n.tick(0);
            for j in Junction::ALL {
                departed[j.index()] += t.report.junctions[j.index()].departed.len();
            }
        }
        assert!(departed[0] > 0, "W 綠燈應有車駛離");
        assert_eq!(departed[1], 0, "E 全紅不應有車駛離");
        assert_eq!(n.sim().stats(Junction::E).passed, 0);
        // W 駛離的車都來自被放行的來向（時相 0＝東西向主線）
        let mut n2 = node();
        for _ in 0..20 {
            n2.tick(0);
        }
        for i in 1..=40 {
            n2.apply_ack(&ack(i, signals, vec![]));
            let t = n2.tick(0);
            assert!(
                t.report.junctions[0]
                    .departed
                    .iter()
                    .all(|d| matches!(d.arm, Arm::Eb | Arm::Wb))
            );
        }
        // 反過來：E 放行側向、W 全紅
        let rev = [
            JunctionSignal::new(
                Junction::W,
                Layout::After,
                SignalState::AllRed { remaining: 1 },
                0,
            ),
            JunctionSignal::new(Junction::E, Layout::After, SignalState::green(3, 30), 0),
        ];
        assert_eq!(rev[1].release, MoveSet::from_arm(Junction::E, Arm::OffRamp));
        let mut n3 = node();
        for _ in 0..20 {
            n3.tick(0);
        }
        let mut e_off = 0;
        for i in 1..=40 {
            n3.apply_ack(&ack(i, rev, vec![]));
            let t = n3.tick(0);
            assert!(t.report.junctions[0].departed.is_empty());
            e_off += t.report.junctions[1].departed.len();
            assert!(
                t.report.junctions[1]
                    .departed
                    .iter()
                    .all(|d| d.arm == Arm::OffRamp)
            );
        }
        assert!(e_off > 0);
    }

    #[test]
    fn 行人觸動停止右轉動線() {
        // After：W 時相 2＝平面側車道、時相 3＝下匝道。ped_hold 時 (Frontage/OffRamp, West) 不放行。
        let run = |ped: u8| {
            let mut n = node();
            for _ in 0..30 {
                n.tick(0);
            }
            let mut right_turns = 0;
            let mut others = 0;
            for i in 1..=60 {
                let sigs = [
                    JunctionSignal::new(
                        Junction::W,
                        Layout::After,
                        SignalState::green(if (i / 10) % 2 == 0 { 2 } else { 3 }, 30),
                        ped,
                    ),
                    red()[1],
                ];
                // 兩個側向時相每 10 秒輪流放行，確保兩條右轉動線都有機會
                n.apply_ack(&ack(i, sigs, vec![]));
                let t = n.tick(0);
                for d in &t.report.junctions[0].departed {
                    if d.dest == crate::geo::Dest::West {
                        right_turns += 1;
                    } else {
                        others += 1;
                    }
                }
            }
            (right_turns, others)
        };
        let (free_right, free_other) = run(0);
        let (held_right, held_other) = run(12);
        assert!(free_right > 0, "沒有行人觸動時右轉車會放行");
        assert_eq!(held_right, 0, "行人觸動期間右轉動線不放行");
        assert!(held_other > 0 && free_other > 0, "其他動線照常");
    }

    #[test]
    fn 上報與模擬核心一致() {
        let mut n = node();
        let mut departed = 0;
        for i in 1..=40 {
            let t = n.tick(0);
            let r = &t.report;
            assert!(r.shape_ok());
            assert_eq!(r.proto_ver, PROTO_VER);
            for j in Junction::ALL {
                assert_eq!(r.queue_len(j), n.sim().queue_len(j));
                for arm in Arm::ALL {
                    assert_eq!(
                        r.critical_queue(j, arm),
                        n.sim().critical_queue(j, arm),
                        "{j:?} {arm:?}"
                    );
                }
                departed += r.junctions[j.index()].departed.len();
            }
            for l in Link::ALL {
                assert_eq!(u32::from(r.link(l).occupancy), n.sim().link_occupancy(l));
            }
            assert_eq!(r.weaving_conflicts, n.sim().weaving_conflicts());
            n.apply_ack(&ack(i, main_green(), vec![]));
        }
        assert!(departed > 0, "40 秒的綠燈應該有車駛離");
        let h = n.health(1, 2, "x");
        assert_eq!(h.layout, Layout::After);
        assert_eq!((h.link_travel_s, h.link_storage_per_lane), (8, 18));
        assert_eq!(h.weave_headway_s, 4);
        assert_eq!(
            (
                h.right_merge_headway_before_s,
                h.right_merge_headway_after_s
            ),
            (3, 2)
        );
        assert_eq!(h.ped_hold_s, 12);
    }

    #[test]
    fn 同種子同號誌_上報完全相同() {
        let run = || {
            let mut n = node();
            (1..=120)
                .map(|i| {
                    let t = n.tick(0);
                    n.apply_ack(&ack(
                        i,
                        if i % 60 < 30 { main_green() } else { red() },
                        vec![],
                    ));
                    t.report
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(run(), run());
    }

    #[test]
    fn 遲到的舊回應不蓋掉新燈號() {
        let mut n = node();
        n.tick(0);
        n.apply_ack(&ack(5, main_green(), vec![]));
        n.apply_ack(&ack(3, red(), vec![]));
        assert_eq!(n.signals(), Some(&main_green()));
    }

    #[test]
    fn 指令只套用一次_並回報已套用編號() {
        let mut n = node();
        n.tick(0);
        let cmds = vec![
            DownCommand {
                id: 1,
                kind: CommandKind::SetScenario(Scenario::OffPeakBalanced),
            },
            DownCommand {
                id: 2,
                kind: CommandKind::SpawnAmbulance(Direction::NorthSouth),
            },
        ];
        n.apply_ack(&ack(1, red(), cmds.clone()));
        let t = n.tick(0);
        assert_eq!(t.report.applied_command_id, 2);
        assert_eq!(t.report.controller_boot_id, 77);
        assert_eq!(t.report.scenario_applied, Scenario::OffPeakBalanced);
        let amb = t.report.ambulance.expect("救護車在場");
        assert_eq!(amb.direction, Direction::NorthSouth);
        assert_eq!(amb.junction, Some(Junction::W));
        // 剛出現：還在路線起點接近停止線（預設 8 秒），過了接近時間才排進停止線
        assert!(amb.approach_s > 0 && amb.approach_s <= 8, "{amb:?}");
        for _ in 0..10 {
            n.tick(0);
        }
        let waiting = n.tick(0).report.ambulance.expect("救護車在停止線");
        assert_eq!(waiting.approach_s, 0);

        // controller 還沒看到確認前會重送同一批指令，不能重複套用
        let off_ramp_green =
            JunctionSignal::new(Junction::W, Layout::After, SignalState::green(3, 10), 0);
        n.apply_ack(&ack(2, [off_ramp_green, red()[1]], cmds));
        let t = n.tick(0);
        assert!(
            t.events.iter().any(|e| matches!(
                e,
                SensorEvent::AmbulancePassed {
                    direction: Direction::NorthSouth,
                    junction: Junction::W,
                    is_final: true,
                    ..
                }
            )),
            "{:?}",
            t.events
        );
        assert_eq!(n.tick(0).report.ambulance, None);
    }

    #[test]
    fn 東行救護車通過兩個路口_最後一個才算完成() {
        let mut n = node();
        n.tick(0);
        n.apply_ack(&ack(
            1,
            main_green(),
            vec![DownCommand {
                id: 1,
                kind: CommandKind::SpawnAmbulance(Direction::EastWest),
            }],
        ));
        let mut passed = Vec::new();
        for i in 2..=40 {
            let t = n.tick(0);
            for e in t.events {
                if let SensorEvent::AmbulancePassed {
                    junction, is_final, ..
                } = e
                {
                    passed.push((junction, is_final));
                }
            }
            n.apply_ack(&ack(i, main_green(), vec![]));
        }
        assert_eq!(passed, vec![(Junction::W, false), (Junction::E, true)]);
    }

    #[test]
    fn reset_後亂數從種子重新開始() {
        let mut a = node();
        let first: Vec<_> = (0..20).map(|_| queues(&a.tick(0))).collect();
        a.apply_ack(&ack(
            20,
            red(),
            vec![DownCommand {
                id: 1,
                kind: CommandKind::Reset,
            }],
        ));
        // reset 後是全紅，與一開始「不知道燈號」一樣都不放行
        let again: Vec<_> = (0..20).map(|_| queues(&a.tick(0))).collect();
        assert_eq!(first, again);
    }

    #[test]
    fn controller_重啟後指令編號重新算() {
        let mut n = node();
        n.tick(0);
        n.apply_ack(&ack(
            1,
            main_green(),
            vec![DownCommand {
                id: 9,
                kind: CommandKind::SetScenario(Scenario::OffPeakBalanced),
            }],
        ));
        assert_eq!(n.applied_command_id, 9);
        let mut restarted = ack(
            1,
            main_green(),
            vec![DownCommand {
                id: 1,
                kind: CommandKind::SetScenario(Scenario::Surge),
            }],
        );
        restarted.controller_boot_id = 78;
        n.apply_ack(&restarted);
        assert_eq!(n.applied_command_id, 1);
        assert_eq!(n.sim().scenario(), Scenario::Surge);
    }

    #[test]
    fn 車流設定經下行指令套用_含配置_reset_後仍沿用() {
        let mut n = node();
        let first = n.tick(0).report;
        assert_eq!(first.traffic_applied, TrafficSettings::default());

        let want = TrafficSettings {
            volume_pct: 150,
            offramp_right_pct: 40,
            frontage_onramp_pct: 90,
            layout: Layout::Before,
            random_pedestrians: true,
            random_ambulances: true,
        };
        n.apply_ack(&ack(
            1,
            main_green(),
            vec![DownCommand {
                id: 1,
                kind: CommandKind::SetTraffic(want),
            }],
        ));
        let t = n.tick(0);
        assert_eq!(t.report.traffic_applied, want);
        assert_eq!(n.health(0, 0, "x").layout, Layout::Before);

        // 同一批指令重送不會再套一次；reset 重建模擬後仍是剛套用的設定
        n.apply_ack(&ack(
            2,
            main_green(),
            vec![DownCommand {
                id: 2,
                kind: CommandKind::Reset,
            }],
        ));
        assert_eq!(n.tick(0).report.traffic_applied, want);
    }
}
