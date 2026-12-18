//! 場景的世界座標與車輛軌跡（俯視圖，北在上，y 軸向下）。
//!
//! 只畫一個路口 W 的「本地座標」，東側路口 E 是它繞整張圖中心轉 180 度（點對稱）：
//! E 的 `Eb` 來向在本地座標就是 W 的 `Wb` 幾何（從連接段來），E 的 `Wb` 對應 `Eb`（4 車道、從外面來），
//! 去向的西與東對調；平面側車道、下匝道、車道編號（0＝行車方向最左）都不變。
//! 這個對應有測試對照 `shared::geo` 的車道表，車道數與用途不在這裡另外寫死。
//!
//! 照交通局圖面調整車道後兩個路口**不再完全對稱**：W.Eb 有 5 條（3 直 2 右）、E.Wb 只有 4 條全直行，
//! 所以 E 的來向用本地座標前 4 條車道；E 看不到的第 5 條車道與機車道只畫在 W 那一側（見 [`local_lanes`]）。

use std::f64::consts::{FRAC_PI_2, PI};

use signalforge_shared::geo::{Arm, Dest, Junction, lane_dests};

pub const WORLD_W: f64 = 1200.0;
pub const WORLD_TOP: f64 = 160.0;
pub const WORLD_BOTTOM: f64 = 880.0;
pub const WORLD_H: f64 = WORLD_BOTTOM - WORLD_TOP;

/// 車道寬、平面側車道與下匝道之間的間隔、中正一路兩向之間的分向帶。
pub const LW: f64 = 14.0;
pub const GAP: f64 = 18.0;
pub const MED: f64 = 8.0;
/// 中正一路中線的 y，W 路口中心的 x，點對稱中心。
pub const ROAD_Y: f64 = 520.0;
pub const XW: f64 = 330.0;
pub const CX: f64 = 600.0;
pub const CY: f64 = 520.0;
/// 路口方框（本地座標）。
pub const BOX_HW: f64 = 58.0;
pub const BOX_HH: f64 = 60.0;
/// 方框南緣離中線的距離：W.Eb 有 5 條車道（外加機車道），方框南緣比北緣多留 24 px。
pub const BOX_HB: f64 = 84.0;
pub const BOX_L: f64 = XW - BOX_HW;
pub const BOX_R: f64 = XW + BOX_HW;
pub const BOX_T: f64 = ROAD_Y - BOX_HH;
pub const BOX_B: f64 = ROAD_Y + BOX_HB;
/// 機車道（只畫、不模擬）的寬度，緊貼 W.Eb 最外側車道的外緣。
pub const MOTO_W: f64 = 10.0;
/// 各來向停止線的位置（北來向是 y，東行是 x，西行是 x）。
pub const N_STOP: f64 = BOX_T - 14.0;
pub const EB_STOP: f64 = BOX_L - 14.0;
pub const WB_STOP: f64 = BOX_R + 14.0;
pub const XWALK: f64 = 12.0;
/// 連接段在本地座標的起點（路口方框外側）。
pub const LINK_START: f64 = BOX_R + 12.0;

pub const CAR_L: f64 = 18.0;
pub const CAR_W: f64 = 8.0;
/// 排隊時相鄰兩台車的中心距；隊首車中心離停止線的距離。
pub const PITCH: f64 = 23.0;
pub const SLOT0: f64 = 12.0;

/// 通往南邊的出口車道 x：平面道路 3 條（由東到西）、上國道 2 條（由西到東）。
pub const SURF_X: [f64; 3] = [XW - 16.0, XW - 30.0, XW - 44.0];
pub const ONR_X: [f64; 2] = [XW + 16.0, XW + 30.0];

/// 本地座標下，路口 `j`（W 或 E）某個來向各車道的去向（E 的去向已換成本地座標：西與東對調）。
/// 畫車道箭頭、導引線用這個，才不會把 W 的 5 條 W.Eb 車道畫到 E 的 4 條 E.Wb 上。
pub fn local_lanes(j: Junction, local: Arm) -> Vec<Vec<Dest>> {
    let f = Frame::of(j);
    lane_dests(j, f.arm(local))
        .iter()
        .map(|ds| ds.iter().map(|&d| f.dest(d)).collect())
        .collect()
}

/// 路口座標轉換：W 是本地座標，E 是點對稱。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame {
    pub rot: bool,
}

impl Frame {
    pub const fn of(j: Junction) -> Self {
        Self {
            rot: matches!(j, Junction::E),
        }
    }

    pub fn pt(self, (x, y): (f64, f64)) -> (f64, f64) {
        if self.rot {
            (2.0 * CX - x, 2.0 * CY - y)
        } else {
            (x, y)
        }
    }

    pub fn heading(self, h: f64) -> f64 {
        if self.rot { h + PI } else { h }
    }

    /// 路口自己的來向 → 本地座標的來向。
    pub const fn arm(self, arm: Arm) -> Arm {
        match (self.rot, arm) {
            (true, Arm::Eb) => Arm::Wb,
            (true, Arm::Wb) => Arm::Eb,
            _ => arm,
        }
    }

    /// 路口自己的去向 → 本地座標的去向（西與東對調，是自己的反函數）。
    pub const fn dest(self, d: Dest) -> Dest {
        match (self.rot, d) {
            (true, Dest::West) => Dest::East,
            (true, Dest::East) => Dest::West,
            _ => d,
        }
    }
}

/// 中正一路東行第 `l` 車道的 y（0＝最靠分向帶）。
pub fn y_eb(l: usize) -> f64 {
    ROAD_Y + MED / 2.0 + (l as f64 + 0.5) * LW
}

/// 中正一路西行第 `l` 車道的 y。
pub fn y_wb(l: usize) -> f64 {
    ROAD_Y - MED / 2.0 - (l as f64 + 0.5) * LW
}

