//! 指標。
//!
//! 效率：延滯（實際旅行時間減自由流時間）、停車次數、通過量、最大排隊。
//! 安全替代指標（三項，皆為計數）：
//! - `conflicts`：衝突區重疊——兩台動線在幾何上相交的車，同時（中心都在交點 3.25 公尺內）佔用交點。
//! - `red_entries`：紅燈或全紅期間通過停止線的次數（黃燈進入不算）。
//! - `risky_gaps`：讓行（許可式左轉、次要道路、圓環進入）時，接受的真實空檔小於 3 秒的次數。
//!
//! 延滯統計涵蓋「到本次模擬結束為止產生的所有車」：已通過的用完整延滯，
//! 還在系統內（含排在入口外的）的用「到目前為止的延滯」，避免過飽和時只算跑得完的車而低估。

use serde::{Deserialize, Serialize};

use super::map::{Turn, VehicleKind};

/// 一次模擬的結果。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RunMetrics {
    pub duration_s: f64,
    pub spawned: f64,
    pub finished: f64,
    pub unfinished: f64,
    /// 通過量（veh/h，已通過的車數換算成每小時）。
    pub throughput_vph: f64,
    pub mean_delay_s: f64,
    pub p50_delay_s: f64,
    pub p90_delay_s: f64,
    pub p95_delay_s: f64,
    /// 每台車平均停車次數。
    pub mean_stops: f64,
    /// 最大排隊（同一來向同時停著的車數的最大值）。
    pub max_queue_veh: f64,
    pub delay_left_s: f64,
    pub delay_through_s: f64,
    pub delay_right_s: f64,
    pub conflicts: f64,
    pub red_entries: f64,
    pub risky_gaps: f64,
    /// 三項安全替代指標的總和。
    pub safety_events: f64,
    /// 號誌路口實際平均週期（秒，沒有號誌或不足兩個週期為 0）。
    pub avg_cycle_s: f64,
    /// 各車種的車輛數（到目前為止產生並進入系統的）。
    #[serde(default)]
    pub n_car: f64,
    #[serde(default)]
    pub n_moto: f64,
    #[serde(default)]
    pub n_bike: f64,
    /// 各車種的平均延滯（秒）。
    #[serde(default)]
    pub delay_car_s: f64,
    #[serde(default)]
    pub delay_moto_s: f64,
    #[serde(default)]
    pub delay_bike_s: f64,
    /// 衝突依車種拆開（總和等於 `conflicts`）：汽車之間、涉及機車（不含自行車）、涉及自行車。
    #[serde(default)]
    pub conflicts_car: f64,
    #[serde(default)]
    pub conflicts_moto: f64,
    #[serde(default)]
    pub conflicts_bike: f64,
    /// 路邊臨停（避車灣題目）：完成的臨停次數、被臨停車擋住過的車數（排在臨停車後面的連鎖，每輛只算一次）、
    /// 從臨停那個來向進來並通過的車數、那個來向的最長排隊。沒有臨停的路口全是 0。
    #[serde(default)]
    pub curb_stops: f64,
    #[serde(default)]
    pub blocked_by_stop: f64,
    #[serde(default)]
    pub finished_curb_arm: f64,
    #[serde(default)]
    pub max_queue_curb_arm: f64,
    /// 臨停那個來向、不是臨停車的車的平均延滯（秒；只算已通過的）。
    #[serde(default)]
    pub delay_curb_arm_s: f64,
    /// 被擋住的車換到旁邊車道繞過臨停車的次數。
    #[serde(default)]
    pub bypass_changes: f64,
    /// 避車灣滿了、沒停成而照常往前開的臨停車數。
    #[serde(default)]
    pub curb_skipped: f64,
    /// 被臨停車擋住的車在連鎖裡停滯的車輛秒數（總和；紅燈本來就要等的部分也在內，所以是上限）。
    #[serde(default)]
    pub blocked_wait_s: f64,
    /// 圓環環道內換車道的次數（一般雙車道圓環：內側車道的車出環前切到外側車道；渦輪式不換道，為 0）。
    #[serde(default)]
    pub ring_changes: f64,
    /// 其中換進去的當下，目標車道上有車太近（上游來車 3 秒內到、或車身蓋住）的次數；模型不讓換道的車等空檔，這項只量不管。
    #[serde(default)]
    pub ring_changes_risky: f64,
    /// 十字路口：主要道路（來向 0、2）與次要道路（來向 1、3）的車平均延滯（秒）。
    #[serde(default)]
    pub delay_major_s: f64,
    #[serde(default)]
    pub delay_minor_s: f64,
    /// 十字路口：次要道路（來向 1、3）進來的車，已通過路口的輛數與到目前為止進來的總輛數（含還沒通過的）。
    /// 過飽和時支道找不到空檔，「平均延滯」只算進來的車、看不出來過不去，要看這兩個數字。
    #[serde(default)]
    pub finished_minor: f64,
    #[serde(default)]
    pub entered_minor: f64,
    /// 感應式的左轉專用時相：被跳過的次數、比固定配時給的綠燈省下的秒數、多給的秒數（固定配時全是 0）。
    #[serde(default)]
    pub left_skips: f64,
    #[serde(default)]
    pub left_saved_s: f64,
    #[serde(default)]
    pub left_extra_s: f64,
}

