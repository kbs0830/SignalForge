//! 兩句大字結論：「標誌標線的重要」與「燈號控制的影響」。
//!
//! 句子全部由 5 個固定種子、每個 600 秒的批次結果產生，數字是這台裝置實際算出來的，沒有寫死；
//! 方向不是預期的、或各種子差很多（不穩）時，如實寫成沒有優勢或不下結論。純函式，有單元測試。

use signalforge_shared::lab::compare::{preset_group_a, preset_group_b};
use signalforge_shared::lab::{Scenario, ScenarioResult};

use super::conclusion::{Dir, delay, dir, f1, find, within_noise};

/// 結論需要的情境（名稱與比較頁 A、B 組相同，所以跑完的結果可以共用）。
pub const HEADLINE_NAMES: [&str; 8] = [
    "a_shared",
    "a_dedicated",
    "a_uncontrolled",
    "a_two_way_stop",
    "a_yield",
    "a_all_way_stop",
    "b_none",
    "b_fixed",
];
/// 兩句結論的第二批：智慧配時（加上面 `b_none`、`b_fixed`）。
pub const HEADLINE_EXTRA: [&str; 1] = ["b_actuated"];

/// 要算的情境清單：只含兩句結論用得到的。
pub fn headline_scenarios() -> Vec<Scenario> {
    let mut v: Vec<Scenario> = preset_group_a()
        .into_iter()
        .filter(|s| HEADLINE_NAMES.contains(&s.name.as_str()))
        .collect();
    v.extend(preset_group_b().into_iter().filter(|s| {
        HEADLINE_NAMES.contains(&s.name.as_str()) || HEADLINE_EXTRA.contains(&s.name.as_str())
    }));
    v
}

/// 成對長條圖的一列：同一個指標，左右兩個做法。
#[derive(Debug, Clone, PartialEq)]
pub struct BarRow {
    pub metric: &'static str,
    pub a_name: &'static str,
    pub a: f64,
    pub b_name: &'static str,
    pub b: f64,
}

/// 一句結論：大字只放一個發現（`text`），其餘發現與代價放 `details`，用正常大小的字列在下面。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Claim {
    pub text: String,
    pub details: Vec<String>,
    pub rows: Vec<BarRow>,
    /// 沒有優勢、不穩定、在雜訊內的地方照實寫在這裡。
    pub notes: Vec<String>,
}