/// 本地座標下，這個來向第 `lane` 車道的橫向座標（北來向是 x，東西向是 y）。
pub fn lane_lat(arm: Arm, lane: usize) -> f64 {
    match arm {
        Arm::Frontage => XW - GAP / 2.0 - (lane as f64 + 0.5) * LW,
        Arm::OffRamp => XW + GAP / 2.0 + (2.5 - lane as f64) * LW,
        Arm::Eb => y_eb(lane),
        Arm::Wb => y_wb(lane),
    }
}

/// 來向可排隊的長度（停止線往後）。下匝道的排隊沿匝道走到國道橋面邊緣（直線段再接彎道），
/// 剛好放得下改善後的停等區容量（每車道 18 台）。
pub const fn arm_len(arm: Arm) -> f64 {
    match arm {
        Arm::OffRamp => 416.0,
        Arm::Frontage => 216.0,
        Arm::Eb => 228.0,
        // 連接段來向：畫 16 台，超過的併進「+N」數字牌。後端每車道容量是 18 台（120 m ÷ 6.5 m，假設值），
        // 18 × PITCH 剛好填滿兩路口方框之間的連接段；試過畫滿 18 台（404），隊尾會頂到上游路口的方框，
        // 連接段上的車找不到位置停，被逾時收掉（矩陣「逾時」最多 13 台），所以維持 376
        Arm::Wb => 376.0,
    }
}

/// 新到的車出現的位置（離停止線的距離）：可見道路邊緣再往外一小段，車子從畫面外開進來。
/// 連接段來向（Wb）的遠端是上游路口的出口，不在畫面邊緣，仍取排隊長度外一小段。
pub fn spawn_s(arm: Arm) -> f64 {
    match arm {
        // 下匝道：從國道橋面底下開出來（沿橋面端點的切線再往外，各車道的出生點都在畫面頂端之外）
        Arm::OffRamp => RAMP_S0 + ramp_curve().len + 150.0,
        Arm::Frontage => N_STOP - (WORLD_TOP - 26.0),
        Arm::Eb => EB_STOP + 26.0,
        Arm::Wb => arm_len(Arm::Wb) + 28.0,
    }
}

// ---------------------------------------------------------------- 下匝道的彎道

/// 下匝道中心線的貝茲曲線（與 `draw::paint_roads` 畫的路面同一條）：從直線段頂端
/// （本地座標 `(XW+30, 244)`）彎向右上，在國道橋面邊緣（x≈540）與橋面相接。
pub const RAMP_BEZIER: [(f64, f64); 4] = [
    (XW + 30.0, 244.0),
    (XW + 30.0, 190.0),
    (470.0, 176.0),
    (556.0, 164.0),
];
/// 下匝道中心線的橫向座標（中間那條車道）。
pub const RAMP_AXIS_X: f64 = XW + 30.0;
/// 下匝道直線段的長度：離停止線這麼遠（`s`）以內是直的，之後沿彎道。
pub const RAMP_S0: f64 = N_STOP - RAMP_BEZIER[0].1;

/// 下匝道彎道的取樣表：每個取樣點是（離彎道起點的弧長、x、y、行駛方向的單位向量、行駛方向的角度）。
pub struct RampCurve {
    pts: Vec<(f64, f64, f64, f64, f64, f64)>,
    /// 彎道全長。
    pub len: f64,
}

fn bezier_at(t: f64) -> ((f64, f64), (f64, f64)) {
    let p = RAMP_BEZIER;
    let u = 1.0 - t;
    let (b0, b1, b2, b3) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
    let pos = (
        b0 * p[0].0 + b1 * p[1].0 + b2 * p[2].0 + b3 * p[3].0,
        b0 * p[0].1 + b1 * p[1].1 + b2 * p[2].1 + b3 * p[3].1,
    );
    let (d0, d1, d2) = (3.0 * u * u, 6.0 * u * t, 3.0 * t * t);
    let tan = (
        d0 * (p[1].0 - p[0].0) + d1 * (p[2].0 - p[1].0) + d2 * (p[3].0 - p[2].0),
        d0 * (p[1].1 - p[0].1) + d1 * (p[2].1 - p[1].1) + d2 * (p[3].1 - p[2].1),
    );
    (pos, tan)
}

/// 彎道取樣表（算一次）。
pub fn ramp_curve() -> &'static RampCurve {
    static CURVE: std::sync::OnceLock<RampCurve> = std::sync::OnceLock::new();
    CURVE.get_or_init(|| {
        const N: usize = 240;
        let mut pts = Vec::with_capacity(N + 1);
        let mut acc = 0.0;
        let mut prev = bezier_at(0.0).0;
        for i in 0..=N {
            let (pos, tan) = bezier_at(i as f64 / N as f64);
            acc += (pos.0 - prev.0).hypot(pos.1 - prev.1);
            prev = pos;
            // 車從橋面往停止線開：行駛方向與貝茲曲線的方向相反
            let n = tan.0.hypot(tan.1).max(1e-9);
            let (dx, dy) = (-tan.0 / n, -tan.1 / n);
            pts.push((acc, pos.0, pos.1, dx, dy, dy.atan2(dx)));
        }
        RampCurve { len: acc, pts }
    })
}

