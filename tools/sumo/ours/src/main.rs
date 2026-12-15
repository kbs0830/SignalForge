//! 輸出 SUMO 對照用的 JSON：每個情境的地圖、車流、時相（`layout().phases`）與 `run_batch` 的結果。
//!
//! 用法：`cargo run --release -- <輸出檔.json> [duration_s] [流量倍率]`（倍率預設 1.0，用 `Demand::scaled`）
//! 種子固定 20261222–20261226。情境清單與 `docs/lab/sumo-validation.md` 的表一致。

use signalforge_shared::lab::map::{ControlKind, JunctionKind, LeftPhasing, MapSpec, SignalCfg};
use signalforge_shared::lab::{Demand, LabMap, LabSim, Scenario, run_batch};

const SEEDS: [u64; 5] = [20261222, 20261223, 20261224, 20261225, 20261226];

struct Item {
    id: &'static str,
    label: &'static str,
    map: LabMap,
    demand: Demand,
}

fn from_template(id: &'static str, label: &'static str) -> Item {
    let p = LabMap::template(id).expect("模板存在");
    Item {
        id,
        label,
        map: p.map,
        demand: p.demand,
    }
}

/// 以 `cross` 模板的車流（每進口 500 veh/h）與幾何，只換左轉相位方式；`left_lanes` 為 0 時左轉與直行共用車道。
fn cross_with(id: &'static str, label: &'static str, left: LeftPhasing, left_lanes: u8) -> Item {
    let spec = MapSpec {
        kind: JunctionKind::Cross,
        control: ControlKind::Signal,
        left_lanes,
        signal: SignalCfg {
            left,
            ..SignalCfg::default()
        },
        major_vph: 500.0,
        minor_vph: 500.0,
        ..MapSpec::default()
    };
    let (mut map, demand) = spec.build().expect("合法");
    map.name = label.into();
    Item {
        id,
        label,
        map,
        demand,
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let out = args
        .next()
        .expect("用法：sf-sumo-export <輸出.json> [秒數]");
    let dur: f64 = args.next().map_or(600.0, |s| s.parse().expect("秒數"));
    let scale: f64 = args.next().map_or(1.0, |s| s.parse().expect("倍率"));
    let mut items = vec![
        from_template("simple_cross", "simple_cross：單車道、共用左轉、許可式"),
        cross_with(
            "cross_permissive",
            "cross 幾何＋許可式左轉",
            LeftPhasing::Permissive,
            1,
        ),
        cross_with(
            "cross_shared",
            "cross 幾何但無左轉專用道（共用車道）＋許可式",
            LeftPhasing::Permissive,
            0,
        ),
        cross_with(
            "cross_protected",
            "cross 幾何＋保護式左轉",
            LeftPhasing::Protected,
            1,
        ),
        from_template("cross", "cross 模板（保護＋許可）"),
        from_template("offset_left_cross", "offset_left_cross（偏心式）"),
        from_template("all_way_stop", "all_way_stop"),
        from_template("roundabout_1", "roundabout_1"),
        from_template("roundabout_2", "roundabout_2"),
        from_template("jp_right_turn_lane", "jp_right_turn_lane（靠左）"),
    ];
    for it in &mut items {
        it.demand = it.demand.scaled(scale);
    }
    let scenarios: Vec<Scenario> = items
        .iter()
        .map(|it| Scenario {
            name: it.id.into(),
            group: "X".into(),
            subgroup: "sumo".into(),
            label: it.label.into(),
            map: it.map.clone(),
            demand: it.demand.clone(),
        })
        .collect();
    let results = run_batch(&scenarios, &SEEDS, dur);
    let mut arr = Vec::new();
    for (it, res) in items.iter().zip(&results) {
        let sim = LabSim::new(&it.map, &it.demand, SEEDS[0]).expect("合法");
        let phases = sim.layout().phases;
        arr.push(serde_json::json!({
            "id": it.id,
            "label": it.label,
            "map": it.map,
            "demand": it.demand,
            "phases": phases,
            "seeds": SEEDS,
            "duration_s": dur,
            "scale": scale,
            "result": res,
        }));
    }
    let doc = serde_json::json!({ "scenarios": arr });
    std::fs::write(&out, serde_json::to_string_pretty(&doc).expect("序列化")).expect("寫檔");
    println!("wrote {out}");
}
