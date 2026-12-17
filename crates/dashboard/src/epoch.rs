//! 「本情境累計」：後端的通過數、等待秒數、交織衝突、匝道回堵秒數都是從啟動（或重置）起累計，切換情境不歸零。
//! 前端在偵測到情境切換的那一刻記下基準，之後顯示「目前值 − 基準」，並另外保留全部累計。
//! 後端沒有提供分情境的累計欄位，所以這裡只用既有的 `LiveState`，不改後端。

use std::cell::Cell;

use signalforge_shared::api::LiveState;
use signalforge_shared::types::Scenario;

thread_local! {
    /// 匝道回堵秒數的基準（跟著目前的 [`Epoch`]）。首頁的 KPI 與地圖右上角的膠囊都讀同一個函式
    /// [`ramp_secs`]；膠囊畫在 canvas 裡拿不到 `Epoch`，所以基準另外放這裡（WASM 是單執行緒）。
    static RAMP_BASE: Cell<u64> = const { Cell::new(0) };
}

/// 兩個路口累計的匝道回堵秒數（從啟動或重置起算）。
pub fn ramp_total(st: &LiveState) -> u64 {
    st.intersections
        .iter()
        .map(|i| u64::from(i.ramp_overflow_s))
        .sum()
}

/// 目前下匝道溢出停等區的車輛數（兩個路口加總）；大於 0 就是正在回堵到國道。
pub fn ramp_overflow_now(st: &LiveState) -> u32 {
    st.intersections.iter().map(|i| i.ramp_overflow).sum()
}

/// 本情境（目前設定）累計的匝道回堵秒數 ＝ 後端累計 − 切換情境那一刻的基準。
/// 首頁 KPI 與地圖膠囊共用，兩處數字一定一樣。
pub fn ramp_secs(st: &LiveState) -> u64 {
    ramp_total(st).saturating_sub(RAMP_BASE.with(Cell::get))
}

/// 從某一刻起算的基準。
#[derive(Debug, Clone, PartialEq)]
pub struct Epoch {
    pub scenario: Scenario,
    pub tick0: u64,
    pub passed0: [u64; 2],
    pub wait0: [u64; 2],
    pub arrived0: [u64; 2],
    pub conflicts0: u64,
    /// 切換那一刻後端累計的匝道回堵秒數。
    pub ramp0: u64,
    /// 這個情境期間觀察到的最大排隊（後端的 `max_queue` 是全部累計，無法相減，所以自己追）。
    pub max_queue: [u32; 2],
}

/// 一個路口在本情境內的數字。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Since {
    pub passed: u64,
    pub arrived: u64,
    pub avg_wait_s: Option<f64>,
    pub max_queue: u32,
}

impl Epoch {
    pub fn start(st: &LiveState) -> Self {
        let g = |f: fn(&signalforge_shared::api::IntersectionState) -> u64| {
            [f(&st.intersections[0]), f(&st.intersections[1])]
        };
        let ramp0 = ramp_total(st);
        RAMP_BASE.with(|b| b.set(ramp0));
        Self {
            scenario: st.scenario_desired,
            tick0: st.tick,
            passed0: g(|i| i.passed),
            wait0: g(|i| i.total_wait_s),
            arrived0: g(|i| i.arrived),
            conflicts0: st.weaving_conflicts,
            ramp0,
            max_queue: [
                st.intersections[0].queue_len(),
                st.intersections[1].queue_len(),
            ],
        }
    }

    /// 後端計數倒退（重置）就重新起算；否則追最大排隊。回傳是否重新起算。
    pub fn observe(&mut self, st: &LiveState) -> bool {
        let reset = (0..2).any(|i| st.intersections[i].passed < self.passed0[i])
            || st.weaving_conflicts < self.conflicts0
            || ramp_total(st) < self.ramp0;
        if reset {
            *self = Self::start(st);
            return true;
        }
        for i in 0..2 {
            self.max_queue[i] = self.max_queue[i].max(st.intersections[i].queue_len());
        }
        false
    }

