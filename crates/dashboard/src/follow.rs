//! 跟車模型（只給畫面動畫用；排隊數、放行數一律以後端為準）。
//!
//! 採 IDM（Intelligent Driver Model）：Treiber, Hennecke & Helbing, "Congested traffic states in
//! empirical observations and microscopic simulations", Phys. Rev. E 62, 1805 (2000)。
//!
//! 加速度 `a_idm = a * [1 - (v/v0)^4 - (s*/gap)^2]`，
//! 期望間距 `s* = s0 + v*T + v*Δv / (2*sqrt(a*b))`。
//!
//! 參數出處（單位換算：車長 18 px ≈ 4.5 m，所以 1 m ≈ 4 px）：
//! - `s0` 的量級（約 2 m）：取 traffic-simulation.de 對 IDM 小客車的預設值（Treiber 與 Kesting）。
//! - `T = 0.8 s`、`a = 3.0 m/s²`：**為了追上後端的放行節奏調過**。後端每 2 秒放行一輛，
//!   原本 T = 1.5、a = 2.0 的跟車間隔約 2.2 秒，比後端慢，待放行會越積越多、畫面看起來卡住；
//!   現在自由流跟車間隔約 1.45 秒，不會慢於後端。
//! - `v0`（市區 54 km/h）、`b`（舒適減速 2.5 m/s²）、救護車參數、轉彎限速、
//!   `s0 = 5 px`（讓排隊車距剛好等於版面的 `PITCH`）、起步反應時間：**動畫用假設值**，沒有校準。
//!
//! 這個模組不碰瀏覽器 API，全部是純函式，方便在主機上寫測試。

use crate::world::{CAR_L, PITCH};

pub const PX_PER_M: f64 = 4.0;

/// IDM 參數（長度 px、時間 s）。
#[derive(Debug, Clone, Copy)]
pub struct Idm {
    /// 期望速度。
    pub v0: f64,
    /// 最大加速度。
    pub a: f64,
    /// 舒適減速度。
    pub b: f64,
    /// 期望時間間距。
    pub t: f64,
    /// 靜止時的最小淨間距（保險桿到保險桿）。
    pub s0: f64,
}

/// 一般車輛。
pub const CAR: Idm = Idm {
    v0: 15.0 * PX_PER_M,
    a: 3.0 * PX_PER_M,
    b: 2.5 * PX_PER_M,
    t: 0.8,
    s0: PITCH - CAR_L,
};

/// 救護車：動畫用假設值（90 km/h、4 m/s²），跟車時間間距縮短。
pub const AMBULANCE: Idm = Idm {
    v0: 25.0 * PX_PER_M,
    a: 4.0 * PX_PER_M,
    b: 3.0 * PX_PER_M,
    t: 1.0,
    s0: PITCH - CAR_L,
};

/// 路口內轉彎限速（約 25 km/h）：動畫用假設值。
pub const V_TURN: f64 = 9.0 * PX_PER_M;
/// 新到車從畫面邊緣進來的速度上限（約 50 km/h，略低於市區期望速度）：為了畫面調整。
pub const V_ARRIVE: f64 = 14.0 * PX_PER_M;
/// 緊急煞車的減速度上限（約 9 m/s²），IDM 在間距過小時不會超過它。
pub const B_MAX: f64 = 9.0 * PX_PER_M;

/// 硬性最小淨間距（px）：每幀強制，後車不得比「前車位置 − 車長 − 這個值」更靠前。
pub const HARD_GAP: f64 = 3.0;
/// 同車道前後兩台車中心距的硬下限。
pub const HARD_PITCH: f64 = CAR_L + HARD_GAP;

/// 後端回報放行後到畫面上車子起步的反應時間：動畫用假設值，依車號在 0.15–0.30 秒間變化。
/// 後端自己已經算過起步損失時間（放行開始後每車道第一台要等一個間隔），這裡只是讓起步不要整齊劃一。
pub fn react_first(id: u64) -> f64 {
    0.15 + 0.05 * (id % 4) as f64
}

/// 起步時加速度上升的速率上限（約 8 m/s³）：IDM 在前車一走就直接給滿加速度，
/// 畫面上看起來是瞬間彈出去；限制加速度的變化率，起步才有「踩油門」的過程。為了畫面調整。
pub const JERK_UP: f64 = 8.0 * PX_PER_M;
/// 煞車燈亮起的減速度門檻（約 1.5 m/s²）；為了畫面調整。
pub const BRAKE_ON: f64 = 1.5 * PX_PER_M;

/// 後車從靜止起、看到前車走開之後的反應時間（秒），依車號在 0.45–0.85 秒間變化：
/// 讓起步像波一樣由前往後傳，不是整排同時動。為了畫面調整，沒有校準。
pub fn react_follow(id: u64) -> f64 {
    0.45 + 0.1 * (id % 5) as f64
}

/// 靜止的後車「想走」的門檻：IDM 加速度超過最大加速度的這個比例才開始計反應時間。
pub const GO_FRAC: f64 = 0.15;

/// 前車要先離開停止位置多遠（px，約半個車身），後車才開始起步。
pub const START_TRIGGER: f64 = 10.0;

