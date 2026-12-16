//! 路口實驗室的車輛動作：只管「畫面」，不碰模擬。
//!
//! 微觀模擬每 0.1 秒（模擬時間）才前進一步，畫面一秒六十幀，不補間車子就會一格一格跳。
//! 這裡把「上一步」與「最新一步」的快照依步內進度 `frac` 線性補間，顯示時間比模擬慢一步；
//! 另外每台車記一點狀態：車頭方向平滑（過彎時不突然轉）、煞車燈遲滯（不閃）、方向燈只在路口附近打、
//! 新出現的車淡入。模擬裡的位置、速度、數字一個都不改。

use std::collections::HashMap;

use signalforge_shared::lab::map::{Turn, VehicleKind};
use signalforge_shared::lab::micro::VehFrame;
use signalforge_shared::lab::params::DT;

/// 相鄰兩步的位移超過這個距離（公尺）就當成跳段（換路段、橫向偏移重設），不補間。
const JUMP_M: f64 = 6.0;
/// 車頭方向平滑的時間常數（模擬秒）。
const HEADING_TAU: f64 = 0.12;
/// 加速度平滑的時間常數（模擬秒）。
const ACC_TAU: f64 = 0.3;
/// 進路口前多遠開始打方向燈（公尺，從路口中心算，含路口半徑）。
const BLINK_RANGE_M: f64 = 26.0;
/// 新出現的車淡入多久（模擬秒）。
const FADE_IN_S: f64 = 0.5;

/// 路口幾何：中心與半徑（公尺），方向燈用。
#[derive(Debug, Clone, Copy)]
pub struct NodeGeo {
    pub x: f64,
    pub y: f64,
    pub r: f64,
}

/// 要畫的一台車：位置、方向已補間，燈號與透明度已算好。
#[derive(Debug, Clone)]
pub struct DrawVeh {
    pub v: VehFrame,
    pub brake: bool,
    /// 方向燈目前亮著的那一側：+1 左、-1 右、0 不亮。
    pub blink: i8,
    pub alpha: f64,
}

#[derive(Debug, Clone, Copy)]
struct St {
    heading: f64,
    acc_s: f64,
    brake: bool,
    age: f64,
    /// 已經進過路口。
    inside: bool,
    /// 這個路口已經轉完，方向燈關掉，直到離路口夠遠。
    done: bool,
    seen: u64,
}

#[derive(Default)]
pub struct Motion {
    st: HashMap<u32, St>,
    last_td: Option<f64>,
    epoch: u64,
}

fn wrap180(d: f64) -> f64 {
    (d + 180.0).rem_euclid(360.0) - 180.0
}

/// 兩個角度（度）沿短的那邊內插。
fn lerp_angle(a: f64, b: f64, k: f64) -> f64 {
    (a + wrap180(b - a) * k).rem_euclid(360.0)
}

impl Motion {
    /// 算這一幀要畫的車。
    /// `prev`：上一步的車；`cur`：最新一步的車，模擬時間 `cur_t`；`frac`：目前在兩步之間走了多少（0..1）；
    /// 暫停時 `frac` 與 `cur_t` 都不變，顯示時間不動，狀態也就不動。
    pub fn blend(
        &mut self,
        prev: &[VehFrame],
        cur: &[VehFrame],
        cur_t: f64,
        frac: f64,
        nodes: &[NodeGeo],
    ) -> Vec<DrawVeh> {
        self.epoch += 1;
        let frac = frac.clamp(0.0, 1.0);
        // 顯示時間 = 上一步的時間 + 步內進度
        let td = cur_t - DT * (1.0 - frac);
        let dts = self.last_td.map_or(0.0, |l| (td - l).clamp(0.0, 0.5));
        self.last_td = Some(td);
        let prev_by_id: HashMap<u32, &VehFrame> = prev.iter().map(|v| (v.id, v)).collect();
        let mut out = Vec::with_capacity(cur.len());
        for c in cur {
            let mut v = c.clone();
            if let Some(p) = prev_by_id.get(&c.id) {
                let jump = (c.x - p.x).hypot(c.y - p.y) > JUMP_M
                    || wrap180(c.heading_deg - p.heading_deg).abs() > 100.0;
                if !jump {
                    v.x = p.x + (c.x - p.x) * frac;
                    v.y = p.y + (c.y - p.y) * frac;
                    v.heading_deg = lerp_angle(p.heading_deg, c.heading_deg, frac);
                    v.speed = p.speed + (c.speed - p.speed) * frac;
                    v.accel = p.accel + (c.accel - p.accel) * frac;
                }
            }
            let epoch = self.epoch;
            let s = self.st.entry(c.id).or_insert(St {
                heading: v.heading_deg,
                acc_s: v.accel,
                brake: false,
                // 模擬一開始就有的車不淡入
                age: if cur_t < 1.0 { FADE_IN_S } else { 0.0 },
                inside: false,
                done: false,
                seen: epoch,
            });
            s.seen = epoch;
            s.age += dts;
            if dts > 0.0 {
                let k = 1.0 - (-dts / HEADING_TAU).exp();
                s.heading = lerp_angle(s.heading, v.heading_deg, k);
                s.acc_s += (v.accel - s.acc_s) * (1.0 - (-dts / ACC_TAU).exp());
            }
            v.heading_deg = s.heading;
            // 煞車燈：明顯減速才亮；停下來之後一直亮到又開始加速（停等中的車亮著煞車燈）
            if s.acc_s < -1.0 && v.speed > 0.3 {
                s.brake = true;
            } else if s.acc_s > 0.4 || (v.speed >= 0.3 && s.acc_s > -0.4) {
                s.brake = false;
            }
            let blink = if c.kind == VehicleKind::Car && c.turn != Turn::Through {
                blink_side(s, c, nodes)
            } else {
                0
            };
            out.push(DrawVeh {
                v,
                brake: s.brake,
                blink,
                alpha: (s.age / FADE_IN_S).clamp(0.0, 1.0),
            });
        }
        let epoch = self.epoch;
        self.st.retain(|_, s| s.seen == epoch);
        out
    }
}