    pub fn since(&self, st: &LiveState, i: usize) -> Since {
        let inter = &st.intersections[i];
        let passed = inter.passed.saturating_sub(self.passed0[i]);
        let wait = inter.total_wait_s.saturating_sub(self.wait0[i]);
        Since {
            passed,
            arrived: inter.arrived.saturating_sub(self.arrived0[i]),
            avg_wait_s: (passed > 0).then(|| wait as f64 / passed as f64),
            max_queue: self.max_queue[i],
        }
    }

    /// 從切換到現在經過幾個 tick（每個 tick 是模擬的 1 秒，不論倍速）。
    pub fn secs(&self, st: &LiveState) -> u64 {
        st.tick.saturating_sub(self.tick0)
    }
}

/// 每收到一筆狀態呼叫一次。`last` 是上一筆的情境。
pub fn track(last: &mut Option<Scenario>, epoch: &mut Option<Epoch>, st: &LiveState) {
    let changed = last.is_some_and(|s| s != st.scenario_desired);
    *last = Some(st.scenario_desired);
    if changed {
        *epoch = Some(Epoch::start(st));
    } else if let Some(e) = epoch {
        e.observe(st);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::tests_support::live;

    #[test]
    fn 切換情境時從那一刻重新累計() {
        let (mut last, mut epoch) = (None, None);
        let mut st = live(1, 2, vec![]);
        st.intersections[0].passed = 100;
        st.intersections[0].total_wait_s = 1000;
        track(&mut last, &mut epoch, &st);
        assert!(epoch.is_none(), "第一筆不算切換");
        st.tick = 50;
        st.intersections[0].passed = 160;
        st.intersections[0].total_wait_s = 1300;
        st.scenario_desired = Scenario::OffPeakBalanced;
        track(&mut last, &mut epoch, &st);
        let e = epoch.clone().unwrap();
        assert_eq!(e.scenario, Scenario::OffPeakBalanced);
        assert_eq!(e.since(&st, 0).passed, 0);
        st.tick = 80;
        st.intersections[0].passed = 190;
        st.intersections[0].total_wait_s = 1360;
        track(&mut last, &mut epoch, &st);
        let e = epoch.unwrap();
        let s = e.since(&st, 0);
        assert_eq!(s.passed, 30);
        assert!((s.avg_wait_s.unwrap() - 2.0).abs() < 1e-9);
        assert_eq!(e.secs(&st), 30);
    }

    #[test]
    fn 匝道回堵秒數_首頁與地圖共用同一個基準() {
        let (mut last, mut epoch) = (None, None);
        let mut st = live(1, 2, vec![]);
        st.intersections[0].ramp_overflow_s = 40;
        st.intersections[1].ramp_overflow_s = 5;
        track(&mut last, &mut epoch, &st);
        assert_eq!(ramp_total(&st), 45);
        // 第一筆不算切換：沒有基準，顯示後端的累計
        assert_eq!(ramp_secs(&st), 45);
        // 切換情境：基準記在那一刻，之後只算增加的部分
        st.scenario_desired = Scenario::OffPeakBalanced;
        track(&mut last, &mut epoch, &st);
        assert_eq!(ramp_secs(&st), 0);
        st.intersections[0].ramp_overflow_s = 52;
        st.intersections[1].ramp_overflow_s = 5;
        st.intersections[0].ramp_overflow = 3;
        track(&mut last, &mut epoch, &st);
        assert_eq!(ramp_secs(&st), 12);
        assert_eq!(ramp_overflow_now(&st), 3);
        // 後端重置（累計倒退）：重新起算
        st.intersections[0].ramp_overflow_s = 1;
        st.intersections[1].ramp_overflow_s = 0;
        track(&mut last, &mut epoch, &st);
        assert_eq!(ramp_secs(&st), 0);
    }

    #[test]
    fn 後端計數倒退_重新起算() {
        let mut st = live(1, 2, vec![]);
        st.intersections[1].passed = 50;
        let mut e = Epoch::start(&st);
        st.intersections[1].passed = 3;
        assert!(e.observe(&st));
        assert_eq!(e.since(&st, 1).passed, 0);
    }

    #[test]
    fn 最大排隊只追本情境() {
        let mut st = live(1, 1, vec![]);
        let mut e = Epoch::start(&st);
        let base = e.max_queue[0];
        st.intersections[0].arms[0].queue += 30;
        e.observe(&st);
        assert!(e.max_queue[0] >= base + 30);
    }
}
