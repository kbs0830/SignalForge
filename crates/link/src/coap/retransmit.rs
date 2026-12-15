//! CON 訊息的重傳策略（RFC 7252 第 4.2 節）。
//!
//! 時間表是純函式（輸入一個 0 到 1 的隨機值，輸出每次等多久），不碰時鐘與亂數，方便單元測試。

use std::time::Duration;

/// 重傳策略。欄位都是公開的，測試可以用很短的逾時。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Retransmit {
    /// `ACK_TIMEOUT`：第一次傳送後等待 ACK 的基準時間。
    pub ack_timeout: Duration,
    /// `ACK_RANDOM_FACTOR`：第一次等待時間在 `[ack_timeout, ack_timeout × 這個值]` 之間隨機（至少 1.0）。
    pub ack_random_factor: f64,
    /// `MAX_RETRANSMIT`：第一次傳送之後最多再重傳幾次。
    pub max_retransmit: u32,
}

/// 一次交易的等待時間表。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Schedule {
    /// 第 `i` 個元素：第 `i + 1` 次傳送之後等多久沒收到回應，就進行第 `i + 2` 次傳送（重傳）。
    /// 長度恰為 `max_retransmit`。
    pub retransmit_after: Vec<Duration>,
    /// 最後一次傳送之後再等多久，仍沒回應就放棄（等於上一個元素的兩倍；沒有重傳時就是第一次的等待）。
    pub give_up_after: Duration,
}

impl Schedule {
    /// 總共會傳送幾次（第一次加上重傳）。
    pub fn transmissions(&self) -> u32 {
        self.retransmit_after.len() as u32 + 1
    }

    /// 每次傳送之後的等待時間（長度為 `transmissions()`，每項是前一項的兩倍）。
    pub fn waits(&self) -> impl Iterator<Item = Duration> + '_ {
        self.retransmit_after
            .iter()
            .copied()
            .chain(std::iter::once(self.give_up_after))
    }

    /// 從第一次傳送到放棄的總時間。
    pub fn total(&self) -> Duration {
        self.waits()
            .fold(Duration::ZERO, |acc, d| acc.saturating_add(d))
    }
}

impl Retransmit {
    /// RFC 7252 預設值：`ACK_TIMEOUT` 2 秒、`ACK_RANDOM_FACTOR` 1.5、`MAX_RETRANSMIT` 4。
    ///
    /// 第一次逾時在 2 到 3 秒之間，之後每次加倍（約 2–3、4–6、8–12、16–24、32–48 秒），
    /// 最久約 93 秒（`MAX_TRANSMIT_WAIT`）才放棄。
    pub const fn rfc7252() -> Self {
        Self {
            ack_timeout: Duration::from_secs(2),
            ack_random_factor: 1.5,
            max_retransmit: 4,
        }
    }

    /// 只送一次、不重傳，超過 `deadline` 就放棄。
    ///
    /// 給每秒一筆的排隊上報用：下一秒就會有更新的一筆資料，重傳這一秒的舊資料沒有意義，
    /// 還會讓舊資料在晚一點的時間蓋過新資料、並多占上行頻寬。所以不重傳，等不到就放棄，由下一筆接手。
    pub const fn single(deadline: Duration) -> Self {
        Self {
            ack_timeout: deadline,
            ack_random_factor: 1.0,
            max_retransmit: 0,
        }
    }

    /// 最多傳送幾次（`1 + max_retransmit`）。
    pub const fn max_transmissions(&self) -> u32 {
        self.max_retransmit.saturating_add(1)
    }

