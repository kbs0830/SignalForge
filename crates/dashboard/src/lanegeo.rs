//! 車道幾何與駛離軌跡（純計算，不碰 Canvas，可在主機上測試）。
//!
//! 一律用「進口座標」：`lat` 是橫向偏移（駕駛右手邊為正），`s` 是離路口中心的距離（往外為正）。
//! 進口車道在 `lat > 0`（右手邊，台灣靠右行駛），出口車道在 `lat < 0`。
//! 車道編號 0 = 最內側（靠分隔島），越大越靠外側。

use signalforge_shared::Turn;

/// 路寬的一半（單側最多三條車道＋分隔帶＋路肩）。
pub const HALF_ROAD: f64 = 100.0;
/// 中央分隔帶的一半寬。救護車走這條帶子插到隊首。
pub const HALF_MEDIAN: f64 = 12.0;

/// 每來向實際車道數的上下限。
pub const MIN_LANES: usize = 1;
pub const MAX_LANES: usize = 3;

/// 單一車道的寬度：車道少時放寬一點，三條時剛好填滿路面。
pub fn lane_width(n: usize) -> f64 {
    match n {
        0 | 1 => 40.0,
        2 => 36.0,
        _ => (HALF_ROAD - HALF_MEDIAN) / 3.0,
    }
}

/// 第 `lane` 條車道的中心線（進口與出口對稱，出口取負值）。
pub fn lane_lat(n: usize, lane: usize) -> f64 {
    HALF_MEDIAN + lane_width(n) * (lane as f64 + 0.5)
}

/// 車道線（含分隔島側與最外側）的橫向位置：`0..=n`。
pub fn lane_edge(n: usize, i: usize) -> f64 {
    HALF_MEDIAN + lane_width(n) * i as f64
}

/// 車道用途：`(左轉, 直行, 右轉)`。
/// 1 條＝左直右共用；2 條＝0 左直、1 直右；3 條＝0 左、1 直、2 直右（與後端模型一致）。
pub fn lane_use(n: usize, lane: usize) -> (bool, bool, bool) {
    match (n.clamp(MIN_LANES, MAX_LANES), lane) {
        (1, _) => (true, true, true),
        (2, 0) => (true, true, false),
        (2, _) => (false, true, true),
        (_, 0) => (true, false, false),
        (_, 1) => (false, true, false),
        _ => (false, true, true),
    }
}

const BEZIER_K: f64 = 0.5523;
const SEGMENTS: usize = 24;
/// 駛離終點（離路口中心的距離，已在畫面外）。
const FAR: f64 = 620.0;
/// 右轉小弧線的半徑。
const RIGHT_R: f64 = 36.0;
/// 左轉從這個 `s` 開始轉彎，終點在對側出口車道。
const LEFT_START_S: f64 = 92.0;
/// 左轉弧線終點離中心的橫向距離（接近路口邊緣）。
const LEFT_END_LAT: f64 = 92.0;

/// 駛離軌跡：折線取樣，用累積距離查位置與車頭方向。
#[derive(Debug, Clone)]
pub struct Path {
    pts: Vec<(f64, f64)>,
    cum: Vec<f64>,
    /// 轉彎弧線開始與結束的累積距離；直行時兩者都是總長。
    pub arc_start: f64,
    pub arc_end: f64,
}

