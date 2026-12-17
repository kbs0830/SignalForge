//! 批次比較：同樣車流、同樣種子，跑不同地圖與管制，回傳可序列化的結果表。
//!
//! 預設情境分兩組：
//! - A 組「標誌標線」：號誌控制固定不變（或同一車流），只改路口設計與標誌標線。
//! - B 組「燈號控制」：路口設計固定不變，只改號誌控制。

use serde::{Deserialize, Serialize};

use super::map::{ControlKind, Demand, LabError, LabMap, LeftPhasing, MapSpec, SignalCfg, Timing};
use super::metrics::RunMetrics;
use super::micro::LabSim;

/// 一個比較情境。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Scenario {
    pub name: String,
    /// "A"（標誌標線）、"B"（燈號控制）或自訂。
    pub group: String,
    /// 同一組內的比較主題，例如 "lane_marking"、"sign"、"timing"、"left_phasing"、"cycle"、"clearance"。
    pub subgroup: String,
    pub label: String,
    pub map: LabMap,
    pub demand: Demand,
}

/// 一個情境在多個種子上的結果。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScenarioResult {
    pub name: String,
    pub group: String,
    pub subgroup: String,
    pub label: String,
    pub seeds: Vec<u64>,
    pub runs: Vec<RunMetrics>,
    /// 各指標的跨種子平均。
    pub mean: RunMetrics,
    /// 平均延滯的跨種子標準差。
    pub mean_delay_sd_s: f64,
    /// 地圖或車流不合法時的錯誤訊息（此時 `runs` 為空）。
    pub error: Option<String>,
}

/// 同樣的種子、同樣的時長，跑每個情境。
pub fn run_batch(scenarios: &[Scenario], seeds: &[u64], duration_s: f64) -> Vec<ScenarioResult> {
    scenarios
        .iter()
        .map(|sc| {
            let mut runs = Vec::new();
            let mut error = None;
            for &seed in seeds {
                match LabSim::new(&sc.map, &sc.demand, seed) {
                    Ok(mut sim) => {
                        sim.run(duration_s);
                        runs.push(sim.metrics());
                    }
                    Err(e) => {
                        error = Some(e.0);
                        break;
                    }
                }
            }
            let mean = RunMetrics::mean_of(&runs);
            let n = runs.len() as f64;
            let sd = if runs.len() > 1 {
                (runs
                    .iter()
                    .map(|r| (r.mean_delay_s - mean.mean_delay_s).powi(2))
                    .sum::<f64>()
                    / (n - 1.0))
                    .sqrt()
            } else {
                0.0
            };
            ScenarioResult {
                name: sc.name.clone(),
                group: sc.group.clone(),
                subgroup: sc.subgroup.clone(),
                label: sc.label.clone(),
                seeds: seeds.to_vec(),
                runs,
                mean,
                mean_delay_sd_s: sd,
                error,
            }
        })
        .collect()
}

/// 結果依組別拆開（"A"、"B"…），給畫面分組畫圖。
pub fn split_by_group(results: &[ScenarioResult]) -> Vec<(String, Vec<&ScenarioResult>)> {
    let mut out: Vec<(String, Vec<&ScenarioResult>)> = Vec::new();
    for r in results {
        match out.iter_mut().find(|(g, _)| *g == r.group) {
            Some((_, v)) => v.push(r),
            None => out.push((r.group.clone(), vec![r])),
        }
    }
    out
}

fn build(
    name: &str,
    group: &str,
    subgroup: &str,
    label: &str,
    spec: &MapSpec,
) -> Result<Scenario, LabError> {
    // 比較頁的數字（LAB-MODEL.md §10.5）鎖定改前的讓行行為：關掉飢餓救濟
    let mut spec = spec.clone();
    spec.signal.relief = false;
    let (mut map, demand) = spec.build()?;
    map.name = label.to_string();
    Ok(Scenario {
        name: name.into(),
        group: group.into(),
        subgroup: subgroup.into(),
        label: label.into(),
        map,
        demand,
    })
}

fn base_signal() -> MapSpec {
    MapSpec {
        left_lanes: 1,
        major_vph: 500.0,
        minor_vph: 500.0,
        // 舊的比較頁 A／B／C 組維持許可式（它們的結果有逐位元鎖定）
        signal: SignalCfg {
            left: LeftPhasing::Permissive,
            ..SignalCfg::default()
        },
        ..MapSpec::default()
    }
}

fn base_sign() -> MapSpec {
    MapSpec {
        major_through_lanes: 1,
        minor_through_lanes: 1,
        left_lanes: 0,
        major_vph: 300.0,
        minor_vph: 300.0,
        ..MapSpec::default()
    }
}

