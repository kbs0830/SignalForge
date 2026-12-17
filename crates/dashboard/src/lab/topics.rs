//! 有自己結論區塊的題目清單：選到那一題時，頁面在背景用 5 個固定種子算結論，並顯示對應的結論文字。

use signalforge_shared::lab::ScenarioResult;
use signalforge_shared::lab::compare::Scenario;

use super::headline::Claim;

/// 一個有自己結論的題目。
pub struct Topic {
    /// 對應 `pairs::PRESETS` 的題目編號。
    pub id: &'static str,
    /// 結論區塊的標題。
    pub heading: &'static str,
    /// 結論卡的小標題。
    pub claim_title: &'static str,
    /// 要算的情境（每個流量檔的兩邊）。
    pub scenarios: fn() -> Vec<Scenario>,
    /// 由算出來的結果產生結論文字。
    pub claim: fn(&[ScenarioResult]) -> Option<Claim>,
}

pub const TOPICS: &[Topic] = &[
    super::curb::TOPIC,
    super::ring::TOPIC,
    super::six::TOPIC,
    super::wide::TOPIC,
];

// ---------------------------------------------------------------- 「甲 對 乙」型題目共用的結論

use super::conclusion::{Dir, delay, dir, f1, find, within_noise};
use super::headline::BarRow;
use super::pairs::{Side, pct_factor, scale_demand};

/// 結論用的流量檔：離峰、平常、尖峰（與車流按鈕同一組倍率）。
/// (百分比, 名稱, 平均等待那一列的標題, 最長排隊那一列的標題)
pub const LEVELS: [(u32, &str, &str, &str); 3] = [
    (
        50,
        "離峰",
        "平均等待（秒）：離峰 ×0.5",
        "最長排隊（輛）：離峰 ×0.5",
    ),
    (
        100,
        "平常",
        "平均等待（秒）：平常 ×1.0",
        "最長排隊（輛）：平常 ×1.0",
    ),
    (
        130,
        "尖峰",
        "平均等待（秒）：尖峰 ×1.3",
        "最長排隊（輛）：尖峰 ×1.3",
    ),
];

/// 一個「甲（左）對 乙（右）」題目：兩邊在三個流量檔各跑一組，結論照數字寫。
pub struct PairCfg {
    /// 情境名稱的前綴（也當作 `Scenario.subgroup`）。
    pub prefix: &'static str,
    /// 左邊、右邊的簡稱（用在結論句裡）。
    pub a: &'static str,
    pub b: &'static str,
    /// 平常流量下額外的說明（安全指標、各動線等待、題目的假設）；由題目自己寫。
    pub notes: fn(a_normal: &ScenarioResult, b_normal: &ScenarioResult) -> Vec<String>,
    /// 每個流量檔那一句結論後面補的話（題目自己的指標，例如被臨停車擋住的車次）；沒有就回 `None`。
    pub level_extra: fn(a: &ScenarioResult, b: &ScenarioResult) -> Option<String>,
}

/// 沒有額外的話。
pub fn no_extra(_: &ScenarioResult, _: &ScenarioResult) -> Option<String> {
    None
}

pub fn name_of(prefix: &str, a_side: bool, pct: u32) -> String {
    format!("{prefix}_{}_{pct}", if a_side { "a" } else { "b" })
}

/// 結論要算的情境：每個流量檔兩個（左、右）。
pub fn pair_scenarios(cfg: &PairCfg, a: &Side, b: &Side) -> Vec<Scenario> {
    let mut v = Vec::new();
    for (pct, ..) in LEVELS {
        for (is_a, s) in [(true, a), (false, b)] {
            v.push(Scenario {
                name: name_of(cfg.prefix, is_a, pct),
                group: "T".into(),
                subgroup: cfg.prefix.into(),
                label: s.label.clone(),
                map: s.map.clone(),
                demand: scale_demand(&s.demand, pct_factor(pct)),
            });
        }
    }
    v
}

fn unstable(r: &ScenarioResult) -> bool {
    r.mean_delay_sd_s > 0.3 * delay(r)
}

