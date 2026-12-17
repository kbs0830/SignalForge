//! 路網的繪圖幾何（靜態，開局取一次）：路段折線，加上畫面要畫路口所需的全部資料——
//! 路口鋪面多邊形、各來向的中心線與路緣、車道線與標線種類、停止線、行人穿越道、指向箭頭、
//! 待轉區／停等區／護島等設施，以及建議的預設視角。
//!
//! 所有座標都是畫面座標（x 向東、y 向北，公尺）；靠左行駛的路網已經左右鏡像。
//! 新增的欄位都有 `serde(default)`，舊的 JSON 讀得進來。

use serde::{Deserialize, Serialize};

use super::control::PhaseInfo;
use super::geom::{NodeGeo, add, taper_len, taper_off};
use super::map::{Control, LabMap, Turn, classify_turn};
use super::net::{Net, Special};
use super::params::*;

pub type Pt = [f64; 2];

/// 路網的繪圖幾何（只需取一次）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LabLayout {
    pub nodes: Vec<LayoutNode>,
    pub segs: Vec<LayoutSeg>,
    pub lane_width: f64,
    pub phases: Vec<Vec<PhaseInfo>>,
    /// 各來向的幾何：中心線、車道偏移、停止線距離。
    #[serde(default)]
    pub arms: Vec<LayoutArm>,
    /// 標線：分向限制線（雙黃實線）、車道線（白虛線）、禁止變換車道線（白實線）、路面邊線。
    #[serde(default)]
    pub lines: Vec<LayoutLine>,
    #[serde(default)]
    pub stop_lines: Vec<StopLine>,
    /// 每條進口車道的指向箭頭。
    #[serde(default)]
    pub arrows: Vec<LaneArrow>,
    /// 多邊形設施：行人穿越道、待轉區、停等區、護島、槽化區、圓環中心島。
    #[serde(default)]
    pub zones: Vec<LayoutZone>,
    /// 線形設施：自行車道中心線（含進口與出口段）。
    #[serde(default)]
    pub paths: Vec<LayoutPath>,
    /// 建議的預設視角 `[x_min, y_min, x_max, y_max]`（公尺）：每個路口周圍約 ±60 m。
    #[serde(default)]
    pub focus: [f64; 4],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayoutNode {
    pub label: String,
    pub x: f64,
    pub y: f64,
    pub radius: f64,
    pub control: String,
    /// 路口鋪面的外框（逆時針的點列，含轉角圓弧）；圓環是外緣圓。
    #[serde(default)]
    pub polygon: Vec<Pt>,
    /// 圓環中心島半徑（公尺）；非圓環為 0。
    #[serde(default)]
    pub island_radius: f64,
    /// 圓環是渦輪式（進口車道決定環道車道、環內不換道）；非圓環與一般圓環為 false。
    #[serde(default)]
    pub ring_turbo: bool,
    /// 圓環的環道車道數；非圓環為 0。
    #[serde(default)]
    pub ring_lanes: u8,
}

/// 路段種類（畫面用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayoutKind {
    Approach,
    Exit,
    Cross,
    Ring,
}

/// 路段的特殊用途（不必靠點數或位置去猜）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SegRole {
    #[default]
    Normal,
    /// 機車二段式左轉的第一段：停止線直行到待轉區。
    TwoStageFirst,
    /// 自行車專用道在路口內的直行動線。
    Bike,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayoutSeg {
    pub kind: LayoutKind,
    pub node: usize,
    pub arm: usize,
    pub lane: usize,
    pub pts: Vec<[f64; 2]>,
    #[serde(default)]
    pub role: SegRole,
    /// 路口內動線的轉向。
    #[serde(default)]
    pub turn: Option<Turn>,
    /// 路口內動線駛往的來向（機車二段式第一段沒有）。
    #[serde(default)]
    pub out_arm: Option<usize>,
    /// 進口車道是不是左轉專用道（附加車道）。
    #[serde(default)]
    pub bay: bool,
}

