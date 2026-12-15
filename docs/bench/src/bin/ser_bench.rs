//! 序列化微基準：專案真實的 QueueReport（尖峰、改善後配置、跑到第 300 秒，與 wire.rs 的大小測試同條件）
//! 用 minicbor（專案實際使用）與 serde_json 編解碼；同一筆的 JSON 另存成 out/report.json 給 Python 量。
use signalforge_shared::geo::{Junction, Layout};
use signalforge_shared::node::SensorNode;
use signalforge_shared::sim::SimConfig;
use signalforge_shared::types::{JunctionSignal, Scenario, SignalState};
use signalforge_shared::wire::{PROTO_VER, QueueReport, ReportAck, cbor};
use std::hint::black_box;
use std::time::Instant;

fn report_at(secs: u32) -> QueueReport {
    let mut n = SensorNode::new(SimConfig::default(), 2026, 1, Scenario::PeakAsymmetric);
    let mut last = None;
    for t in 0..=secs {
        let rep = n.tick(1_765_000_000_000 + u64::from(t) * 1000).report;
        let sigs = [Junction::W, Junction::E].map(|j| {
            let off = if j == Junction::E { 10 } else { 0 };
            let c = (t + 68 - off) % 68;
            let state = if c < 30 {
                SignalState::green(0, 30 - c as u8)
            } else if c < 34 {
                SignalState::AllRed { remaining: 1 }
            } else if c < 64 {
                SignalState::green(1, 64 - c as u8)
            } else {
                SignalState::AllRed { remaining: 1 }
            };
            JunctionSignal::new(j, Layout::After, state, 0)
        });
        n.apply_ack(&ReportAck {
            controller_boot_id: 77,
            ack_seq: t + 1,
            server_ms: 0,
            signals: sigs,
            commands: vec![],
            proto_ver: PROTO_VER,
        });
        last = Some(rep);
    }
    last.unwrap()
}

fn bench<F: FnMut()>(iters: u32, mut f: F) -> f64 {
    for _ in 0..1000 {
        f();
    }
    let t0 = Instant::now();
    for _ in 0..iters {
        f();
    }
    f64::from(iters) / t0.elapsed().as_secs_f64()
}

fn main() {
    let r = report_at(300);
    let cbor_bytes = cbor::to_vec(&r);
    let json_bytes = serde_json::to_vec(&r).unwrap();
    assert_eq!(cbor::from_slice::<QueueReport>(&cbor_bytes).unwrap(), r);
    std::fs::create_dir_all("out").unwrap();
    std::fs::write("out/report.json", &json_bytes).unwrap();
    let iters = 200_000;
    let ce = bench(iters, || {
        black_box(cbor::to_vec(black_box(&r)));
    });
    let cd = bench(iters, || {
        black_box(cbor::from_slice::<QueueReport>(black_box(&cbor_bytes)).unwrap());
    });
    let je = bench(iters, || {
        black_box(serde_json::to_vec(black_box(&r)).unwrap());
    });
    let jd = bench(iters, || {
        black_box(serde_json::from_slice::<QueueReport>(black_box(&json_bytes)).unwrap());
    });
    println!(
        "{{\"report\":\"QueueReport 尖峰／改善後／第300秒\",\"cbor_bytes\":{},\"json_bytes\":{},\"rust_cbor_encode_per_s\":{ce:.0},\"rust_cbor_decode_per_s\":{cd:.0},\"rust_json_encode_per_s\":{je:.0},\"rust_json_decode_per_s\":{jd:.0}}}",
        cbor_bytes.len(),
        json_bytes.len()
    );
}
