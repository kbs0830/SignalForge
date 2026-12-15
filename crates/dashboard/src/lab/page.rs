//! 路口實驗室分頁：選路口、即時動畫、數據。比較、結論、限制與出處在 `compare_ui.rs`。

use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use leptos::prelude::*;
use signalforge_shared::lab::ScenarioResult;
use signalforge_shared::lab::map::{JunctionKind, templates};

use super::compare_ui::{ComparePanel, ConclusionPanel, LimitsPanel, SourcesPanel};
use super::fields::{CheckField, ChoiceField, CiteBox, NumField};
use super::form::SpecForm;
use super::runtime::{Mode, SimCtl, drop_sim};
use super::sources::tpl_key;
use crate::gesture;
use crate::ui::Panel;

#[component]
pub fn LabHeader() -> impl IntoView {
    view! {
        <header class="sticky top-0 z-30 border-b border-white/[0.06] bg-ink-950/85 backdrop-blur-md">
            <div class="mx-auto flex max-w-[1520px] flex-col gap-1 px-3 pb-2 pt-2.5 sm:px-5">
                <div class="flex min-w-0 items-center gap-3">
                    <svg class="h-8 w-8 flex-none" viewBox="0 0 32 32" aria-hidden="true">
                        <rect x="9" y="2" width="14" height="28" rx="5" fill="#0b1015" stroke="#3a4754" stroke-width="1.5" />
                        <circle cx="16" cy="9" r="3.2" fill="#ff4d4f" />
                        <circle cx="16" cy="16" r="3.2" fill="#6b5a1f" />
                        <circle cx="16" cy="23" r="3.2" fill="#2fd68b" />
                    </svg>
                    <div class="min-w-0 leading-tight">
                        <h1 class="truncate text-[15px] font-semibold tracking-wide text-slate-100 sm:text-base">
                            "SignalForge "
                            <span class="font-medium text-slate-400">"路口實驗室"</span>
                        </h1>
                        <p class="truncate text-[11px] text-slate-500 sm:text-xs">"各種路口設計與號誌控制的模擬比較"</p>
                    </div>
                </div>
                <NavTabs lab=true />
            </div>
        </header>
    }
}

/// 頁首的兩個分頁連結（hash 路由）。
#[component]
pub fn NavTabs(lab: bool) -> impl IntoView {
    let cls = |on: bool| {
        if on { "nav-tab nav-tab-on" } else { "nav-tab" }
    };
    view! {
        <nav class="flex gap-1" aria-label="頁面">
            <a href="#/" class=cls(!lab) aria-current=if lab { None } else { Some("page") }>
                "即時儀表板"
            </a>
            <a href="#/lab" class=cls(lab) aria-current=if lab { Some("page") } else { None }>
                "路口實驗室"
            </a>
        </nav>
    }
}

#[component]
pub fn LabPage() -> impl IntoView {
    let ctl = SimCtl::new();
    let results: RwSignal<Vec<ScenarioResult>> = RwSignal::new(Vec::new());

    let alive = Arc::new(AtomicBool::new(true));
    {
        let a = alive.clone();
        on_cleanup(move || {
            a.store(false, Ordering::Relaxed);
            drop_sim(ctl);
        });
    }
    ctl.apply();
    ctl.start_loop(alive);

    // 畫布掛上之後掛一次手勢（拖曳、滾輪、雙指）
    let attached = Cell::new(false);
    Effect::new(move |_| {
        if let Some(c) = ctl.canvas.get()
            && !attached.replace(true)
        {
            gesture::attach(&c, ctl.view);
        }
    });

    view! {
        <div class="min-h-dvh">
            <LabHeader />
            <main class="mx-auto flex max-w-[1520px] flex-col gap-3 px-3 pb-12 pt-3 sm:px-5 lg:gap-4">
                <Intro />
                <div class="flex flex-col gap-3 lg:grid lg:grid-cols-[minmax(0,1fr)_minmax(340px,430px)] lg:items-start lg:gap-4">
                    <div class="order-2 flex min-w-0 flex-col gap-3 lg:order-none lg:gap-4">
                        <ScenePanel ctl=ctl />
                        <LivePanel ctl=ctl />
                    </div>
                    <div class="order-1 min-w-0 lg:order-none">
                        <PickPanel ctl=ctl />
                    </div>
                </div>
                <ComparePanel results=results />
                <ConclusionPanel results=results />
                <LimitsPanel />
                <SourcesPanel />
            </main>
        </div>
    }
}

