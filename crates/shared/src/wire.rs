//! 感知層（Pi）與運算層（controller）之間交換的訊息。
//!
//! 連線永遠由 Pi 發起：Pi 上報，controller 在同一筆回應裡帶回燈號與指令。
//! 這些型別以 CBOR（整數鍵的 map）編碼，經 CoAP over DTLS 1.3 傳送；HTTP API 仍用 serde JSON。
//!
//! 欄位與 variant 的 `#[n(..)]` 編號就是線上格式：新增欄位只能往後加編號，不可重用或改號。

use minicbor::{Decode, Encode};
use serde::{Deserialize, Serialize};

use crate::types::{Direction, PerDir, Scenario, SignalState};

/// 等待中的救護車。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Encode, Decode)]
#[cbor(map)]
pub struct AmbulanceWaiting {
    #[n(0)]
    pub direction: Direction,
    #[n(1)]
    pub waited_s: u32,
}

/// 每秒一筆的排隊上報（`/sensors/queue`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Encode, Decode)]
#[cbor(map)]
pub struct QueueReport {
    /// Pi 這次開機的識別碼；換了就代表模擬器重啟過，序號重新算。
    #[n(0)]
    pub boot_id: u32,
    /// 遞增序號。UDP 不保證順序，controller 丟棄序號較舊的遲到封包。
    #[n(1)]
    pub seq: u32,
    /// Pi 送出時的時間（Unix 毫秒）。
    #[n(2)]
    pub sent_ms: u64,
    #[n(3)]
    pub sim_time_s: u32,
    #[n(4)]
    pub queues: PerDir<u32>,
    #[n(5)]
    pub arrived: PerDir<u64>,
    #[n(6)]
    pub passed: PerDir<u64>,
    #[n(7)]
    pub total_wait_s: PerDir<u64>,
    #[n(8)]
    pub max_queue: PerDir<u32>,
    /// Pi 實際套用中的情境（儀表板顯示這個，不顯示按下去的）。
    #[n(9)]
    pub scenario_applied: Scenario,
    #[n(10)]
    pub surge_left_s: u32,
    /// 已套用到第幾號下行指令，以及這個編號屬於哪一次 controller 開機。
    #[n(11)]
    pub applied_command_id: u32,
    #[n(12)]
    pub controller_boot_id: u32,
    #[n(13)]
    pub ambulance: Option<AmbulanceWaiting>,
    /// Pi 是否還在依燈號放行；與 controller 失聯超過 5 秒會停止。
    #[n(14)]
    pub discharging: bool,
    /// 感知層量到的**上一筆**排隊上報的 CoAP 往返時間（微秒）。
    /// 還沒量到（第一筆、剛重連）或那次有重傳就是 `None`。
    /// [`crate::node::SensorNode`] 產生報告時填 `None`，由模擬器在送出前填入。
    #[n(15)]
    pub last_rtt_us: Option<u32>,
}

