//! 「自己設計一個路口」表單：整理過的欄位，套用後放到比較的 B 側。
//! 機車比例、自行車比例用滑桿。表單文字 → `MapSpec` 在 `form.rs`。

use leptos::prelude::*;
use signalforge_shared::lab::map::JunctionKind;

use super::fields::{CheckField, ChoiceField, NumField, SliderField};
use super::form::SpecForm;
use super::runtime::SimCtl;

const KINDS: &[(&str, &str)] = &[
    ("十字路口", "cross"),
    ("T 字路口", "tee"),
    ("圓環", "roundabout"),
];
const CONTROLS: &[(&str, &str)] = &[
    ("號誌", "signal"),
    ("全向停車再開", "all_way_stop"),
    ("兩向停車（次要道路停）", "two_way_stop"),
    ("兩向讓路（次要道路讓）", "two_way_yield"),
    ("無管制（沒有標誌標線）", "uncontrolled"),
];
const LANES14: &[(&str, &str)] = &[("1", "1"), ("2", "2"), ("3", "3"), ("4", "4")];
const LEFT_LANES: &[(&str, &str)] = &[
    ("0：與直行共用", "0"),
    ("1：專用左轉道", "1"),
    ("2：雙左轉", "2"),
];
const TIMINGS: &[(&str, &str)] = &[
    ("固定配時（Webster）", "fixed"),
    ("智慧配時（感應式）", "actuated"),
];
const PHASINGS: &[(&str, &str)] = &[
    ("許可式（自己找空檔）", "permissive"),
    ("保護式（左轉專用時相）", "protected"),
    ("保護＋許可", "protected_permissive"),
];
const LEGS: &[(&str, &str)] = &[("3", "3"), ("4", "4"), ("5", "5")];
const RING_LANES: &[(&str, &str)] = &[("1", "1"), ("2", "2")];

macro_rules! str_field {
    ($get:ident, $set:ident, $f:ident) => {
        fn $get(f: &SpecForm) -> &String {
            &f.$f
        }
        fn $set(f: &mut SpecForm, v: String) {
            f.$f = v;
        }
    };
}
macro_rules! u8_field {
    ($get:ident, $set:ident, $f:ident) => {
        fn $get(f: &SpecForm) -> String {
            f.$f.to_string()
        }
        fn $set(f: &mut SpecForm, v: &str) {
            if let Ok(n) = v.parse() {
                f.$f = n;
            }
        }
    };
}
str_field!(g_cycle, s_cycle, cycle);
str_field!(g_yellow, s_yellow, yellow);
str_field!(g_all_red, s_all_red, all_red);
str_field!(g_ped, s_ped, pedestrian);
str_field!(g_min_green, s_min_green, min_green);
str_field!(g_max_green, s_max_green, max_green);
str_field!(g_gap, s_gap, gap);
str_field!(g_ring_radius, s_ring_radius, ring_radius);
str_field!(g_major_vph, s_major_vph, major_vph);
str_field!(g_minor_vph, s_minor_vph, minor_vph);
str_field!(g_left_pct, s_left_pct, left_pct);
str_field!(g_right_pct, s_right_pct, right_pct);
str_field!(g_approach, s_approach, approach_len);
str_field!(g_speed, s_speed, speed_kmh);
str_field!(g_advance, s_advance, advance_stop);
str_field!(g_moto_pct, s_moto_pct, moto_pct);
str_field!(g_bike_pct, s_bike_pct, bike_pct);
str_field!(g_moto_vmax, s_moto_vmax, moto_vmax);
u8_field!(g_major_lanes, s_major_lanes, major_lanes);
u8_field!(g_minor_lanes, s_minor_lanes, minor_lanes);
u8_field!(g_left_lanes, s_left_lanes, left_lanes);
u8_field!(g_ring_lanes, s_ring_lanes, ring_lanes);
u8_field!(g_legs, s_legs, legs);

