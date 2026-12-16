//! 「全部比較」：把 A、B、C 三組（標誌標線、燈號控制、各國設計）全部跑完並列圖表；
//! 另有模型限制（分組）與參考資料出處。都放在頁面下方的收合區。

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use leptos::prelude::*;
use signalforge_shared::lab::ScenarioResult;
use signalforge_shared::lab::compare::{preset_group_a, preset_group_b, preset_group_c};

use super::charts::{figure_svg, has_light};
use super::conclusion;
use super::job::{DURATION_S, SEEDS};
use super::runner::{AliveSv, Cmp, run_scenarios};
use super::sources::{LIMITS, PARAMS, REFS};

fn group_scenarios(groups: &[&str]) -> Vec<signalforge_shared::lab::Scenario> {
    let mut v = Vec::new();
    for g in groups {
        v.extend(match *g {
            "A" => preset_group_a(),
            "B" => preset_group_b(),
            _ => preset_group_c(),
        });
    }
    v
}

fn group_title(g: &str) -> (&'static str, &'static str) {
    match g {
        "A" => (
            "A　標誌標線",
            "號誌控制不變（或同一車流），只改路口的設計：車道怎麼畫、立什麼標誌、有沒有機車待轉區、停等區與自行車護島。",
        ),
        "B" => (
            "B　燈號控制",
            "路口設計固定（各進口 2 車道＋左轉專用道，每進口 500 veh/h），只改號誌怎麼控制。",
        ),
        _ => (
            "C　各國設計並列",
            "直接取各模板與它的預設車流，車流與車種組成不完全相同，所以只能看大概，不要逐項硬比，更不是排名。",
        ),
    }
}

fn subgroup_info(sub: &str) -> (&'static str, &'static str) {
    match sub {
        "lane_marking" => (
            "車道標線：左轉車道怎麼畫",
            "同一組固定配時號誌（許可式左轉）、每進口 500 veh/h；只改左轉車道：共用、專用、偏心式專用。",
        ),
        "sign" => (
            "標誌與管制方式：誰先走、誰要停",
            "單車道十字路口、每進口 300 veh/h（總流量 1200）；只改標誌標線：無管制、讓路、停車再開、圓環。",
        ),
        "timing" => (
            "配時方式",
            "2 車道＋左轉專用道、每進口 500 veh/h：無號誌、固定配時（Webster）、智慧配時（感應式）。",
        ),
        "left_phasing" => (
            "左轉相位",
            "固定配時，只改左轉是許可式、保護式還是保護＋許可。",
        ),
        "cycle" => ("週期長短", "固定配時，週期手動設成 60、90、120 秒。"),
        "clearance" => (
            "黃燈與全紅",
            "固定配時，只改黃燈與全紅的秒數，看闖紅燈與延滯怎麼取捨。",
        ),
        "signal_500" => (
            "號誌路口與雙車道圓環（每進口約 500 veh/h）",
            "各模板用自己的預設車流。日本與台灣同型的數字相同是鏡像的結果，不是設計差異。",
        ),
        "unsignalized_low" => (
            "單車道無號誌（較低流量）",
            "全向停車與圓環每進口 250–300 veh/h，兩向停車總流量 1200，流量不同不能直接比。",
        ),
        "moto_facility" => (
            "機車設施：待轉區與停等區（台灣）",
            "同一組號誌、每進口 500 veh/h、機車占 40%；只改設施：沒有（對照）、機車停等區 3 m、機車兩段式左轉待轉區。機車在次車道並行、不被汽車擋住（模型簡化）。",
        ),
        "bike_facility" => (
            "自行車設施：一般路口與保護型路口（荷蘭）",
            "同樣單車道加左轉專用道、每進口 400 veh/h、自行車占 30%、有自行車專用道；只改護島與汽車停止線後退 5 m。自行車衝突的差距來自右轉死角機率的假設。",
        ),
        "light_vehicle" => (
            "含機車或自行車的路口並列（車流各不相同）",
            "台灣兩段式左轉、日本原付（有無二段階右折）、荷蘭保護型路口：車流、車道與車種比例不同，只是並列，不是排名。",
        ),
        _ => ("其他", ""),
    }
}