impl RampCurve {
    /// 在偏離中心線 `off`（正＝車道 0 那一側）的車道上，離彎道起點 `rel` 處的位置與行駛方向。
    ///
    /// 偏離中心線的車道在彎道上走的路程和中心線不一樣長（內側短、外側長），
    /// 所以 `rel` 是沿「這條車道自己」量的距離：這樣不論哪條車道，相鄰兩個車位的實際距離都一樣。
    /// 超出橋面端點的部分沿端點的切線延伸。
    fn lane_at(&self, rel: f64, off: f64) -> (f64, f64, f64, f64) {
        let h0 = self.pts[0].5;
        // 車道自己的弧長：u − off·(航向變化)；off·h' < 1（曲率半徑大於偏移量）所以單調遞增
        let along = |p: &(f64, f64, f64, f64, f64, f64)| p.0 - off * (p.5 - h0);
        let last = self.pts[self.pts.len() - 1];
        let end = along(&last);
        let place = |p: &(f64, f64, f64, f64, f64, f64), e: f64| {
            // 路面法線：行駛方向 (dx, dy) 往 (dy, −dx) 偏
            (
                p.1 + p.4 * off - p.3 * e,
                p.2 - p.3 * off - p.4 * e,
                p.3,
                p.4,
            )
        };
        if rel >= end {
            // 橋面端點之外（在橋面底下，新車從這裡開進來）：沿端點的切線往外延伸
            return place(&last, rel - end);
        }
        if rel <= 0.0 {
            return place(&self.pts[0], rel);
        }
        let i = self
            .pts
            .partition_point(|p| along(p) < rel)
            .clamp(1, self.pts.len() - 1);
        let (a, b) = (self.pts[i - 1], self.pts[i]);
        let t = ((rel - along(&a)) / (along(&b) - along(&a)).max(1e-9)).clamp(0.0, 1.0);
        let mix = (
            a.0 + (b.0 - a.0) * t,
            a.1 + (b.1 - a.1) * t,
            a.2 + (b.2 - a.2) * t,
            a.3 + (b.3 - a.3) * t,
            a.4 + (b.4 - a.4) * t,
            a.5 + (b.5 - a.5) * t,
        );
        let n = mix.3.hypot(mix.4).max(1e-9);
        place(&(mix.0, mix.1, mix.2, mix.3 / n, mix.4 / n, mix.5), 0.0)
    }
}

/// 排隊車（任一來向）在本地座標的位置與朝向：離停止線 `s`、橫向座標 `lat`。
/// 下匝道超過直線段後沿彎道走（橫向位移改成沿路面法線），其餘來向都是直的。
pub fn queue_xy(arm: Arm, lat: f64, s: f64) -> (f64, f64, f64) {
    match arm {
        Arm::OffRamp if s > RAMP_S0 => {
            let (x, y, dx, dy) = ramp_curve().lane_at(s - RAMP_S0, lat - RAMP_AXIS_X);
            (x, y, dy.atan2(dx))
        }
        Arm::Frontage | Arm::OffRamp => (lat, N_STOP - s, FRAC_PI_2),
        Arm::Eb => (EB_STOP - s, lat, 0.0),
        Arm::Wb => (WB_STOP + s, lat, PI),
    }
}

/// 下匝道停等區的末端（離停止線的距離 `s`）：每車道可停 `cap` 台，車位以 `PITCH` 排。
pub fn ramp_storage_end_s(cap: u32) -> f64 {
    SLOT0 - PITCH / 2.0 + f64::from(cap) * PITCH
}

/// 救護車接近階段的起點（離停止線的距離）：路線在畫面上的起點。
/// 下匝道是匝道從橋面底下露出來的地方，其餘來向是畫面邊緣的出生點。
pub fn approach_from_s(arm: Arm) -> f64 {
    match arm {
        Arm::OffRamp => RAMP_S0 + ramp_curve().len + 10.0,
        _ => spawn_s(arm),
    }
}

/// 一條車道最多實體化幾台車（再多只顯示「+N」）。
pub fn lane_cap(arm: Arm) -> usize {
    (((arm_len(arm) - SLOT0) / PITCH).floor() as usize) + 1
}

pub fn slot_s(k: usize) -> f64 {
    SLOT0 + k as f64 * PITCH
}

/// 本地座標：離停止線 `s`（往後為正）的車道上的點。
#[cfg(test)]
pub fn queue_pt(arm: Arm, lane: usize, s: f64) -> (f64, f64) {
    let lat = lane_lat(arm, lane);
    match arm {
        Arm::Frontage | Arm::OffRamp => (lat, N_STOP - s),
        Arm::Eb => (EB_STOP - s, lat),
        Arm::Wb => (WB_STOP + s, lat),
    }
}

/// 把世界座標反推成「離停止線 s、橫向座標」（本地座標）。
pub fn to_queue_coords(arm: Arm, (x, y): (f64, f64)) -> (f64, f64) {
    match arm {
        Arm::Frontage | Arm::OffRamp => (N_STOP - y, x),
        Arm::Eb => (EB_STOP - x, y),
        Arm::Wb => (x - WB_STOP, y),
    }
}

/// 排隊車的朝向（本地座標）。
pub const fn arm_heading(arm: Arm) -> f64 {
    match arm {
        Arm::Frontage | Arm::OffRamp => FRAC_PI_2,
        Arm::Eb => 0.0,
        Arm::Wb => PI,
    }
}

/// 轉向：-1 左轉、0 直行、1 右轉（本地座標；只用來打方向燈）。
pub fn turn_of(arm: Arm, dest: Dest) -> i8 {
    match (arm, dest) {
        (Arm::Frontage | Arm::OffRamp, Dest::West) => 1,
        // 下匝道直左車道的左轉（往連接段方向匯入中正一路）
        (Arm::OffRamp, Dest::East) => -1,
        (Arm::Eb, Dest::Surface) => 1,
        (Arm::Wb, Dest::Surface) => -1,
        _ => 0,
    }
}

/// 這個動線離開路口後是不是進連接段（本地座標：東行來向往東）。
pub fn enters_link(arm: Arm, dest: Dest) -> bool {
    matches!(arm, Arm::Eb | Arm::OffRamp) && dest == Dest::East
}

// ---------------------------------------------------------------- 軌跡

/// 一條駛離軌跡：折線＋累計長度，可依距離取位置與朝向。
#[derive(Debug, Clone)]
pub struct Path {
    pub pts: Vec<(f64, f64)>,
    cum: Vec<f64>,
    pub len: f64,
    /// 轉彎結束的距離（之後不再打方向燈）。
    pub turn_end: f64,
    /// 軌跡編號（來向、車道、去向、配置），讓兩條軌跡的衝突關係可以快取。
    pub key: u32,
    /// 下匝道的軌跡：起點往回（`d < 0`）要沿匝道的彎道延伸，這是車道的橫向座標；其餘軌跡是 `None`。
    ramp_lat: Option<f64>,
}

