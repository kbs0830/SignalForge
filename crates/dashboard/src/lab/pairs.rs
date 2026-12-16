//! 「要比什麼」：預設的兩種設計組合、車流倍率，以及把它們變成可以跑的兩側（地圖＋車流）。
//!
//! 純計算，不碰瀏覽器，有單元測試鎖住每個預設組的兩邊都真的存在。

use signalforge_shared::lab::Demand;
use signalforge_shared::lab::map::{
    ControlKind, LabMap, LeftPhasing, MapSpec, SignalCfg, Timing, templates,
};

/// 兩邊用同一個種子：只是示範用的一組車流，結論另外用 5 個固定種子算。
pub const LIVE_SEED: u64 = 1;

/// 車流：離峰、平常、尖峰。倍率是我們自己的假設，不是實測。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Peak {
    Off,
    Normal,
    Rush,
}

impl Peak {
    pub const ALL: [Peak; 3] = [Peak::Off, Peak::Normal, Peak::Rush];

    pub fn factor(self) -> f64 {
        match self {
            Peak::Off => 0.5,
            Peak::Normal => 1.0,
            Peak::Rush => 1.3,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Peak::Off => "離峰",
            Peak::Normal => "平常",
            Peak::Rush => "尖峰",
        }
    }
}

/// 模板的流量乘上倍率（每個進口各乘；車種比例與轉向比例不變）。
pub fn scale_demand(d: &Demand, k: f64) -> Demand {
    let mut out = d.clone();
    for f in &mut out.flows {
        f.veh_per_hour *= k;
    }
    out
}

/// 一側：名牌上的名稱、地圖、車流。
#[derive(Debug, Clone)]
pub struct Side {
    pub label: String,
    pub map: LabMap,
    pub demand: Demand,
}

impl Side {
    fn from_spec(label: &str, spec: &MapSpec) -> Result<Self, String> {
        let (mut map, demand) = spec.build().map_err(|e| e.0)?;
        map.name = label.to_string();
        Ok(Self {
            label: label.to_string(),
            map,
            demand,
        })
    }

    pub fn from_template(id: &str, label: &str) -> Result<Self, String> {
        let p = LabMap::template(id).map_err(|e| e.0)?;
        Ok(Self {
            label: label.to_string(),
            map: p.map,
            demand: p.demand,
        })
    }
}

/// 全部進口的總流量（veh/h），用來判斷兩邊車流是否相同。
pub fn total_vph(d: &Demand) -> f64 {
    d.flows.iter().map(|f| f.veh_per_hour).sum()
}

/// 這一組主要看哪一類車的數字。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Focus {
    /// 全部車輛。
    #[default]
    All,
    /// 機車：數字列與差距句只算機車（機車平均延滯、涉及機車的衝突）。
    Moto,
}

/// 一個預設的比較組。
#[derive(Debug, Clone, Copy)]
pub struct Preset {
    pub id: &'static str,
    /// 按鈕上的字。
    pub label: &'static str,
    /// 兩張圖上方的白話說明：這一組在看什麼。
    pub blurb: &'static str,
    pub focus: Focus,
    /// 差距句說「看不出差別」時補上的原因（只寫 docs/LAB-MODEL.md 有寫的說法）；沒有就留空。
    pub why_flat: &'static str,
}