#[component]
pub fn ComparePanel(results: RwSignal<Vec<ScenarioResult>>) -> impl IntoView {
    let status = RwSignal::new(Cmp::Idle);
    let alive_sv: AliveSv = StoredValue::new_local(Arc::new(AtomicBool::new(true)));
    on_cleanup(move || {
        let _ = alive_sv.try_with_value(|a| a.store(false, Ordering::Relaxed));
    });
    let running = move || matches!(status.get(), Cmp::Running { .. });
    let run_btn = move |label: &'static str, groups: &'static [&'static str], primary: bool| {
        view! {
            <button
                type="button"
                class=if primary { "go" } else { "quiet" }
                disabled=running
                on:click=move |_| run_scenarios(group_scenarios(groups), results, status, alive_sv)
            >
                {label}
            </button>
        }
    };
    view! {
        <div class="min-w-0">
            <p class="text-body">
                {format!(
                    "按下去之後在這個瀏覽器分頁內把情境各跑 {} 個種子、每個 {DURATION_S:.0} 秒；同種子同結果，所以重跑會得到一樣的數字。上面結論用到的情境已經算過，不會重算。",
                    SEEDS.len(),
                )}
            </p>
            <div class="mt-3 flex flex-wrap gap-2">
                {run_btn("全部跑（A＋B＋C）", &["A", "B", "C"], true)}
                {run_btn("只跑標誌標線", &["A"], false)}
                {run_btn("只跑燈號控制", &["B"], false)}
                {run_btn("只跑各國設計", &["C"], false)}
            </div>
            {move || match status.get() {
                Cmp::Idle => view! { <p class="note mt-2">"還沒有跑。"</p> }.into_any(),
                Cmp::Running { p, done, total } => {
                    view! {
                        <div class="mt-2">
                            <div
                                class="h-2 bg-kerb"
                                role="progressbar"
                                aria-valuemin="0"
                                aria-valuemax="100"
                                aria-valuenow=format!("{:.0}", p * 100.0)
                            >
                                <div class="h-full bg-sign-green" style=format!("width:{:.1}%", p * 100.0)></div>
                            </div>
                            <p class="note mt-1">
                                {format!("正在算第 {} ／{} 組（{:.0}%）", done + 1, total, p * 100.0)}
                            </p>
                        </div>
                    }
                        .into_any()
                }
                Cmp::Done { secs, runs } => {
                    view! {
                        <p class="note mt-2">
                            {format!("算完了：新算 {runs} 次模擬（每次 {DURATION_S:.0} 秒的模擬時間），瀏覽器實際花 {secs:.1} 秒。")}
                        </p>
                    }
                        .into_any()
                }
            }}
            <Legend />
            <FullConclusion results=results />
            {["A", "B", "C"]
                .into_iter()
                .map(|g| {
                    view! { <GroupView results=results group=g /> }
                })
                .collect_view()}
        </div>
    }
}

#[component]
fn Legend() -> impl IntoView {
    let chip = |color: &'static str, text: &'static str| {
        view! {
            <span class="inline-flex items-center gap-1.5">
                <i class="inline-block h-3 w-4" style=format!("background:{color}")></i>
                {text}
            </span>
        }
    };
    view! {
        <div class="note my-3 flex flex-wrap gap-x-4 gap-y-1">
            {chip("#114b9b", "平均延滯（秒，黑線＝5 個種子的最小到最大）")}
            {chip("#b45309", "衝突（次）")}
            {chip("#6d4aa8", "危險空檔（次）")}
            {chip("#c4161c", "闖紅燈（次）")}
            {chip("#56708f", "汽車延滯")}
            {chip("#c8651b", "機車延滯")}
            {chip("#138f8a", "自行車延滯")}
        </div>
    }
}

const CAPTION: &str = "量法：每個情境用種子 1–5 各跑 600 秒，取 5 次的平均；延滯＝實際行駛時間減自由流時間，白色誤差線是各個種子的平均延滯的最小到最大；衝突＝兩台車的中心同時進到同一個交會點 3.25 公尺內的事件，危險空檔＝讓行時接受的空檔不到 3 秒，闖紅燈＝紅燈時越過停止線（黃燈不算），三項都是每 600 秒的次數、是替代指標不是事故數；四種指標各用各的比例尺，只能在同一種指標內比長短。含機車或自行車的情境另外畫分車種的延滯（三種車共用一個比例尺）與分車種的衝突（一對衝突只算一類：涉自行車優先，其次涉機車，其餘是汽車之間）。模型結果，非實地量測。";

#[component]
fn GroupView(results: RwSignal<Vec<ScenarioResult>>, group: &'static str) -> impl IntoView {
    view! {
        {move || {
            let rows: Vec<ScenarioResult> = results
                .with(|r| r.iter().filter(|x| x.group == group).cloned().collect());
            if rows.is_empty() {
                return None;
            }
            let mut subs: Vec<String> = Vec::new();
            for r in &rows {
                if !subs.contains(&r.subgroup) {
                    subs.push(r.subgroup.clone());
                }
            }
            let (title, note) = group_title(group);
            let figs = subs
                .into_iter()
                .map(|s| {
                    let in_sub: Vec<ScenarioResult> = rows.iter().filter(|r| r.subgroup == s).cloned().collect();
                    view! { <Figure sub=s rows=in_sub /> }
                })
                .collect_view();
            Some(
                view! {
                    <section class="mt-6">
                        <h3 class="text-head font-bold">{title}</h3>
                        <p class="note mt-1">{note}</p>
                        <div class="mt-3 grid gap-6 lg:grid-cols-2">{figs}</div>
                    </section>
                },
            )
        }}
    }
}

