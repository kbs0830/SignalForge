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

/// 幀率的結算結果：最近 `FPS_WINDOW_MS`（約 1 秒）內實測幀間隔的平均與 p95。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FpsSummary {
    /// 最近約 1 秒的平均幀率（幀數 ÷ 經過的時間，等於平均幀間隔的倒數）。
    /// 用平均而不是單一幀或中位數：顯示不會在 120 與 30 之間來回跳，卡頓也照實拉低數字。
    pub avg_fps: f64,
    /// 同一視窗內以幀間隔中位數換算的幀率（路口實驗室頁還在讀這個欄位；主畫面改讀 `avg_fps`）。
    pub median_fps: f64,
    /// 幀間隔的 p95（毫秒）：每 20 幀有 1 幀比這個更慢。
    pub p95_ms: f64,
    pub n: usize,
}

/// 由 rAF 時間戳統計幀率：滑動視窗（最近約 1 秒）的幀間隔取平均，每 0.5 秒結算一次
/// （畫面上的數字每秒最多更新 2 次）。受螢幕更新率影響（60 Hz 螢幕上限約 60 fps），這是瀏覽器實測值。
#[derive(Debug, Default)]
pub struct FpsMeter {
    /// (時間戳, 與前一幀的間隔)
    window: VecDeque<(f64, f64)>,
    last_ts: Option<f64>,
    last_emit: Option<f64>,
}

pub const FPS_WINDOW_MS: f64 = 1000.0;
const FPS_EMIT_MS: f64 = 500.0;

impl FpsMeter {
    /// 每一幀呼叫一次，傳入 rAF 的時間戳（毫秒）。每 0.5 秒結算一次，其餘回傳 `None`。
    pub fn frame(&mut self, ts_ms: f64) -> Option<FpsSummary> {
        if let Some(prev) = self.last_ts {
            self.window.push_back((ts_ms, (ts_ms - prev).max(0.0)));
        }
        self.last_ts = Some(ts_ms);
        while self
            .window
            .front()
            .is_some_and(|(t, _)| ts_ms - t > FPS_WINDOW_MS)
        {
            self.window.pop_front();
        }
        let start = *self.last_emit.get_or_insert(ts_ms);
        if ts_ms - start < FPS_EMIT_MS || self.window.is_empty() {
            return None;
        }
        self.last_emit = Some(ts_ms);
        let mut v: Vec<f64> = self.window.iter().map(|(_, d)| *d).collect();
        v.sort_by(|a, b| a.total_cmp(b));
        let at = |q: f64| v[(((v.len() - 1) as f64) * q).round() as usize];
        let med = at(0.5).max(0.001);
        let mean = (v.iter().sum::<f64>() / v.len() as f64).max(0.001);
        Some(FpsSummary {
            avg_fps: 1000.0 / mean,
            median_fps: 1000.0 / med,
            p95_ms: at(0.95),
            n: v.len(),
        })
    }

    /// 分頁被切到背景再回來等長時間中斷後，重新起算。
    pub fn restart(&mut self) {
        self.window.clear();
        self.last_ts = None;
        self.last_emit = None;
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
    fn 幀率是近一秒幀間隔的平均_卡頓照實拉低() {
        let mut f = FpsMeter::default();
        assert_eq!(f.frame(0.0), None);
        let mut out = None;
        let mut t = 0.0;
        for _ in 1..=200 {
            t += 16.0;
            if let Some(v) = f.frame(t) {
                out = Some(v);
            }
        }
        let s = out.unwrap();
        assert!((s.avg_fps - 62.5).abs() < 0.5, "{s:?}");
        assert!(s.n <= 63, "視窗只留最近約 1 秒：{}", s.n);

        // 視窗內有一次 200 ms 的卡頓：平均要反映，不能像中位數那樣完全看不出來
        let mut out = None;
        for i in 1..=60 {
            t += if i == 30 { 200.0 } else { 16.0 };
            if let Some(v) = f.frame(t) {
                out = Some(v);
            }
        }
        let s = out.unwrap();
        assert!(s.avg_fps < 60.0 && s.avg_fps > 40.0, "{s:?}");
    }

    #[test]
    fn 幀率視窗只留最近一秒_每半秒才更新一次() {
        let mut f = FpsMeter::default();
        let mut t = 0.0;
        // 前 3 秒 30 fps，後 3 秒 120 fps：結算值要反映最近一秒的
        let mut last = None;
        let mut emits = 0;
        for _ in 0..90 {
            t += 33.3;
            if let Some(v) = f.frame(t) {
                last = Some(v);
            }
        }
        for _ in 0..360 {
            t += 8.33;
            if let Some(v) = f.frame(t) {
                last = Some(v);
                emits += 1;
            }
        }
        assert!((last.unwrap().avg_fps - 120.0).abs() < 2.0);
        // 3 秒內最多結算 6 次（每 0.5 秒一次），畫面文字每秒最多更新 2 次
        assert!(emits <= 7, "{emits}");
        f.restart();
        assert_eq!(f.frame(t), None);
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