/// A 組：標誌標線。
/// - `lane_marking`：同一個號誌（固定配時、許可式左轉）下，共用車道／左轉專用道／偏心式左轉道。
/// - `sign`：同一車流（每進口 300 veh/h、單車道）下，無管制／讓路標誌／停車再開（兩向、全向）／圓環讓行標線。
pub fn preset_group_a() -> Vec<Scenario> {
    let mut v = Vec::new();
    let lm = |left_lanes: u8, offset: bool| MapSpec {
        left_lanes,
        left_offset: offset,
        ..base_signal()
    };
    let items: Vec<(&str, &str, &str, MapSpec)> = vec![
        (
            "a_shared",
            "lane_marking",
            "共用車道（無左轉專用道）",
            lm(0, false),
        ),
        ("a_dedicated", "lane_marking", "左轉專用道", lm(1, false)),
        ("a_offset", "lane_marking", "偏心式左轉專用道", lm(1, true)),
        (
            "a_uncontrolled",
            "sign",
            "無管制（無停止線、無標誌）",
            MapSpec {
                control: ControlKind::Uncontrolled,
                ..base_sign()
            },
        ),
        (
            "a_yield",
            "sign",
            "兩向讓路標誌",
            MapSpec {
                control: ControlKind::TwoWayYield,
                ..base_sign()
            },
        ),
        (
            "a_two_way_stop",
            "sign",
            "兩向停車再開",
            MapSpec {
                control: ControlKind::TwoWayStop,
                ..base_sign()
            },
        ),
        (
            "a_all_way_stop",
            "sign",
            "全向停車再開",
            MapSpec {
                control: ControlKind::AllWayStop,
                ..base_sign()
            },
        ),
        (
            "a_roundabout",
            "sign",
            "單車道圓環（讓行標線）",
            MapSpec {
                kind: super::map::JunctionKind::Roundabout,
                ring_lanes: 1,
                ..base_sign()
            },
        ),
    ];
    for (name, sub, label, spec) in items {
        if let Ok(s) = build(name, "A", sub, label, &spec) {
            v.push(s);
        }
    }
    // 輕型車設施：同車流（每進口 500／400 veh/h，機車占 40%、自行車占 30%），只改有無待轉區、停等區、護島。
    for (name, tpl, sub) in [
        ("a_moto_none", "tw_moto_none", "moto_facility"),
        ("a_moto_box", "tw_moto_box", "moto_facility"),
        ("a_moto_two_stage", "tw_moto_two_stage", "moto_facility"),
        ("a_bike_conventional", "nl_conventional", "bike_facility"),
        (
            "a_bike_protected",
            "nl_protected_intersection",
            "bike_facility",
        ),
    ] {
        if let Some(s) = from_template(name, "A", sub, tpl) {
            v.push(s);
        }
    }
    v
}

/// 比較頁是階段二以前的固定對照（數字鎖在 docs/LAB-MODEL.md），機車模板在階段二改成保護式左轉，
/// 這裡把它們改回當時的許可式，比較頁的數字才不變。路口實驗室的題目用的是新的保護式。
fn legacy_left(tpl: &str, mut map: LabMap) -> LabMap {
    for n in &mut map.nodes {
        if let super::map::Control::Signal(c) = &mut n.control {
            if tpl.starts_with("tw_moto_") {
                c.left = LeftPhasing::Permissive;
            }
            // 比較頁的數字（§10.5）鎖定改前的讓行行為：關掉飢餓救濟
            c.relief = false;
        }
    }
    map
}

fn from_template(name: &str, group: &str, sub: &str, tpl: &str) -> Option<Scenario> {
    let p = LabMap::template(tpl).ok()?;
    let map = legacy_left(tpl, p.map);
    let label = map.name.clone();
    Some(Scenario {
        name: name.into(),
        group: group.into(),
        subgroup: sub.into(),
        label,
        map,
        demand: p.demand,
    })
}