#[component]
fn Intro() -> impl IntoView {
    view! {
        <section class="panel p-3 text-sm leading-relaxed text-slate-300 sm:p-4">
            <p>
                "這一頁用同一個微觀交通模型（瀏覽器內執行，跟後端無關）模擬各種路口：選模板或自己設計，看車怎麼走；"
                "再用同樣的車流與 5 個固定種子比較「標誌標線」與「燈號控制」各自改變了什麼。"
            </p>
            <p class="mt-2 text-xs text-slate-500">
                "所有數字都是模型結果，不是實地量測；參數的出處或假設，點各處的「出處」可以看。"
            </p>
        </section>
    }
}

// ---------------------------------------------------------------- 選路口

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
fn PickPanel(ctl: SimCtl) -> impl IntoView {
    let mode_btn = move |label: &'static str, m: Mode| {
        view! {
            <button
                type="button"
                class=move || if ctl.mode.get() == m { "seg seg-on" } else { "seg" }
                aria-pressed=move || (ctl.mode.get() == m).to_string()
                on:click=move |_| {
                    ctl.mode.set(m);
                    ctl.apply();
                }
            >
                {label}
            </button>
        }
    };
    view! {
        <Panel title="選路口" hint="現成中正路・模板・自訂" class="lg:sticky lg:top-24">
            <div class="seg-group mb-3 flex w-full" role="group" aria-label="路口來源">
                {mode_btn("現成中正路", Mode::Chongzheng)}
                {mode_btn("路口模板", Mode::Template)}
                {mode_btn("自訂路口", Mode::Custom)}
            </div>
            {move || match ctl.mode.get() {
                Mode::Chongzheng => view! { <ChongzhengPick ctl=ctl /> }.into_any(),
                Mode::Template => view! { <TemplatePick ctl=ctl /> }.into_any(),
                Mode::Custom => view! { <CustomPick ctl=ctl /> }.into_any(),
            }}
            {move || {
                ctl.err
                    .get()
                    .filter(|_| ctl.mode.get() != Mode::Custom)
                    .map(|e| {
                        view! {
                            <p role="alert" class="mt-3 rounded-lg border border-sig-red/40 bg-sig-red/10 px-3 py-2 text-xs text-red-200">
                                {e}
                            </p>
                        }
                    })
            }}
        </Panel>
    }
}

fn describe(id: &str) -> (&'static str, &'static str) {
    templates()
        .iter()
        .find(|t| t.id == id)
        .map_or(("", ""), |t| (t.label, t.description))
}

#[component]
fn ChongzhengPick(ctl: SimCtl) -> impl IntoView {
    let btn = move |label: &'static str, id: &'static str| {
        view! {
            <button
                type="button"
                class=move || if ctl.cz_id.get() == id { "seg seg-on" } else { "seg" }
                aria-pressed=move || (ctl.cz_id.get() == id).to_string()
                on:click=move |_| {
                    ctl.cz_id.set(id);
                    ctl.apply();
                }
            >
                {label}
            </button>
        }
    };
    view! {
        <div class="flex flex-col gap-2">
            <div class="seg-group flex w-full" role="group" aria-label="時相">
                {btn("現況", "chongzheng")}
                {btn("分流時相", "chongzheng_split")}
            </div>
            <p class="text-sm font-medium text-slate-200">{move || describe(ctl.cz_id.get()).0}</p>
            <p class="text-xs leading-relaxed text-slate-400">{move || describe(ctl.cz_id.get()).1}</p>
            <p class="text-xs leading-relaxed text-slate-500">
                "這是本專案中正路交流道的實際車道表，丟進同一個通用模型。即時畫面在「即時儀表板」，這裡的是模型自己跑的車流，兩邊不連動。"
            </p>
            <CiteBox key=Signal::derive(move || tpl_key(ctl.cz_id.get())) />
        </div>
    }
}