/// IDM 加速度。`gap` 是到前車的淨間距（沒有前車傳 `None`），`dv` ＝ 自己速度 − 前車速度。
pub fn accel(p: &Idm, v: f64, v0: f64, lead: Option<(f64, f64)>) -> f64 {
    let free = 1.0 - (v / v0.max(1.0)).powi(4);
    let inter = lead.map_or(0.0, |(gap, dv)| {
        let gap = gap.max(0.5);
        let s_star = p.s0 + (v * p.t + v * dv / (2.0 * (p.a * p.b).sqrt())).max(0.0);
        (s_star / gap).powi(2)
    });
    (p.a * (free - inter)).max(-B_MAX)
}

/// 一步積分：回傳 (新速度, 這一步前進的距離)。速度不倒退。畫面用 [`step_smooth`]，這個只給測試對照。
#[cfg(test)]
pub fn step(p: &Idm, v: f64, v0: f64, lead: Option<(f64, f64)>, dt: f64) -> (f64, f64) {
    let a = accel(p, v, v0, lead);
    let nv = (v + a * dt).max(0.0);
    // 梯形積分，避免煞停時往回走
    (nv, 0.5 * (v + nv) * dt)
}

/// 同 [`step`]，但加速度從 0 往上爬的速率不超過 [`JERK_UP`]（減速不限，安全優先）。
/// `acc` 是上一步的加速度；回傳 (新速度, 前進距離, 這一步的加速度)。
pub fn step_smooth(
    p: &Idm,
    v: f64,
    v0: f64,
    lead: Option<(f64, f64)>,
    dt: f64,
    acc: f64,
) -> (f64, f64, f64) {
    let a = accel(p, v, v0, lead).min(acc.max(0.0) + JERK_UP * dt);
    let nv = (v + a * dt).max(0.0);
    (nv, 0.5 * (v + nv) * dt, (nv - v) / dt.max(1e-9))
}

/// 新到的車進來時的速度：要來得及停在前車（或停止線）後面。
pub fn arrive_speed(free_gap: f64) -> f64 {
    V_ARRIVE.min((2.0 * CAR.b * free_gap.max(0.0)).sqrt() * 0.8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 靜止時最小間距剛好等於版面車距() {
        assert!((CAR.s0 + CAR_L - PITCH).abs() < 1e-9);
        // 前車靜止、間距等於 s0：加速度約為 0
        let a = accel(&CAR, 0.0, CAR.v0, Some((CAR.s0, 0.0)));
        assert!(a.abs() < 1e-9, "{a}");
        // 間距大於 s0：會往前
        assert!(accel(&CAR, 0.0, CAR.v0, Some((CAR.s0 * 3.0, 0.0))) > 0.0);
    }

    #[test]
    fn 自由路況從零加速到期望速度() {
        let (mut v, mut x) = (0.0, 0.0);
        for _ in 0..4000 {
            let (nv, dx) = step(&CAR, v, CAR.v0, None, 0.01);
            v = nv;
            x += dx;
        }
        assert!((v - CAR.v0).abs() < 1.0, "{v}");
        assert!(x > 0.0);
        // 起步加速度不超過 a
        assert!(accel(&CAR, 0.0, CAR.v0, None) <= CAR.a + 1e-9);
    }

    #[test]
    fn 前方靜止障礙會減速停下_不超過緊急減速度() {
        let (mut v, mut x) = (CAR.v0, 0.0);
        let wall = 300.0; // 障礙在 300 px 處
        for _ in 0..10_000 {
            let gap = wall - x - CAR_L;
            let (nv, dx) = step(&CAR, v, CAR.v0, Some((gap, v)), 0.005);
            assert!(accel(&CAR, v, CAR.v0, Some((gap, v))) >= -B_MAX - 1e-9);
            v = nv;
            x += dx;
        }
        assert!(v < 0.5, "{v}");
        assert!(wall - x - CAR_L > 0.0, "不能撞上：{}", wall - x - CAR_L);
    }

    #[test]
    fn 起步加速度上升有速率上限_且不超過最大加速度() {
        let (mut v, mut acc) = (0.0, 0.0);
        let dt = 1.0 / 60.0;
        let mut first_full = None;
        for i in 0..600 {
            let (nv, _, a) = step_smooth(&CAR, v, CAR.v0, None, dt, acc);
            assert!(a - acc <= JERK_UP * dt + 1e-6, "加速度跳升 {acc} → {a}");
            assert!(a <= CAR.a + 1e-6);
            if first_full.is_none() && a > CAR.a * 0.99 {
                first_full = Some(i);
            }
            v = nv;
            acc = a;
        }
        // 從 0 爬到滿加速度要花 a / jerk ＝ 0.375 秒，不是瞬間
        assert!(first_full.unwrap() as f64 * dt > 0.3);
    }

    #[test]
    fn 後車反應時間在範圍內() {
        for id in 0..20 {
            let r = react_follow(id);
            assert!((0.45..=0.85 + 1e-9).contains(&r), "{r}");
        }
    }

    #[test]
    fn 新到車速度來得及停() {
        assert!(arrive_speed(0.0) < 1e-9);
        assert!(arrive_speed(10_000.0) <= V_ARRIVE + 1e-9);
        let g = 40.0;
        let v = arrive_speed(g);
        assert!(v * v / (2.0 * CAR.b) <= g);
    }
}