fn g_kind(f: &SpecForm) -> String {
    match f.kind {
        JunctionKind::Cross => "cross",
        JunctionKind::Tee => "tee",
        JunctionKind::Roundabout => "roundabout",
    }
    .into()
}
fn s_kind(f: &mut SpecForm, v: &str) {
    f.kind = match v {
        "tee" => JunctionKind::Tee,
        "roundabout" => JunctionKind::Roundabout,
        _ => JunctionKind::Cross,
    };
}
fn g_control(f: &SpecForm) -> String {
    use signalforge_shared::lab::map::ControlKind::*;
    match f.control {
        Signal => "signal",
        AllWayStop => "all_way_stop",
        TwoWayStop => "two_way_stop",
        TwoWayYield => "two_way_yield",
        Uncontrolled => "uncontrolled",
    }
    .into()
}
fn s_control(f: &mut SpecForm, v: &str) {
    use signalforge_shared::lab::map::ControlKind::*;
    f.control = match v {
        "all_way_stop" => AllWayStop,
        "two_way_stop" => TwoWayStop,
        "two_way_yield" => TwoWayYield,
        "uncontrolled" => Uncontrolled,
        _ => Signal,
    };
}
fn g_timing(f: &SpecForm) -> String {
    use signalforge_shared::lab::map::Timing::*;
    match f.timing {
        Fixed => "fixed",
        Actuated => "actuated",
    }
    .into()
}
fn s_timing(f: &mut SpecForm, v: &str) {
    use signalforge_shared::lab::map::Timing::*;
    f.timing = if v == "actuated" { Actuated } else { Fixed };
}
fn g_phasing(f: &SpecForm) -> String {
    use signalforge_shared::lab::map::LeftPhasing::*;
    match f.phasing {
        Permissive => "permissive",
        Protected => "protected",
        ProtectedPermissive => "protected_permissive",
    }
    .into()
}
fn s_phasing(f: &mut SpecForm, v: &str) {
    use signalforge_shared::lab::map::LeftPhasing::*;
    f.phasing = match v {
        "protected" => Protected,
        "protected_permissive" => ProtectedPermissive,
        _ => Permissive,
    };
}
fn g_offset(f: &SpecForm) -> bool {
    f.left_offset
}
fn s_offset(f: &mut SpecForm, v: bool) {
    f.left_offset = v;
}
fn g_turbo(f: &SpecForm) -> bool {
    f.turbo
}
fn s_turbo(f: &mut SpecForm, v: bool) {
    f.turbo = v;
}
fn g_two_stage(f: &SpecForm) -> bool {
    f.two_stage
}
fn s_two_stage(f: &mut SpecForm, v: bool) {
    f.two_stage = v;
}
fn g_bike_lane(f: &SpecForm) -> bool {
    f.bike_lane
}
fn s_bike_lane(f: &mut SpecForm, v: bool) {
    f.bike_lane = v;
}
fn g_corner(f: &SpecForm) -> bool {
    f.protected_corner
}
fn s_corner(f: &mut SpecForm, v: bool) {
    f.protected_corner = v;
}
fn g_drive_left(f: &SpecForm) -> bool {
    f.drive_left
}
fn s_drive_left(f: &mut SpecForm, v: bool) {
    f.drive_left = v;
}

