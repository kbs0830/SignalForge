//! 實驗結果的「結論」：把實驗清單依（情境 × 配置）平均，再用數字產生結論句。
//!
//! 全部是純函式，不碰瀏覽器 API，在主機上就能測。句子裡的每個數字都從實驗資料算出來；
//! 變差、取捨也照實寫，不只挑好的講。

use signalforge_shared::api::{ExperimentList, ExperimentSummary, MODEL_INTERCHANGE};
use signalforge_shared::geo::Layout;
use signalforge_shared::traffic::TrafficSettings;
use signalforge_shared::types::Scenario;

use crate::exp_fmt::{fmt_duration, interchange_only, ramp_total_s};

pub const SCENARIOS: [Scenario; 2] = [Scenario::PeakAsymmetric, Scenario::OffPeakBalanced];
pub const LAYOUTS: [Layout; 2] = [Layout::Before, Layout::After];

pub const fn scenario_short(s: Scenario) -> &'static str {
    match s {
        Scenario::PeakAsymmetric => "尖峰",
        Scenario::OffPeakBalanced => "離峰",
        Scenario::Surge => "突發壅塞",
    }
}

pub const fn layout_short(l: Layout) -> &'static str {
    match l {
        Layout::Before => "改善前",
        Layout::After => "改善後",
    }
}

/// 一次實驗拿來平均的數字。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Obs {
    /// 實驗編號（同一組設定重跑過，取最新那次的編號）。
    pub id: u64,
    pub scenario: Scenario,
    pub layout: Layout,
    pub seed: u64,
    pub duration_s: u32,
    pub fixed_wait: f64,
    pub smart_wait: f64,
    /// 兩個路口累計的匝道回堵秒數（下匝道排隊超過停等區的秒數）。
    pub fixed_ramp_s: u64,
    pub smart_ramp_s: u64,
}

/// 只收新模型、標準車流設定（流量 100%、預設去向比例、沒開隨機事件）、兩個模式都有平均等待的實驗；
/// 手動調過車流的實驗不混進平均。
pub fn observe(e: &ExperimentSummary) -> Option<Obs> {
    if e.model != MODEL_INTERCHANGE {
        return None;
    }
    let layout = e.layout?;
    // 舊紀錄沒量過下匝道停等區（現況也是舊的三時相模型）：不混進平均
    e.ramp_storage_per_lane?;
    if !SCENARIOS.contains(&e.scenario) {
        return None;
    }
    let (t, d) = (e.traffic?, TrafficSettings::default());
    if t.volume_pct != d.volume_pct
        || t.offramp_right_pct != d.offramp_right_pct
        || t.frontage_onramp_pct != d.frontage_onramp_pct
        || t.random_pedestrians
        || t.random_ambulances
    {
        return None;
    }
    Some(Obs {
        id: e.id,
        scenario: e.scenario,
        layout,
        seed: e.seed,
        duration_s: e.duration_s,
        fixed_wait: e.fixed.avg_wait_s?,
        smart_wait: e.smart.avg_wait_s?,
        fixed_ramp_s: ramp_total_s(&e.fixed) as u64,
        smart_ramp_s: ramp_total_s(&e.smart) as u64,
    })
}

/// 同一組設定（情境、配置、種子、時長）重跑過就只留最新的一次：
/// 控制邏輯改版後重跑的結果，不跟舊版的結果混著平均。
pub fn observations(list: &ExperimentList) -> Vec<Obs> {
    let mut latest: Vec<(u64, Obs)> = Vec::new();
    for e in interchange_only(list) {
        let Some(o) = observe(e) else { continue };
        let same = |p: &Obs| {
            (p.scenario, p.layout, p.seed, p.duration_s)
                == (o.scenario, o.layout, o.seed, o.duration_s)
        };
        match latest.iter_mut().find(|(_, p)| same(p)) {
            Some(slot) if e.id > slot.0 => *slot = (e.id, o),
            Some(_) => {}
            None => latest.push((e.id, o)),
        }
    }
    latest.into_iter().map(|(_, o)| o).collect()
}

