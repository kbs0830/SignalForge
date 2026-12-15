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
                                    <span class="text-slate-500">"[" {r.n} "] "</span>
                                    <a
                                        href=r.url
                                        target="_blank"
                                        rel="noopener noreferrer"
                                        class="text-sky-300 underline decoration-sky-300/40 underline-offset-2 hover:text-sky-200"
                                    >
                                        {r.title}
                                    </a>
                                    <span class="text-slate-500">"（" {r.note} "）"</span>
                                </li>
                            }
                        })
                        .collect_view();
                    let has_refs = !c.refs.is_empty();
                    view! {
                        <details class="cite">
                            <summary>{if label.is_empty() { "出處" } else { label }}</summary>
                            <div class="cite-body">
                                <p class="font-medium text-slate-200">{c.title}</p>
                                <p>{c.note}</p>
                                {has_refs.then(|| view! { <ul class="mt-1 list-none space-y-1">{refs}</ul> })}
                                {(!has_refs).then(|| view! { <p class="mt-1 text-slate-500">"沒有找到可引用的文獻，以上都是模型假設。"</p> })}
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
        <div class="flex min-w-0 flex-col gap-1 text-xs text-slate-400">
            <label class="flex min-w-0 flex-col gap-1">
                <span class="flex items-center justify-between gap-2">
                    <span>{label}</span>
                    {(!unit.is_empty()).then(|| view! { <span class="text-slate-600">{unit}</span> })}
                </span>
                <input
                    type="text"
                    inputmode="decimal"
                    class="fld"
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
        <div class="flex min-w-0 flex-col gap-1 text-xs text-slate-400">
            <label class="flex min-w-0 flex-col gap-1">
                <span>{label}</span>
                <select
                    class="fld"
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
        <div class="flex min-w-0 flex-col gap-1 text-xs text-slate-400">
            <label class="flex min-h-11 cursor-pointer items-center gap-2 rounded-lg border border-white/10 bg-ink-800 px-2 text-slate-200">
                <input
                    type="checkbox"
                    class="h-4 w-4 accent-sky-400"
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