/// 預設的比較組。第一個是預設。
pub const PRESETS: &[Preset] = &[
    Preset {
        id: "left_lane",
        label: "左轉車道：直左共用 對 左轉專用道",
        blurb: "左轉車和直行車擠在同一條車道，對比另外畫出左轉專用道。看每輛車平均要等多久。",
        focus: Focus::All,
        why_flat: "",
    },
    Preset {
        id: "moto",
        label: "機車左轉：兩段式待轉 對 直接左轉",
        blurb: "機車要左轉，可以先騎進待轉區、等下一個綠燈再過（兩段式），也可以直接左轉。這一組只看機車：機車的平均等待，和涉及機車的衝突。",
        focus: Focus::Moto,
        why_flat: "模型的結果本來就是這樣：兩段式左轉在本模型下沒有顯示出衝突改善（docs/LAB-MODEL.md §10：5 個種子平均，涉機車衝突的次數很小、未做檢定，分不出差別），代價是機車多等約 1 秒。模型假設機車在次車道並行、不被汽車擋住。",
    },
    Preset {
        id: "phasing",
        label: "左轉時相：許可式 對 保護式",
        blurb: "許可式：左轉車看空檔穿越對向直行車。保護式：左轉車有自己的綠燈。看等待與衝突各差多少。",
        focus: Focus::All,
        why_flat: "",
    },
    Preset {
        id: "timing",
        label: "號誌怎麼開：固定配時 對 感應配時",
        blurb: "固定配時：綠燈秒數照表走。感應配時：依車流偵測延長或縮短。這裡的車流是對稱的，感應式不一定比較好。",
        focus: Focus::All,
        why_flat: "",
    },
    Preset {
        id: "stop_signal",
        label: "要不要號誌：兩向停車 對 號誌路口",
        blurb: "沒有號誌、靠停車標誌讓行，對比裝上號誌。看衝突少了多少、等待多了多少。",
        focus: Focus::All,
        why_flat: "",
    },
    Preset {
        id: "chongzheng",
        label: "中正路交流道：現況 對 分流時相",
        blurb: "中正路兩個相鄰的路口，現況的號誌時相，對比把車流分開放行的分流時相。",
        focus: Focus::All,
        why_flat: "",
    },
    Preset {
        id: "custom",
        label: "自己選",
        blurb: "自己挑兩個路口模板並排比。各模板的車流不一定相同，兩邊車流不同時數字不能直接比。",
        focus: Focus::All,
        why_flat: "",
    },
];

pub const DEFAULT_PRESET: &str = "left_lane";

pub fn preset(id: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|p| p.id == id)
}

/// 模板選單的分組：沒列到的 id 歸到「其他」。
pub const TPL_GROUPS: &[(&str, &[&str])] = &[
    (
        "台灣常見路口（號誌）",
        &[
            "simple_cross",
            "cross",
            "large_cross",
            "offset_left_cross",
            "tee",
        ],
    ),
    ("無號誌（標誌管制）", &["all_way_stop", "two_way_stop"]),
    (
        "圓環",
        &["roundabout_1", "roundabout_2", "nl_turbo_roundabout"],
    ),
    (
        "日本（靠左行駛）",
        &[
            "jp_right_turn_lane",
            "jp_right_arrow",
            "jp_two_way_stop",
            "jp_all_way_stop",
            "jp_scramble",
            "jp_genpatsu_none",
            "jp_genpatsu_two_stage",
        ],
    ),
    (
        "台灣機車設施（機車占 40%）",
        &["tw_moto_none", "tw_moto_box", "tw_moto_two_stage"],
    ),
    (
        "荷蘭自行車設施（自行車占 30%）",
        &["nl_conventional", "nl_protected_intersection"],
    ),
    ("中正路交流道", &["chongzheng", "chongzheng_split"]),
];

/// 與比較頁 A、B 組同一個基礎路口：2 車道加左轉專用道、每進口 500 veh/h。
fn signal_base() -> MapSpec {
    MapSpec {
        left_lanes: 1,
        major_vph: 500.0,
        minor_vph: 500.0,
        ..MapSpec::default()
    }
}

fn with_signal(f: impl FnOnce(&mut SignalCfg)) -> MapSpec {
    let mut s = SignalCfg::default();
    f(&mut s);
    MapSpec {
        signal: s,
        ..signal_base()
    }
}

/// 單車道、每進口 300 veh/h 的十字路口（比較頁 A 組標誌那一批的基礎）。
fn single_lane_base() -> MapSpec {
    MapSpec {
        major_through_lanes: 1,
        minor_through_lanes: 1,
        left_lanes: 0,
        major_vph: 300.0,
        minor_vph: 300.0,
        ..MapSpec::default()
    }
}

/// 模板在選單上的名字。
pub fn template_label(id: &str) -> String {
    templates()
        .iter()
        .find(|t| t.id == id)
        .map_or_else(|| id.to_string(), |t| t.label.to_string())
}

/// 取一個模板的兩側（自己選用）。
pub fn pick_side(id: &str) -> Result<Side, String> {
    Side::from_template(id, &template_label(id))
}