/// 模板選單的分組：沒列到的 id 歸到「其他」。
const TPL_GROUPS: &[(&str, &[&str])] = &[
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
];

#[component]
fn TemplatePick(ctl: SimCtl) -> impl IntoView {
    let all = templates();
    let groups = TPL_GROUPS
        .iter()
        .map(|(title, ids)| {
            let opts = ids
                .iter()
                .filter_map(|id| all.iter().find(|t| t.id == *id))
                .map(|t| view! { <option value=t.id>{t.label}</option> })
                .collect_view();
            view! { <optgroup label=*title>{opts}</optgroup> }
        })
        .collect_view();
    view! {
        <div class="flex flex-col gap-2">
            <label class="flex flex-col gap-1 text-xs text-slate-400">
                "模板"
                <select
                    class="fld"
                    prop:value=move || ctl.tpl_id.get()
                    on:change=move |ev| {
                        ctl.tpl_id.set(event_target_value(&ev));
                        ctl.apply();
                    }
                >
                    {groups}
                </select>
            </label>
            <p class="text-xs leading-relaxed text-slate-400">{move || describe(&ctl.tpl_id.get()).1}</p>
            <CiteBox key=Signal::derive(move || tpl_key(&ctl.tpl_id.get())) />
        </div>
    }
}

#[component]
fn CustomPick(ctl: SimCtl) -> impl IntoView {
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
            <p class="text-xs text-slate-500">"改完按「產生並模擬」。每個欄位旁的「出處」可以點開。"</p>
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
                            <fieldset class="rounded-lg border border-white/[0.07] p-2">
                                <legend class="px-1 text-[11px] font-semibold tracking-wider text-slate-500">"號誌"</legend>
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
            <fieldset class="rounded-lg border border-white/[0.07] p-2">
                <legend class="px-1 text-[11px] font-semibold tracking-wider text-slate-500">"車流（每個進口）"</legend>
                <div class="grid grid-cols-2 gap-2">
                    <NumField label="主要道路" unit="veh/h" form=form get=g_major_vph set=s_major_vph cite_key="p:flow" />
                    <NumField label="次要道路" unit="veh/h" form=form get=g_minor_vph set=s_minor_vph />
                    <NumField label="左轉比例" unit="%" form=form get=g_left_pct set=s_left_pct />
                    <NumField label="右轉比例" unit="%" form=form get=g_right_pct set=s_right_pct />
                </div>
            </fieldset>
            <fieldset class="rounded-lg border border-white/[0.07] p-2">
                <legend class="px-1 text-[11px] font-semibold tracking-wider text-slate-500">"機車與自行車（占車流的比例）"</legend>
                <div class="grid grid-cols-2 gap-2">
                    <NumField label="機車比例" unit="%" form=form get=g_moto_pct set=s_moto_pct cite_key="p:moto_share" />
                    <NumField label="自行車比例" unit="%" form=form get=g_bike_pct set=s_bike_pct cite_key="p:bike_share" />
                    <NumField label="機車速度上限" unit="km/h" placeholder="空白＝不限" form=form get=g_moto_vmax set=s_moto_vmax cite_key="p:moto_vmax" />
                </div>
                <p class="mt-1 text-[11px] leading-relaxed text-slate-500">
                    "總流量不變，只是把一部分汽車換成機車或自行車；它們在車道旁的次車道並行，不會被汽車擋住。"
                </p>
            </fieldset>
            {move || {
                is_signal()
                    .then(|| {
                        view! {
                            <fieldset class="rounded-lg border border-white/[0.07] p-2">
                                <legend class="px-1 text-[11px] font-semibold tracking-wider text-slate-500">"設施（號誌路口）"</legend>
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
                            <p role="alert" class="rounded-lg border border-sig-red/40 bg-sig-red/10 px-3 py-2 text-xs text-red-200">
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
                            <p role="alert" class="rounded-lg border border-sig-red/40 bg-sig-red/10 px-3 py-2 text-xs text-red-200">
                                {e}
                            </p>
                        }
                    })
            }}
            <button
                type="button"
                class="btn-primary"
                disabled=move || form_err.get().is_some()
                on:click=move |_| ctl.apply()
            >
                "產生並模擬"
            </button>
        </div>
    }
}