/// 一個來向的幾何摘要。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayoutArm {
    pub node: usize,
    pub arm: usize,
    pub label: String,
    /// 從路口中心往外的方位角（度，0＝東，逆時針；已鏡像）。
    pub angle_deg: f64,
    /// 從路口中心往外的單位向量（已鏡像）。
    pub dir: Pt,
    /// 中心線（分向線）：從路口鋪面外緣往外到來向末端的折線。
    pub axis: Vec<Pt>,
    /// 中心線相對路口中心的橫向偏移（公尺，沿駕駛進入時的右手邊）。
    pub lateral_m: f64,
    /// 停止線離路口中心的距離；路口方框邊緣；鋪面多邊形外緣。
    pub stop_dist: f64,
    pub mouth_dist: f64,
    pub poly_dist: f64,
    pub length_m: f64,
    pub in_lanes: usize,
    pub out_lanes: usize,
    /// 進口車道中心離中心線的距離（停止線處，沿右手邊）；出口車道（路口端）。
    pub in_offsets: Vec<f64>,
    pub out_offsets: Vec<f64>,
    /// 進口最前面幾條左轉專用道（附加車道）。
    pub bay_lanes: usize,
    /// 偏心式左轉專用道：停止線處往分向線偏移 `OFFSET_BAY_SHIFT_M`，是刻意的設計。
    pub offset_left: bool,
    /// 進口一側、出口一側的路面邊線（含出口側的漸變段），由路口鋪面外緣往外。
    pub edge_in: Vec<Pt>,
    pub edge_out: Vec<Pt>,
    /// 這個來向有連接段（另一端接下一個路口）。
    pub linked: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineKind {
    /// 分向限制線（雙黃實線）。
    Divider,
    /// 車道線（白虛線）。
    LaneDashed,
    /// 白實線：近路口的禁止變換車道線、左轉專用道與直行車道之間的線。
    LaneSolid,
    /// 路面邊線。
    Edge,
    /// 槽化區（出口側讓出對向專用道的空間）的邊線。
    FlushEdge,
    /// 渦輪式圓環的實體車道分隔（示意，不可跨越）：環道內兩個車道之間，與進口、出口靠近環道的一段。
    RaisedDivider,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayoutLine {
    pub kind: LineKind,
    pub node: usize,
    pub arm: usize,
    pub pts: Vec<Pt>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopKind {
    /// 停止線（號誌、停車標誌）。
    Stop,
    /// 讓路線。
    Yield,
    /// 汽車停止線（後退的那一條；機車停等區、自行車前置停止線的設施）。
    CarAdvance,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StopLine {
    pub node: usize,
    pub arm: usize,
    pub kind: StopKind,
    pub a: Pt,
    pub b: Pt,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArrowKind {
    Through,
    Left,
    Right,
    ThroughLeft,
    ThroughRight,
    LeftRight,
    LeftThroughRight,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LaneArrow {
    pub node: usize,
    pub arm: usize,
    pub lane: usize,
    pub kind: ArrowKind,
    pub pos: Pt,
    /// 箭頭朝向（行車方向，度，0＝東，逆時針）。
    pub heading_deg: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ZoneKind {
    /// 行人穿越道（號誌路口才有）。
    Crosswalk,
    /// 機車二段式左轉的待轉區。
    WaitBox,
    /// 機車停等區（汽車停止線後退留出的空間）。
    MotoBox,
    /// 分隔島、偏心式左轉專用道旁的槽化島。
    Island,
    /// 槽化區：出口側在路口端讓出對向專用道的空間。
    FlushMedian,
    /// 轉角護島（荷蘭保護型路口）。
    CornerIsland,
    /// 圓環中心島。
    CentralIsland,
    /// 路邊避車灣（避車灣題目）：進口外側車道旁讓出的停車空間。
    CurbBay,
    /// 一般雙車道圓環：模型讓內側車道的車切到外側車道（出環前）的位置，每一段環道的起點、長 `RING_BLEND_M`（示意）。
    RingWeave,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayoutZone {
    pub kind: ZoneKind,
    pub node: usize,
    pub arm: usize,
    pub poly: Vec<Pt>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PathKind {
    /// 自行車道中心線（進口、路口內、出口連續，橫向位置不跳）。
    Bike,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayoutPath {
    pub kind: PathKind,
    pub node: usize,
    pub arm: usize,
    pub pts: Vec<Pt>,
}

fn arrow_kind(turns: &[Turn]) -> Option<ArrowKind> {
    let has = |t: Turn| turns.contains(&t);
    Some(
        match (has(Turn::Left), has(Turn::Through), has(Turn::Right)) {
            (true, false, false) => ArrowKind::Left,
            (false, true, false) => ArrowKind::Through,
            (false, false, true) => ArrowKind::Right,
            (true, true, false) => ArrowKind::ThroughLeft,
            (false, true, true) => ArrowKind::ThroughRight,
            (true, false, true) => ArrowKind::LeftRight,
            (true, true, true) => ArrowKind::LeftThroughRight,
            _ => return None,
        },
    )
}

/// 沿來向取樣的距離（距停止線 s 公尺）：包含漸變段的取樣點。
fn samples(s0: f64, s1: f64, taper: f64) -> Vec<f64> {
    let mut v = vec![s0];
    for k in 1..16 {
        let s = taper * f64::from(k) / 16.0;
        if s > s0 + 1e-6 && s < s1 - 1e-6 {
            v.push(s);
        }
    }
    if taper > s0 + 1e-6 && taper < s1 - 1e-6 {
        v.push(taper);
    }
    v.push(s1);
    v.sort_by(f64::total_cmp);
    v.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    v
}

pub(crate) fn build(map: &LabMap, net: &Net, phases: Vec<Vec<PhaseInfo>>) -> LabLayout {
    let left = map.drive_left;
    let fx = |p: Pt| if left { [-p[0], p[1]] } else { p };
    let fv = |p: &[Pt]| -> Vec<Pt> { p.iter().map(|&q| fx(q)).collect() };
    let heading = |a: Pt, b: Pt| -> f64 {
        libm::atan2(b[1] - a[1], b[0] - a[0])
            .to_degrees()
            .rem_euclid(360.0)
    };

    let nodes = map
        .nodes
        .iter()
        .zip(&net.geo)
        .map(|(n, g)| LayoutNode {
            label: n.label.clone(),
            x: fx(g.center)[0],
            y: g.center[1],
            radius: g.radius,
            control: match n.control {
                Control::Signal(_) => "signal",
                Control::AllWayStop => "all_way_stop",
                Control::TwoWayStop => "two_way_stop",
                Control::TwoWayYield => "two_way_yield",
                Control::Uncontrolled => "uncontrolled",
                Control::Roundabout { .. } => "roundabout",
            }
            .to_string(),
            polygon: fv(&g.polygon),
            island_radius: match n.control {
                Control::Roundabout {
                    radius_m,
                    ring_lanes,
                    ..
                } => (radius_m - f64::from(ring_lanes) * LANE_W - 0.5).max(1.0),
                _ => 0.0,
            },
            ring_turbo: matches!(n.control, Control::Roundabout { turbo: true, .. }),
            ring_lanes: match n.control {
                Control::Roundabout { ring_lanes, .. } => ring_lanes,
                _ => 0,
            },
        })
        .collect();

    use super::micro::seg_layout_kind;
    let segs = net
        .segs
        .iter()
        .map(|s| {
            let (kind, node, arm, lane) = seg_layout_kind(net, s);
            let (mut role, mut turn, mut out_arm, mut bay) = (SegRole::Normal, None, None, false);
            match kind {
                LayoutKind::Cross => {
                    if let super::net::SegKind::Cross { mv } = s.kind {
                        let m = &net.moves[mv];
                        turn = Some(m.turn);
                        out_arm = (m.out_arm != super::net::NONE).then_some(m.out_arm);
                        role = match m.special {
                            Special::None => SegRole::Normal,
                            Special::TwoStage { .. } => SegRole::TwoStageFirst,
                            Special::Bike => SegRole::Bike,
                        };
                    }
                }
                LayoutKind::Approach => {
                    bay = lane < net.geo[node].arms[arm].bay;
                }
                _ => {}
            }
            LayoutSeg {
                kind,
                node,
                arm,
                lane,
                pts: fv(&s.pts),
                role,
                turn,
                out_arm,
                bay,
            }
        })
        .collect();

    let mut arms_out: Vec<LayoutArm> = Vec::new();
    let mut lines: Vec<LayoutLine> = Vec::new();
    let mut stop_lines: Vec<StopLine> = Vec::new();
    let mut arrows: Vec<LaneArrow> = Vec::new();
    let mut zones: Vec<LayoutZone> = Vec::new();
    let mut paths: Vec<LayoutPath> = Vec::new();

    for (ni, (n, g)) in map.nodes.iter().zip(&net.geo).enumerate() {
        let c = g.center;
        let round = g.round.is_some();
        let ring_turbo = matches!(n.control, Control::Roundabout { turbo: true, .. });
        let ring2 = matches!(n.control, Control::Roundabout { ring_lanes: 2, .. });
        for (ai, (a, ga)) in n.arms.iter().zip(&g.arms).enumerate() {
            let len = ga.length;
            let tl = taper_len(len);
            // 距停止線 s 公尺、橫向（沿右手邊）off 的點
            let pt = |s: f64, off: f64| add(ga.axis_pt(c, ga.d_stop + s), ga.rin, off);
            // 一條沿來向的線：橫向位置由 near→far 在漸變段內平滑變化
            let line = |s0: f64, s1: f64, near: f64, far: f64, sign: f64| -> Vec<Pt> {
                samples(s0, s1, tl)
                    .into_iter()
                    .map(|s| pt(s, sign * taper_off(near, far, s, tl)))
                    .collect()
            };
            let s_edge = (ga.d_poly - ga.d_stop).max(0.0);
            let in_edge_near = ga.in_ext;
            let gap = ga.out_near.first().map_or(0.0, |&o| o - LANE_W / 2.0);
            // 中心線
            let axis: Vec<Pt> = vec![ga.axis_pt(c, ga.d_poly), ga.axis_pt(c, ga.d_stop + len)];
            // 路面邊線
            let edge_in = if ga.n_in > 0 {
                line(s_edge, len, in_edge_near, in_edge_near, 1.0)
            } else {
                vec![]
            };
            let edge_out = if ga.n_out > 0 {
                line(s_edge, len, ga.out_ext_near, ga.out_ext_far, -1.0)
            } else {
                vec![]
            };
            arms_out.push(LayoutArm {
                node: ni,
                arm: ai,
                label: a.label.clone(),
                angle_deg: heading([0.0, 0.0], fx(ga.u)),
                dir: fx(ga.u),
                axis: fv(&axis),
                lateral_m: ga.lat,
                stop_dist: ga.d_stop,
                mouth_dist: ga.d_mouth,
                poly_dist: ga.d_poly,
                length_m: len,
                in_lanes: ga.n_in,
                out_lanes: ga.n_out,
                in_offsets: ga.in_near.clone(),
                out_offsets: ga.out_near.clone(),
                bay_lanes: ga.bay,
                offset_left: ga.offset_left,
                edge_in: fv(&edge_in),
                edge_out: fv(&edge_out),
                linked: ga.link,
            });
            let mut push_line = |kind: LineKind, pts: Vec<Pt>| {
                lines.push(LayoutLine {
                    kind,
                    node: ni,
                    arm: ai,
                    pts: fv(&pts),
                });
            };
            // 分向線：進、出口都有才是雙黃實線；只有單向的來向，中心線那一側是島的路緣
            if ga.n_in > 0 && ga.n_out > 0 {
                push_line(LineKind::Divider, line(0.0, len, 0.0, 0.0, 1.0));
            } else {
                push_line(LineKind::Edge, line(0.0, len, 0.0, 0.0, 1.0));
            }
            if !edge_in.is_empty() {
                push_line(LineKind::Edge, edge_in);
            }
            if !edge_out.is_empty() {
                push_line(LineKind::Edge, edge_out);
            }
            // 槽化區邊線與區域
            if gap > 1e-6 && ga.n_in > 0 {
                let far = ga.out_far.first().map_or(0.0, |&o| o - LANE_W / 2.0);
                push_line(LineKind::FlushEdge, line(0.0, len, gap, far, -1.0));
                let mut poly: Vec<Pt> = samples(0.0, tl, tl)
                    .into_iter()
                    .map(|s| pt(s, 0.0))
                    .collect();
                poly.extend(
                    samples(0.0, tl, tl)
                        .into_iter()
                        .rev()
                        .map(|s| pt(s, -taper_off(gap, far, s, tl))),
                );
                if far > 1e-6 {
                    // 對稱路面：槽化區延伸到整個進口段
                    poly = vec![pt(0.0, 0.0), pt(len, 0.0), pt(len, -far), pt(0.0, -gap)];
                }
                zones.push(LayoutZone {
                    kind: ZoneKind::FlushMedian,
                    node: ni,
                    arm: ai,
                    poly: fv(&poly),
                });
            }
            // 車道線
            for l in 0..ga.n_in.saturating_sub(1) {
                let near = (ga.in_near[l] + ga.in_near[l + 1]) / 2.0;
                let far = (ga.in_far[l] + ga.in_far[l + 1]) / 2.0;
                if l < ga.bay || (ring_turbo && ring2) {
                    // 渦輪式圓環：進口前就選好車道，整條進口的車道線都是實線（不可換道）
                    push_line(LineKind::LaneSolid, line(0.0, len, near, far, 1.0));
                } else {
                    let s_solid = NO_LANE_CHANGE_M.min(len);
                    push_line(LineKind::LaneSolid, line(0.0, s_solid, near, far, 1.0));
                    if len > s_solid + 1e-6 {
                        push_line(LineKind::LaneDashed, line(s_solid, len, near, far, 1.0));
                    }
                }
            }
            for j in 0..ga.n_out.saturating_sub(1) {
                let near = (ga.out_near[j] + ga.out_near[j + 1]) / 2.0;
                let far = (ga.out_far[j] + ga.out_far[j + 1]) / 2.0;
                push_line(LineKind::LaneDashed, line(0.0, len, near, far, -1.0));
            }
            // 偏心式專用道旁的槽化島
            if ga.offset_left {
                let l = ga.bay.saturating_sub(1);
                let r_near = ga.in_near[l] + LANE_W / 2.0;
                let l_near = ga.in_near[ga.bay] - LANE_W / 2.0;
                let (r_far, l_far) = (
                    ga.in_far[l] + LANE_W / 2.0,
                    ga.in_far[ga.bay] - LANE_W / 2.0,
                );
                let ss = samples(0.0, tl, tl);
                let mut poly: Vec<Pt> = ss
                    .iter()
                    .map(|&s| pt(s, taper_off(r_near, r_far, s, tl)))
                    .collect();
                poly.extend(
                    ss.iter()
                        .rev()
                        .map(|&s| pt(s, taper_off(l_near, l_far, s, tl))),
                );
                zones.push(LayoutZone {
                    kind: ZoneKind::Island,
                    node: ni,
                    arm: ai,
                    poly: fv(&poly),
                });
            }
            // 路邊避車灣：在外側車道旁讓出一格停車空間，入口與出口各有漸變段
            if let Some(cs) = &n.facility.curb_stop
                && cs.arm == ai
                && cs.bay
                && ga.n_in > 0
            {
                use super::params::{
                    BAY_BACK_M, BAY_EXIT_TAPER_M, BAY_FRONT_M, BAY_SLOT_M, BAY_TAPER_M, BAY_W,
                };
                let extra = f64::from(cs.bay_slots.max(1) - 1) * BAY_SLOT_M;
                let ext = ga.in_ext;
                let s_front = (cs.from_line_m - BAY_FRONT_M).max(0.0);
                let s_back = cs.from_line_m + extra + 4.5 + BAY_BACK_M;
                let s_in = cs.from_line_m + extra + BAY_TAPER_M;
                let s_out = (s_front - BAY_EXIT_TAPER_M).max(0.0);
                let poly = vec![
                    pt(s_out, ext),
                    pt(s_front, ext + BAY_W),
                    pt(s_back, ext + BAY_W),
                    pt(s_in, ext),
                ];
                zones.push(LayoutZone {
                    kind: ZoneKind::CurbBay,
                    node: ni,
                    arm: ai,
                    poly: fv(&poly),
                });
            }
            // 停止線
            if ga.n_in > 0 {
                let lo = ga
                    .in_near
                    .iter()
                    .map(|&o| o - LANE_W / 2.0)
                    .fold(f64::INFINITY, f64::min)
                    .max(if ga.offset_left {
                        f64::NEG_INFINITY
                    } else {
                        0.0
                    });
                let kind = match &n.control {
                    Control::Signal(_) | Control::AllWayStop => Some(StopKind::Stop),
                    Control::TwoWayStop => a.minor.then_some(StopKind::Stop),
                    Control::TwoWayYield => a.minor.then_some(StopKind::Yield),
                    Control::Roundabout { .. } => Some(StopKind::Yield),
                    Control::Uncontrolled => None,
                };
                if let Some(kind) = kind {
                    stop_lines.push(StopLine {
                        node: ni,
                        arm: ai,
                        kind,
                        a: fx(pt(0.0, lo)),
                        b: fx(pt(0.0, in_edge_near)),
                    });
                    if g.signal && n.facility.advance_stop_m > 0.0 {
                        let adv = n.facility.advance_stop_m;
                        stop_lines.push(StopLine {
                            node: ni,
                            arm: ai,
                            kind: StopKind::CarAdvance,
                            a: fx(pt(adv, lo)),
                            b: fx(pt(adv, in_edge_near)),
                        });
                        zones.push(LayoutZone {
                            kind: ZoneKind::MotoBox,
                            node: ni,
                            arm: ai,
                            poly: fv(&[
                                pt(0.0, lo),
                                pt(0.0, in_edge_near),
                                pt(adv, in_edge_near),
                                pt(adv, lo),
                            ]),
                        });
                    }
                }
            }
            // 行人穿越道（號誌路口才有）
            if g.signal && (ga.n_in > 0 || ga.n_out > 0) {
                let d0 = ga.d_mouth + CROSSWALK_GAP;
                let d1 = d0 + CROSSWALK_W;
                let p = |d: f64, off: f64| add(add(add(c, ga.u, d), ga.rin, ga.lat), ga.rin, off);
                let poly = [
                    p(d0, -ga.out_ext_near),
                    p(d0, ga.in_ext),
                    p(d1, ga.in_ext),
                    p(d1, -ga.out_ext_near),
                ];
                zones.push(LayoutZone {
                    kind: ZoneKind::Crosswalk,
                    node: ni,
                    arm: ai,
                    poly: fv(&poly),
                });
            }
            // 指向箭頭（雙車道圓環也畫：兩邊的進口車道去向相同；渦輪式另外在更遠處多畫一組預告箭頭）
            if !round || ring2 {
                for (l, lane) in a.in_lanes.iter().enumerate() {
                    let turns: Vec<Turn> = lane
                        .to
                        .iter()
                        .map(|&o| classify_turn(a.angle_deg, n.arms[o].angle_deg))
                        .collect();
                    if let Some(kind) = arrow_kind(&turns) {
                        let s = ARROW_DIST_M.min(len * 0.5);
                        let pos = pt(s, taper_off(ga.in_near[l], ga.in_far[l], s, tl));
                        let ahead =
                            pt(s - 1.0, taper_off(ga.in_near[l], ga.in_far[l], s - 1.0, tl));
                        arrows.push(LaneArrow {
                            node: ni,
                            arm: ai,
                            lane: l,
                            kind,
                            pos: fx(pos),
                            heading_deg: heading(fx(pos), fx(ahead)),
                        });
                        if ring_turbo && len > TURBO_ARROW_FAR_M + 5.0 {
                            let s = TURBO_ARROW_FAR_M;
                            let pos = pt(s, taper_off(ga.in_near[l], ga.in_far[l], s, tl));
                            let ahead =
                                pt(s - 1.0, taper_off(ga.in_near[l], ga.in_far[l], s - 1.0, tl));
                            arrows.push(LaneArrow {
                                node: ni,
                                arm: ai,
                                lane: l,
                                kind,
                                pos: fx(pos),
                                heading_deg: heading(fx(pos), fx(ahead)),
                            });
                        }
                    }
                }
            }
        }
        // 同方向的平行來向之間的分隔島
        let mut order: Vec<usize> = (0..g.arms.len()).collect();
        order.sort_by(|&a, &b| {
            g.arms[a]
                .ang
                .total_cmp(&g.arms[b].ang)
                .then(g.arms[a].lat.total_cmp(&g.arms[b].lat))
        });
        for w in order.windows(2) {
            let (a, b) = (&g.arms[w[0]], &g.arms[w[1]]);
            if (a.ang - b.ang).abs() > 1.0 {
                continue;
            }
            let (lo, hi) = (a.lat + a.in_ext, b.lat - b.out_ext_near);
            if hi - lo < 0.5 {
                continue;
            }
            let (d0, d1) = (a.d_poly.min(b.d_poly), a.d_stop.max(b.d_stop) + 30.0);
            let p = |d: f64, off: f64| add(add(c, a.u, d), a.rin, off);
            zones.push(LayoutZone {
                kind: ZoneKind::Island,
                node: ni,
                arm: w[0],
                poly: fv(&[p(d0, lo), p(d0, hi), p(d1, hi), p(d1, lo)]),
            });
        }
        // 圓環中心島
        if let Control::Roundabout {
            radius_m,
            ring_lanes,
            ..
        } = n.control
        {
            let r = (radius_m - f64::from(ring_lanes) * LANE_W - 0.5).max(1.0);
            let poly: Vec<Pt> = (0..32)
                .map(|i| {
                    let a = std::f64::consts::TAU * f64::from(i) / 32.0;
                    [c[0] + r * libm::cos(a), c[1] + r * libm::sin(a)]
                })
                .collect();
            zones.push(LayoutZone {
                kind: ZoneKind::CentralIsland,
                node: ni,
                arm: 0,
                poly: fv(&poly),
            });
        }
        if ring2 {
            ring_marks(ni, n, net, &fx, &mut lines, &mut zones);
        }
        // 轉角護島（荷蘭保護型路口）
        if g.signal && n.facility.protected_corner && n.facility.bike_lane {
            corner_islands(ni, n, g, &mut zones, &fx);
        }
    }

    // 機車二段式左轉待轉區、自行車道
    for (ni, nn) in net.nodes.iter().enumerate() {
        for (ai, mv) in nn.two_stage.iter().enumerate() {
            let Some(mi) = *mv else { continue };
            let m = &net.moves[mi];
            let Special::TwoStage {
                b_move,
                box_s,
                skip_arm,
            } = m.special
            else {
                continue;
            };
            let (bx, by, h) = net.segs[net.moves[b_move].seg_cross].at(box_s);
            let (dx, dy) = (libm::cos(h), libm::sin(h));
            let (hl, hw) = (1.6, (LANE_W - 0.5) / 2.0);
            let (cx, cy) = (bx - dx * 0.4, by - dy * 0.4);
            let corner = |a: f64, b: f64| [cx + dx * a - dy * b, cy + dy * a + dx * b];
            zones.push(LayoutZone {
                kind: ZoneKind::WaitBox,
                node: ni,
                arm: skip_arm,
                poly: fv(&[
                    corner(-hl, -hw),
                    corner(hl, -hw),
                    corner(hl, hw),
                    corner(-hl, hw),
                ]),
            });
            let _ = ai;
        }
        for (ai, mv) in nn.bike_mv.iter().enumerate() {
            let Some(mi) = *mv else { continue };
            let m = &net.moves[mi];
            let seg = &net.segs[m.seg_cross];
            let ga = &net.geo[ni].arms[ai];
            let c = net.geo[ni].center;
            let opp = nn.opposite[ai];
            let (p0, p3) = (seg.pts[0], seg.pts[seg.pts.len() - 1]);
            let far_in = add(p0, ga.u, ga.length);
            let mut pts = vec![fx(far_in), fx(p0)];
            pts.extend(seg.pts[1..seg.pts.len() - 1].iter().map(|&q| fx(q)));
            pts.push(fx(p3));
            if let Some(t) = opp {
                let gt = &net.geo[ni].arms[t];
                pts.push(fx(add(p3, gt.u, gt.length)));
            }
            let _ = c;
            paths.push(LayoutPath {
                kind: PathKind::Bike,
                node: ni,
                arm: ai,
                pts,
            });
        }
    }

    // 建議視角：每個路口周圍 ±FOCUS_R_M
    let mut f = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for (n, g) in map.nodes.iter().zip(&net.geo) {
        let c = fx(g.center);
        f[0] = f[0].min(c[0] - FOCUS_R_M);
        f[1] = f[1].min(c[1] - FOCUS_R_M);
        f[2] = f[2].max(c[0] + FOCUS_R_M);
        f[3] = f[3].max(c[1] + FOCUS_R_M);
        // 路邊臨停：臨停點與避車灣的入口要在視野內（臨停點離停止線有 `from_line_m`，避車灣入口再往上游一段漸變）
        if let Some(cs) = &n.facility.curb_stop
            && let Some(ga) = g.arms.get(cs.arm)
        {
            let far = ga.d_stop
                + cs.from_line_m
                + f64::from(cs.bay_slots.max(1) - 1) * super::params::BAY_SLOT_M
                + super::params::BAY_TAPER_M
                + 6.0;
            let p = fx(ga.axis_pt(g.center, far));
            f[0] = f[0].min(p[0] - 8.0);
            f[1] = f[1].min(p[1] - 8.0);
            f[2] = f[2].max(p[0] + 8.0);
            f[3] = f[3].max(p[1] + 8.0);
        }
    }

    LabLayout {
        nodes,
        segs,
        lane_width: LANE_W,
        phases,
        arms: arms_out,
        lines,
        stop_lines,
        arrows,
        zones,
        paths,
        focus: f,
    }
}

/// 取折線上離起點（`from_start`）或終點 `d` 公尺處的點。
fn at_dist(seg: &super::net::Seg, d: f64, from_start: bool) -> Pt {
    let pos = if from_start { d } else { seg.len - d };
    let (x, y, _) = seg.at(pos);
    [x, y]
}

/// 兩條車道中心線之間的中線：由各自離起點（或終點）相同距離的點取中點，最長取到 `max_m` 公尺。
/// 回傳的點依行車方向排列（進口：由遠到近；出口：由近到遠）。
fn lane_pair_mid(
    a: &super::net::Seg,
    b: &super::net::Seg,
    max_m: f64,
    from_start: bool,
) -> Vec<Pt> {
    let max = max_m.min(a.len).min(b.len);
    let steps = (max / 1.5).ceil().max(1.0) as usize;
    let mut pts: Vec<Pt> = (0..=steps)
        .map(|i| {
            let d = max * i as f64 / steps as f64;
            let (p, q) = (at_dist(a, d, from_start), at_dist(b, d, from_start));
            [(p[0] + q[0]) / 2.0, (p[1] + q[1]) / 2.0]
        })
        .collect();
    if !from_start {
        pts.reverse();
    }
    pts
}

/// 雙車道圓環的環道標線與示意：
/// - 一般圓環：兩個環道車道之間畫白色虛線（可以換道），並標出模型讓內側車道的車切到外側車道的位置（`RingWeave`）。
/// - 渦輪式：車道之間是連續的實體分隔（`RaisedDivider`，不可跨越），從進口一路接進環道、再接到出口，沿用實際的車道中心線，
///   所以分隔線和車走的路一致。環道與中央島仍是同心圓，因為模型的環道車道是同心圓（沒有畫螺旋）。
fn ring_marks(
    ni: usize,
    n: &super::map::Node,
    net: &Net,
    fx: &dyn Fn(Pt) -> Pt,
    lines: &mut Vec<LayoutLine>,
    zones: &mut Vec<LayoutZone>,
) {
    let Control::Roundabout {
        radius_m, turbo, ..
    } = n.control
    else {
        return;
    };
    let nn = &net.nodes[ni];
    let Some(ring) = &nn.ring else { return };
    let c = nn.center;
    let r_div = radius_m - LANE_W;
    let circle = |r: f64, a0: f64, a1: f64, steps: usize| -> Vec<Pt> {
        (0..=steps)
            .map(|i| {
                let a = a0 + (a1 - a0) * i as f64 / steps as f64;
                fx([c[0] + r * libm::cos(a), c[1] + r * libm::sin(a)])
            })
            .collect()
    };
    lines.push(LayoutLine {
        kind: if turbo {
            LineKind::RaisedDivider
        } else {
            LineKind::LaneDashed
        },
        node: ni,
        arm: 0,
        pts: circle(r_div, 0.0, std::f64::consts::TAU, 96),
    });
    if turbo {
        for ai in 0..n.arms.len() {
            let (a_in, a_out) = (&nn.in_seg[ai], &nn.out_seg[ai]);
            if a_in.len() == 2 && a_in.iter().all(|&s| s != super::net::NONE) {
                let pts = lane_pair_mid(
                    &net.segs[a_in[0]],
                    &net.segs[a_in[1]],
                    TURBO_DIVIDER_IN_M,
                    false,
                );
                lines.push(LayoutLine {
                    kind: LineKind::RaisedDivider,
                    node: ni,
                    arm: ai,
                    pts: pts.iter().map(|&p| fx(p)).collect(),
                });
            }
            if a_out.len() == 2 && a_out.iter().all(|&s| s != super::net::NONE) {
                let pts = lane_pair_mid(
                    &net.segs[a_out[0]],
                    &net.segs[a_out[1]],
                    TURBO_DIVIDER_OUT_M,
                    true,
                );
                lines.push(LayoutLine {
                    kind: LineKind::RaisedDivider,
                    node: ni,
                    arm: ai,
                    pts: pts.iter().map(|&p| fx(p)).collect(),
                });
            }
        }
    } else {
        // 模型的環內換道在每一段環道的起點（見 `micro.rs` 的路線：內側走到最後一段才切到外側）
        let (r_in, r_out) = (radius_m - 2.0 * LANE_W, radius_m);
        for (k, segs) in ring.segs.iter().enumerate() {
            let Some(&s0) = segs.first() else { continue };
            let p = net.segs[s0].pts[0];
            let a0 = libm::atan2(p[1] - c[1], p[0] - c[0]);
            let da = RING_BLEND_M / r_div;
            let mut poly = circle(r_out, a0, a0 + da, 6);
            let mut inner = circle(r_in, a0, a0 + da, 6);
            inner.reverse();
            poly.extend(inner);
            zones.push(LayoutZone {
                kind: ZoneKind::RingWeave,
                node: ni,
                arm: ring.order[k],
                poly,
            });
        }
    }
}

/// 轉角護島：每個來向「右手邊」最近的下一個來向之間的角落。畫法沿用實驗室畫面原本的算法。
fn corner_islands(
    ni: usize,
    n: &super::map::Node,
    g: &NodeGeo,
    zones: &mut Vec<LayoutZone>,
    fx: &dyn Fn(Pt) -> Pt,
) {
    const ISLAND_R: f64 = 2.0;
    let c = g.center;
    for (ai, a) in n.arms.iter().enumerate() {
        if a.in_lanes.is_empty() {
            continue;
        }
        let next = n
            .arms
            .iter()
            .enumerate()
            .filter(|(bi, b)| *bi != ai && b.out_lanes > 0)
            .map(|(bi, b)| (bi, (b.angle_deg - a.angle_deg).rem_euclid(360.0)))
            .filter(|(_, d)| (30.0..=150.0).contains(d))
            .min_by(|x, y| x.1.total_cmp(&y.1));
        let Some((bi, _)) = next else { continue };
        let (ga, gb) = (&g.arms[ai], &g.arms[bi]);
        let pa = add(c, ga.rin, ga.lat + ga.in_ext + 2.0);
        let pb = add(c, gb.rin, gb.lat - gb.out_ext_near - 2.0);
        let det = ga.u[0] * gb.u[1] - ga.u[1] * gb.u[0];
        if det.abs() < 1e-9 {
            continue;
        }
        let w = [pb[0] - pa[0], pb[1] - pa[1]];
        let t = (w[0] * gb.u[1] - w[1] * gb.u[0]) / det;
        let corner = add(pa, ga.u, t);
        let to_c = [c[0] - corner[0], c[1] - corner[1]];
        let l = to_c[0].hypot(to_c[1]).max(1e-9);
        let mid = add(corner, [to_c[0] / l, to_c[1] / l], 0.8);
        let poly: Vec<Pt> = (0..16)
            .map(|i| {
                let ang = std::f64::consts::TAU * f64::from(i) / 16.0;
                [
                    mid[0] + ISLAND_R * libm::cos(ang),
                    mid[1] + ISLAND_R * libm::sin(ang),
                ]
            })
            .map(fx)
            .collect();
        zones.push(LayoutZone {
            kind: ZoneKind::CornerIsland,
            node: ni,
            arm: ai,
            poly,
        });
    }
}
