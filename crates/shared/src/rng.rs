//! 可重現的亂數：同一顆種子在 Pi、桌機、任何平台都產生同一串數字。
//!
//! 位元流用 ChaCha8（跨平台、跨版本穩定），Poisson 取樣自己做，
//! 指數函式用純 Rust 的 `libm`，不依賴各平台 C 函式庫的捨入差異。

use rand_chacha::ChaCha8Rng;
use rand_core::{Rng, SeedableRng};

/// 模擬用亂數產生器。
#[derive(Debug, Clone)]
pub struct SimRng(ChaCha8Rng);

impl SimRng {
    /// 由種子與串流編號建立。同種子、不同串流互相獨立，
    /// 用來把「車輛到達」與「隨機事件」分開，兩者互不影響。
    pub fn new(seed: u64, stream: u64) -> Self {
        let mut rng = ChaCha8Rng::seed_from_u64(seed);
        rng.set_stream(stream);
        Self(rng)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0.next_u64()
    }

    /// [0, 1) 均勻分布，取高 53 位元，結果是精確的。
    pub fn next_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Poisson(λ) 取樣（Knuth 乘積法）。本專案 λ 都小於 1，夠用。
    pub fn poisson(&mut self, lambda: f64) -> u32 {
        if lambda <= 0.0 || lambda.is_nan() {
            return 0;
        }
        let limit = libm::exp(-lambda.min(30.0));
        let mut count = 0u32;
        let mut product = self.next_f64();
        while product > limit {
            count += 1;
            product *= self.next_f64();
        }
        count
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 同種子同串流結果相同() {
        let mut a = SimRng::new(42, 0);
        let mut b = SimRng::new(42, 0);
        for _ in 0..1000 {
            assert_eq!(a.next_u64(), b.next_u64());
        }
    }

    #[test]
    fn 不同串流互相獨立() {
        let mut a = SimRng::new(42, 0);
        let mut b = SimRng::new(42, 1);
        let same = (0..100).filter(|_| a.next_u64() == b.next_u64()).count();
        assert_eq!(same, 0);
    }

    #[test]
    fn poisson_平均值接近_lambda() {
        for lambda in [0.10, 0.12, 0.30, 0.80] {
            let mut rng = SimRng::new(7, 0);
            let n = 200_000;
            let sum: u64 = (0..n).map(|_| u64::from(rng.poisson(lambda))).sum();
            let mean = sum as f64 / n as f64;
            assert!((mean - lambda).abs() < 0.01, "λ={lambda} 實測平均 {mean}");
        }
    }

    #[test]
    fn poisson_零或負值回傳零() {
        let mut rng = SimRng::new(1, 0);
        assert_eq!(rng.poisson(0.0), 0);
        assert_eq!(rng.poisson(-1.0), 0);
    }
}
