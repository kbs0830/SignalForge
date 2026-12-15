//! 感知節點：把模擬核心包成「每秒上報一次、套用回應」的邏輯，不含任何網路程式碼。
//!
//! Pi 模擬器把它接在 CoAP 上；傳輸怎麼做與這裡無關。

use crate::sim::{Intersection, SimConfig, SimEvent};
use crate::types::{Direction, PerDir, Scenario, SignalState};
use crate::wire::{
    AmbulanceWaiting, CommandKind, DepartedVehicle, HealthReport, QueueReport, ReportAck,
    SensorEvent,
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
    sim: Intersection,
    seq: u32,
    signal: Option<SignalState>,
    last_ack_seq: u32,
    ticks_since_ack: u32,
    applied_command_id: u32,
    controller_boot_id: u32,
    reports_sent: u64,
    acks_received: u64,
}

impl SensorNode {
    pub fn new(cfg: SimConfig, seed: u64, boot_id: u32, scenario: Scenario) -> Self {
        Self {
            sim: Intersection::new(cfg.clone(), seed, scenario),
            cfg,
            seed,
            boot_id,
            seq: 0,
            signal: None,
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
        self.signal.is_some() && self.ticks_since_ack < OFFLINE_AFTER_S
    }

    pub const fn sim(&self) -> &Intersection {
        &self.sim
    }

    /// 每秒呼叫一次：推進模擬並產生上報。
    pub fn tick(&mut self, now_ms: u64) -> NodeTick {
        // 不知道燈號就不能假設綠燈：失聯時兩向都不放行，車照樣到達
        let discharging = self.controller_online();
        let green = if discharging {
            self.signal.and_then(|s| s.green_direction())
        } else {
            None
        };
        let out = self.sim.tick(green);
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
                    waited_s,
                    ..
                } => Some(SensorEvent::AmbulancePassed {
                    direction,
                    waited_s,
                }),
                SimEvent::SurgeEnded => None,
            })
            .collect();

        let stat = |f: fn(&crate::sim::LaneStats) -> u64| {
            PerDir::new(
                f(&self.sim.stats(Direction::NorthSouth)),
                f(&self.sim.stats(Direction::EastWest)),
            )
        };
        let report = QueueReport {
            boot_id: self.boot_id,
            seq: self.seq,
            sent_ms: now_ms,
            sim_time_s: out.time_s,
            queues: self.sim.queues(),
            arrived: stat(|s| s.arrived),
            passed: stat(|s| s.passed),
            total_wait_s: stat(|s| s.total_wait_s),
            max_queue: PerDir::new(
                self.sim.stats(Direction::NorthSouth).max_queue,
                self.sim.stats(Direction::EastWest).max_queue,
            ),
            scenario_applied: self.sim.scenario(),
            surge_left_s: self.sim.surge_left_s(),
            applied_command_id: self.applied_command_id,
            controller_boot_id: self.controller_boot_id,
            ambulance: self
                .sim
                .ambulance()
                .map(|(_, direction, waited_s)| AmbulanceWaiting {
                    direction,
                    waited_s,
                }),
            discharging,
            last_rtt_us: None,
            lanes_per_approach: self.sim.lanes_per_approach(),
            lane_queues: self
                .sim
                .lane_queues()
                .into_iter()
                .map(|n| u16::try_from(n).unwrap_or(u16::MAX))
                .collect(),
            lane_heads: self.sim.lane_heads(),
            traffic_applied: Some(self.sim.traffic_settings()),
            departed: out
                .departures
                .iter()
                .map(|d| DepartedVehicle {
                    approach: d.approach,
                    lane: d.lane,
                    turn: d.turn,
                })
                .collect(),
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
            self.signal = Some(ack.signal);
            self.ticks_since_ack = 0;
        }
        for cmd in &ack.commands {
            if cmd.id <= self.applied_command_id {
                continue;
            }
            match cmd.kind {
                CommandKind::Reset => {
                    let scenario = self.sim.scenario();
                    self.sim = Intersection::new(self.cfg.clone(), self.seed, scenario);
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
        HealthReport {
            boot_id: self.boot_id,
            sent_ms: now_ms,
            uptime_s,
            version: version.to_owned(),
            reports_sent: self.reports_sent,
            reports_unanswered: self.reports_sent.saturating_sub(self.acks_received),
            lanes_per_approach: Some(self.sim.lanes_per_approach()),
            turn_left_pm: Some(per_mille(self.cfg.turn_left)),
            turn_right_pm: Some(per_mille(self.cfg.turn_right)),
            left_turn_headway_s: Some(
                u8::try_from(self.cfg.left_turn_headway_s).unwrap_or(u8::MAX),
            ),
        }
    }
}

/// 比例（0–1）轉千分比整數。
pub fn per_mille(ratio: f64) -> u16 {
    (ratio.clamp(0.0, 1.0) * 1000.0).round() as u16
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::DownCommand;

    fn node() -> SensorNode {
        SensorNode::new(SimConfig::default(), 2026, 1, Scenario::PeakAsymmetric)
    }

    fn ack(seq: u32, signal: SignalState, commands: Vec<DownCommand>) -> ReportAck {
        ReportAck {
            controller_boot_id: 77,
            ack_seq: seq,
            server_ms: 0,
            signal,
            commands,
        }
    }

    const NS_GREEN: SignalState = SignalState::NorthSouthGreen { remaining: 30 };

    #[test]
    fn 沒收過燈號之前不放行() {
        let mut n = node();
        for _ in 0..30 {
            let t = n.tick(0);
            assert!(!t.report.discharging);
            assert_eq!(t.report.passed, PerDir::new(0, 0));
        }
        assert!(n.sim().queue_len(Direction::NorthSouth) > 0);
    }

    #[test]
    fn 失聯超過五秒停止放行_恢復後繼續() {
        let mut n = node();
        // 先累積一些車
        for i in 1..=10 {
            n.tick(0);
            n.apply_ack(&ack(i, SignalState::AllRed { remaining: 1 }, vec![]));
        }
        // 綠燈，正常放行
        let mut seq = 10;
        for _ in 0..6 {
            seq += 1;
            let t = n.tick(0);
            assert!(t.report.discharging);
            n.apply_ack(&ack(seq, NS_GREEN, vec![]));
        }
        let passed_online = n.sim().stats(Direction::NorthSouth).passed;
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
        let passed_frozen = n.sim().stats(Direction::NorthSouth).passed;
        n.tick(0);
        assert_eq!(n.sim().stats(Direction::NorthSouth).passed, passed_frozen);

        // 恢復：以 controller 回應的燈號為準繼續
        n.apply_ack(&ack(seq + 20, NS_GREEN, vec![]));
        assert!(n.controller_online());
        for _ in 0..4 {
            n.tick(0);
            n.apply_ack(&ack(seq + 30, NS_GREEN, vec![]));
        }
        assert!(n.sim().stats(Direction::NorthSouth).passed > passed_frozen);
    }

    #[test]
    fn 上報帶車道資訊_與模擬核心一致() {
        let mut n = node();
        let mut departed = 0;
        let mut last = None;
        for i in 1..=40 {
            let t = n.tick(0);
            let r = &t.report;
            assert!(r.has_lane_detail());
            assert_eq!(r.lanes_per_approach, 2);
            assert_eq!(r.lane_queues.len(), 8);
            assert_eq!(
                r.lane_queues.iter().map(|&q| u32::from(q)).sum::<u32>(),
                r.queues.ns + r.queues.ew
            );
            assert_eq!(
                r.critical_lane_queues(),
                n.sim().critical_queues(),
                "上報的關鍵車道與模擬核心一致"
            );
            departed += r.departed.len();
            last = Some(r.clone());
            n.apply_ack(&ack(i, NS_GREEN, vec![]));
        }
        assert!(departed > 0, "40 秒的南北綠燈應該有車駛離");
        let r = last.unwrap();
        let h = n.health(1, 2, "x");
        assert_eq!(h.lanes_per_approach, Some(2));
        assert_eq!((h.turn_left_pm, h.turn_right_pm), (Some(200), Some(150)));
        assert_eq!(h.left_turn_headway_s, Some(4));
        assert!(r.lane_heads.len() == 8);
    }

    #[test]
    fn 遲到的舊回應不蓋掉新燈號() {
        let mut n = node();
        n.tick(0);
        n.apply_ack(&ack(5, NS_GREEN, vec![]));
        n.apply_ack(&ack(3, SignalState::AllRed { remaining: 1 }, vec![]));
        assert_eq!(n.signal, Some(NS_GREEN));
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
                kind: CommandKind::SpawnAmbulance(Direction::EastWest),
            },
        ];
        n.apply_ack(&ack(1, SignalState::AllRed { remaining: 1 }, cmds.clone()));
        let t = n.tick(0);
        assert_eq!(t.report.applied_command_id, 2);
        assert_eq!(t.report.controller_boot_id, 77);
        assert_eq!(t.report.scenario_applied, Scenario::OffPeakBalanced);
        assert_eq!(
            t.report.ambulance.map(|a| a.direction),
            Some(Direction::EastWest)
        );

        // controller 還沒看到確認前會重送同一批指令，不能重複套用
        n.apply_ack(&ack(2, SignalState::EastWestGreen { remaining: 10 }, cmds));
        let t = n.tick(0);
        assert!(
            t.events.contains(&SensorEvent::AmbulancePassed {
                direction: Direction::EastWest,
                waited_s: 1,
            }),
            "{:?}",
            t.events
        );
        assert_eq!(n.tick(0).report.ambulance, None);
    }

    #[test]
    fn reset_後亂數從種子重新開始() {
        let mut a = node();
        let first: Vec<_> = (0..20).map(|_| a.tick(0).report.queues).collect();
        a.apply_ack(&ack(
            20,
            SignalState::AllRed { remaining: 1 },
            vec![DownCommand {
                id: 1,
                kind: CommandKind::Reset,
            }],
        ));
        // reset 後沒有綠燈（AllRed），與一開始「不知道燈號」一樣都不放行
        let again: Vec<_> = (0..20).map(|_| a.tick(0).report.queues).collect();
        assert_eq!(first, again);
    }

    #[test]
    fn controller_重啟後指令編號重新算() {
        let mut n = node();
        n.tick(0);
        n.apply_ack(&ack(
            1,
            NS_GREEN,
            vec![DownCommand {
                id: 9,
                kind: CommandKind::SetScenario(Scenario::OffPeakBalanced),
            }],
        ));
        assert_eq!(n.applied_command_id, 9);
        let mut restarted = ack(
            1,
            NS_GREEN,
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
    fn 車流設定經下行指令套用_上報回報實際套用中的設定_reset_後仍沿用() {
        use crate::traffic::TrafficSettings;
        let mut n = node();
        let first = n.tick(0).report;
        assert_eq!(first.traffic_applied, Some(TrafficSettings::default()));

        let want = TrafficSettings {
            volume_pct: 150,
            turn_left_pct: 25,
            turn_right_pct: 15,
            lanes_per_approach: 3,
            random_pedestrians: true,
            random_ambulances: true,
        };
        n.apply_ack(&ack(
            1,
            NS_GREEN,
            vec![DownCommand {
                id: 1,
                kind: CommandKind::SetTraffic(want),
            }],
        ));
        let t = n.tick(0);
        assert_eq!(t.report.traffic_applied, Some(want));
        assert_eq!(t.report.lanes_per_approach, 3);
        assert_eq!(t.report.lane_queues.len(), 12);
        let h = n.health(0, 0, "x");
        assert_eq!(h.lanes_per_approach, Some(3));
        assert_eq!((h.turn_left_pm, h.turn_right_pm), (Some(250), Some(150)));

        // 同一批指令重送不會再套一次；reset 重建模擬後仍是剛套用的設定
        n.apply_ack(&ack(
            2,
            NS_GREEN,
            vec![DownCommand {
                id: 2,
                kind: CommandKind::Reset,
            }],
        ));
        assert_eq!(n.tick(0).report.traffic_applied, Some(want));
    }
}