#[component]
fn Figure(sub: String, rows: Vec<ScenarioResult>) -> impl IntoView {
    let (title, note) = subgroup_info(&sub);
    let refs: Vec<&ScenarioResult> = rows.iter().collect();
    let svg = figure_svg(title, &refs);
    let light = rows.iter().any(has_light);
    let trs = rows
        .iter()
        .map(|r| {
            let m = &r.mean;
            view! {
                <tr>
                    <th scope="row" class="whitespace-nowrap pr-3 text-left font-normal">{r.label.clone()}</th>
                    <td>{format!("{:.1}", m.mean_delay_s)}</td>
                    <td>{format!("{:.1}", r.mean_delay_sd_s)}</td>
                    <td>{format!("{:.1}", m.p95_delay_s)}</td>
                    <td>{format!("{:.2}", m.mean_stops)}</td>
                    <td>{format!("{:.0}", m.throughput_vph)}</td>
                    <td>{format!("{:.1}", m.max_queue_veh)}</td>
                    <td>{format!("{:.1}", m.conflicts)}</td>
                    <td>{format!("{:.1}", m.red_entries)}</td>
                    <td>{format!("{:.1}", m.risky_gaps)}</td>
                    <td>{format!("{:.0}", m.avg_cycle_s)}</td>
                    {light
                        .then(|| {
                            let d = |n: f64, v: f64| if n > 0.0 { format!("{v:.1}") } else { "–".to_string() };
                            view! {
                                <td>{format!("{:.0}／{:.0}／{:.0}", m.n_car, m.n_moto, m.n_bike)}</td>
                                <td>{d(m.n_car, m.delay_car_s)}</td>
                                <td>{d(m.n_moto, m.delay_moto_s)}</td>
                                <td>{d(m.n_bike, m.delay_bike_s)}</td>
                                <td>{format!("{:.1}", m.conflicts_car)}</td>
                                <td>{format!("{:.1}", m.conflicts_moto)}</td>
                                <td>{format!("{:.1}", m.conflicts_bike)}</td>
                            }
                        })}
                </tr>
            }
        })
        .collect_view();
    view! {
        <figure class="min-w-0 border-t border-kerb pt-3">
            <h4 class="text-lead font-bold">{title}</h4>
            <p class="note mb-2 mt-1">{note}</p>
            <div inner_html=svg></div>
            <figcaption class="note mt-2">{CAPTION}</figcaption>
            <details class="cite mt-2">
                <summary>"看數字（5 個種子的平均）"</summary>
                <div class="cite-body overflow-x-auto">
                    <table class="num-table">
                        <thead>
                            <tr>
                                <th scope="col" class="text-left">"情境"</th>
                                <th scope="col">"延滯 s"</th>
                                <th scope="col">"sd"</th>
                                <th scope="col">"p95 s"</th>
                                <th scope="col">"停等次數"</th>
                                <th scope="col">"通過量 veh/h"</th>
                                <th scope="col">"最大排隊"</th>
                                <th scope="col">"衝突"</th>
                                <th scope="col">"闖紅燈"</th>
                                <th scope="col">"危險空檔"</th>
                                <th scope="col">"週期 s"</th>
                                {light
                                    .then(|| {
                                        view! {
                                            <th scope="col">"汽車／機車／自行車（輛）"</th>
                                            <th scope="col">"汽車延滯 s"</th>
                                            <th scope="col">"機車延滯 s"</th>
                                            <th scope="col">"自行車延滯 s"</th>
                                            <th scope="col">"汽車間衝突"</th>
                                            <th scope="col">"涉機車衝突"</th>
                                            <th scope="col">"涉自行車衝突"</th>
                                        }
                                    })}
                            </tr>
                        </thead>
                        <tbody>{trs}</tbody>
                    </table>
                    <p class="mt-1">"sd＝5 個種子的平均延滯的標準差；其餘是 5 個種子的平均。"</p>
                </div>
            </details>
        </figure>
    }
}