pub(crate) fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

/// 逐台車的紀錄（算指標用）。
#[derive(Debug, Clone, Copy)]
pub(crate) struct VehRecord {
    pub delay: f64,
    pub stops: u32,
    pub turn: Turn,
    pub finished: bool,
    pub kind: VehicleKind,
    /// 進入的來向（十字路口：偶數是主要道路、奇數是次要道路）。
    pub arm: u8,
}

impl RunMetrics {
    pub(crate) fn from_records(
        duration_s: f64,
        recs: &[VehRecord],
        pending_delays: &[f64],
        max_queue: u32,
        conflicts: u32,
        red_entries: u32,
        risky_gaps: u32,
        avg_cycle_s: f64,
        conflicts_by: [u32; 3],
    ) -> Self {
        let mut delays: Vec<f64> = recs.iter().map(|r| r.delay).collect();
        delays.extend_from_slice(pending_delays);
        let n = delays.len();
        let mean = if n > 0 {
            delays.iter().sum::<f64>() / n as f64
        } else {
            0.0
        };
        delays.sort_by(f64::total_cmp);
        let finished = recs.iter().filter(|r| r.finished).count() as f64;
        let by_turn = |t: Turn| {
            let v: Vec<f64> = recs
                .iter()
                .filter(|r| r.turn == t)
                .map(|r| r.delay)
                .collect();
            if v.is_empty() {
                0.0
            } else {
                v.iter().sum::<f64>() / v.len() as f64
            }
        };
        let stops: u32 = recs.iter().map(|r| r.stops).sum();
        let by_kind = |k: VehicleKind| {
            let v: Vec<f64> = recs
                .iter()
                .filter(|r| r.kind == k)
                .map(|r| r.delay)
                .collect();
            let mean = if v.is_empty() {
                0.0
            } else {
                v.iter().sum::<f64>() / v.len() as f64
            };
            (v.len() as f64, mean)
        };
        let (n_car, delay_car_s) = by_kind(VehicleKind::Car);
        let (n_moto, delay_moto_s) = by_kind(VehicleKind::Motorcycle);
        let (n_bike, delay_bike_s) = by_kind(VehicleKind::Bicycle);
        let by_road = |odd: bool| {
            let v: Vec<f64> = recs
                .iter()
                .filter(|r| (r.arm % 2 == 1) == odd)
                .map(|r| r.delay)
                .collect();
            if v.is_empty() {
                0.0
            } else {
                v.iter().sum::<f64>() / v.len() as f64
            }
        };
        Self {
            duration_s,
            spawned: n as f64,
            finished,
            unfinished: n as f64 - finished,
            throughput_vph: finished * 3600.0 / duration_s.max(1.0),
            mean_delay_s: mean,
            p50_delay_s: percentile(&delays, 0.50),
            p90_delay_s: percentile(&delays, 0.90),
            p95_delay_s: percentile(&delays, 0.95),
            mean_stops: if recs.is_empty() {
                0.0
            } else {
                f64::from(stops) / recs.len() as f64
            },
            max_queue_veh: f64::from(max_queue),
            delay_left_s: by_turn(Turn::Left),
            delay_through_s: by_turn(Turn::Through),
            delay_right_s: by_turn(Turn::Right),
            conflicts: f64::from(conflicts),
            red_entries: f64::from(red_entries),
            risky_gaps: f64::from(risky_gaps),
            safety_events: f64::from(conflicts + red_entries + risky_gaps),
            avg_cycle_s,
            n_car,
            n_moto,
            n_bike,
            delay_car_s,
            delay_moto_s,
            delay_bike_s,
            conflicts_car: f64::from(conflicts_by[0]),
            conflicts_moto: f64::from(conflicts_by[1]),
            conflicts_bike: f64::from(conflicts_by[2]),
            curb_stops: 0.0,
            blocked_by_stop: 0.0,
            finished_curb_arm: 0.0,
            max_queue_curb_arm: 0.0,
            delay_curb_arm_s: 0.0,
            bypass_changes: 0.0,
            curb_skipped: 0.0,
            blocked_wait_s: 0.0,
            ring_changes: 0.0,
            ring_changes_risky: 0.0,
            delay_major_s: by_road(false),
            delay_minor_s: by_road(true),
            finished_minor: recs.iter().filter(|r| r.arm % 2 == 1 && r.finished).count() as f64,
            entered_minor: recs.iter().filter(|r| r.arm % 2 == 1).count() as f64,
            left_skips: 0.0,
            left_saved_s: 0.0,
            left_extra_s: 0.0,
        }
    }

