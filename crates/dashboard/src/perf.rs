//! 效能實測的純計算：SSE 推播延遲（含時鐘差估計）。
//!
//! 這裡不碰瀏覽器 API，時間都由呼叫端傳進來，方便在主機上寫單元測試。

use std::collections::VecDeque;

/// 一次 `GET /api/health` 往返得到的時鐘差樣本。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClockSample {
    /// 往返時間（毫秒）。越小，時鐘差估計越準。
    pub rtt_ms: f64,
    /// 伺服器時鐘減本機時鐘（毫秒）。
    pub offset_ms: f64,
}

impl ClockSample {
    /// `t0`、`t1` 是請求前後的本機 `Date.now()`，`server_ms` 是回應裡的伺服器時間。
    /// 假設去程與回程延遲對稱，伺服器產生時間點約等於 `(t0 + t1) / 2`：
    /// `offset = server_ms - (t0 + t1) / 2`。
    pub fn from_exchange(t0: f64, t1: f64, server_ms: f64) -> Self {
        Self {
            rtt_ms: (t1 - t0).max(0.0),
            offset_ms: server_ms - (t0 + t1) / 2.0,
        }
    }
}

/// 保留最近幾次樣本，取 RTT 最小的那一筆當時鐘差。
#[derive(Debug, Default)]
pub struct ClockSync {
    samples: VecDeque<ClockSample>,
}

/// 每 30 秒一筆，保留 5 筆約 2.5 分鐘。
const CLOCK_KEEP: usize = 5;

impl ClockSync {
    pub fn add(&mut self, sample: ClockSample) {
        self.samples.push_back(sample);
        while self.samples.len() > CLOCK_KEEP {
            self.samples.pop_front();
        }
    }

    /// RTT 最小的樣本；相同時取較新的。
    pub fn best(&self) -> Option<ClockSample> {
        self.samples
            .iter()
            .copied()
            .reduce(|a, b| if b.rtt_ms <= a.rtt_ms { b } else { a })
    }

    /// 一筆 `state` 事件的推播延遲：`本機現在 + offset - server_ms`。
    /// 還沒有時鐘差樣本時回傳 `None`。
    pub fn latency_ms(&self, local_now_ms: f64, server_ms: f64) -> Option<f64> {
        self.best().map(|b| local_now_ms + b.offset_ms - server_ms)
    }
}

/// 最近 60 筆推播延遲。
#[derive(Debug, Default)]
pub struct LatencyStats {
    window: VecDeque<f64>,
}

pub const LATENCY_WINDOW: usize = 60;

impl LatencyStats {
    pub fn push(&mut self, ms: f64) {
        self.window.push_back(ms);
        while self.window.len() > LATENCY_WINDOW {
            self.window.pop_front();
        }
    }

    pub fn last(&self) -> Option<f64> {
        self.window.back().copied()
    }

    pub fn avg(&self) -> Option<f64> {
        if self.window.is_empty() {
            None
        } else {
            Some(self.window.iter().sum::<f64>() / self.window.len() as f64)
        }
    }

    pub fn len(&self) -> usize {
        self.window.len()
    }
}

/// 由 rAF 時間戳統計幀率：每滿 `FPS_WINDOW_MS` 結算一次。
#[derive(Debug, Default)]
pub struct FpsMeter {
    window_start: Option<f64>,
    frames: u32,
}

const FPS_WINDOW_MS: f64 = 500.0;

impl FpsMeter {
    /// 每一幀呼叫一次，傳入 rAF 的時間戳（毫秒）。結算時回傳 fps。
    pub fn frame(&mut self, ts_ms: f64) -> Option<f64> {
        let Some(start) = self.window_start else {
            self.window_start = Some(ts_ms);
            self.frames = 0;
            return None;
        };
        self.frames += 1;
        let elapsed = ts_ms - start;
        if elapsed >= FPS_WINDOW_MS {
            let fps = f64::from(self.frames) * 1000.0 / elapsed;
            self.window_start = Some(ts_ms);
            self.frames = 0;
            Some(fps)
        } else {
            None
        }
    }

    /// 分頁被切到背景再回來等長時間中斷後，重新起算。
    pub fn restart(&mut self) {
        self.window_start = None;
        self.frames = 0;
    }
}

/// 最近 N 幀「更新＋繪製」耗時（毫秒）的分位數。
#[derive(Debug, Default)]
pub struct FrameStats {
    window: VecDeque<f64>,
}

/// 保留最近 300 幀（約 5 秒）。
pub const FRAME_WINDOW: usize = 300;