/// 一組（情境 × 配置）的平均。
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub scenario: Scenario,
    pub layout: Layout,
    /// 幾次實驗、幾個不同種子。
    pub n: usize,
    pub seeds: usize,
    pub fixed_wait: f64,
    pub smart_wait: f64,
    /// 平均每次實驗的匝道回堵秒數。
    pub fixed_ramp_s: f64,
    pub smart_ramp_s: f64,
}

impl Group {
    /// 智慧相對固定的平均等待變化（%，負的是變短）。
    pub fn change_pct(&self) -> f64 {
        (self.smart_wait - self.fixed_wait) / self.fixed_wait * 100.0
    }

    pub fn label(&self) -> String {
        format!(
            "{}、{}",
            scenario_short(self.scenario),
            layout_short(self.layout)
        )
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Summary {
    pub groups: Vec<Group>,
    /// 平均所用的實驗時長（取最多次實驗用的那種）。
    pub duration_s: u32,
    pub total: usize,
    /// 這一批實驗的編號範圍（最小、最大）。
    pub id_range: (u64, u64),
}

pub fn summarize(obs: &[Obs]) -> Option<Summary> {
    // 實驗時長不一樣不能混著平均：取最多次實驗用的時長，一樣多取長的
    let mut counts: Vec<(u32, usize)> = Vec::new();
    for o in obs {
        match counts.iter_mut().find(|c| c.0 == o.duration_s) {
            Some(c) => c.1 += 1,
            None => counts.push((o.duration_s, 1)),
        }
    }
    let duration_s = counts.iter().max_by_key(|c| (c.1, c.0))?.0;

    let mut groups = Vec::new();
    for scenario in SCENARIOS {
        for layout in LAYOUTS {
            let sel: Vec<&Obs> = obs
                .iter()
                .filter(|o| {
                    o.scenario == scenario && o.layout == layout && o.duration_s == duration_s
                })
                .collect();
            if sel.is_empty() {
                continue;
            }
            let n = sel.len();
            let mean = |f: fn(&Obs) -> f64| sel.iter().map(|o| f(o)).sum::<f64>() / n as f64;
            let mut seeds: Vec<u64> = sel.iter().map(|o| o.seed).collect();
            seeds.sort_unstable();
            seeds.dedup();
            groups.push(Group {
                scenario,
                layout,
                n,
                seeds: seeds.len(),
                fixed_wait: mean(|o| o.fixed_wait),
                smart_wait: mean(|o| o.smart_wait),
                fixed_ramp_s: mean(|o| o.fixed_ramp_s as f64),
                smart_ramp_s: mean(|o| o.smart_ramp_s as f64),
            });
        }
    }
    let total = groups.iter().map(|g| g.n).sum();
    let used = || {
        obs.iter()
            .filter(|o| o.duration_s == duration_s)
            .map(|o| o.id)
    };
    let id_range = (used().min().unwrap_or(0), used().max().unwrap_or(0));
    (!groups.is_empty()).then_some(Summary {
        groups,
        duration_s,
        total,
        id_range,
    })
}

/// 結論：一句標題、幾行補充（取捨照實寫）、資料基礎，加上一個大數字。
#[derive(Debug, Clone, PartialEq)]
pub struct Conclusion {
    pub headline: String,
    /// 大數字（例如「−31%」）與它的說明；沒有任何一組變短就是 `None`。
    pub hero: Option<(String, String)>,
    pub lines: Vec<String>,
    pub basis: String,
}

fn signed_pct(p: f64) -> String {
    let r = p.round();
    if r < 0.0 {
        format!("−{}%", -r)
    } else if r > 0.0 {
        format!("+{r}%")
    } else {
        "0%".to_string()
    }
}

pub fn conclude(s: &Summary) -> Conclusion {
    let improved: Vec<&Group> = s
        .groups
        .iter()
        .filter(|g| g.smart_wait < g.fixed_wait)
        .collect();
    let worse: Vec<&Group> = s
        .groups
        .iter()
        .filter(|g| g.smart_wait >= g.fixed_wait)
        .collect();
    let best = improved
        .iter()
        .max_by(|a, b| (a.fixed_wait - a.smart_wait).total_cmp(&(b.fixed_wait - b.smart_wait)))
        .copied();

    // 主角是下匝道回堵：有回堵的組裡，智慧配時有沒有把回堵秒數壓下來。
    let with_ramp: Vec<&Group> = s
        .groups
        .iter()
        .filter(|g| g.fixed_ramp_s.round() > 0.0 || g.smart_ramp_s.round() > 0.0)
        .collect();
    let ramp_cut = with_ramp
        .iter()
        .filter(|g| g.smart_ramp_s < g.fixed_ramp_s)
        .copied()
        .collect::<Vec<_>>();
    let ramp_best = ramp_cut
        .iter()
        .max_by(|a, b| {
            (a.fixed_ramp_s - a.smart_ramp_s).total_cmp(&(b.fixed_ramp_s - b.smart_ramp_s))
        })
        .copied();
    let wait_part = match (improved.len(), s.groups.len()) {
        (0, _) => "平均等待在這些情況下都沒有比固定配時短".to_string(),
        (k, total) if k == total => {
            let b = best.expect("k > 0");
            format!(
                "平均等待在 {k} 種情況下都比固定配時短，最多少等 {:.1} 秒（{}）",
                b.fixed_wait - b.smart_wait,
                b.label()
            )
        }
        (k, total) => format!(
            "平均等待在 {total} 種情況中有 {k} 種較短，{} 反而較長",
            worse
                .iter()
                .map(|g| format!("{}（{}）", g.label(), signed_pct(g.change_pct())))
                .collect::<Vec<_>>()
                .join("、")
        ),
    };
    let headline = if with_ramp.is_empty() {
        format!("這些情況下下匝道都沒有排出停等區（沒有回堵到國道）；{wait_part}。")
    } else if let Some(b) = ramp_best {
        format!(
            "回堵到國道：智慧配時在 {} 種有回堵的情況中有 {} 種把回堵秒數壓低，最多從平均 {:.0} 秒降到 {:.0} 秒（{}）；{wait_part}。",
            with_ramp.len(),
            ramp_cut.len(),
            b.fixed_ramp_s,
            b.smart_ramp_s,
            b.label()
        )
    } else {
        format!(
            "回堵到國道：智慧配時在 {} 種有回堵的情況下都沒有把回堵秒數壓低；{wait_part}。",
            with_ramp.len()
        )
    };
    // 大數字：回堵秒數降幅最大的一組；沒有任何一組降低才退回平均等待最短的那組
    let hero = match ramp_best {
        Some(b) => Some((
            signed_pct((b.smart_ramp_s - b.fixed_ramp_s) / b.fixed_ramp_s * 100.0),
            format!("{}的匝道回堵秒數，智慧配時相對固定配時", b.label()),
        )),
        None => best.map(|b| {
            (
                signed_pct(b.change_pct()),
                format!("{}的平均等待，智慧配時相對固定配時", b.label()),
            )
        }),
    };

    let mut lines = Vec::new();
    // 各組的回堵秒數（固定 → 智慧），不管好壞全部列出
    if !s.groups.is_empty() {
        lines.push(format!(
            "匝道回堵秒數（平均每次實驗，固定配時 → 智慧配時）：{}。",
            s.groups
                .iter()
                .map(|g| format!(
                    "{} {:.0} → {:.0}",
                    g.label(),
                    g.fixed_ramp_s,
                    g.smart_ramp_s
                ))
                .collect::<Vec<_>>()
                .join("；")
        ));
    }
    // 改善前 vs 改善後（看智慧配時）：回堵與等待往哪個方向
    for scenario in SCENARIOS {
        let find = |l: Layout| {
            s.groups
                .iter()
                .find(|g| g.scenario == scenario && g.layout == l)
        };
        let (Some(b), Some(a)) = (find(Layout::Before), find(Layout::After)) else {
            continue;
        };
        let name = scenario_short(scenario);
        let (cb, ca) = (b.smart_ramp_s.round(), a.smart_ramp_s.round());
        let wait_up = a.smart_wait > b.smart_wait + 0.05;
        let line = if cb == 0.0 && ca == 0.0 {
            format!(
                "{name}：改善前後下匝道都沒有回堵；智慧配時的平均等待 {:.1} 秒（改善後）對 {:.1} 秒（改善前）。",
                a.smart_wait, b.smart_wait
            )
        } else if wait_up && ca < cb {
            format!(
                "{name}：改善後（右轉專用車道加右轉箭頭、加長停等區）把智慧配時的匝道回堵從平均 {cb:.0} 秒降到 {ca:.0} 秒，但平均等待由 {:.1} 秒增加為 {:.1} 秒，是用等待時間換較少回堵的取捨。",
                b.smart_wait, a.smart_wait
            )
        } else if !wait_up && ca < cb {
            format!(
                "{name}：改善後智慧配時的平均等待（{:.1} 秒對 {:.1} 秒）與匝道回堵（平均 {ca:.0} 秒對 {cb:.0} 秒）都比改善前少。",
                a.smart_wait, b.smart_wait
            )
        } else {
            format!(
                "{name}：改善後相對改善前，智慧配時的平均等待 {:.1} 秒對 {:.1} 秒，匝道回堵平均 {ca:.0} 秒對 {cb:.0} 秒，沒有看到回堵減少。",
                a.smart_wait, b.smart_wait
            )
        };
        lines.push(line);
    }
    // 智慧配時沒有減少回堵的情況也照實寫
    let worse_ramp: Vec<String> = s
        .groups
        .iter()
        .filter(|g| g.smart_ramp_s.round() > g.fixed_ramp_s.round())
        .map(|g| {
            format!(
                "{}智慧配時平均 {:.0} 秒、固定配時 {:.0} 秒",
                g.label(),
                g.smart_ramp_s,
                g.fixed_ramp_s
            )
        })
        .collect();
    if !worse_ramp.is_empty() {
        lines.push(format!(
            "智慧配時沒有減少回堵、反而更久的情況：{}。",
            worse_ramp.join("；")
        ));
    }

    let (nmin, nmax) = s
        .groups
        .iter()
        .fold((usize::MAX, 0), |(lo, hi), g| (lo.min(g.n), hi.max(g.n)));
    let per = if nmin == nmax {
        format!("每組 {nmin} 次")
    } else {
        format!("每組 {nmin} 到 {nmax} 次")
    };
    let seeds = s.groups.iter().map(|g| g.seeds).max().unwrap_or(0);
    let d = TrafficSettings::default();
    let basis = format!(
        "{} 次實驗平均（這一批：實驗編號 {}–{}，每次模擬 {} 秒＝{}，{} 組，{per}，最多 {seeds} 個不同種子）。固定與智慧用同一組種子，數字照實驗結果，沒有挑選。只取標準車流（流量 {}%、下匝道右轉 {}%、平面側車道上國道 {}%、不開隨機事件）、同一組設定重跑只留最新一次、秒數取次數最多的那種；其他秒數與手動調過車流的實驗另列在「單次實驗明細」。",
        s.total,
        s.id_range.0,
        s.id_range.1,
        s.duration_s,
        fmt_duration(s.duration_s),
        s.groups.len(),
        d.volume_pct,
        d.offramp_right_pct,
        d.frontage_onramp_pct
    );

    Conclusion {
        headline,
        hero,
        lines,
        basis,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obs(sc: Scenario, l: Layout, seed: u64, fw: f64, sw: f64, fr: u64, sr: u64) -> Obs {
        Obs {
            id: seed,
            scenario: sc,
            layout: l,
            seed,
            duration_s: 600,
            fixed_wait: fw,
            smart_wait: sw,
            fixed_ramp_s: fr,
            smart_ramp_s: sr,
        }
    }

    /// 測試用的假資料（不是實驗結果）：改善前固定配時回堵很久、智慧少很多，改善後都沒有回堵。
    fn sample() -> Vec<Obs> {
        let mut v = Vec::new();
        for seed in 1..=2 {
            v.push(obs(
                Scenario::PeakAsymmetric,
                Layout::Before,
                seed,
                25.0,
                20.0,
                200,
                40,
            ));
            v.push(obs(
                Scenario::PeakAsymmetric,
                Layout::After,
                seed,
                40.0,
                30.0,
                0,
                0,
            ));
            v.push(obs(
                Scenario::OffPeakBalanced,
                Layout::Before,
                seed,
                15.0,
                11.0,
                30,
                35,
            ));
            v.push(obs(
                Scenario::OffPeakBalanced,
                Layout::After,
                seed,
                30.0,
                22.0,
                0,
                0,
            ));
        }
        v
    }

    #[test]
    fn 依情境與配置平均() {
        let s = summarize(&sample()).unwrap();
        assert_eq!(s.groups.len(), 4);
        assert_eq!(s.total, 8);
        let g = &s.groups[1];
        assert_eq!(
            (g.scenario, g.layout),
            (Scenario::PeakAsymmetric, Layout::After)
        );
        assert_eq!((g.n, g.seeds), (2, 2));
        assert!((g.fixed_wait - 40.0).abs() < 1e-9);
        assert!((g.change_pct() + 25.0).abs() < 1e-9);
    }

    #[test]
    fn 沒有資料就沒有結論() {
        assert!(summarize(&[]).is_none());
    }

    #[test]
    fn 時長不同只平均最多的那種() {
        let mut v = sample();
        v.push(Obs {
            duration_s: 60,
            ..v[0]
        });
        let s = summarize(&v).unwrap();
        assert_eq!(s.duration_s, 600);
        assert_eq!(s.total, 8);
    }

    #[test]
    fn 結論照實寫取捨() {
        let c = conclude(&summarize(&sample()).unwrap());
        // 主角是回堵：有回堵的 2 組（尖峰改善前、離峰改善前）裡，尖峰那組從 200 秒降到 40 秒
        assert!(c.basis.contains("實驗編號 1–2"), "{}", c.basis);
        assert!(c.basis.contains("600 秒"), "{}", c.basis);
        assert!(c.headline.contains("回堵到國道"), "{}", c.headline);
        assert!(c.headline.contains("200 秒降到 40 秒"), "{}", c.headline);
        assert!(c.headline.contains("4 種情況"), "{}", c.headline);
        assert!(c.headline.contains("10.0 秒"), "{}", c.headline);
        // 大數字：回堵降幅最大的一組（200 → 40 ＝ −80%）
        assert_eq!(c.hero.as_ref().unwrap().0, "−80%");
        assert!(c.hero.as_ref().unwrap().1.contains("匝道回堵"));
        // 第一行列出每一組的回堵秒數，好壞都列
        assert!(
            c.lines[0].contains("尖峰、改善前 200 → 40"),
            "{}",
            c.lines[0]
        );
        assert!(
            c.lines[0].contains("離峰、改善前 30 → 35"),
            "{}",
            c.lines[0]
        );
        assert!(c.lines[1].contains("取捨"), "{}", c.lines[1]);
        assert!(c.lines[1].contains("40 秒降到 0 秒"), "{}", c.lines[1]);
        // 離峰改善前智慧的回堵比固定久，要照實寫
        assert!(
            c.lines
                .last()
                .unwrap()
                .contains("離峰、改善前智慧配時平均 35 秒、固定配時 30 秒")
        );
        assert!(c.basis.contains("8 次實驗平均"));
    }

    #[test]
    fn 智慧較長時不說變短() {
        let v = vec![obs(
            Scenario::PeakAsymmetric,
            Layout::Before,
            1,
            10.0,
            12.0,
            5,
            5,
        )];
        let c = conclude(&summarize(&v).unwrap());
        assert!(c.headline.contains("沒有比固定配時短"));
        assert!(
            c.headline.contains("都沒有把回堵秒數壓低"),
            "{}",
            c.headline
        );
        assert!(c.hero.is_none());
    }

    #[test]
    fn 沒有回堵就說沒有回堵() {
        let v = vec![obs(
            Scenario::OffPeakBalanced,
            Layout::After,
            1,
            20.0,
            15.0,
            0,
            0,
        )];
        let c = conclude(&summarize(&v).unwrap());
        assert!(c.headline.contains("沒有回堵到國道"), "{}", c.headline);
        // 回堵都是 0，大數字退回平均等待
        assert!(c.hero.as_ref().unwrap().1.contains("平均等待"));
    }

    #[test]
    fn 百分比符號() {
        assert_eq!(signed_pct(-31.4), "−31%");
        assert_eq!(signed_pct(4.6), "+5%");
        assert_eq!(signed_pct(0.2), "0%");
    }
}