/// 全部的文字結論（依跑完的數字產生；還沒跑的那一條略過）。
#[component]
fn FullConclusion(results: RwSignal<Vec<ScenarioResult>>) -> impl IntoView {
    let list = |title: &'static str, lead: Option<String>, items: Vec<String>| {
        view! {
            <div class="min-w-0">
                <h3 class="text-lead font-bold">{title}</h3>
                {lead.map(|l| view! { <p class="mt-1 text-body font-bold">{l}</p> })}
                <ul class="mt-2 list-disc space-y-2 pl-5 text-body">
                    {items.into_iter().map(|t| view! { <li>{t}</li> }).collect_view()}
                </ul>
            </div>
        }
    };
    view! {
        {move || {
            let c = results.with(|r| conclusion::build(r));
            let none = c.marking.is_empty() && c.signal.is_empty() && c.light.is_empty();
            if none {
                return None;
            }
            Some(
                view! {
                    <div class="mt-6 grid gap-6 lg:grid-cols-2">
                        {list("標誌標線", c.marking_lead.clone(), c.marking.clone())}
                        {list("燈號控制", c.signal_lead.clone(), c.signal.clone())}
                        {(!c.light.is_empty())
                            .then(|| list("機車與自行車設施", c.light_lead.clone(), c.light.clone()))}
                    </div>
                },
            )
        }}
    }
}

// ---------------------------------------------------------------- 限制、出處

/// 模型限制分四組（編號是 `LIMITS` 的順序）。
pub const LIMIT_GROUPS: &[(&str, &[usize])] = &[
    ("數字怎麼讀", &[13, 11, 1, 9]),
    ("機車與自行車", &[3, 4, 5, 6]),
    ("各國與特殊設計", &[2, 7, 8, 10, 0]),
    ("號誌控制", &[12]),
];

#[component]
pub fn LimitsList() -> impl IntoView {
    view! {
        <div class="grid gap-6 lg:grid-cols-2">
            {LIMIT_GROUPS
                .iter()
                .map(|(title, idx)| {
                    view! {
                        <div class="min-w-0">
                            <h3 class="text-lead font-bold">{*title}</h3>
                            <ul class="mt-2 list-disc space-y-2 pl-5 text-body">
                                {idx.iter().map(|&i| view! { <li>{LIMITS[i]}</li> }).collect_view()}
                            </ul>
                        </div>
                    }
                })
                .collect_view()}
        </div>
    }
}

#[component]
pub fn SourcesList() -> impl IntoView {
    view! {
        <div class="min-w-0">
            <p class="note">"只列實際查到的；沒找到的寫「模型假設」。"</p>
            <details class="cite mt-2">
                <summary>"參數表（模型用的值與出處）"</summary>
                <div class="cite-body overflow-x-auto">
                    <table class="num-table">
                        <thead>
                            <tr>
                                <th scope="col" class="!text-left">"參數"</th>
                                <th scope="col" class="!text-left">"值"</th>
                                <th scope="col" class="!text-left">"出處／狀態"</th>
                            </tr>
                        </thead>
                        <tbody>
                            {PARAMS
                                .iter()
                                .map(|(n, v, s)| {
                                    view! {
                                        <tr>
                                            <th scope="row" class="!text-left pr-3 font-normal">{*n}</th>
                                            <td class="!text-left">{*v}</td>
                                            <td class="!text-left">{*s}</td>
                                        </tr>
                                    }
                                })
                                .collect_view()}
                        </tbody>
                    </table>
                </div>
            </details>
            <details class="cite mt-2">
                <summary>"參考文獻（編號與 docs/LAB-MODEL.md 相同）"</summary>
                <ol class="cite-body list-none space-y-1.5">
                    {REFS
                        .iter()
                        .map(|r| {
                            view! {
                                <li>
                                    <span>"[" {r.n} "] "</span>
                                    <a
                                        href=r.url
                                        target="_blank"
                                        rel="noopener noreferrer"
                                        class="break-words text-sign-blue underline underline-offset-2"
                                    >
                                        {r.title}
                                    </a>
                                    <span>"（" {r.note} "）"</span>
                                </li>
                            }
                        })
                        .collect_view()}
                </ol>
                <p class="cite-body">
                    "沒有找到、因此沒有引用：《臺灣公路容量手冊》、《交通工程手冊》、《市區道路及附屬工程設計規範》、讓路與停車標誌的設置條文、HCM 圓環原表、NCHRP 672 原文、CROW 荷蘭設計手冊、日本道路構造令、警察庁信号機設置指針、《平面交差の計画と設計》。"
                </p>
            </details>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 限制分組涵蓋每一條而且不重複() {
        let mut all: Vec<usize> = LIMIT_GROUPS
            .iter()
            .flat_map(|(_, v)| v.iter().copied())
            .collect();
        all.sort_unstable();
        assert_eq!(all, (0..LIMITS.len()).collect::<Vec<_>>());
    }
}