    /// 純函式：依隨機值 `random`（0 到 1，超出會被夾住）算出等待時間表。
    ///
    /// 第一次等待 = `ack_timeout × (1 + (ack_random_factor − 1) × random)`，之後每次加倍。
    pub fn schedule(&self, random: f64) -> Schedule {
        let random = if random.is_finite() {
            random.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let factor = if self.ack_random_factor.is_finite() && self.ack_random_factor > 1.0 {
            self.ack_random_factor
        } else {
            1.0
        };
        let scale = 1.0 + (factor - 1.0) * random;
        let initial = Duration::try_from_secs_f64(self.ack_timeout.as_secs_f64() * scale)
            .unwrap_or(Duration::MAX);

        let double = |n: u32| initial.saturating_mul(2u32.saturating_pow(n));
        Schedule {
            retransmit_after: (0..self.max_retransmit).map(double).collect(),
            give_up_after: double(self.max_retransmit),
        }
    }

    /// 以真正的隨機值產生一次交易的時間表。
    pub fn random_schedule(&self) -> Schedule {
        self.schedule(super::random_unit())
    }
}

impl Default for Retransmit {
    fn default() -> Self {
        Self::rfc7252()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(s: f64) -> Duration {
        Duration::from_secs_f64(s)
    }

    #[test]
    fn rfc7252_第一次在二到三秒之間且之後加倍() {
        let policy = Retransmit::rfc7252();
        for random in [0.0, 0.25, 0.5, 0.999, 1.0] {
            let s = policy.schedule(random);
            assert_eq!(s.retransmit_after.len(), 4, "重傳次數應等於 max_retransmit");
            assert_eq!(s.transmissions(), 5);
            let first = s.retransmit_after[0];
            assert!(
                first >= Duration::from_secs(2) && first <= Duration::from_secs(3),
                "第一次等待 {first:?} 不在 2–3 秒"
            );
            let waits: Vec<_> = s.waits().collect();
            assert_eq!(waits.len(), 5);
            for pair in waits.windows(2) {
                assert_eq!(pair[1], pair[0] * 2, "之後每次要加倍：{waits:?}");
            }
        }
    }

    #[test]
    fn 隨機值的兩端對應到下限與上限() {
        let policy = Retransmit::rfc7252();
        assert_eq!(policy.schedule(0.0).retransmit_after[0], secs(2.0));
        assert_eq!(policy.schedule(1.0).retransmit_after[0], secs(3.0));
        assert_eq!(policy.schedule(0.5).retransmit_after[0], secs(2.5));
        // 超出範圍的值被夾住，不會算出怪數字
        assert_eq!(policy.schedule(-3.0), policy.schedule(0.0));
        assert_eq!(policy.schedule(9.0), policy.schedule(1.0));
        assert_eq!(policy.schedule(f64::NAN), policy.schedule(0.0));
    }

    #[test]
    fn rfc7252_總等待時間符合_max_transmit_wait() {
        // MAX_TRANSMIT_WAIT = ACK_TIMEOUT × (2^(MAX_RETRANSMIT+1) − 1) × ACK_RANDOM_FACTOR = 93 秒
        let policy = Retransmit::rfc7252();
        assert_eq!(policy.schedule(1.0).total(), secs(93.0));
        // 下限：2 × 31 = 62 秒
        assert_eq!(policy.schedule(0.0).total(), secs(62.0));
        assert_eq!(policy.schedule(0.0).give_up_after, secs(32.0));
    }

    #[test]
    fn single_只送一次且等待時間就是期限() {
        let policy = Retransmit::single(Duration::from_millis(800));
        for random in [0.0, 0.5, 1.0] {
            let s = policy.schedule(random);
            assert!(s.retransmit_after.is_empty());
            assert_eq!(s.transmissions(), 1);
            assert_eq!(s.give_up_after, Duration::from_millis(800));
            assert_eq!(s.total(), Duration::from_millis(800));
        }
        assert_eq!(policy.max_transmissions(), 1);
    }

    #[test]
    fn 自訂欄位與不合理的值不會讓時間表壞掉() {
        let policy = Retransmit {
            ack_timeout: Duration::from_millis(50),
            ack_random_factor: 1.0,
            max_retransmit: 3,
        };
        let s = policy.schedule(0.7);
        assert_eq!(
            s.waits().collect::<Vec<_>>(),
            vec![
                Duration::from_millis(50),
                Duration::from_millis(100),
                Duration::from_millis(200),
                Duration::from_millis(400),
            ]
        );
        // 隨機因子小於 1 或不是數字：當成 1.0
        for bad in [0.2, f64::NAN, f64::NEG_INFINITY] {
            let p = Retransmit {
                ack_random_factor: bad,
                ..policy
            };
            assert_eq!(p.schedule(1.0), policy.schedule(1.0));
        }
        // 很大的重傳次數：飽和而不是溢位
        let huge = Retransmit {
            max_retransmit: 200,
            ..Retransmit::rfc7252()
        };
        let s = huge.schedule(0.5);
        assert_eq!(s.retransmit_after.len(), 200);
        assert!(s.give_up_after >= s.retransmit_after[199]);
        let _ = s.total();
    }
}