impl Path {
    fn new(pts: Vec<(f64, f64)>, turn_end_frac: f64) -> Self {
        let mut cum = Vec::with_capacity(pts.len());
        let mut acc = 0.0;
        cum.push(0.0);
        for w in pts.windows(2) {
            acc += (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1);
            cum.push(acc);
        }
        Self {
            pts,
            cum,
            len: acc,
            turn_end: acc * turn_end_frac,
            key: 0,
            ramp_lat: None,
        }
    }

    /// 距離 `d` 處的位置與朝向（`d` 超出範圍時夾在兩端）。
    pub fn at(&self, d: f64) -> (f64, f64, f64) {
        let d = d.clamp(0.0, self.len);
        let i = match self.cum.binary_search_by(|c| c.total_cmp(&d)) {
            Ok(i) => i.min(self.pts.len() - 2),
            Err(i) => i.saturating_sub(1).min(self.pts.len() - 2),
        };
        let (a, b) = (self.pts[i], self.pts[i + 1]);
        let seg = (self.cum[i + 1] - self.cum[i]).max(1e-9);
        let t = ((d - self.cum[i]) / seg).clamp(0.0, 1.0);
        (
            a.0 + (b.0 - a.0) * t,
            a.1 + (b.1 - a.1) * t,
            (b.1 - a.1).atan2(b.0 - a.0),
        )
    }
}

impl Path {
    /// 同 `at`，但 `d < 0`（還在起點後面的車道上）時沿車道往回延伸，不夾在起點
    /// （下匝道沿它的彎道，其餘沿第一段的直線）。
    pub fn at_ext(&self, d: f64) -> (f64, f64, f64) {
        if d >= 0.0 {
            return self.at(d);
        }
        if let Some(lat) = self.ramp_lat {
            return queue_xy(Arm::OffRamp, lat, SLOT0 - d);
        }
        let (x, y, h) = self.at(0.0);
        (x + d * h.cos(), y + d * h.sin(), h)
    }
}

struct Builder {
    pts: Vec<(f64, f64)>,
}

impl Builder {
    fn start(p: (f64, f64)) -> Self {
        Self { pts: vec![p] }
    }

    fn last(&self) -> (f64, f64) {
        *self.pts.last().unwrap_or(&(0.0, 0.0))
    }

    /// 目前折線的長度。
    fn length(&self) -> f64 {
        self.pts
            .windows(2)
            .map(|w| (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1))
            .sum()
    }

    fn line(&mut self, p: (f64, f64)) -> &mut Self {
        self.pts.push(p);
        self
    }

    fn quad(&mut self, c: (f64, f64), p: (f64, f64)) -> &mut Self {
        let a = self.last();
        const N: usize = 14;
        for i in 1..=N {
            let t = i as f64 / N as f64;
            let u = 1.0 - t;
            self.pts.push((
                u * u * a.0 + 2.0 * u * t * c.0 + t * t * p.0,
                u * u * a.1 + 2.0 * u * t * c.1 + t * t * p.1,
            ));
        }
        self
    }

    fn cubic(&mut self, c1: (f64, f64), c2: (f64, f64), p: (f64, f64)) -> &mut Self {
        let a = self.last();
        const N: usize = 18;
        for i in 1..=N {
            let t = i as f64 / N as f64;
            let u = 1.0 - t;
            let (b0, b1, b2, b3) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
            self.pts.push((
                b0 * a.0 + b1 * c1.0 + b2 * c2.0 + b3 * p.0,
                b0 * a.1 + b1 * c1.1 + b2 * c2.1 + b3 * p.1,
            ));
        }
        self
    }
}

/// 右轉匯入段長度：改善前短、改善後長（「增加匯入長度」）。
pub const fn merge_len(after: bool) -> f64 {
    if after { 150.0 } else { 50.0 }
}

/// 匯入段（第 4 條西行車道）的起點 x（本地座標）：右轉車從這裡開始往中間併入。
pub const fn merge_taper_start_x(after: bool) -> f64 {
    EB_STOP - merge_len(after) + 30.0
}

/// 右轉往西的軌跡終點 x（本地座標）。比直行車（Wb 來向往西）的終點（-30）多開 2 px：
/// 兩條終點相同的軌跡會被 `scene::find_lead` 當成「併進同一條出口車道」互排先後，
/// 但右轉車與直行車從不同時相放行、開進同一條車道只靠幾何前車偵測就夠；
/// 不讓它們互排先後，方框中間的直行車才不會被右轉車擋住（問題紀錄 #46）。
/// 右轉車之間（匯入車道併進隔壁車道的兩股）終點相同，照舊互排先後。
pub const RIGHT_EXIT_X: f64 = -32.0;

/// 右轉往西（本地座標）的接收車道（`y_wb` 的編號，0＝最靠分向帶，3＝最靠路緣的匯入車道）。
///
/// 所有能右轉往西的來向車道（平面側車道、下匝道）依車道中心的 x 由西到東排，第 `i` 條接到
/// 西行第 `3 − i` 車道：最西邊（轉彎半徑最小）的接最靠路緣的那條，越東邊的越往分向帶那邊，
/// 彼此平行、不交叉。W 路口目前有 4 條（平面側 L3、L2，下匝道 L2、L1）剛好對到 4 條；
/// E 路口是點對稱，本地座標下同一張表。
pub fn right_target_lane(arm: Arm, lane: usize) -> usize {
    let mut srcs: Vec<(f64, Arm, usize)> = Vec::new();
    for a in [Arm::Frontage, Arm::OffRamp] {
        for (l, ds) in lane_dests(Junction::W, a).iter().enumerate() {
            if ds.contains(&Dest::West) {
                srcs.push((lane_lat(a, l), a, l));
            }
        }
    }
    srcs.sort_by(|a, b| a.0.total_cmp(&b.0));
    let i = srcs
        .iter()
        .position(|&(_, a, l)| a == arm && l == lane)
        .unwrap_or(0);
    3 - i.min(3)
}