impl Path {
    /// 從 `(lane_lat, s0)` 出發、依 `turn` 通過路口的軌跡。
    /// - 直行：沿同一條線開出去（出口車道與進口車道同編號）。
    /// - 右轉：小弧線轉進右手邊路口的**最外側**出口車道。
    /// - 左轉：大弧線轉進左手邊路口的最內側出口車道。
    pub fn build(n: usize, lane: usize, turn: Turn, s0: f64) -> Self {
        let n = n.clamp(MIN_LANES, MAX_LANES);
        let lane = lane.min(n - 1);
        let l = lane_lat(n, lane);
        let mut pts = vec![(l, s0)];
        let (arc_start_idx, arc_end_idx);
        match turn {
            Turn::Straight => {
                pts.push((l, -FAR));
                arc_start_idx = pts.len() - 1;
                arc_end_idx = arc_start_idx;
            }
            Turn::Right => {
                let c_out = lane_lat(n, n - 1);
                let s_e = (c_out + RIGHT_R).min(s0);
                let p3 = (l + RIGHT_R, c_out);
                push_line(&mut pts, (l, s_e));
                arc_start_idx = pts.len() - 1;
                let p0 = (l, s_e);
                let p1 = (l, s_e - BEZIER_K * (s_e - p3.1));
                let p2 = (p3.0 - BEZIER_K * (p3.0 - l), p3.1);
                push_bezier(&mut pts, p0, p1, p2, p3);
                arc_end_idx = pts.len() - 1;
                pts.push((FAR, c_out));
            }
            Turn::Left => {
                let c_out = lane_lat(n, 0);
                let s_e = LEFT_START_S.min(s0);
                let p3 = (-LEFT_END_LAT, -c_out);
                push_line(&mut pts, (l, s_e));
                arc_start_idx = pts.len() - 1;
                let p0 = (l, s_e);
                let p1 = (l, s_e - BEZIER_K * (s_e - p3.1));
                let p2 = (p3.0 + BEZIER_K * (l - p3.0), p3.1);
                push_bezier(&mut pts, p0, p1, p2, p3);
                arc_end_idx = pts.len() - 1;
                pts.push((-FAR, -c_out));
            }
        }
        let mut cum = Vec::with_capacity(pts.len());
        let mut acc = 0.0;
        cum.push(0.0);
        for w in pts.windows(2) {
            acc += (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1);
            cum.push(acc);
        }
        Self {
            arc_start: cum[arc_start_idx],
            arc_end: cum[arc_end_idx],
            pts,
            cum,
        }
    }

    pub fn total(&self) -> f64 {
        *self.cum.last().unwrap_or(&0.0)
    }

    /// 累積距離 `d` 處的 `(lat, s, 車頭旋轉角)`。旋轉角是畫車用的：車頭預設朝 `-s`（角度 0），
    /// 往右轉（`+lat`）為正。
    pub fn at(&self, d: f64) -> (f64, f64, f64) {
        let d = d.clamp(0.0, self.total());
        let i = match self.cum.binary_search_by(|c| c.total_cmp(&d)) {
            Ok(i) => i.min(self.pts.len() - 2),
            Err(i) => i.saturating_sub(1).min(self.pts.len() - 2),
        };
        let (a, b) = (self.pts[i], self.pts[i + 1]);
        let seg = (self.cum[i + 1] - self.cum[i]).max(1e-9);
        let t = ((d - self.cum[i]) / seg).clamp(0.0, 1.0);
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        (a.0 + dx * t, a.1 + dy * t, dx.atan2(-dy))
    }
}

fn push_line(pts: &mut Vec<(f64, f64)>, p: (f64, f64)) {
    if pts
        .last()
        .is_none_or(|q| (q.0 - p.0).hypot(q.1 - p.1) > 0.01)
    {
        pts.push(p);
    }
}

fn push_bezier(
    pts: &mut Vec<(f64, f64)>,
    p0: (f64, f64),
    p1: (f64, f64),
    p2: (f64, f64),
    p3: (f64, f64),
) {
    for i in 1..=SEGMENTS {
        let t = i as f64 / SEGMENTS as f64;
        let u = 1.0 - t;
        let (b0, b1, b2, b3) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
        pts.push((
            b0 * p0.0 + b1 * p1.0 + b2 * p2.0 + b3 * p3.0,
            b0 * p0.1 + b1 * p1.1 + b2 * p2.1 + b3 * p3.1,
        ));
    }
}

/// 把角度差正規化到 `-PI..PI`（測試用）。
#[cfg(test)]
fn wrap(a: f64) -> f64 {
    use std::f64::consts::PI;
    (a + PI).rem_euclid(2.0 * PI) - PI
}

#[cfg(test)]
mod tests {
    use std::f64::consts::PI;

