//! 倍速節拍器：每 `period` 一步，晚到的步會「補跑」，不丟步。
//!
//! 為什麼不用 `tokio::time::interval`：Windows 的計時器解析度約 15 毫秒，32×（31.25 毫秒一步）時
//! 每個 tick 都可能晚個 5–15 毫秒；`MissedTickBehavior::Skip` 把晚超過 5 毫秒的 tick 當成錯過而跳掉，
//! 實際速度掉到一半左右。這裡改成「依格線算現在該走到第幾步」：醒來時把所有到期的步一次跑完，
//! 格線永遠對齊起點，長期平均精確等於 k 步／秒；只有落後超過 [`MAX_CATCH_UP`] 步（程序被凍結、
//! 筆電睡眠）才放棄補跑、從現在重新起算，並累計到 [`Pacer::skipped`]。

use std::time::Duration;

use tokio::time::Instant;

/// 一次醒來最多補跑幾步；超過代表落後太多（凍結過），重新對齊而不是一口氣狂跑。
pub const MAX_CATCH_UP: u32 = 64;

#[derive(Debug)]
pub struct Pacer {
    period: Duration,
    start: Instant,
    /// 已經排定（含已跑）的步數；下一步的時間是 `start + period × done`。
    done: u32,
    skipped: u64,
}

impl Pacer {
    /// 第一步在一個完整間隔之後。
    pub fn new(period: Duration) -> Self {
        Self {
            period,
            start: Instant::now(),
            done: 1,
            skipped: 0,
        }
    }

    /// 下一步的時間點，給 `sleep_until` 用。
    pub fn next_at(&self) -> Instant {
        self.start + self.period.saturating_mul(self.done)
    }

    /// 現在 `now` 起該跑幾步（至少 0 步），並把它們記為已跑。
    pub fn due(&mut self, now: Instant) -> u32 {
        let late = now.saturating_duration_since(self.next_at());
        if now < self.next_at() {
            return 0;
        }
        let behind = (late.as_nanos() / self.period.as_nanos().max(1)) as u32 + 1;
        if behind > MAX_CATCH_UP {
            // 落後太多：丟掉落後的部分，從現在重新對齊
            self.skipped += u64::from(behind - 1);
            self.start = now;
            self.done = 2;
            return 1;
        }
        self.done += behind;
        behind
    }

    /// 因落後太多而放棄補跑的步數累計。
    pub fn skipped(&self) -> u64 {
        self.skipped
    }

    pub fn period(&self) -> Duration {
        self.period
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn 晚到的步補跑_長期平均精確() {
        let mut p = Pacer::new(Duration::from_micros(31_250));
        let t0 = Instant::now();
        let mut steps = 0u64;
        // 每 20 毫秒才醒一次（比節拍粗），共 8 秒
        while Instant::now() - t0 < Duration::from_secs(8) {
            tokio::time::advance(Duration::from_millis(20)).await;
            steps += u64::from(p.due(Instant::now()));
        }
        assert!(steps.abs_diff(256) <= 1, "8 秒應走 256 步，實際 {steps}");
        assert_eq!(p.skipped(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn 凍結很久不狂跑_重新對齊() {
        let mut p = Pacer::new(Duration::from_millis(125));
        tokio::time::advance(Duration::from_secs(60)).await;
        assert_eq!(p.due(Instant::now()), 1);
        assert!(p.skipped() > 400);
        assert!(p.next_at() > Instant::now());
    }

    #[tokio::test(start_paused = true)]
    async fn 還沒到時間不走() {
        let mut p = Pacer::new(Duration::from_millis(125));
        tokio::time::advance(Duration::from_millis(100)).await;
        assert_eq!(p.due(Instant::now()), 0);
        tokio::time::advance(Duration::from_millis(30)).await;
        assert_eq!(p.due(Instant::now()), 1);
    }
}