#[component]
pub fn CustomForm(ctl: SimCtl) -> impl IntoView {
    let form = ctl.form;
    // 邊改邊驗證：訊息直接用生成器回的中文
    let form_err = Signal::derive(move || form.with(|f| f.build().err()));
    let kind = move || form.with(|f| f.kind);
    let is_ring = move || kind() == JunctionKind::Roundabout;
    let is_signal = move || {
        form.with(|f| {
            f.kind != JunctionKind::Roundabout
                && f.control == signalforge_shared::lab::map::ControlKind::Signal
        })
    };
    let actuated =
        move || form.with(|f| f.timing == signalforge_shared::lab::map::Timing::Actuated);
    view! {
        <div class="flex flex-col gap-3">
            <p class="note">"改完按「放到右邊比較」，自己設計的路口會換掉右邊（B）。每個欄位旁的「出處」可以點開。"</p>
            <div class="grid grid-cols-2 gap-2">
                <ChoiceField label="路口類型" options=KINDS form=form get=g_kind set=s_kind cite_key="p:kind" />
                {move || {
                    if is_ring() {
                        view! {
                            <ChoiceField label="來向數" options=LEGS form=form get=g_legs set=s_legs />
                        }
                            .into_any()
                    } else {
                        view! {
                            <ChoiceField label="管制方式" options=CONTROLS form=form get=g_control set=s_control cite_key="p:control" />
                        }
                            .into_any()
                    }
                }}
            </div>
            {move || {
                if is_ring() {
                    view! {
                        <div class="grid grid-cols-2 gap-2">
                            <NumField label="外緣半徑" unit="公尺" form=form get=g_ring_radius set=s_ring_radius />
                            <ChoiceField label="環道車道數" options=RING_LANES form=form get=g_ring_lanes set=s_ring_lanes />
                            <CheckField label="渦輪式（簡化）" form=form get=g_turbo set=s_turbo cite_key="tpl:nl_turbo_roundabout" />
                        </div>
                    }
                        .into_any()
                } else {
                    view! {
                        <div class="grid grid-cols-2 gap-2">
                            <ChoiceField label="主要道路直行車道" options=LANES14 form=form get=g_major_lanes set=s_major_lanes cite_key="p:lanes" />
                            <ChoiceField label="次要道路直行車道" options=LANES14 form=form get=g_minor_lanes set=s_minor_lanes />
                            <ChoiceField label="左轉車道數" options=LEFT_LANES form=form get=g_left_lanes set=s_left_lanes cite_key="p:left" />
                            <CheckField label="偏心式左轉專用道" form=form get=g_offset set=s_offset cite_key="tpl:offset_left_cross" />
                        </div>
                    }
                        .into_any()
                }
            }}
            {move || {
                is_signal()
                    .then(|| {
                        view! {
                            <fieldset class="border-t border-kerb pt-2">
                                <legend class="note pr-2 font-bold">"號誌"</legend>
                                <div class="grid grid-cols-2 gap-2">
                                    <ChoiceField label="配時方式" options=TIMINGS form=form get=g_timing set=s_timing cite_key="p:timing" />
                                    <ChoiceField label="左轉相位" options=PHASINGS form=form get=g_phasing set=s_phasing cite_key="p:phasing" />
                                    <NumField label="週期" unit="秒" placeholder="空白＝自動" form=form get=g_cycle set=s_cycle cite_key="p:cycle" />
                                    <NumField label="黃燈" unit="秒" placeholder="空白＝自動" form=form get=g_yellow set=s_yellow cite_key="p:yellow" />
                                    <NumField label="全紅" unit="秒" placeholder="空白＝自動" form=form get=g_all_red set=s_all_red />
                                    <NumField label="行人專用時相" unit="秒" placeholder="空白＝沒有" form=form get=g_ped set=s_ped cite_key="p:ped" />
                                </div>
                                {move || {
                                    actuated()
                                        .then(|| {
                                            view! {
                                                <div class="mt-2 grid grid-cols-3 gap-2">
                                                    <NumField label="最短綠" unit="秒" form=form get=g_min_green set=s_min_green />
                                                    <NumField label="最長綠" unit="秒" form=form get=g_max_green set=s_max_green />
                                                    <NumField label="斷流空檔" unit="秒" form=form get=g_gap set=s_gap />
                                                </div>
                                            }
                                        })
                                }}
                            </fieldset>
                        }
                    })
            }}
            <fieldset class="border-t border-kerb pt-2">
                <legend class="note pr-2 font-bold">"車流（每個進口）"</legend>
                <div class="grid grid-cols-2 gap-2">
                    <NumField label="主要道路" unit="veh/h" form=form get=g_major_vph set=s_major_vph cite_key="p:flow" />
                    <NumField label="次要道路" unit="veh/h" form=form get=g_minor_vph set=s_minor_vph />
                    <NumField label="左轉比例" unit="%" form=form get=g_left_pct set=s_left_pct />
                    <NumField label="右轉比例" unit="%" form=form get=g_right_pct set=s_right_pct />
                </div>
            </fieldset>
            <fieldset class="border-t border-kerb pt-2">
                <legend class="note pr-2 font-bold">"機車與自行車（占車流的比例）"</legend>
                <div class="grid grid-cols-2 gap-2">
                    <SliderField label="機車比例" max=80 form=form get=g_moto_pct set=s_moto_pct cite_key="p:moto_share" />
                    <SliderField label="自行車比例" max=60 form=form get=g_bike_pct set=s_bike_pct cite_key="p:bike_share" />
                    <NumField label="機車速度上限" unit="km/h" placeholder="空白＝不限" form=form get=g_moto_vmax set=s_moto_vmax cite_key="p:moto_vmax" />
                </div>
                <p class="note mt-1">
                    "總流量不變，只是把一部分汽車換成機車或自行車；它們在車道旁的次車道並行，不會被汽車擋住。"
                </p>
            </fieldset>
            {move || {
                is_signal()
                    .then(|| {
                        view! {
                            <fieldset class="border-t border-kerb pt-2">
                                <legend class="note pr-2 font-bold">"設施（號誌路口）"</legend>
                                <div class="grid grid-cols-2 gap-2">
                                    <CheckField label="機車兩段式左轉待轉區" form=form get=g_two_stage set=s_two_stage cite_key="p:two_stage" />
                                    <NumField label="停等區縱深（汽車停止線後退）" unit="公尺" form=form get=g_advance set=s_advance cite_key="p:advance_stop" />
                                    <CheckField label="自行車專用道" form=form get=g_bike_lane set=s_bike_lane cite_key="p:bike_lane" />
                                    <CheckField label="轉角護島（需自行車專用道）" form=form get=g_corner set=s_corner cite_key="p:protected_corner" />
                                </div>
                            </fieldset>
                        }
                    })
            }}
            <div class="grid grid-cols-2 gap-2">
                <NumField label="進口長度" unit="公尺" form=form get=g_approach set=s_approach />
                <NumField label="速限" unit="km/h" form=form get=g_speed set=s_speed cite_key="p:speed" />
                <CheckField label="靠左行駛（鏡像）" form=form get=g_drive_left set=s_drive_left cite_key="p:drive_left" />
            </div>
            {move || {
                form_err
                    .get()
                    .map(|e| {
                        view! {
                            <p role="alert" class="strip strip-red">
                                {e}
                            </p>
                        }
                    })
            }}
            {move || {
                ctl.err
                    .get()
                    .filter(|_| form_err.get().is_none())
                    .map(|e| {
                        view! {
                            <p role="alert" class="strip strip-red">
                                {e}
                            </p>
                        }
                    })
            }}
            <button
                type="button"
                class="go self-start"
                disabled=move || form_err.get().is_some()
                on:click=move |_| {
                    ctl.apply_form();
                    super::oplog::custom();
                }
            >
                "放到右邊比較"
            </button>
        </div>
    }
}