// ---------------------------------------------------------------- 動畫

#[component]
fn ScenePanel(ctl: SimCtl) -> impl IntoView {
    let speed_btn = move |label: &'static str, v: f64| {
        view! {
            <button
                type="button"
                class=move || if (ctl.speed.get() - v).abs() < 1e-9 { "seg seg-on" } else { "seg" }
                aria-pressed=move || ((ctl.speed.get() - v).abs() < 1e-9).to_string()
                on:click=move |_| ctl.speed.set(v)
            >
                {label}
            </button>
        }
    };
    let zoom_btn = move |label: &'static str, aria: &'static str, factor: f64| {
        view! {
            <button
                type="button"
                class="seg seg-icon"
                aria-label=aria
                on:click=move |_| {
                    if let Some(c) = ctl.canvas.get_untracked() {
                        gesture::zoom_by(&c, ctl.view, factor);
                    }
                }
            >
                {label}
            </button>
        }
    };
    view! {
        <Panel title="模擬畫面" hint="可拖曳平移、滾輪或雙指縮放">
            <div class="mb-2 flex flex-wrap items-center justify-between gap-2">
                <div class="seg-group" role="group" aria-label="播放">
                    <button
                        type="button"
                        class="seg"
                        aria-pressed=move || ctl.paused.get().to_string()
                        on:click=move |_| ctl.paused.update(|p| *p = !*p)
                    >
                        {move || if ctl.paused.get() { "繼續" } else { "暫停" }}
                    </button>
                    {speed_btn("1×", 1.0)}
                    {speed_btn("4×", 4.0)}
                    {speed_btn("16×", 16.0)}
                </div>
                <div class="seg-group" role="group" aria-label="重來與種子">
                    <button type="button" class="seg" on:click=move |_| ctl.restart()>
                        "重來"
                    </button>
                    <button type="button" class="seg" on:click=move |_| ctl.reseed()>
                        "換種子"
                    </button>
                </div>
            </div>
            <div class="mb-2 flex flex-wrap items-center justify-between gap-2">
                <p class="min-w-0 truncate text-xs text-slate-400">
                    {move || ctl.title.get()} "・種子 " {move || ctl.seed.get()}
                </p>
                <div class="seg-group" role="group" aria-label="縮放與平移">
                    {zoom_btn("＋", "放大", 1.4)}
                    {zoom_btn("－", "縮小", 1.0 / 1.4)}
                    <button
                        type="button"
                        class="seg"
                        disabled=move || ctl.view.get().is_default()
                        on:click=move |_| gesture::reset(ctl.canvas.get_untracked(), ctl.view)
                    >
                        "回到預設視角"
                    </button>
                </div>
            </div>
            <div class="lab-wrap">
                <canvas
                    node_ref=ctl.canvas
                    class="block h-full w-full cursor-grab touch-pan-y rounded-lg bg-ink-900"
                    role="img"
                    aria-label="路口俯視動畫：車道、標線、號誌、機車待轉區與自行車道，以及行駛中的汽車、機車與自行車"
                ></canvas>
            </div>
            <Legend />
            <PerfLine ctl=ctl />
        </Panel>
    }
}

