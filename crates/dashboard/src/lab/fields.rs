//! 路口實驗室的小元件：出處展開框、表單欄位。

use leptos::prelude::*;

use super::form::SpecForm;
use super::sources::{cite, ref_by_n};

/// 「出處」展開框：列出對應的文獻編號與名稱，以及哪些部分只是模型假設。
#[component]
pub fn CiteBox(
    #[prop(into)] key: Signal<String>,
    #[prop(optional)] label: &'static str,
) -> impl IntoView {
    view! {
        {move || {
            let k = key.get();
            cite(&k)
                .map(|c| {
                    let refs = c
                        .refs
                        .iter()
                        .filter_map(|&n| ref_by_n(n))
                        .map(|r| {
                            view! {
                                <li>
                                    <span class="text-asphalt-2">"[" {r.n} "] "</span>
                                    <a
                                        href=r.url
                                        target="_blank"
                                        rel="noopener noreferrer"
                                        class="text-sign-blue underline underline-offset-2"
                                    >
                                        {r.title}
                                    </a>
                                    <span class="text-asphalt-2">"（" {r.note} "）"</span>
                                </li>
                            }
                        })
                        .collect_view();
                    let has_refs = !c.refs.is_empty();
                    view! {
                        <details class="cite">
                            <summary>{if label.is_empty() { "出處" } else { label }}</summary>
                            <div class="cite-body">
                                <p class="font-bold">{c.title}</p>
                                <p>{c.note}</p>
                                {has_refs.then(|| view! { <ul class="mt-1 list-none space-y-1">{refs}</ul> })}
                                {(!has_refs).then(|| view! { <p class="mt-1 text-asphalt-2">"沒有找到可引用的文獻，以上都是模型假設。"</p> })}
                            </div>
                        </details>
                    }
                })
        }}
    }
}

/// 數字輸入欄（文字保存在表單裡，按下去才解析）。
#[component]
pub fn NumField(
    label: &'static str,
    #[prop(optional)] unit: &'static str,
    #[prop(optional)] placeholder: &'static str,
    form: RwSignal<SpecForm>,
    get: fn(&SpecForm) -> &String,
    set: fn(&mut SpecForm, String),
    #[prop(optional)] cite_key: &'static str,
) -> impl IntoView {
    view! {
        <div class="note flex min-w-0 flex-col gap-1">
            <label class="flex min-w-0 flex-col gap-1">
                <span class="flex items-center justify-between gap-2">
                    <span>{label}</span>
                    {(!unit.is_empty()).then(|| view! { <span>{unit}</span> })}
                </span>
                <input
                    type="text"
                    inputmode="decimal"
                    class="field"
                    placeholder=placeholder
                    prop:value=move || form.with(|f| get(f).clone())
                    on:input=move |ev| {
                        let v = event_target_value(&ev);
                        form.update(|f| set(f, v));
                    }
                />
            </label>
            {(!cite_key.is_empty()).then(|| view! { <CiteBox key=cite_key.to_string() /> })}
        </div>
    }
}

/// 下拉選單（選項值是字串，由 `get`／`set` 對應到表單欄位）。
#[component]
pub fn ChoiceField(
    label: &'static str,
    options: &'static [(&'static str, &'static str)],
    form: RwSignal<SpecForm>,
    get: fn(&SpecForm) -> String,
    set: fn(&mut SpecForm, &str),
    #[prop(optional)] cite_key: &'static str,
) -> impl IntoView {
    view! {
        <div class="note flex min-w-0 flex-col gap-1">
            <label class="flex min-w-0 flex-col gap-1">
                <span>{label}</span>
                <select
                    class="field"
                    prop:value=move || form.with(get)
                    on:change=move |ev| {
                        let v = event_target_value(&ev);
                        form.update(|f| set(f, &v));
                    }
                >
                    {options
                        .iter()
                        .map(|(text, value)| view! { <option value=*value>{*text}</option> })
                        .collect_view()}
                </select>
            </label>
            {(!cite_key.is_empty()).then(|| view! { <CiteBox key=cite_key.to_string() /> })}
        </div>
    }
}

/// 勾選框。
#[component]
pub fn CheckField(
    label: &'static str,
    form: RwSignal<SpecForm>,
    get: fn(&SpecForm) -> bool,
    set: fn(&mut SpecForm, bool),
    #[prop(optional)] cite_key: &'static str,
) -> impl IntoView {
    view! {
        <div class="note flex min-w-0 flex-col gap-1">
            <label class="field flex cursor-pointer items-center gap-2">
                <input
                    type="checkbox"
                    class="h-5 w-5 accent-sign-green"
                    prop:checked=move || form.with(get)
                    on:change=move |ev| {
                        let v = event_target_checked(&ev);
                        form.update(|f| set(f, v));
                    }
                />
                <span>{label}</span>
            </label>
            {(!cite_key.is_empty()).then(|| view! { <CiteBox key=cite_key.to_string() /> })}
        </div>
    }
}

/// 滑桿（0 到 `max`，每 5 一格）；值存在表單的字串欄位裡，跟輸入框共用同一個欄位。
#[component]
pub fn SliderField(
    label: &'static str,
    max: u32,
    form: RwSignal<SpecForm>,
    get: fn(&SpecForm) -> &String,
    set: fn(&mut SpecForm, String),
    #[prop(optional)] cite_key: &'static str,
) -> impl IntoView {
    let value = move || form.with(|f| get(f).trim().parse::<f64>().unwrap_or(0.0));
    view! {
        <div class="note flex min-w-0 flex-col gap-0">
            <label class="flex min-w-0 flex-col">
                <span class="flex items-center justify-between gap-2">
                    <span>{label}</span>
                    <span class="num text-body font-bold text-asphalt">{move || format!("{:.0}%", value())}</span>
                </span>
                <input
                    type="range"
                    class="rng"
                    min="0"
                    max=max.to_string()
                    step="5"
                    prop:value=move || format!("{:.0}", value())
                    on:input=move |ev| {
                        let v = event_target_value(&ev);
                        form.update(|f| set(f, v));
                    }
                />
            </label>
            {(!cite_key.is_empty()).then(|| view! { <CiteBox key=cite_key.to_string() /> })}
        </div>
    }
}