/// 方向燈：進路口前一小段開始打，一直打到轉出路口為止；之後關掉，離路口夠遠才重新準備。
fn blink_side(s: &mut St, c: &VehFrame, nodes: &[NodeGeo]) -> i8 {
    let Some((d, r)) = nodes
        .iter()
        .map(|n| ((c.x - n.x).hypot(c.y - n.y), n.r))
        .min_by(|a, b| (a.0 - a.1).total_cmp(&(b.0 - b.1)))
    else {
        return 0;
    };
    if d > r + BLINK_RANGE_M + 14.0 {
        s.done = false;
        s.inside = false;
    }
    if d < r {
        s.inside = true;
    } else if s.inside && d > r + 2.0 {
        s.done = true;
    }
    if s.done || d > r + BLINK_RANGE_M {
        return 0;
    }
    match c.turn {
        Turn::Left => 1,
        Turn::Right => -1,
        Turn::Through => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn veh(id: u32, x: f64, h: f64, speed: f64, accel: f64) -> VehFrame {
        VehFrame {
            id,
            x,
            y: 0.0,
            heading_deg: h,
            speed,
            accel,
            len: 4.0,
            turn: Turn::Through,
            kind: VehicleKind::Car,
        }
    }

    #[test]
    fn 兩步之間依進度補間() {
        let mut m = Motion::default();
        let (p, c) = (
            vec![veh(1, 10.0, 0.0, 5.0, 0.0)],
            vec![veh(1, 11.0, 0.0, 5.0, 0.0)],
        );
        let o = m.blend(&p, &c, 5.0, 0.25, &[]);
        assert!((o[0].v.x - 10.25).abs() < 1e-9);
        let o = m.blend(&p, &c, 5.0, 1.0, &[]);
        assert!((o[0].v.x - 11.0).abs() < 1e-9);
    }

    #[test]
    fn 跳段不補間而且方向走短邊() {
        let mut m = Motion::default();
        let o = m.blend(
            &[veh(1, 0.0, 0.0, 5.0, 0.0)],
            &[veh(1, 30.0, 0.0, 5.0, 0.0)],
            5.0,
            0.5,
            &[],
        );
        assert!((o[0].v.x - 30.0).abs() < 1e-9);
        assert!(
            (lerp_angle(350.0, 10.0, 0.5) - 0.0).abs() < 1e-9
                || (lerp_angle(350.0, 10.0, 0.5) - 360.0).abs() < 1e-9
        );
    }

    #[test]
    fn 煞車燈有遲滯不閃() {
        let mut m = Motion::default();
        let mut t = 5.0;
        let mut brake = |m: &mut Motion, acc: f64, speed: f64| {
            t += 0.1;
            let v = [veh(1, 0.0, 0.0, speed, acc)];
            m.blend(&v, &v, t, 1.0, &[])[0].brake
        };
        for _ in 0..10 {
            brake(&mut m, -3.0, 6.0);
        }
        assert!(brake(&mut m, -3.0, 5.0));
        for _ in 0..10 {
            brake(&mut m, 0.0, 0.0);
        }
        assert!(brake(&mut m, 0.0, 0.0), "停下來之後保持亮");
        for _ in 0..10 {
            brake(&mut m, 2.0, 1.0);
        }
        assert!(!brake(&mut m, 2.0, 2.0), "起步後熄");
    }

    #[test]
    fn 直行車不打方向燈而轉彎車在路口前打() {
        let nodes = [NodeGeo {
            x: 0.0,
            y: 0.0,
            r: 10.0,
        }];
        let mut m = Motion::default();
        let mut c = veh(1, -25.0, 0.0, 5.0, 0.0);
        c.turn = Turn::Left;
        let blink = |m: &mut Motion, c: &VehFrame, t: f64| {
            m.blend(
                std::slice::from_ref(c),
                std::slice::from_ref(c),
                t,
                1.0,
                &nodes,
            )[0]
            .blink
        };
        assert_eq!(blink(&mut m, &c, 5.0), 1);
        c.x = -80.0;
        assert_eq!(blink(&mut m, &c, 5.1), 0);
        c.turn = Turn::Through;
        c.x = -25.0;
        assert_eq!(blink(&mut m, &c, 5.2), 0);
    }
}
