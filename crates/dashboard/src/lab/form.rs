//! 自訂路口表單：輸入框的文字 → `MapSpec`。純計算，不碰瀏覽器，方便在主機上測試。
//!
//! 數字欄位用字串保存（使用者還在打字時不要被吃掉），按下去才解析。
//! 解析失敗與規格不合法都回中文訊息：後者直接用 `MapSpec::build` 回的 `LabError`。

use signalforge_shared::lab::map::{
    ControlKind, JunctionKind, LeftPhasing, MapSpec, SignalCfg, Timing,
};
use signalforge_shared::lab::{Demand, LabMap};

#[derive(Debug, Clone, PartialEq)]
pub struct SpecForm {
    pub kind: JunctionKind,
    pub control: ControlKind,
    pub major_lanes: u8,
    pub minor_lanes: u8,
    pub left_lanes: u8,
    pub left_offset: bool,
    pub timing: Timing,
    pub phasing: LeftPhasing,
    /// 空字串＝自動。
    pub cycle: String,
    pub yellow: String,
    pub all_red: String,
    pub pedestrian: String,
    pub min_green: String,
    pub max_green: String,
    pub gap: String,
    pub ring_radius: String,
    pub ring_lanes: u8,
    pub legs: u8,
    pub turbo: bool,
    pub major_vph: String,
    pub minor_vph: String,
    /// 百分比（0–100）。
    pub left_pct: String,
    pub right_pct: String,
    pub approach_len: String,
    pub speed_kmh: String,
    pub drive_left: bool,
}

impl Default for SpecForm {
    fn default() -> Self {
        let d = MapSpec::default();
        let s = SignalCfg::default();
        Self {
            kind: d.kind,
            control: d.control,
            major_lanes: d.major_through_lanes,
            minor_lanes: d.minor_through_lanes,
            left_lanes: d.left_lanes,
            left_offset: d.left_offset,
            timing: s.timing,
            phasing: s.left,
            cycle: String::new(),
            yellow: String::new(),
            all_red: String::new(),
            pedestrian: String::new(),
            min_green: num(s.min_green_s),
            max_green: num(s.max_green_s),
            gap: num(s.gap_s),
            ring_radius: num(d.ring_radius_m),
            ring_lanes: d.ring_lanes,
            legs: d.legs,
            turbo: d.turbo,
            major_vph: num(d.major_vph),
            minor_vph: num(d.minor_vph),
            left_pct: num(d.left_share * 100.0),
            right_pct: num(d.right_share * 100.0),
            approach_len: num(d.approach_len_m),
            speed_kmh: num(d.speed_kmh),
            drive_left: d.drive_left,
        }
    }
}

/// 去掉多餘的小數尾巴（15.000000000000002 → 15）。
fn num(v: f64) -> String {
    let r = (v * 1000.0).round() / 1000.0;
    format!("{r}")
}

fn parse(name: &str, s: &str) -> Result<f64, String> {
    let t = s.trim();
    t.parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .ok_or_else(|| format!("「{name}」要填數字，現在是「{t}」"))
}

fn parse_opt(name: &str, s: &str) -> Result<Option<f64>, String> {
    if s.trim().is_empty() {
        Ok(None)
    } else {
        parse(name, s).map(Some)
    }
}

impl SpecForm {
    /// 表單 → `MapSpec`（還沒驗證範圍，範圍由 `MapSpec::validate` 檢查）。
    pub fn to_spec(&self) -> Result<MapSpec, String> {
        let signal = SignalCfg {
            timing: self.timing,
            left: self.phasing,
            cycle_s: parse_opt("週期", &self.cycle)?,
            yellow_s: parse_opt("黃燈", &self.yellow)?,
            all_red_s: parse_opt("全紅", &self.all_red)?,
            min_green_s: parse("最短綠", &self.min_green)?,
            max_green_s: parse("最長綠", &self.max_green)?,
            gap_s: parse("斷流空檔", &self.gap)?,
            phases: None,
            pedestrian_s: parse_opt("行人專用時相", &self.pedestrian)?,
        };
        Ok(MapSpec {
            kind: self.kind,
            major_through_lanes: self.major_lanes,
            minor_through_lanes: self.minor_lanes,
            left_lanes: self.left_lanes,
            left_offset: self.left_offset,
            control: self.control,
            signal,
            ring_radius_m: parse("圓環外緣半徑", &self.ring_radius)?,
            ring_lanes: self.ring_lanes,
            legs: self.legs,
            major_vph: parse("主要道路流量", &self.major_vph)?,
            minor_vph: parse("次要道路流量", &self.minor_vph)?,
            left_share: parse("左轉比例", &self.left_pct)? / 100.0,
            right_share: parse("右轉比例", &self.right_pct)? / 100.0,
            approach_len_m: parse("進口長度", &self.approach_len)?,
            speed_kmh: parse("速限", &self.speed_kmh)?,
            drive_left: self.drive_left,
            turbo: self.turbo,
        })
    }

    /// 表單 → 地圖與車流。錯誤訊息直接給人看。
    pub fn build(&self) -> Result<(LabMap, Demand), String> {
        let spec = self.to_spec()?;
        let (mut map, demand) = spec.build().map_err(|e| e.0)?;
        map.name = "自訂路口".to_string();
        Ok((map, demand))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 預設表單等於預設規格() {
        let spec = SpecForm::default().to_spec().unwrap();
        // 百分比來回換算可能差 1e-16，逐欄比
        let d = MapSpec::default();
        assert_eq!(spec.kind, d.kind);
        assert_eq!(spec.signal, d.signal);
        assert_eq!(spec.major_vph, d.major_vph);
        assert!((spec.left_share - d.left_share).abs() < 1e-12);
        assert!((spec.right_share - d.right_share).abs() < 1e-12);
        assert_eq!(spec.approach_len_m, d.approach_len_m);
    }

    #[test]
    fn 預設表單能生成地圖() {
        let (map, demand) = SpecForm::default().build().unwrap();
        assert_eq!(map.name, "自訂路口");
        assert!(demand.total_vph() > 0.0);
    }

    #[test]
    fn 不是數字給中文訊息() {
        let f = SpecForm {
            major_vph: "abc".into(),
            ..SpecForm::default()
        };
        let e = f.build().unwrap_err();
        assert!(e.contains("主要道路流量") && e.contains("abc"), "{e}");
    }

    #[test]
    fn 規格不合法用生成器回的訊息() {
        // 偏心式需要左轉專用道
        let f = SpecForm {
            left_lanes: 0,
            left_offset: true,
            ..SpecForm::default()
        };
        let e = f.build().unwrap_err();
        assert!(e.contains("偏心式"), "{e}");
        // 左轉與右轉比例總和超過 100%
        let f = SpecForm {
            left_pct: "70".into(),
            right_pct: "50".into(),
            ..SpecForm::default()
        };
        assert!(f.build().unwrap_err().contains("總和不可超過 100%"));
    }

    #[test]
    fn 週期空白是自動() {
        let mut f = SpecForm::default();
        assert_eq!(f.to_spec().unwrap().signal.cycle_s, None);
        f.cycle = " 90 ".into();
        assert_eq!(f.to_spec().unwrap().signal.cycle_s, Some(90.0));
    }

    #[test]
    fn 圓環與丁字都能生成() {
        let f = SpecForm {
            kind: JunctionKind::Roundabout,
            ..SpecForm::default()
        };
        assert!(f.build().is_ok());
        let f = SpecForm {
            kind: JunctionKind::Tee,
            ..SpecForm::default()
        };
        assert!(f.build().is_ok());
    }
}