impl Claim {
    /// 大字加細節合成一段（測試用）。
    #[cfg(test)]
    pub fn full(&self) -> String {
        format!("{}{}", self.text, self.details.concat())
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Headline {
    pub marking: Option<Claim>,
    pub signal: Option<Claim>,
}

const DELAY: &str = "平均等待（秒）";
const CONFLICT: &str = "衝突（次／10 分鐘）";

fn unstable(r: &ScenarioResult) -> bool {
    r.mean_delay_sd_s > 0.3 * delay(r)
}

/// 一個發現：一句主句、一句補充（可空）。
struct Finding {
    main: String,
    detail: String,
}

/// 兩個情境的平均等待怎麼說：降、升或差不多（含 5 個種子的雜訊判斷）。回傳 (發現, 是否變短)。
fn wait_finding(from: &ScenarioResult, to: &ScenarioResult, subject: &str) -> (Finding, bool) {
    let (a, b) = (delay(from), delay(to));
    let noisy = within_noise(from, to);
    match dir(a, b, 0.5) {
        Dir::Down if !noisy => (
            Finding {
                main: format!("{subject}每輛車平均少等 {} 秒", f1(a - b)),
                detail: format!("平均等待從 {} 秒降到 {} 秒。", f1(a), f1(b)),
            },
            true,
        ),
        Dir::Up if !noisy => (
            Finding {
                main: format!("{subject}沒有讓平均等待變短，反而變長"),
                detail: format!("平均等待從 {} 秒升到 {} 秒。", f1(a), f1(b)),
            },
            false,
        ),
        _ => (
            Finding {
                main: format!("{subject}平均等待看不出差別"),
                detail: format!(
                    "平均等待 {} 秒與 {} 秒，在 5 個種子的變動範圍內。",
                    f1(a),
                    f1(b)
                ),
            },
            false,
        ),
    }
}

/// 衝突這種小數字怎麼說（差到 0.25 次以內算差不多）；變少時另外寫代價。
fn conflict_finding(from: &ScenarioResult, to: &ScenarioResult, what: &str) -> Finding {
    let (a, b) = (from.mean.conflicts, to.mean.conflicts);
    let wait = delay(to) - delay(from);
    match dir(a, b, 0.25) {
        Dir::Down => Finding {
            main: format!("{what}後衝突從 {} 次降到 {} 次", f1(a), f1(b)),
            detail: if wait > 0.5 {
                format!("代價是平均每輛多等 {} 秒。", f1(wait))
            } else {
                String::new()
            },
        },
        Dir::Up => Finding {
            main: format!("{what}後衝突沒有變少，反而從 {} 次升到 {} 次", f1(a), f1(b)),
            detail: String::new(),
        },
        Dir::Same => Finding {
            main: format!("{what}後衝突看不出差別（{} 次與 {} 次）", f1(a), f1(b)),
            detail: String::new(),
        },
    }
}

/// 第一個發現當大字，其餘的主句加補充變成細節。
fn assemble(c: &mut Claim, findings: Vec<Finding>) -> bool {
    let mut it = findings.into_iter();
    let Some(first) = it.next() else {
        return false;
    };
    c.text = format!("{}。", first.main);
    if !first.detail.is_empty() {
        c.details.push(first.detail);
    }
    for f in it {
        c.details.push(format!("{}。{}", f.main, f.detail));
    }
    true
}

fn marking(rs: &[ScenarioResult]) -> Option<Claim> {
    let shared = find(rs, "a_shared");
    let ded = find(rs, "a_dedicated");
    let unc = find(rs, "a_uncontrolled");
    let all = find(rs, "a_all_way_stop");
    let mut c = Claim::default();
    let mut found = Vec::new();
    if let (Some(s), Some(d)) = (shared, ded) {
        found.push(wait_finding(s, d, "畫出左轉專用道，").0);
        c.rows.push(BarRow {
            metric: DELAY,
            a_name: "直行左轉共用",
            a: delay(s),
            b_name: "左轉專用道",
            b: delay(d),
        });
    }
    if let (Some(u), Some(a)) = (unc, all) {
        found.push(conflict_finding(
            u,
            a,
            "路口完全沒有標誌標線時，立上停車標誌",
        ));
        c.rows.push(BarRow {
            metric: CONFLICT,
            a_name: "沒有標誌標線",
            a: u.mean.conflicts,
            b_name: "全向停車標誌",
            b: a.mean.conflicts,
        });
    }
    if !assemble(&mut c, found) {
        return None;
    }
    for (name, r) in [
        ("兩向停車", find(rs, "a_two_way_stop")),
        ("兩向讓路", find(rs, "a_yield")),
    ] {
        if let Some(r) = r
            && unstable(r)
        {
            c.notes.push(format!(
                "{name}的結果每個種子差很多（平均 {} 秒、標準差 {} 秒），這組不穩定，不下結論。",
                f1(delay(r)),
                f1(r.mean_delay_sd_s)
            ));
        }
    }
    if let (Some(u), Some(_)) = (unc, all) {
        c.notes.push(format!(
            "沒有標誌標線的「衝突」是車輛不閃避的暴露量（{} 次），不是事故率。",
            f1(u.mean.conflicts)
        ));
    }
    Some(c)
}

fn signal(rs: &[ScenarioResult]) -> Option<Claim> {
    let none = find(rs, "b_none");
    let fixed = find(rs, "b_fixed");
    let act = find(rs, "b_actuated");
    let mut c = Claim::default();
    let mut found = Vec::new();
    let mut extra_notes = Vec::new();
    if let (Some(n), Some(f)) = (none, fixed) {
        found.push(conflict_finding(n, f, "裝上固定配時號誌"));
        c.rows.push(BarRow {
            metric: CONFLICT,
            a_name: "沒有號誌",
            a: n.mean.conflicts,
            b_name: "固定配時號誌",
            b: f.mean.conflicts,
        });
    }
    if let (Some(f), Some(a)) = (fixed, act) {
        let (fd, better) = wait_finding(f, a, "號誌改成感應配時，");
        found.push(fd);
        c.rows.push(BarRow {
            metric: DELAY,
            a_name: "固定配時",
            a: delay(f),
            b_name: "感應配時",
            b: delay(a),
        });
        if !better {
            extra_notes.push(
                "這組是對稱、中等的車流；感應配時的好處要在各向車流不平均時才看得到，這裡沒有算，所以不下「智慧配時比較好」的結論。"
                    .to_string(),
            );
        }
        if unstable(a) {
            extra_notes.push(format!(
                "感應配時的結果每個種子差很多（標準差 {} 秒），只能參考。",
                f1(a.mean_delay_sd_s)
            ));
        }
    }
    if !assemble(&mut c, found) {
        return None;
    }
    c.notes.extend(extra_notes);
    Some(c)
}

pub fn headline(rs: &[ScenarioResult]) -> Headline {
    Headline {
        marking: marking(rs),
        signal: signal(rs),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lab::job::Job;
    use signalforge_shared::lab::RunMetrics;

    fn fake(name: &str, delay: f64, conflicts: f64, sd: f64) -> ScenarioResult {
        let mean = RunMetrics {
            mean_delay_s: delay,
            conflicts,
            ..RunMetrics::default()
        };
        ScenarioResult {
            name: name.into(),
            group: "A".into(),
            subgroup: "x".into(),
            label: name.into(),
            seeds: vec![1],
            runs: vec![mean.clone()],
            mean,
            mean_delay_sd_s: sd,
            error: None,
        }
    }

    #[test]
    fn 情境名稱都存在() {
        let sc = headline_scenarios();
        assert_eq!(sc.len(), HEADLINE_NAMES.len() + HEADLINE_EXTRA.len());
        for n in HEADLINE_NAMES.iter().chain(&HEADLINE_EXTRA) {
            assert!(sc.iter().any(|s| s.name == *n), "{n}");
        }
    }

    #[test]
    fn 沒有結果就沒有結論() {
        assert_eq!(headline(&[]), Headline::default());
    }

    #[test]
    fn 標誌標線的句子帶真實數字() {
        let rs = [
            fake("a_shared", 22.3, 2.0, 0.5),
            fake("a_dedicated", 14.4, 3.0, 0.5),
            fake("a_uncontrolled", 3.0, 80.0, 0.1),
            fake("a_all_way_stop", 12.0, 9.0, 0.5),
        ];
        let c = headline(&rs).marking.unwrap();
        assert!(
            c.full().contains("22.3") && c.full().contains("14.4"),
            "{}",
            c.full()
        );
        assert!(c.full().contains("少等 7.9 秒"), "{}", c.full());
        assert!(c.full().contains("從 80.0 次降到 9.0 次"), "{}", c.full());
        assert!(c.full().contains("多等 9.0 秒"), "{}", c.full());
        assert_eq!(c.rows.len(), 2);
    }

    #[test]
    fn 專用道沒有比較快就照實寫() {
        let rs = [
            fake("a_shared", 10.0, 2.0, 0.2),
            fake("a_dedicated", 18.0, 2.0, 0.2),
        ];
        let c = headline(&rs).marking.unwrap();
        assert!(c.full().contains("沒有讓平均等待變短"), "{}", c.full());
        // 差距在雜訊內
        let rs = [
            fake("a_shared", 10.0, 2.0, 5.0),
            fake("a_dedicated", 10.8, 2.0, 5.0),
        ];
        let c = headline(&rs).marking.unwrap();
        assert!(c.full().contains("看不出差別"), "{}", c.full());
    }

    #[test]
    fn 不穩定的兩向讓路不下結論() {
        let rs = [
            fake("a_shared", 10.0, 2.0, 0.2),
            fake("a_dedicated", 8.0, 2.0, 0.2),
            fake("a_yield", 20.0, 5.0, 12.0),
        ];
        let c = headline(&rs).marking.unwrap();
        assert!(
            c.notes
                .iter()
                .any(|n| n.contains("兩向讓路") && n.contains("不下結論"))
        );
    }

    #[test]
    fn 感應配時沒優勢時如實說() {
        let rs = [
            fake("b_none", 3.0, 60.0, 0.1),
            fake("b_fixed", 10.0, 5.0, 0.3),
            fake("b_actuated", 14.0, 5.0, 0.3),
        ];
        let c = headline(&rs).signal.unwrap();
        assert!(c.full().contains("沒有讓平均等待變短"), "{}", c.full());
        assert!(c.notes.iter().any(|n| n.contains("不下")));
        assert!(c.full().contains("從 60.0 次降到 5.0 次"), "{}", c.full());
    }

    #[test]
    fn 真的跑一遍兩句都出得來() {
        let mut job = Job::new(headline_scenarios(), &[1, 2], 90.0);
        let mut rs = Vec::new();
        while !job.is_done() {
            rs.extend(job.advance(5000));
        }
        let h = headline(&rs);
        let (m, s) = (h.marking.unwrap(), h.signal.unwrap());
        assert_eq!(m.rows.len(), 2);
        assert_eq!(s.rows.len(), 2);
        assert!(m.text.ends_with('。') && s.text.ends_with('。'));
        // 大字只講一件事
        assert!(!m.text.contains('；') && !s.text.contains('；'));
    }
}