#[component]
fn Legend() -> impl IntoView {
    use super::render::{Pace, kind_color};
    use signalforge_shared::lab::map::VehicleKind as K;
    let chip = |color: &'static str, text: &'static str| {
        view! {
            <span class="inline-flex items-center gap-1.5">
                <i class="inline-block h-2.5 w-2.5 rounded-sm" style=format!("background:{color}")></i>
                {text}
            </span>
        }
    };
    // 車種：形狀＋顏色（色相分車種，深淺分狀態）
    let kind_chip = |kind: K, shape: &'static str, text: &'static str| {
        view! {
            <span class="inline-flex items-center gap-1.5">
                <i
                    class=shape
                    style=format!("background:{}", kind_color(kind, Pace::Moving))
                ></i>
                {text}
            </span>
        }
    };
    let frame = |text: &'static str, style: &'static str| {
        view! {
            <span class="inline-flex items-center gap-1.5">
                <i class="inline-block h-2.5 w-4 rounded-sm" style=style></i>
                {text}
            </span>
        }
    };
    view! {
        <div class="mt-2 flex flex-wrap gap-x-4 gap-y-1 text-[11px] text-slate-400">
            {kind_chip(K::Car, "inline-block h-2.5 w-4 rounded-sm", "汽車（長方形）")}
            {kind_chip(K::Motorcycle, "inline-block h-2.5 w-3 rounded-full", "機車（較小的膠囊＋騎士）")}
            {kind_chip(K::Bicycle, "inline-block h-1.5 w-4 rounded-full", "自行車（細長、綠色）")}
            {chip("#7dd3fc", "汽車行駛")}
            {chip("#fbbf24", "慢行（< 3 m/s）")}
            {chip("#fb7185", "停等（機車、自行車的停等色較淺）")}
            {chip("#2fd68b", "綠燈")}
            {chip("#a3e635", "綠燈但要讓行（許可式）")}
            {chip("#ffc93d", "黃燈")}
            {chip("#ff4d4f", "紅燈")}
            {chip("#e5e7eb", "停止線／讓路線（虛線）")}
        </div>
        <div class="mt-1 flex flex-wrap gap-x-4 gap-y-1 text-[11px] text-slate-400">
            {frame("待轉區（白框，機車兩段式左轉）", "background:rgba(196,181,253,0.25);border:1px solid #f8fafc")}
            {frame("停等區（汽車停止線退後，機車停在白色前置線）", "background:rgba(251,191,36,0.3)")}
            {frame("自行車道", "background:rgba(52,211,153,0.4)")}
            {frame("轉角護島（荷蘭）", "background:#1f3b2d;border:1px solid #4ade80")}
        </div>
    }
}

#[component]
fn PerfLine(ctl: SimCtl) -> impl IntoView {
    view! {
        <p class="mt-2 text-[11px] leading-relaxed text-slate-500">
            {move || match ctl.perf.get() {
                None => "每幀耗時：量測中…".to_string(),
                Some(p) => {
                    format!(
                        "每幀耗時（瀏覽器實測，模擬＋繪圖）：p50 {:.2} ms、p99 {:.2} ms；中位數拆開：模擬 {:.2} ms、繪圖 {:.2} ms{}",
                        p.frame.p50_ms,
                        p.frame.p99_ms,
                        p.step_p50,
                        p.draw_p50,
                        p.fps.map(|f| format!("；{f:.0} fps")).unwrap_or_default(),
                    )
                }
            }}
        </p>
    }
}

// ---------------------------------------------------------------- 即時數據

#[component]
fn Tile(
    label: &'static str,
    #[prop(into)] value: Signal<String>,
    #[prop(optional)] unit: &'static str,
) -> impl IntoView {
    view! {
        <div class="min-w-0 rounded-lg border border-white/[0.07] bg-ink-900 px-3 py-2">
            <p class="stat-label">{label}</p>
            <p class="mt-0.5 truncate text-lg font-semibold tabular-nums text-slate-100">
                {value} <span class="ml-1 text-xs font-normal text-slate-500">{unit}</span>
            </p>
        </div>
    }
}