/// 下行指令的內容。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Encode, Decode)]
#[cbor(map)]
#[serde(rename_all = "snake_case")]
pub enum CommandKind {
    /// 重置模擬：清空排隊與統計，亂數從種子重新開始。
    #[n(0)]
    Reset,
    #[n(1)]
    SetScenario(#[n(0)] Scenario),
    /// 救護車到達指定方向。
    #[n(2)]
    SpawnAmbulance(#[n(0)] Direction),
}

/// 一筆下行指令。編號遞增，Pi 只套用比自己已套用編號更新的。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Encode, Decode)]
#[cbor(map)]
pub struct DownCommand {
    #[n(0)]
    pub id: u32,
    #[n(1)]
    pub kind: CommandKind,
}

/// controller 對排隊上報的回應：目前燈號＋尚未被確認的指令。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Encode, Decode)]
#[cbor(map)]
pub struct ReportAck {
    #[n(0)]
    pub controller_boot_id: u32,
    /// 這筆回應對應的上報序號。
    #[n(1)]
    pub ack_seq: u32,
    #[n(2)]
    pub server_ms: u64,
    #[n(3)]
    pub signal: SignalState,
    #[n(4)]
    pub commands: Vec<DownCommand>,
}

/// 即時事件（`/sensors/event`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Encode, Decode)]
#[cbor(map)]
#[serde(rename_all = "snake_case")]
pub enum SensorEvent {
    #[n(0)]
    PedestrianButton,
    #[n(1)]
    AmbulanceApproaching {
        #[n(0)]
        direction: Direction,
    },
    #[n(2)]
    AmbulancePassed {
        #[n(0)]
        direction: Direction,
        #[n(1)]
        waited_s: u32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Encode, Decode)]
#[cbor(map)]
pub struct EventReport {
    #[n(0)]
    pub boot_id: u32,
    #[n(1)]
    pub sent_ms: u64,
    #[n(2)]
    pub event: SensorEvent,
}

/// 每 10 秒一筆的健康回報（`/sensors/health`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Encode, Decode)]
#[cbor(map)]
pub struct HealthReport {
    #[n(0)]
    pub boot_id: u32,
    #[n(1)]
    pub sent_ms: u64,
    #[n(2)]
    pub uptime_s: u64,
    #[n(3)]
    pub version: String,
    /// 累計送出的上報數與沒收到回應的次數。
    #[n(4)]
    pub reports_sent: u64,
    #[n(5)]
    pub reports_unanswered: u64,
}

/// CBOR 編解碼的薄包裝，其他 crate 不必直接依賴 minicbor。
pub mod cbor {
    use std::fmt;

    use minicbor::{Decode, Encode};

    /// CBOR 編解碼失敗。解碼垃圾或截斷資料只會回這個錯誤，不會 panic。
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct CborError(String);

    impl fmt::Display for CborError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "CBOR 錯誤：{}", self.0)
        }
    }

    impl std::error::Error for CborError {}

    /// 編碼成 CBOR 位元組。寫入 `Vec` 不會失敗。
    pub fn to_vec<T: Encode<()>>(value: &T) -> Vec<u8> {
        minicbor::to_vec(value).expect("寫入 Vec 不會失敗")
    }

    /// 從 CBOR 位元組解碼。
    pub fn from_slice<T>(bytes: &[u8]) -> Result<T, CborError>
    where
        T: for<'b> Decode<'b, ()>,
    {
        minicbor::decode(bytes).map_err(|e| CborError(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::cbor::{from_slice, to_vec};
    use super::*;
    use crate::types::{Lamp, Mode};

    fn roundtrip<T>(value: &T)
    where
        T: Encode<()> + for<'b> Decode<'b, ()> + PartialEq + std::fmt::Debug,
    {
        let bytes = to_vec(value);
        let back: T = from_slice(&bytes).expect("應能解回來");
        assert_eq!(&back, value);
    }

    const DIRS: [Direction; 2] = [Direction::NorthSouth, Direction::EastWest];
    const SCENARIOS: [Scenario; 3] = [
        Scenario::PeakAsymmetric,
        Scenario::OffPeakBalanced,
        Scenario::Surge,
    ];

    fn all_signals() -> Vec<SignalState> {
        let mut v = vec![
            SignalState::NorthSouthGreen { remaining: 20 },
            SignalState::NorthSouthYellow { remaining: 3 },
            SignalState::EastWestGreen { remaining: 255 },
            SignalState::EastWestYellow { remaining: 0 },
            SignalState::PedestrianPhase { remaining: 15 },
            SignalState::AllRed { remaining: 1 },
        ];
        for d in DIRS {
            v.push(SignalState::AmbulancePriority {
                direction: d,
                remaining: 12,
            });
        }
        v
    }

    fn all_kinds() -> Vec<CommandKind> {
        let mut v = vec![CommandKind::Reset];
        v.extend(SCENARIOS.map(CommandKind::SetScenario));
        v.extend(DIRS.map(CommandKind::SpawnAmbulance));
        v
    }

    fn sample_report(ambulance: Option<AmbulanceWaiting>) -> QueueReport {
        QueueReport {
            boot_id: 0x5f3a_91c2,
            seq: 1234,
            sent_ms: 1_765_000_000_000,
            sim_time_s: 1234,
            queues: PerDir::new(7, 3),
            arrived: PerDir::new(370, 122),
            passed: PerDir::new(363, 119),
            total_wait_s: PerDir::new(4210, 1380),
            max_queue: PerDir::new(15, 9),
            scenario_applied: Scenario::PeakAsymmetric,
            surge_left_s: 0,
            applied_command_id: 4,
            controller_boot_id: 0x77aa_01bc,
            ambulance,
            discharging: true,
            last_rtt_us: Some(842),
        }
    }

    fn sample_ack() -> ReportAck {
        ReportAck {
            controller_boot_id: 0x77aa_01bc,
            ack_seq: 1234,
            server_ms: 1_765_000_000_020,
            signal: SignalState::NorthSouthGreen { remaining: 14 },
            commands: vec![DownCommand {
                id: 5,
                kind: CommandKind::SetScenario(Scenario::Surge),
            }],
        }
    }

    #[test]
    fn 方向與情境每個值都能來回() {
        for d in DIRS {
            roundtrip(&d);
        }
        for s in SCENARIOS {
            roundtrip(&s);
        }
        for lamp in [Lamp::Red, Lamp::Yellow, Lamp::Green] {
            roundtrip(&lamp);
        }
        for m in [Mode::Fixed, Mode::Smart] {
            roundtrip(&m);
        }
    }

    #[test]
    fn 號誌每個時相都能來回() {
        for s in all_signals() {
            roundtrip(&s);
        }
    }

    #[test]
    fn 排隊上報有無救護車都能來回() {
        roundtrip(&sample_report(None));
        for d in DIRS {
            roundtrip(&sample_report(Some(AmbulanceWaiting {
                direction: d,
                waited_s: 9,
            })));
        }
        let mut r = sample_report(None);
        r.discharging = false;
        r.scenario_applied = Scenario::Surge;
        r.surge_left_s = 30;
        roundtrip(&r);
    }

    #[test]
    fn 往返時間欄位有值沒值都能來回_舊格式沒有它也能解() {
        let mut r = sample_report(None);
        for rtt in [None, Some(0), Some(842), Some(u32::MAX)] {
            r.last_rtt_us = rtt;
            roundtrip(&r);
        }
        // 沒有編號 15 的舊格式：解出來是 None
        r.last_rtt_us = None;
        let bytes = to_vec(&r);
        let back: QueueReport = from_slice(&bytes).unwrap();
        assert_eq!(back.last_rtt_us, None);
    }

    #[test]
    fn 回應與下行指令都能來回() {
        for kind in all_kinds() {
            roundtrip(&DownCommand { id: 99, kind });
        }
        for signal in all_signals() {
            let mut ack = sample_ack();
            ack.signal = signal;
            roundtrip(&ack);
        }
        let mut ack = sample_ack();
        ack.commands.clear();
        roundtrip(&ack);
        ack.commands = all_kinds()
            .into_iter()
            .zip(1u32..)
            .map(|(kind, id)| DownCommand { id, kind })
            .collect();
        roundtrip(&ack);
    }

    #[test]
    fn 事件與健康回報都能來回() {
        let mut events = vec![SensorEvent::PedestrianButton];
        for d in DIRS {
            events.push(SensorEvent::AmbulanceApproaching { direction: d });
            events.push(SensorEvent::AmbulancePassed {
                direction: d,
                waited_s: 17,
            });
        }
        for event in events {
            roundtrip(&EventReport {
                boot_id: 1,
                sent_ms: 1_765_000_000_000,
                event,
            });
        }
        roundtrip(&HealthReport {
            boot_id: 1,
            sent_ms: 1_765_000_010_000,
            uptime_s: 86_400,
            version: "0.1.0".to_string(),
            reports_sent: 86_000,
            reports_unanswered: 12,
        });
    }

    #[test]
    fn 壞資料回錯誤而不是_panic() {
        assert!(from_slice::<QueueReport>(&[]).is_err());
        assert!(from_slice::<ReportAck>(&[0xff, 0xff, 0xff]).is_err());
        assert!(from_slice::<HealthReport>(b"not cbor at all").is_err());
        assert!(from_slice::<DownCommand>(&[0xa0]).is_err());

        let full = to_vec(&sample_report(Some(AmbulanceWaiting {
            direction: Direction::EastWest,
            waited_s: 4,
        })));
        for n in 0..full.len() {
            assert!(
                from_slice::<QueueReport>(&full[..n]).is_err(),
                "截到 {n} 位元組應失敗"
            );
        }
        let ack = to_vec(&sample_ack());
        for n in 0..ack.len() {
            assert!(from_slice::<ReportAck>(&ack[..n]).is_err());
        }
        // 錯誤訊息可以顯示
        let err = from_slice::<ReportAck>(&[]).unwrap_err();
        assert!(!err.to_string().is_empty());
    }

    #[test]
    fn cbor_比_json_小() {
        let report = sample_report(None);
        let ack = sample_ack();
        let (rc, rj) = (
            to_vec(&report).len(),
            serde_json::to_vec(&report).unwrap().len(),
        );
        let (ac, aj) = (to_vec(&ack).len(), serde_json::to_vec(&ack).unwrap().len());
        println!("QueueReport：CBOR {rc} 位元組，JSON {rj} 位元組");
        println!("ReportAck：CBOR {ac} 位元組，JSON {aj} 位元組");
        assert!(rc < rj);
        assert!(ac < aj);
    }

    #[test]
    fn 固定位元組不得改動() {
        // 線上格式的 golden bytes：編號被改到這裡會失敗。
        let ev = EventReport {
            boot_id: 1,
            sent_ms: 1000,
            event: SensorEvent::AmbulancePassed {
                direction: Direction::EastWest,
                waited_s: 7,
            },
        };
        let expected: &[u8] = &[
            0xa3, // map(3)
            0x00, 0x01, // 0: boot_id = 1
            0x01, 0x19, 0x03, 0xe8, // 1: sent_ms = 1000
            0x02, 0x82, 0x02, // 2: event = [2, ...]（AmbulancePassed）
            0xa2, 0x00, 0x01, // { 0: direction = EastWest(1),
            0x01, 0x07, //   1: waited_s = 7 }
        ];
        assert_eq!(to_vec(&ev), expected);
        assert_eq!(from_slice::<EventReport>(expected).unwrap(), ev);

        let state = SignalState::EastWestGreen { remaining: 9 };
        assert_eq!(to_vec(&state), [0x82, 0x02, 0xa1, 0x00, 0x09]);
    }

    #[test]
    fn 未知欄位會被忽略以便日後加欄位() {
        // 在 EventReport 多塞一個編號 9 的欄位，舊版仍應能解。
        let bytes: &[u8] = &[
            0xa4, 0x00, 0x01, 0x01, 0x01, 0x02, 0x82, 0x00, 0xa0, 0x09, 0x00,
        ];
        let ev: EventReport = from_slice(bytes).unwrap();
        assert_eq!(ev.event, SensorEvent::PedestrianButton);
    }
}