    use super::*;

    #[test]
    fn 車道用途與後端模型一致() {
        assert_eq!(lane_use(1, 0), (true, true, true));
        assert_eq!(lane_use(2, 0), (true, true, false));
        assert_eq!(lane_use(2, 1), (false, true, true));
        assert_eq!(lane_use(3, 0), (true, false, false));
        assert_eq!(lane_use(3, 1), (false, true, false));
        assert_eq!(lane_use(3, 2), (false, true, true));
    }

    #[test]
    fn 三條車道放得進路面且車不重疊() {
        for n in 1..=3 {
            let last = lane_lat(n, n - 1) + lane_width(n) / 2.0;
            assert!(last <= HALF_ROAD + 1e-9, "n={n} {last}");
            for i in 1..n {
                // 相鄰車道中心距大於車寬
                assert!(lane_lat(n, i) - lane_lat(n, i - 1) > 20.0 + 6.0, "n={n}");
            }
            // 最內側車道不碰到分隔帶
            assert!(lane_lat(n, 0) - 10.0 > HALF_MEDIAN);
        }
    }

    #[test]
    fn 直行沿原車道開出() {
        let p = Path::build(3, 1, Turn::Straight, 160.0);
        let (lat, s, ang) = p.at(0.0);
        assert!((lat - lane_lat(3, 1)).abs() < 1e-9 && (s - 160.0).abs() < 1e-9);
        assert!(ang.abs() < 1e-9);
        let (lat, s, _) = p.at(p.total());
        assert!((lat - lane_lat(3, 1)).abs() < 1e-9 && s <= -FAR + 1e-6);
        assert_eq!(p.arc_start, p.arc_end);
    }

    #[test]
    fn 右轉進右手邊路口的外側出口車道() {
        for n in 1..=3 {
            let lane = n - 1;
            let p = Path::build(n, lane, Turn::Right, 160.0);
            let (lat, s, ang) = p.at(p.total());
            // 終點：往 +lat 開、橫向落在最外側出口車道（右手邊 = +s）
            assert!(lat >= FAR - 1e-6, "n={n} {lat}");
            assert!((s - lane_lat(n, n - 1)).abs() < 1e-6, "n={n} {s}");
            assert!((wrap(ang - PI / 2.0)).abs() < 1e-6, "{ang}");
            // 轉彎區間內位置連續、航向單調變化
            let mut last = p.at(p.arc_start).2;
            let mut d = p.arc_start;
            while d < p.arc_end {
                d += 1.0;
                let a = p.at(d.min(p.arc_end)).2;
                assert!(a >= last - 1e-9, "航向不應倒退");
                last = a;
            }
        }
    }

    #[test]
    fn 左轉進左手邊路口的內側出口車道() {
        for n in 1..=3 {
            let p = Path::build(n, 0, Turn::Left, 160.0);
            let (lat, s, ang) = p.at(p.total());
            assert!(lat <= -FAR + 1e-6, "n={n} {lat}");
            assert!((s + lane_lat(n, 0)).abs() < 1e-6, "n={n} {s}");
            assert!((wrap(ang + PI / 2.0)).abs() < 1e-6, "{ang}");
            // 左轉弧線比右轉長（大弧線）
            let r = Path::build(n, n - 1, Turn::Right, 160.0);
            assert!(p.arc_end - p.arc_start > 2.0 * (r.arc_end - r.arc_start));
        }
    }

    #[test]
    fn 軌跡平順無跳點() {
        for turn in Turn::ALL {
            let p = Path::build(3, 2, turn, 158.0);
            let mut prev = p.at(0.0);
            let mut d = 0.0;
            while d < p.total() {
                d += 0.5;
                let cur = p.at(d);
                let step = (cur.0 - prev.0).hypot(cur.1 - prev.1);
                assert!(step < 0.6, "{turn:?} d={d} 跳 {step}");
                assert!(wrap(cur.2 - prev.2).abs() < 0.2, "{turn:?} 航向突變");
                prev = cur;
            }
        }
    }
}