/// 進連接段的軌跡接到連接段的哪一條車道（0＝最靠分向帶）。中正一路東行三條直行車道照原來的位置進連接段
/// （0、1、2；多出來的車道不是直行）。下匝道直左進來的車接到內側直行車道（1），不擠進最左邊那一道。
/// 不能全部擠進 1、2：三條車道的車流進兩條連接段車道，畫面上的連接段會塞，對岸路口的到達接不上。
pub fn link_lane(arm: Arm, lane: usize) -> usize {
    match arm {
        Arm::OffRamp => 1,
        _ => lane.min(2),
    }
}

/// 某來向、車道、去向的駛離軌跡（本地座標）。`arm`、`dest` 都是本地座標下的值。
/// 起點是隊首車中心，終點是離開畫面或連接段起點。
pub fn build_path(arm: Arm, lane: usize, dest: Dest, after: bool) -> Path {
    let la = lane_lat(arm, lane);
    let mut turn_end = 0.5;
    // 轉彎結束的絕對距離（有就優先於 `turn_end` 的比例）
    let mut turn_end_dist: Option<f64> = None;
    let mut b;
    match arm {
        Arm::Frontage | Arm::OffRamp => {
            let xa = la;
            b = Builder::start((xa, N_STOP - SLOT0));
            match dest {
                Dest::Surface | Dest::OnRamp => {
                    b.line((xa, BOX_T));
                    let on_ramp = dest == Dest::OnRamp;
                    // 出口車道的順序要和進口車道一致（不交叉）：Frontage 的車道 0 在最東側（x 最大），
                    // 要接到最東側的上匝道車道（ONR_X 的第 2 條），車道 1 接內側那條。
                    // 順序反了，兩條軌跡在方框中央交叉，兩邊的車互相當前車、越積越多
                    let xe = if on_ramp {
                        ONR_X[1 - lane.min(1)]
                    } else {
                        SURF_X[lane.min(2)]
                    };
                    b.cubic((xa, ROAD_Y), (xe, ROAD_Y), (xe, BOX_B + 18.0));
                    if on_ramp {
                        // 上匝道的路面（`draw::paint_roads`）是一條 34 px 寬、兩車道的帶子，中心線從
                        // (XW + 23, BOX_B + 50) 彎向 (572, 910)。兩條車道各自離中心線 ±7 px，一路平行開出畫面，
                        // 不併成同一個終點：併成一點的話，兩條車道的車在畫面裡要拉鍊式交替通過，
                        // 一條車道的流量追不上後端兩條車道同時放行，線前的車越積越多
                        let side = xe - (XW + 23.0);
                        b.cubic((xe, 690.0), (566.0 + side, 770.0), (572.0 + side, 900.0));
                    } else {
                        b.line((xe, 900.0));
                    }
                }
                Dest::East => {
                    // 下匝道直左車道：沿車道開進方框，在方框東緣前轉向東，進連接段的內側車道
                    let ye = y_eb(link_lane(arm, lane));
                    b.line((xa, ye - 36.0));
                    b.quad((xa, ye), (BOX_R, ye));
                    b.line((LINK_START, ye));
                    turn_end = 0.7;
                }
                Dest::West => {
                    // 右轉往西：每條右轉車道各自開進自己的接收車道（`right_target_lane`），
                    // 不再全部擠進同一條匯入車道。左邊（東邊）的來向車道轉進離路緣較遠的車道，
                    // 彼此平行、不交叉。轉彎段用一個轉角（`xa, ye`）當控制點的二次貝茲曲線：
                    // 從方框北緣外 8 px 垂直往南起彎，轉成朝西，剛好落在接收車道的中心線上。
                    let k = right_target_lane(arm, lane);
                    let ye = y_wb(k);
                    let y0 = BOX_T - 8.0;
                    b.line((xa, y0));
                    // 彎得越遠的車道（接收車道離路緣越遠）水平方向也多走一點，曲率半徑才不會太小
                    b.quad((xa, ye), (xa - ((ye - y0) + 11.0), ye));
                    turn_end_dist = Some(b.length());
                    if k == 3 {
                        // 最靠路緣的接收車道（匯入車道）：開到匯入段尾端併進隔壁車道（y_wb(2)），
                        // 匯入段長度改善前 50、改善後 150（`merge_len`）
                        let xs = merge_taper_start_x(after);
                        b.line((xs, ye));
                        b.cubic((xs - 15.0, ye), (xs - 15.0, y_wb(2)), (xs - 30.0, y_wb(2)));
                        b.line((RIGHT_EXIT_X, y_wb(2)));
                    } else {
                        b.line((RIGHT_EXIT_X, ye));
                    }
                }
            }
        }
        Arm::Eb => {
            b = Builder::start((EB_STOP - SLOT0, la));
            match dest {
                Dest::Surface => {
                    // 右轉往南（2 條右轉專用車道，L3、L4）：留在鋪面內，用小半徑的彎（8 px）完成。
                    // L3 轉進中間的出口車道、L4 轉進最靠路緣的出口車道，兩條各走各的，不在出口交會。
                    let xe = SURF_X[(lane + 1).saturating_sub(3).min(2)];
                    b.line((xe - 8.0, la));
                    b.cubic((xe - 3.5, la), (xe, la + 3.5), (xe, la + 8.0));
                    b.line((xe, 900.0));
                    turn_end = 0.3;
                }
                _ => {
                    let ye = y_eb(link_lane(arm, lane));
                    b.line((BOX_L, la));
                    b.cubic((310.0, la), (350.0, ye), (BOX_R, ye));
                    b.line((LINK_START, ye));
                }
            }
        }
        Arm::Wb => {
            b = Builder::start((WB_STOP + SLOT0, la));
            b.line((BOX_R, la));
            match dest {
                Dest::Surface => {
                    b.quad((SURF_X[0], la), (SURF_X[0], BOX_B + 18.0));
                    b.line((SURF_X[0], 900.0));
                    turn_end = 0.45;
                }
                _ => {
                    b.line((-30.0, la));
                }
            }
        }
    }
    let mut path = Path::new(b.pts, turn_end);
    if let Some(d) = turn_end_dist {
        path.turn_end = d;
    }
    if arm == Arm::OffRamp {
        path.ramp_lat = Some(la);
    }
    path
}