/// 幀耗時的結算結果。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameSummary {
    pub p50_ms: f64,
    pub p99_ms: f64,
    pub max_ms: f64,
    pub n: usize,
}

impl FrameStats {
    pub fn push(&mut self, ms: f64) {
        self.window.push_back(ms.max(0.0));
        while self.window.len() > FRAME_WINDOW {
            self.window.pop_front();
        }
    }

    /// 最近視窗內的 p50、p99、最大值；沒有資料回傳 `None`。
    pub fn summary(&self) -> Option<FrameSummary> {
        if self.window.is_empty() {
            return None;
        }
        let mut v: Vec<f64> = self.window.iter().copied().collect();
        v.sort_by(|a, b| a.total_cmp(b));
        let at = |q: f64| v[(((v.len() - 1) as f64) * q).round() as usize];
        Some(FrameSummary {
            p50_ms: at(0.50),
            p99_ms: at(0.99),
            max_ms: v[v.len() - 1],
            n: v.len(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 時鐘差公式() {
        // 本機比伺服器慢 5000 ms：伺服器在本機 1000 與 1040 的中點（1020）產生回應，
        // 伺服器時鐘讀到 6020。
        let s = ClockSample::from_exchange(1000.0, 1040.0, 6020.0);
        assert_eq!(s.rtt_ms, 40.0);
        assert_eq!(s.offset_ms, 5000.0);
    }

    #[test]
    fn 推播延遲用最小rtt的樣本() {
        let mut c = ClockSync::default();
        assert_eq!(c.latency_ms(0.0, 0.0), None);
        c.add(ClockSample::from_exchange(0.0, 200.0, 5100.0)); // rtt 200，offset 5000
        c.add(ClockSample::from_exchange(1000.0, 1010.0, 6003.0)); // rtt 10，offset 4998
        c.add(ClockSample::from_exchange(2000.0, 2100.0, 7050.0)); // rtt 100，offset 5000
        let best = c.best().unwrap();
        assert_eq!(best.rtt_ms, 10.0);
        // 伺服器在它的 12000 送出，本機在 7000 + 12 ms 後收到（本機 7012 → 伺服器時間 12010）
        // 這裡直接驗公式：local + offset - server
        let lat = c.latency_ms(7012.0, 12000.0).unwrap();
        assert!((lat - 10.0).abs() < 1e-9, "{lat}");
    }

    #[test]
    fn 樣本只留最近幾筆() {
        let mut c = ClockSync::default();
        // 第一筆 RTT 最小，但之後塞滿 5 筆更大的，它就該被擠掉
        c.add(ClockSample {
            rtt_ms: 1.0,
            offset_ms: 111.0,
        });
        for _ in 0..CLOCK_KEEP {
            c.add(ClockSample {
                rtt_ms: 50.0,
                offset_ms: 222.0,
            });
        }
        assert_eq!(c.best().unwrap().offset_ms, 222.0);
    }

    #[test]
    fn 延遲平均只算最近六十筆() {
        let mut l = LatencyStats::default();
        assert_eq!(l.avg(), None);
        for _ in 0..100 {
            l.push(1000.0);
        }
        for _ in 0..LATENCY_WINDOW {
            l.push(10.0);
        }
        assert_eq!(l.len(), LATENCY_WINDOW);
        assert_eq!(l.avg(), Some(10.0));
        assert_eq!(l.last(), Some(10.0));
    }

    #[test]
    fn 幀率每半秒結算一次() {
        let mut f = FpsMeter::default();
        assert_eq!(f.frame(0.0), None);
        let mut out = None;
        for i in 1..=40 {
            if let Some(v) = f.frame(f64::from(i) * 16.0) {
                out = Some(v);
            }
        }
        let fps = out.unwrap();
        assert!((fps - 62.5).abs() < 1.0, "{fps}");
    }

    #[test]
    fn 幀耗時分位數() {
        let mut s = FrameStats::default();
        assert_eq!(s.summary(), None);
        for i in 1..=100 {
            s.push(f64::from(i));
        }
        let r = s.summary().unwrap();
        assert_eq!(r.n, 100);
        assert!((r.p50_ms - 50.0).abs() <= 1.0);
        assert!((r.p99_ms - 99.0).abs() <= 1.0);
        assert_eq!(r.max_ms, 100.0);
        for _ in 0..FRAME_WINDOW {
            s.push(2.0);
        }
        assert_eq!(s.summary().unwrap().max_ms, 2.0);
    }
}