    /// 多個種子取平均（計數類也取平均）。
    pub fn mean_of(runs: &[RunMetrics]) -> RunMetrics {
        let n = runs.len().max(1) as f64;
        let avg = |f: fn(&RunMetrics) -> f64| runs.iter().map(f).sum::<f64>() / n;
        RunMetrics {
            duration_s: avg(|r| r.duration_s),
            spawned: avg(|r| r.spawned),
            finished: avg(|r| r.finished),
            unfinished: avg(|r| r.unfinished),
            throughput_vph: avg(|r| r.throughput_vph),
            mean_delay_s: avg(|r| r.mean_delay_s),
            p50_delay_s: avg(|r| r.p50_delay_s),
            p90_delay_s: avg(|r| r.p90_delay_s),
            p95_delay_s: avg(|r| r.p95_delay_s),
            mean_stops: avg(|r| r.mean_stops),
            max_queue_veh: avg(|r| r.max_queue_veh),
            delay_left_s: avg(|r| r.delay_left_s),
            delay_through_s: avg(|r| r.delay_through_s),
            delay_right_s: avg(|r| r.delay_right_s),
            conflicts: avg(|r| r.conflicts),
            red_entries: avg(|r| r.red_entries),
            risky_gaps: avg(|r| r.risky_gaps),
            safety_events: avg(|r| r.safety_events),
            avg_cycle_s: avg(|r| r.avg_cycle_s),
            n_car: avg(|r| r.n_car),
            n_moto: avg(|r| r.n_moto),
            n_bike: avg(|r| r.n_bike),
            delay_car_s: avg(|r| r.delay_car_s),
            delay_moto_s: avg(|r| r.delay_moto_s),
            delay_bike_s: avg(|r| r.delay_bike_s),
            conflicts_car: avg(|r| r.conflicts_car),
            conflicts_moto: avg(|r| r.conflicts_moto),
            conflicts_bike: avg(|r| r.conflicts_bike),
            curb_stops: avg(|r| r.curb_stops),
            blocked_by_stop: avg(|r| r.blocked_by_stop),
            finished_curb_arm: avg(|r| r.finished_curb_arm),
            max_queue_curb_arm: avg(|r| r.max_queue_curb_arm),
            delay_curb_arm_s: avg(|r| r.delay_curb_arm_s),
            bypass_changes: avg(|r| r.bypass_changes),
            curb_skipped: avg(|r| r.curb_skipped),
            blocked_wait_s: avg(|r| r.blocked_wait_s),
            ring_changes: avg(|r| r.ring_changes),
            ring_changes_risky: avg(|r| r.ring_changes_risky),
            delay_major_s: avg(|r| r.delay_major_s),
            delay_minor_s: avg(|r| r.delay_minor_s),
            finished_minor: avg(|r| r.finished_minor),
            entered_minor: avg(|r| r.entered_minor),
            left_skips: avg(|r| r.left_skips),
            left_saved_s: avg(|r| r.left_saved_s),
            left_extra_s: avg(|r| r.left_extra_s),
        }
    }
}