/// 分車種的即時數據（路口有機車或自行車時才出現）。
#[component]
fn KindTable(live: RwSignal<Option<super::runtime::Live>>) -> impl IntoView {
    view! {
        {move || {
            live.with(|l| {
                let l = l.as_ref()?;
                if l.kinds.is_empty() {
                    return None;
                }
                let rows = l
                    .kinds
                    .iter()
                    .map(|k| {
                        view! {
                            <tr>
                                <th scope="row" class="whitespace-nowrap pr-3 text-left font-normal text-slate-200">
                                    {k.kind.label()}
                                </th>
                                <td>{format!("{}（{}）", k.on_field, k.stopped)}</td>
                                <td>{format!("{:.0}", k.entered)}</td>
                                <td>{if k.entered > 0.0 { format!("{:.1}", k.delay) } else { "—".to_string() }}</td>
                                <td>{k.conflicts}</td>
                            </tr>
                        }
                    })
                    .collect_view();
                Some(
                    view! {
                        <div class="mt-3 overflow-x-auto">
                            <table class="num-table">
                                <caption class="mb-1 text-left text-[11px] text-slate-500">"分車種（累計）"</caption>
                                <thead>
                                    <tr>
                                        <th scope="col" class="text-left">"車種"</th>
                                        <th scope="col">"場內（停等）"</th>
                                        <th scope="col">"已進入"</th>
                                        <th scope="col">"平均延滯 s"</th>
                                        <th scope="col">"衝突"</th>
                                    </tr>
                                </thead>
                                <tbody>{rows}</tbody>
                            </table>
                            <p class="mt-1 text-[11px] leading-relaxed text-slate-500">
                                "衝突依車種拆開，一對衝突只算一類：涉及自行車優先，其次涉及機車，其餘是汽車之間；三列加起來等於上面的總衝突。"
                            </p>
                        </div>
                    },
                )
            })
        }}
    }
}

#[component]
fn LivePanel(ctl: SimCtl) -> impl IntoView {
    let live = ctl.live;
    let pick = move |f: fn(&super::runtime::Live) -> String| {
        Signal::derive(move || live.with(|l| l.as_ref().map_or_else(|| "—".to_string(), f)))
    };
    view! {
        <Panel title="即時數據" hint="從模擬開始累計・每 0.4 秒更新">
            <div class="grid grid-cols-2 gap-2 sm:grid-cols-3">
                <Tile label="模擬時間" value=pick(|l| format!("{:.0}", l.t)) unit="秒" />
                <Tile label="場內車輛（停等）" value=pick(|l| format!("{}（{}）", l.vehicles, l.stopped)) unit="輛" />
                <Tile label="平均延滯" value=pick(|l| format!("{:.1}", l.delay)) unit="秒" />
                <Tile label="p95 延滯" value=pick(|l| format!("{:.1}", l.p95)) unit="秒" />
                <Tile label="通過量" value=pick(|l| format!("{:.0}", l.throughput)) unit="veh/h" />
                <Tile label="最大排隊" value=pick(|l| format!("{:.0}", l.queue_max)) unit="輛" />
                <Tile label="衝突" value=pick(|l| l.conflicts.to_string()) unit="次" />
                <Tile label="闖紅燈" value=pick(|l| l.red.to_string()) unit="次" />
                <Tile label="危險空檔" value=pick(|l| l.risky.to_string()) unit="次" />
            </div>
            <KindTable live=live />
            <div class="mt-3 space-y-1 text-xs text-slate-400">
                {move || {
                    live.with(|l| {
                        l.as_ref()
                            .map(|l| {
                                l.sigs
                                    .iter()
                                    .map(|s| {
                                        view! {
                                            <p>
                                                <span class="text-slate-500">{s.node.clone()} "："</span>
                                                {s.phase.clone()} "・" {s.stage} " " {format!("{:.0}", s.t_in)} " 秒"
                                            </p>
                                        }
                                    })
                                    .collect_view()
                            })
                    })
                }}
            </div>
            <p class="hint">
                "衝突、闖紅燈、危險空檔是替代指標的累計次數，不是事故數；定義見下方比較區。模型結果，非實地量測。"
            </p>
        </Panel>
    }
}