/// B 組：燈號控制（路口設計固定：各進口 2 車道＋左轉專用道、每進口 500 veh/h）。
/// - `timing`：無號誌（無管制）／固定配時／智慧配時（感應式）。
/// - `left_phasing`：許可式／保護式／保護＋許可（固定配時）。
/// - `cycle`：固定配時週期 60／90／120 秒與 Webster 自動。
/// - `clearance`：黃燈與全紅長短。
pub fn preset_group_b() -> Vec<Scenario> {
    let mut v = Vec::new();
    let sig = |f: &dyn Fn(&mut SignalCfg)| {
        let mut s = base_signal().signal;
        f(&mut s);
        MapSpec {
            signal: s,
            ..base_signal()
        }
    };
    let mut items: Vec<(String, &str, String, MapSpec)> = vec![
        (
            "b_none".into(),
            "timing",
            "無號誌（無管制）".into(),
            MapSpec {
                control: ControlKind::Uncontrolled,
                ..base_signal()
            },
        ),
        (
            "b_fixed".into(),
            "timing",
            "固定配時（Webster）".into(),
            sig(&|_| {}),
        ),
        (
            "b_actuated".into(),
            "timing",
            "智慧配時（感應式）".into(),
            sig(&|s| s.timing = Timing::Actuated),
        ),
        (
            "b_permissive".into(),
            "left_phasing",
            "許可式左轉".into(),
            sig(&|s| s.left = LeftPhasing::Permissive),
        ),
        (
            "b_protected".into(),
            "left_phasing",
            "保護式左轉".into(),
            sig(&|s| s.left = LeftPhasing::Protected),
        ),
        (
            "b_pp".into(),
            "left_phasing",
            "保護＋許可左轉".into(),
            sig(&|s| s.left = LeftPhasing::ProtectedPermissive),
        ),
    ];
    for c in [60.0, 90.0, 120.0] {
        items.push((
            format!("b_cycle_{c}"),
            "cycle",
            format!("固定週期 {c} 秒"),
            sig(&|s| s.cycle_s = Some(c)),
        ));
    }
    for (y, r) in [(2.0, 0.0), (3.0, 0.5), (3.0, 1.0), (4.0, 2.0)] {
        items.push((
            format!("b_clear_{y}_{r}"),
            "clearance",
            format!("黃燈 {y} 秒＋全紅 {r} 秒"),
            sig(&|s| {
                s.yellow_s = Some(y);
                s.all_red_s = Some(r);
            }),
        ));
    }
    for (name, sub, label, spec) in items {
        if let Ok(s) = build(&name, "B", sub, &label, &spec) {
            v.push(s);
        }
    }
    v
}

/// C 組：台灣／日本／荷蘭設計並列（直接取模板與其預設車流，各自的車流量見 `Demand::total_vph`）。
/// - `signal_500`：每進口 500 veh/h、2 車道＋左（右）轉專用道的號誌路口與雙車道圓環。
/// - `unsignalized_low`：單車道、較低車流（250–300 veh/h/進口）的停車再開與圓環。
///
/// - `light_vehicle`：含機車或自行車的路口（台灣機車兩段式左轉、日本原付二段階右折、荷蘭保護型路口），
///   車流與車種比例各模板不同，不完全可比。
///
/// 日本模板靠左行駛（鏡像）；荷蘭渦輪式圓環是簡化版（見 docs/LAB-MODEL.md）。
pub fn preset_group_c() -> Vec<Scenario> {
    let items: [(&str, &str, &str); 15] = [
        ("c_tw_offset", "offset_left_cross", "signal_500"),
        ("c_tw_pp", "cross", "signal_500"),
        ("c_jp_right_lane", "jp_right_turn_lane", "signal_500"),
        ("c_jp_right_arrow", "jp_right_arrow", "signal_500"),
        ("c_jp_scramble", "jp_scramble", "signal_500"),
        ("c_roundabout_2", "roundabout_2", "signal_500"),
        ("c_nl_turbo", "nl_turbo_roundabout", "signal_500"),
        ("c_tw_all_way_stop", "all_way_stop", "unsignalized_low"),
        ("c_jp_all_way_stop", "jp_all_way_stop", "unsignalized_low"),
        ("c_jp_two_way_stop", "jp_two_way_stop", "unsignalized_low"),
        ("c_roundabout_1", "roundabout_1", "unsignalized_low"),
        ("c_tw_moto_two_stage", "tw_moto_two_stage", "light_vehicle"),
        ("c_jp_genpatsu_none", "jp_genpatsu_none", "light_vehicle"),
        (
            "c_jp_genpatsu_two_stage",
            "jp_genpatsu_two_stage",
            "light_vehicle",
        ),
        (
            "c_nl_protected",
            "nl_protected_intersection",
            "light_vehicle",
        ),
    ];
    items
        .iter()
        .filter_map(|(name, tpl, sub)| {
            let p = LabMap::template(tpl).ok()?;
            let map = legacy_left(tpl, p.map);
            let label = map.name.clone();
            Some(Scenario {
                name: (*name).into(),
                group: "C".into(),
                subgroup: (*sub).into(),
                label,
                map,
                demand: p.demand,
            })
        })
        .collect()
}