/// 預設組 → 兩側。`custom` 要用 [`pick_side`]。
pub fn build_preset(id: &str) -> Result<(Side, Side), String> {
    match id {
        "moto" => Ok((
            Side::from_template("tw_moto_two_stage", "機車兩段式待轉")?,
            Side::from_template("tw_moto_none", "左轉專用道直接左轉")?,
        )),
        "left_lane" => Ok((
            Side::from_spec(
                "直行左轉共用車道",
                &MapSpec {
                    left_lanes: 0,
                    ..signal_base()
                },
            )?,
            Side::from_spec("左轉專用道", &signal_base())?,
        )),
        "phasing" => Ok((
            Side::from_spec(
                "許可式左轉",
                &with_signal(|s| s.left = LeftPhasing::Permissive),
            )?,
            Side::from_spec(
                "保護式左轉",
                &with_signal(|s| s.left = LeftPhasing::Protected),
            )?,
        )),
        "timing" => Ok((
            Side::from_spec("固定配時", &with_signal(|s| s.timing = Timing::Fixed))?,
            Side::from_spec("感應配時", &with_signal(|s| s.timing = Timing::Actuated))?,
        )),
        "stop_signal" => Ok((
            Side::from_spec(
                "兩向停車",
                &MapSpec {
                    control: ControlKind::TwoWayStop,
                    ..single_lane_base()
                },
            )?,
            Side::from_spec(
                "號誌路口",
                &MapSpec {
                    control: ControlKind::Signal,
                    ..single_lane_base()
                },
            )?,
        )),
        "chongzheng" => Ok((
            Side::from_template("chongzheng", "現況")?,
            Side::from_template("chongzheng_split", "分流時相")?,
        )),
        _ => Err(format!("沒有這個比較組：{id}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use signalforge_shared::lab::LabSim;

    #[test]
    fn 每個預設組的兩邊都存在而且能開跑() {
        for id in PRESETS.iter().map(|p| p.id).filter(|id| *id != "custom") {
            let (a, b) = build_preset(id).unwrap_or_else(|e| panic!("{id}: {e}"));
            for s in [&a, &b] {
                let mut sim = LabSim::new(&s.map, &s.demand, LIVE_SEED)
                    .unwrap_or_else(|e| panic!("{id}/{}: {}", s.label, e.0));
                sim.run(5.0);
                assert!(!sim.layout().arms.is_empty());
            }
            // 預設組兩邊的車流要相同，數字才能直接比
            assert!(
                (total_vph(&a.demand) - total_vph(&b.demand)).abs() < 1e-6,
                "{id}: 兩邊車流不同 {} {}",
                total_vph(&a.demand),
                total_vph(&b.demand)
            );
        }
        assert_eq!(PRESETS[0].id, DEFAULT_PRESET);
        assert!(preset("moto").is_some_and(|p| p.focus == Focus::Moto));
        assert!(build_preset("nope").is_err());
    }

    #[test]
    fn 兩段式與左轉專用道的比較組真的差在待轉區() {
        let (a, b) = build_preset("moto").unwrap();
        let wait = |s: &Side| {
            LabSim::new(&s.map, &s.demand, 1)
                .unwrap()
                .layout()
                .zones
                .iter()
                .filter(|z| z.kind == signalforge_shared::lab::layout::ZoneKind::WaitBox)
                .count()
        };
        assert!(wait(&a) > 0, "兩段式要有待轉區");
        assert_eq!(wait(&b), 0);
        // 另一邊有左轉專用道
        let bay = LabSim::new(&b.map, &b.demand, 1)
            .unwrap()
            .layout()
            .arms
            .iter()
            .any(|x| x.bay_lanes > 0);
        assert!(bay);
    }

    #[test]
    fn 預設組各邊的流程與選單裡的模板都存在() {
        for (_, ids) in TPL_GROUPS {
            for id in *ids {
                assert!(pick_side(id).is_ok(), "{id}");
            }
        }
        // 選單涵蓋全部模板
        let listed: Vec<&str> = TPL_GROUPS
            .iter()
            .flat_map(|(_, v)| v.iter().copied())
            .collect();
        for t in templates() {
            assert!(listed.contains(&t.id), "選單漏了 {}", t.id);
        }
    }

    #[test]
    fn 車流倍率只乘流量() {
        let (a, _) = build_preset("left_lane").unwrap();
        let peak = scale_demand(&a.demand, Peak::Rush.factor());
        assert!((peak.flows[0].veh_per_hour - a.demand.flows[0].veh_per_hour * 1.3).abs() < 1e-9);
        assert_eq!(peak.moto_share, a.demand.moto_share);
        let off = scale_demand(&a.demand, Peak::Off.factor());
        assert!(
            off.flows
                .iter()
                .zip(&a.demand.flows)
                .all(|(x, y)| x.veh_per_hour <= y.veh_per_hour)
        );
    }
}