/// 導引線的顏色對應（交通局改善構想圖）：紅＝右轉中正一路、綠＝直行上國道、藍＝直行三多路。
/// 下匝道直左車道的左轉也是進中正一路，同用紅色。顏色取比號誌燈暗一點的色調，免得和燈號混在一起。
pub const fn guide_rgb(dest: Dest) -> (u8, u8, u8) {
    match dest {
        Dest::West | Dest::East => (0xC9, 0x3A, 0x32),
        Dest::OnRamp => (0x2E, 0x9E, 0x57),
        Dest::Surface => (0x2A, 0x6C, 0xC8),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use signalforge_shared::geo::{ENTRY_POINTS, lane_count, lane_dests};

    #[test]
    fn 點對稱對應的車道數與去向和車道表一致() {
        // 照交通局圖面調整後兩個路口不再完全對稱：W.Eb 5 條、E.Wb 4 條；
        // E 的車道是本地（W）車道的前幾條，去向必須是本地車道去向的子集
        for arm in Arm::ALL {
            for j in Junction::ALL {
                let f = Frame::of(j);
                let local = f.arm(arm);
                assert!(
                    lane_count(j, arm) <= lane_count(Junction::W, local),
                    "{j:?}.{arm:?}"
                );
                if (j, arm) != (Junction::E, Arm::Wb) {
                    assert_eq!(
                        lane_count(j, arm),
                        lane_count(Junction::W, local),
                        "{j:?}.{arm:?}"
                    );
                }
                for (i, dests) in lane_dests(j, arm).iter().enumerate() {
                    let w_dests = lane_dests(Junction::W, local)[i];
                    // E.Wb 第 4 車道是圖面上多出來的外側直行車道（W.Eb 同位置是右轉車道），去向沒有對應
                    if (j, arm, i) == (Junction::E, Arm::Wb, 3) {
                        continue;
                    }
                    for d in *dests {
                        assert!(
                            w_dests.contains(&f.dest(*d)),
                            "{j:?}.{arm:?} L{i} {d:?} 對不到本地 {local:?}"
                        );
                    }
                }
                // 本地車道表（給畫圖用）與 E 的車道表同形
                assert_eq!(local_lanes(j, local).len(), lane_count(j, arm));
            }
        }
        assert_eq!(lane_count(Junction::W, Arm::Eb), 5);
        assert_eq!(lane_count(Junction::E, Arm::Wb), 4);
    }

    #[test]
    fn 每條車道每個允許的去向都有軌跡_終點在畫面外或連接段() {
        for arm in Arm::ALL {
            for lane in 0..lane_count(Junction::W, arm) {
                for &dest in lane_dests(Junction::W, arm)[lane] {
                    for after in [false, true] {
                        let p = build_path(arm, lane, dest, after);
                        assert!(p.len > 100.0, "{arm:?} L{lane} {dest:?}");
                        let (x, y, _) = p.at(p.len);
                        let link = enters_link(arm, dest);
                        if link {
                            assert!((x - LINK_START).abs() < 1.0, "{x}");
                        } else {
                            assert!(x <= 0.0 || y >= WORLD_BOTTOM - 1.0 || x < 0.0, "{x},{y}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn 軌跡取點_起點在隊首_朝向連續() {
        let p = build_path(Arm::OffRamp, 2, Dest::West, true);
        let (x, y, h) = p.at(0.0);
        let q = queue_pt(Arm::OffRamp, 2, SLOT0);
        assert!((x - q.0).abs() < 1e-9 && (y - q.1).abs() < 1e-9);
        assert!((h - FRAC_PI_2).abs() < 1e-9);
        // 往西轉完，朝向接近 π
        let (_, _, h_end) = p.at(p.len);
        assert!((h_end.abs() - PI).abs() < 0.2, "{h_end}");
    }

    #[test]
    fn 軌跡往回延伸_起點後面仍在車道直線上() {
        let p = build_path(Arm::Frontage, 1, Dest::OnRamp, true);
        let (x0, y0, h0) = p.at(0.0);
        let (x, y, h) = p.at_ext(-23.0);
        assert!((x - x0).abs() < 1e-9 && ((y0 - y) - 23.0).abs() < 1e-9 && h == h0);
        assert_eq!(p.at_ext(5.0), p.at(5.0));
    }

    /// 同一個來向、同時往同一個去向的不同車道，軌跡不可以互相交叉（交叉的兩條軌跡上，兩邊的車會互當前車，
    /// 車越積越多）。檢查兩條軌跡在每個軌跡距離上的橫向順序一致。
    #[test]
    fn 同來向同去向的軌跡不交叉() {
        for j in [Junction::W, Junction::E] {
            for arm in Arm::ALL {
                for after in [false, true] {
                    for dest in [Dest::Surface, Dest::OnRamp, Dest::East, Dest::West] {
                        let lanes: Vec<usize> = (0..lane_count(j, arm))
                            .filter(|&l| lane_dests(j, arm)[l].contains(&dest))
                            .collect();
                        for w in lanes.windows(2) {
                            let (pa, pb) = (
                                build_path(arm, w[0], dest, after),
                                build_path(arm, w[1], dest, after),
                            );
                            // 前半段（還沒併到同一個出口之前）：以車道線的橫向位置排序，順序不可翻轉
                            let side0 = lane_lat(arm, w[0]) - lane_lat(arm, w[1]);
                            let n = (pa.len.min(pb.len) * 0.45 / 2.0) as usize;
                            for k in 0..=n {
                                let d = k as f64 * 2.0;
                                let (xa, ya, _) = pa.at(d);
                                let (xb, yb, _) = pb.at(d);
                                // 只比較軌跡在直線南北向（Frontage、OffRamp）時的 x；東西向來向比 y
                                let side = if matches!(arm, Arm::Frontage | Arm::OffRamp) {
                                    xa - xb
                                } else {
                                    ya - yb
                                };
                                let sign_ok = if matches!(arm, Arm::Frontage | Arm::OffRamp)
                                    || side0 != 0.0
                                {
                                    side * side0 >= -0.5
                                } else {
                                    true
                                };
                                assert!(
                                    sign_ok,
                                    "{j:?} {arm:?} 車道 {} 與 {} 去 {dest:?}（改善後={after}）在軌跡距離 {d} 交叉",
                                    w[0], w[1]
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    /// 四條右轉車道（平面側 L3、L2，下匝道 L2、L1）各接一條不同的西行車道，由西到東對應 3、2、1、0；
    /// 軌跡兩兩之間任何時候都隔著一個車道寬以上（兩股平行、不交叉、車身不重疊）。
    /// 例外是匯入車道（3）併進隔壁車道（2）的那一對：只檢查併入開始之前（匯入段尾端之前）。
    #[test]
    fn 右轉軌跡各走各的接收車道_互不交叉_間距夠() {
        let srcs = [
            (Arm::Frontage, 3, 3usize),
            (Arm::Frontage, 2, 2),
            (Arm::OffRamp, 2, 1),
            (Arm::OffRamp, 1, 0),
        ];
        for (arm, lane, want) in srcs {
            assert_eq!(right_target_lane(arm, lane), want, "{arm:?} L{lane}");
        }
        for after in [false, true] {
            let paths: Vec<Path> = srcs
                .iter()
                .map(|&(a, l, _)| build_path(a, l, Dest::West, after))
                .collect();
            // 終點的橫向位置：除了匯入車道併進隔壁車道，其餘各在自己的車道中心線上
            for (p, &(_, _, k)) in paths.iter().zip(&srcs) {
                let (x, y, _) = p.at(p.len);
                let want_y = y_wb(if k == 3 { 2 } else { k });
                assert!((y - want_y).abs() < 0.5 && x < 0.0, "k={k} 終點 ({x},{y})");
            }
            for i in 0..paths.len() {
                for j in i + 1..paths.len() {
                    // 匯入車道（i＝0）對隔壁車道（j＝1）：只比到匯入段尾端
                    let limit_x = if (i, j) == (0, 1) {
                        merge_taper_start_x(after)
                    } else {
                        f64::NEG_INFINITY
                    };
                    let mut min = f64::MAX;
                    let mut d = 0.0;
                    while d <= paths[i].len {
                        let (x, y, _) = paths[i].at(d);
                        d += 1.0;
                        if x < limit_x {
                            break;
                        }
                        for e in 0..=(paths[j].len as usize) {
                            let (x2, y2, _) = paths[j].at(e as f64);
                            min = min.min((x - x2).hypot(y - y2));
                        }
                    }
                    assert!(
                        min >= LW - 2.0,
                        "after={after} 軌跡 {i} 與 {j} 最近只有 {min:.1} px"
                    );
                }
            }
            // 轉彎結束的距離（不再打方向燈）在轉彎段尾端，比整條軌跡的 0.3 短得多或相近，且都在方框附近
            for p in &paths {
                let (x, _, _) = p.at(p.turn_end);
                assert!(x > 150.0, "轉彎結束點 x={x}");
            }
        }
    }

    #[test]
    fn 匯入段改善後比改善前長() {
        assert!(merge_len(true) > merge_len(false));
        assert!(merge_taper_start_x(true) < merge_taper_start_x(false));
    }

    #[test]
    fn 隊列座標互為反函數() {
        for arm in Arm::ALL {
            let (x, y) = queue_pt(arm, 1, 70.0);
            let (s, lat) = to_queue_coords(arm, (x, y));
            assert!((s - 70.0).abs() < 1e-9);
            assert!((lat - lane_lat(arm, 1)).abs() < 1e-9);
        }
    }

    #[test]
    fn 實體化上限夠放_進入點都有隊列空間() {
        for (_, arm) in ENTRY_POINTS {
            let local = Frame::of(Junction::W).arm(arm);
            assert!(lane_cap(local) >= 8);
        }
        assert!(lane_cap(Arm::Wb) > lane_cap(Arm::Frontage));
    }

    #[test]
    fn 下匝道排隊座標_直線與彎道銜接_各車道車位等距() {
        // 直線段與彎道交界處位置、朝向連續
        for lat in [
            lane_lat(Arm::OffRamp, 0),
            lane_lat(Arm::OffRamp, 1),
            lane_lat(Arm::OffRamp, 2),
        ] {
            let a = queue_xy(Arm::OffRamp, lat, RAMP_S0 - 0.01);
            let b = queue_xy(Arm::OffRamp, lat, RAMP_S0 + 0.01);
            assert!((a.0 - b.0).hypot(a.1 - b.1) < 0.1, "{lat}: {a:?} {b:?}");
            assert!((a.2 - b.2).abs() < 0.01);
            // 相鄰兩個車位的實際距離（含彎道上內外側）都比車長大、不會比車位間距小太多
            let mut prev = queue_xy(Arm::OffRamp, lat, slot_s(0));
            for k in 1..lane_cap(Arm::OffRamp) {
                let p = queue_xy(Arm::OffRamp, lat, slot_s(k));
                let d = (p.0 - prev.0).hypot(p.1 - prev.1);
                assert!(
                    d > CAR_L + 2.0 && d < PITCH + 1.0,
                    "lat {lat} 車位 {k} 間距 {d}"
                );
                prev = p;
            }
        }
    }

    #[test]
    fn 下匝道出生點在畫面之外_最後一個車位在橋面邊緣() {
        for lane in 0..3 {
            let (x, y, _) = queue_xy(
                Arm::OffRamp,
                lane_lat(Arm::OffRamp, lane),
                spawn_s(Arm::OffRamp),
            );
            assert!(
                y < WORLD_TOP || x > WORLD_W,
                "車道 {lane} 出生點 ({x:.0},{y:.0}) 在畫面內"
            );
        }
        // 改善後容量 18 台：最後一個車位的中心離橋面邊緣（x=540）不到一個車長
        let last = lane_cap(Arm::OffRamp) - 1;
        let (x, _, _) = queue_xy(Arm::OffRamp, RAMP_AXIS_X, slot_s(last));
        assert!((x - 540.0).abs() < 25.0, "{x}");
        // 停等區末端隨容量變長：現況（9）在直線段尾端，改善後（18）在橋面邊緣
        assert!(ramp_storage_end_s(9) < RAMP_S0 + 10.0);
        assert!(ramp_storage_end_s(18) > ramp_storage_end_s(9) + 8.0 * PITCH);
        assert_eq!(lane_cap(Arm::OffRamp), 18);
    }

    #[test]
    fn 世界座標點對稱兩次回到原點() {
        let f = Frame::of(Junction::E);
        let p = (123.0, 456.0);
        let q = f.pt(f.pt(p));
        assert!((q.0 - p.0).abs() < 1e-9 && (q.1 - p.1).abs() < 1e-9);
        assert_eq!(f.dest(f.dest(Dest::West)), Dest::West);
    }

    /// 本地座標（西側路口）的鋪面：中正一路西段與路口方框、北側兩組車道、南側出口路。
    fn on_pavement(x: f64, y: f64) -> bool {
        let tol = 0.5;
        let inside = |x0: f64, x1: f64, y0: f64, y1: f64| {
            x >= x0 - tol && x <= x1 + tol && y >= y0 - tol && y <= y1 + tol
        };
        // 西段：北邊多一條匯入車道，南邊到東行最外側車道外緣
        inside(-60.0, BOX_L, ROAD_Y - MED / 2.0 - 4.0 * LW, ROAD_Y + MED / 2.0 + 5.0 * LW + MOTO_W)
            // 路口方框
            || inside(BOX_L, BOX_R, BOX_T, BOX_B)
            // 北、南向的路：XW ± 51
            || inside(XW - 65.0, XW + 59.0, 0.0, BOX_T)
            || inside(XW - 51.0, XW + 51.0, BOX_B, 1000.0)
            // 連接段（東行 3 車道、西行 3 車道）
            || inside(BOX_R, LINK_START + 50.0, ROAD_Y - MED / 2.0 - 3.0 * LW, ROAD_Y + MED / 2.0 + 3.0 * LW)
    }

    #[test]
    fn 所有軌跡的取樣點都在鋪面內() {
        let mut bad: Vec<String> = Vec::new();
        for arm in Arm::ALL {
            for lane in 0..lane_count(Junction::W, arm) {
                for &dest in lane_dests(Junction::W, arm)[lane] {
                    for after in [false, true] {
                        let p = build_path(arm, lane, dest, after);
                        let n = (p.len / 2.0) as usize;
                        for k in 0..=n {
                            let (x, y, h) = p.at(k as f64 * 2.0);
                            // 上匝道另有一條獨立的斜坡，不在這個多邊形裡
                            if dest == Dest::OnRamp && y > BOX_B + 18.0 {
                                continue;
                            }
                            // 車身四個角都要在鋪面內（容許 1.5 px：車角圓弧與路緣線寬）
                            let (c, sn) = (h.cos(), h.sin());
                            let ok = [(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)]
                                .iter()
                                .all(|&(a, b)| {
                                    let (u, v) = (a * CAR_L / 2.0, b * CAR_W / 2.0);
                                    on_pavement(x + u * c - v * sn, y + u * sn + v * c)
                                });
                            if !ok {
                                bad.push(format!(
                                    "{arm:?} L{lane} {dest:?} after={after} 距離 {:.0} ({x:.1},{y:.1})",
                                    k as f64 * 2.0
                                ));
                                break;
                            }
                        }
                    }
                }
            }
        }
        assert!(bad.is_empty(), "軌跡離開鋪面：\n{}", bad.join("\n"));
    }

    /// 每條軌跡：起點在自己車道的中心線上、軌跡連續沒有縫、終點對上下一段的車道中心線（誤差 < 0.5 px）。
    #[test]
    fn 軌跡起訖點對齊車道中心線_相鄰路段無縫() {
        let tol = 0.5;
        for arm in Arm::ALL {
            for lane in 0..lane_count(Junction::W, arm) {
                for &dest in lane_dests(Junction::W, arm)[lane] {
                    for after in [false, true] {
                        let p = build_path(arm, lane, dest, after);
                        let ctx = format!("{arm:?} L{lane} {dest:?} after={after}");
                        // 起點：落在自己車道中心線上，朝停止線的方向開
                        let (x0, y0, _) = p.at(0.0);
                        let lat = lane_lat(arm, lane);
                        let on_lane = match arm {
                            Arm::Frontage | Arm::OffRamp => x0,
                            Arm::Eb | Arm::Wb => y0,
                        };
                        assert!(
                            (on_lane - lat).abs() < tol,
                            "{ctx}: 起點偏離車道中心 {on_lane} vs {lat}"
                        );
                        // 連續：每 2 px 取一點，相鄰點不跳
                        let n = (p.len / 2.0) as usize;
                        let mut prev = p.at(0.0);
                        for k in 1..=n {
                            let q = p.at(k as f64 * 2.0);
                            assert!(
                                (q.0 - prev.0).hypot(q.1 - prev.1) < 3.0,
                                "{ctx}: 軌跡在 {k} 處有縫"
                            );
                            prev = q;
                        }
                        let (xe, ye, _) = p.at(p.len);
                        if enters_link(arm, dest) {
                            // 進連接段：終點在連接段起點，y 剛好是對岸路口那條車道的中心線（點對稱換算）
                            let want = Frame::of(Junction::E)
                                .pt((0.0, lane_lat(Arm::Wb, link_lane(arm, lane))))
                                .1;
                            assert!((xe - LINK_START).abs() < tol, "{ctx}: 連接段起點 x={xe}");
                            assert!(
                                (ye - want).abs() < tol,
                                "{ctx}: 連接段車道 y={ye} 對岸車道 {want}"
                            );
                        } else if dest == Dest::Surface {
                            assert!(
                                SURF_X.iter().any(|x| (xe - x).abs() < tol),
                                "{ctx}: 平面道路出口 x={xe}"
                            );
                        }
                    }
                }
            }
        }
    }
}
