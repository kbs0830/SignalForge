//! 同演算法微基準（Rust 版）：單一路口、4 來向 × 2 車道、固定配時 68 秒週期。
//! 與 python/sim_bench.py 逐行對應；兩邊用同一個 xorshift64* 與 Knuth 法 Poisson，結果必須完全一致。
use std::collections::VecDeque;
use std::time::Instant;

const L_NS: f64 = 0.7408182206817179; // exp(-0.30)：南北每來向每秒平均 0.30 輛
const L_EW: f64 = 0.8869204367171575; // exp(-0.12)：東西每來向每秒平均 0.12 輛
const HEADWAY: u32 = 2;
const CYCLE: u32 = 68;

struct Rng(u64);
impl Rng {
    fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn uniform(&mut self) -> f64 {
        (self.next() >> 11) as f64 * (1.0 / 9007199254740992.0)
    }
    fn poisson(&mut self, l: f64) -> u32 {
        let mut k = 0u32;
        let mut p = 1.0f64;
        loop {
            k += 1;
            p *= self.uniform();
            if p <= l {
                return k - 1;
            }
        }
    }
}

#[derive(Default, Clone, Copy)]
struct Out {
    arrived: u64,
    passed: u64,
    wait_sum: u64,
    max_q: u64,
    unfinished: u64,
}

fn run_once(seed: u64, secs: u32) -> Out {
    let mut rng = Rng::new(seed);
    let mut q: [[VecDeque<u32>; 2]; 4] = Default::default();
    let mut since = [[0u32; 2]; 4];
    let mut o = Out::default();
    for t in 0..secs {
        let c = t % CYCLE;
        let green_axis: i32 = if c < 30 {
            0
        } else if (34..64).contains(&c) {
            1
        } else {
            -1
        };
        for a in 0..4 {
            let l = if a < 2 { L_NS } else { L_EW };
            let n = rng.poisson(l);
            for _ in 0..n {
                let lane = if q[a][0].len() <= q[a][1].len() { 0 } else { 1 };
                q[a][lane].push_back(t);
                o.arrived += 1;
            }
        }
        for a in 0..4 {
            let is_green = green_axis == (a / 2) as i32;
            for lane in 0..2 {
                if is_green {
                    since[a][lane] = (since[a][lane] + 1).min(HEADWAY);
                    if since[a][lane] >= HEADWAY {
                        if let Some(t0) = q[a][lane].pop_front() {
                            o.passed += 1;
                            o.wait_sum += u64::from(t - t0);
                            since[a][lane] = 0;
                        }
                    }
                } else {
                    since[a][lane] = 0;
                }
                o.max_q = o.max_q.max(q[a][lane].len() as u64);
            }
        }
    }
    o.unfinished = q.iter().flatten().map(|d| d.len() as u64).sum();
    o
}

#[repr(C)]
#[derive(Default)]
struct Pmc {
    cb: u32,
    page_fault_count: u32,
    peak_working_set: usize,
    working_set: usize,
    quota_peak_paged: usize,
    quota_paged: usize,
    quota_peak_nonpaged: usize,
    quota_nonpaged: usize,
    pagefile: usize,
    peak_pagefile: usize,
}
unsafe extern "system" {
    fn GetCurrentProcess() -> isize;
    fn K32GetProcessMemoryInfo(h: isize, p: *mut Pmc, cb: u32) -> i32;
}
fn peak_ws_bytes() -> usize {
    let mut p = Pmc::default();
    p.cb = size_of::<Pmc>() as u32;
    unsafe {
        K32GetProcessMemoryInfo(GetCurrentProcess(), &mut p, p.cb);
    }
    p.peak_working_set
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let get = |k: &str, d: u64| -> u64 {
        args.iter().position(|a| a == k).and_then(|i| args.get(i + 1)).map_or(d, |v| v.parse().unwrap())
    };
    let runs = get("--runs", 200);
    let secs = get("--secs", 600) as u32;
    let seed0 = get("--seed", 20261222);
    let t0 = Instant::now();
    let mut tot = Out::default();
    let mut first = Vec::new();
    for i in 0..runs {
        let o = run_once(seed0 + i, secs);
        if i < 3 {
            first.push(format!("[{},{},{},{},{}]", o.arrived, o.passed, o.wait_sum, o.max_q, o.unfinished));
        }
        tot.arrived += o.arrived;
        tot.passed += o.passed;
        tot.wait_sum += o.wait_sum;
        tot.max_q = tot.max_q.max(o.max_q);
        tot.unfinished += o.unfinished;
    }
    let el = t0.elapsed().as_secs_f64();
    println!(
        "{{\"lang\":\"rust\",\"runs\":{runs},\"secs\":{secs},\"arrived\":{},\"passed\":{},\"wait_sum\":{},\"max_q\":{},\"unfinished\":{},\"first3\":[{}],\"elapsed_s\":{el:.6},\"peak_ws_bytes\":{}}}",
        tot.arrived, tot.passed, tot.wait_sum, tot.max_q, tot.unfinished, first.join(","), peak_ws_bytes()
    );
}