/// 平均等待：左（甲）對右（乙）。如實說誰比較短、或看不出差別。
fn delay_verdict(cfg: &PairCfg, a: &ScenarioResult, b: &ScenarioResult) -> String {
    let (na, nb) = (cfg.a, cfg.b);
    let (da, db) = (delay(a), delay(b));
    if within_noise(a, b) {
        return format!(
            "平均等待看不出差別（{na} {} 秒、{nb} {} 秒，差距在 5 個種子的變動範圍內）",
            f1(da),
            f1(db)
        );
    }
    match dir(da, db, 0.5) {
        Dir::Down => format!(
            "{nb}比{na}每輛車平均少等 {} 秒（{} 秒對 {} 秒）",
            f1(da - db),
            f1(db),
            f1(da)
        ),
        Dir::Up => format!(
            "{na}反而比{nb}每輛車平均少等 {} 秒（{} 秒對 {} 秒）",
            f1(db - da),
            f1(da),
            f1(db)
        ),
        Dir::Same => format!("平均等待差不多（{na} {} 秒、{nb} {} 秒）", f1(da), f1(db)),
    }
}

/// 「甲 對 乙」的結論：全部由 5 個固定種子、每個 600 秒的平均產生，沒有寫死。
/// 三個流量檔各說一次；哪邊比較好就說哪邊（左邊比較好就寫左邊比較好），沒有差別就說沒有差別。
pub fn pair_claim(cfg: &PairCfg, rs: &[ScenarioResult]) -> Option<Claim> {
    let (na, nb) = (cfg.a, cfg.b);
    let mut c = Claim::default();
    let mut lines: Vec<(usize, String)> = Vec::new();
    for (i, (pct, name, m_delay, m_queue)) in LEVELS.iter().enumerate() {
        let (Some(a), Some(b)) = (
            find(rs, &name_of(cfg.prefix, true, *pct)),
            find(rs, &name_of(cfg.prefix, false, *pct)),
        ) else {
            continue;
        };
        let extra = (cfg.level_extra)(a, b).unwrap_or_default();
        lines.push((
            i,
            format!(
                "{name}（流量 {pct}%）：{}；最長排隊 {na} {} 輛、{nb} {} 輛；600 秒內通過 {na} {} 輛、{nb} {} 輛。{extra}",
                delay_verdict(cfg, a, b),
                f1(a.mean.max_queue_veh),
                f1(b.mean.max_queue_veh),
                f1(a.mean.finished),
                f1(b.mean.finished)
            ),
        ));
        c.rows.push(BarRow {
            metric: m_delay,
            a_name: cfg.a,
            a: delay(a),
            b_name: cfg.b,
            b: delay(b),
        });
        c.rows.push(BarRow {
            metric: m_queue,
            a_name: cfg.a,
            a: a.mean.max_queue_veh,
            b_name: cfg.b,
            b: b.mean.max_queue_veh,
        });
        if unstable(a) || unstable(b) {
            c.notes.push(format!(
                "{name}：有一邊的結果每個種子差很多（標準差 {} 秒與 {} 秒），只能參考。",
                f1(a.mean_delay_sd_s),
                f1(b.mean_delay_sd_s)
            ));
        }
        let (ua, ub) = (a.mean.unfinished, b.mean.unfinished);
        if ua.max(ub) >= 20.0 {
            c.notes.push(format!(
                "{name}：600 秒結束時還沒通過路口的車，{na}平均 {} 輛、{nb} {} 輛；這些車的等待算到結束那一刻為止，所以實際等待比數字更長。",
                f1(ua),
                f1(ub)
            ));
        }
    }
    if let (Some(a), Some(b)) = (
        find(rs, &name_of(cfg.prefix, true, 100)),
        find(rs, &name_of(cfg.prefix, false, 100)),
    ) {
        c.notes.extend((cfg.notes)(a, b));
    }
    // 大字：平常流量那一句；沒有平常的資料就用第一句
    let lead = lines.iter().position(|(i, _)| *i == 1).unwrap_or(0);
    c.text = lines.get(lead)?.1.clone();
    for (k, (_, l)) in lines.iter().enumerate() {
        if k != lead {
            c.details.push(l.clone());
        }
    }
    Some(c)
}
