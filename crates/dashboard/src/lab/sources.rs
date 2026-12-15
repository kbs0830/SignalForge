//! 路口實驗室的出處、參數表與模型限制（純資料）。
//!
//! 內容照 `docs/LAB-MODEL.md`：只列實際查到的出處，沒找到的就寫「模型假設，未查證」，
//! 不補頁碼、表號與數值。文獻編號與該文件 §9 相同。

/// 一筆參考文獻。
pub struct Ref {
    pub n: u8,
    pub title: &'static str,
    pub url: &'static str,
    /// 取得程度（原表有沒有讀到）。
    pub note: &'static str,
}

pub const REFS: &[Ref] = &[
    Ref {
        n: 1,
        title: "HCM 基本飽和流量 1,900 pc/h/ln（FHWA HPMS Field Manual 附錄 5）",
        url: "https://www.fhwa.dot.gov/ohim/hpmsmanl/appn5.cfm",
        note: "間接來源，HCM 原表未取得",
    },
    Ref {
        n: 2,
        title: "HCM 非號誌路口臨界空檔（PTV Visum 2024 說明頁，引 HCM 第 6 版）",
        url: "https://cgi.ptvgroup.com/vision-help/VISUM_2024_ENG/Content/1_Benutzermodell%20IV/1_5_Vorfahrtsgeregelte%20Knoten.htm",
        note: "二手來源，後續時距未取得",
    },
    Ref {
        n: 3,
        title: "Treiber, Hennecke, Helbing (2000) IDM 跟車模型，Physical Review E 62",
        url: "https://arxiv.org/abs/cond-mat/0002177",
        note: "書目確認，公式未逐段讀過",
    },
    Ref {
        n: 4,
        title: "Wikipedia：Intelligent driver model（輔助）",
        url: "https://en.wikipedia.org/wiki/Intelligent_driver_model",
        note: "只當範例參數對照",
    },
    Ref {
        n: 5,
        title: "Webster (1958) Traffic Signal Settings（週期公式出自 Allsop 1971 的引述）",
        url: "https://www.scribd.com/document/579924100/allsop1971",
        note: "原文未取得，二手來源",
    },
    Ref {
        n: 6,
        title: "FHWA Signal Timing Manual 第 5 章（黃燈公式）",
        url: "https://ops.fhwa.dot.gov/publications/fhwahop08024/chapter5.htm",
        note: "摘要，第 2 版原書未取得",
    },
    Ref {
        n: 7,
        title: "納許維爾公共工程局：信號時制與時相標準（黃燈、全紅）",
        url: "https://filetransfer.nashville.gov/portals/0/sitecontent/pw/docs/drawings/pw_timing_phasing.pdf",
        note: "地方標準，當範例",
    },
    Ref {
        n: 8,
        title: "FHWA：Yellow Change Intervals（引 MUTCD §4F.17）",
        url: "https://highways.dot.gov/safety/proven-safety-countermeasures/yellow-change-intervals",
        note: "MUTCD 原條文未取得",
    },
    Ref {
        n: 9,
        title: "交通部《道路交通標誌標線號誌設置規則》（停止線、待轉區、停等區、兩段左轉）",
        url: "https://law.moj.gov.tw/LawClass/LawAll.aspx?PCode=K0040014",
        note: "條文有查到，但待轉區等設施本模型尚未實作，只列作後續依據",
    },
    Ref {
        n: 10,
        title: "Louisiana LTRC (2021) TS 640：圓環現場資料 tc=4.76 s",
        url: "https://www.ltrc.lsu.edu/pdf/2021/ts_640.pdf",
        note: "現場值，不是 HCM 預設",
    },
    Ref {
        n: 11,
        title: "SCDOT Roundabout Criteria（單車道內切圓、設計速度）",
        url: "https://www.scdot.org/business/pdf/I85/RoadwayDesign/Roundabout_Criteria.pdf",
        note: "次級摘要",
    },
    Ref {
        n: 12,
        title: "CDOT Roadway Design Guide 2018 第 19 章（圓環）",
        url: "https://www.codot.gov/business/designsupport/bulletins_manuals/cdot-roadway-design-guide-2018/dg18-ch19/",
        note: "次級摘要",
    },
    Ref {
        n: 13,
        title: "Fortuijn (2009) Turbo roundabouts, Transportation Research Record 2096",
        url: "https://doi.org/10.3141/2096-03",
        note: "付費牆，只確認書目",
    },
    Ref {
        n: 14,
        title: "FHWA CMF Clearinghouse：渦輪式圓環",
        url: "https://cmfclearinghouse.fhwa.dot.gov/study_detail.php?stid=123",
        note: "本模型沒用其數字",
    },
    Ref {
        n: 15,
        title: "SWOV：渦輪式圓環摘要",
        url: "https://swov.nl/node/156409",
        note: "本模型沒用其數字",
    },
    Ref {
        n: 16,
        title: "SWOV：Sustainable Safety 五大原則",
        url: "https://swov.nl/en/fact/sustainable-safety-how-did-sustainable-safety-develop",
        note: "背景，未轉成參數",
    },
    Ref {
        n: 17,
        title: "國土交通省：原付二段階右折（1986 年起施行）",
        url: "https://www.mlit.go.jp/notice/noticedata/sgml/067/79000035/79000035.html",
        note: "道路交通法原文未取得，本模型未實作",
    },
];

pub fn ref_by_n(n: u8) -> Option<&'static Ref> {
    REFS.iter().find(|r| r.n == n)
}

/// 一個可點開的出處說明：對應哪幾篇文獻，以及哪些部分只是模型假設。
pub struct Cite {
    pub key: &'static str,
    pub title: &'static str,
    pub refs: &'static [u8],
    pub note: &'static str,
}

const JP_NOTE: &str = "日本靠左行駛：模型內部照靠右運算，輸出時左右鏡像。參數沿用台灣同一套，所以日本與台灣的同型路口結果完全一樣，這是鏡像的必然結果，不是日本設計本身的差異。日本設計準則（道路構造令、警察庁信号機設置指針）沒取得，沒有引用。";

pub const CITES: &[Cite] = &[
    // ---- 模板 ----
    Cite {
        key: "tpl:simple_cross",
        title: "簡單十字路口",
        refs: &[1, 5, 6, 7],
        note: "固定配時：週期用 Webster 公式 [5]（二手來源），黃燈與全紅依 [6][7]，飽和流量取 1800 veh/h/ln（模型選擇）。車道寬 3.5 m、車長 4.5 m 是模型假設，沒查證。",
    },
    Cite {
        key: "tpl:cross",
        title: "一般十字路口（保護＋許可左轉）",
        refs: &[2, 5, 6, 7],
        note: "保護＋許可左轉：先有保護左轉，直行綠燈時仍可找空檔。空檔門檻參考 HCM 非號誌路口臨界空檔 [2]（二手）；相位排序與長度是本模型自己的設計，沒有出處。",
    },
    Cite {
        key: "tpl:large_cross",
        title: "大型十字路口（雙左轉、保護式）",
        refs: &[5, 6, 7],
        note: "配時同上。雙左轉車道的容量沒有另外校正。",
    },
    Cite {
        key: "tpl:offset_left_cross",
        title: "偏心式左轉十字路口",
        refs: &[],
        note: "偏心式的效果在模型裡是假設：對向左轉車擋視線的看漏機率 0.35、臨界空檔少 0.3 s，兩個數字都沒找到出處。所以「偏心式比較安全」只在這個假設成立時才成立，不是獨立證明。",
    },
    Cite {
        key: "tpl:tee",
        title: "T 字路口",
        refs: &[2, 5, 6, 7],
        note: "主線 2 車道加左轉專用道、次要道路 1 車道。配時與臨界空檔的出處同十字路口。",
    },
    Cite {
        key: "tpl:all_way_stop",
        title: "全向停車再開",
        refs: &[2],
        note: "每台都先停、先到先走；停車後找空檔的臨界值參考 [2]（二手）。停車再開的起步反應時間是模型假設。",
    },
    Cite {
        key: "tpl:two_way_stop",
        title: "兩向停車",
        refs: &[2],
        note: "次要道路停車再開，找主要道路的空檔。次道左轉 7.1 s、直行 6.5 s、右轉 6.2 s 取自 [2]（少於 4 車道的值，二手）。",
    },
    Cite {
        key: "tpl:roundabout_1",
        title: "單車道圓環",
        refs: &[10, 11, 12],
        note: "進入前讓環內車。進口臨界空檔 4.9 s 沒查到 HCM 預設值；[10] 的現場資料是 4.76 s（路易斯安那，不是預設），只作對照。圓環幾何落在 [11][12] 的內切圓範圍附近，但沒有逐項比對。",
    },
    Cite {
        key: "tpl:roundabout_2",
        title: "雙車道圓環",
        refs: &[10, 11, 12],
        note: "同單車道圓環；環道沒有換道，只做空檔接受。",
    },
    Cite {
        key: "tpl:nl_turbo_roundabout",
        title: "荷蘭：渦輪式圓環（簡化）",
        refs: &[13, 14, 15],
        note: "簡化版：兩車道環道，進口車道決定環道車道，環道內不換道。沒有依 Fortuijn [13] 的容量與安全數據校正（付費牆，只確認書目）；[14][15] 的安全效益數字本模型沒用。",
    },
    Cite {
        key: "tpl:jp_right_turn_lane",
        title: "日本：右轉專用車道＋許可式",
        refs: &[2, 5],
        note: JP_NOTE,
    },
    Cite {
        key: "tpl:jp_right_arrow",
        title: "日本：右折矢印（保護＋許可）",
        refs: &[2, 5],
        note: JP_NOTE,
    },
    Cite {
        key: "tpl:jp_two_way_stop",
        title: "日本：止まれ（兩向停車）",
        refs: &[2],
        note: JP_NOTE,
    },
    Cite {
        key: "tpl:jp_all_way_stop",
        title: "日本：全向停止",
        refs: &[2],
        note: JP_NOTE,
    },
    Cite {
        key: "tpl:jp_scramble",
        title: "日本：行人專用時相（スクランブル）",
        refs: &[5],
        note: "每週期尾端加 20 s 全部車輛紅燈，20 s 是模型假設；只算車輛的時間成本，行人不存在於模型，所以看不到行人的好處。其餘同日本其他模板：參數沿用台灣一套，結果是鏡像。",
    },
    Cite {
        key: "tpl:chongzheng",
        title: "中正路交流道（現況）",
        refs: &[5, 6, 7],
        note: "把本專案中正路交流道的車道表（shared::geo）轉成通用路網：兩個路口、連接段、匝道。下匝道與平面側車道同一時相。配時與黃燈出處同十字路口。",
    },
    Cite {
        key: "tpl:chongzheng_split",
        title: "中正路交流道（分流時相）",
        refs: &[5, 6, 7],
        note: "同現況路網，但平面側車道與下匝道各一個時相。",
    },
    // ---- 參數 ----
    Cite {
        key: "p:kind",
        title: "路口類型與圓環幾何",
        refs: &[11, 12, 13],
        note: "圓環外緣半徑 8–60 m；[11] 單車道內切圓 105–150 ft、[12] 為 90–180 ft（皆為次級摘要）。渦輪式是簡化版（見渦輪式圓環模板）。",
    },
    Cite {
        key: "p:lanes",
        title: "車道數與車道寬",
        refs: &[],
        note: "車道寬 3.5 m 是模型假設（《市區道路及附屬工程設計規範》沒取得）。車輛固定車道、沒有換道。",
    },
    Cite {
        key: "p:left",
        title: "左轉處理",
        refs: &[2, 9],
        note: "共用車道的左轉車停下等空檔時會擋住同車道直行車。許可式左轉的空檔門檻用 [2]（主道左轉 4.1 s）。偏心式的看漏機率 0.35 與臨界空檔少 0.3 s 沒有出處；[9] 的待轉區等設施本模型沒實作。",
    },
    Cite {
        key: "p:control",
        title: "管制方式",
        refs: &[2],
        note: "臨界空檔：次道左轉 7.1、直行 6.5、右轉 6.2 s（[2]，二手）；讓路標誌臨界空檔再減 1.0 s（模型假設）。無管制：沒有停止線與標誌，先到先走，車輛不互相閃避，所以衝突只是暴露量。",
    },
    Cite {
        key: "p:timing",
        title: "配時方式",
        refs: &[5],
        note: "固定配時：Webster 週期 C=(1.5L+5)/(1−Y)，夾在 40–120 s（夾限是模型假設）。感應式（智慧配時）：最短綠、最長綠、斷流空檔、偵測區 35 m、呼叫區 150 m 都是模型假設，沒查證。",
    },
    Cite {
        key: "p:phasing",
        title: "左轉相位",
        refs: &[2],
        note: "許可式：與對向直行同時綠燈，自己找空檔；保護式：左轉專用時相；保護＋許可：兩者都有。相位排序與長度是本模型的設計，保護＋許可沒有顯示出文獻說的效率優勢，可能與這個設計有關。",
    },
    Cite {
        key: "p:cycle",
        title: "週期",
        refs: &[5],
        note: "空白＝用 Webster 公式。Webster 1958 原文沒取得，公式出自二手來源。",
    },
    Cite {
        key: "p:yellow",
        title: "黃燈與全紅",
        refs: &[6, 7, 8],
        note: "黃燈 Y = t + v/(2a)，t≈1 s、a=10 ft/s²（3.05 m/s²），省略坡度項；全紅 (W+L)/V，L=6.1 m，W 取 6 m（模型假設），夾在 1–4 s。空白＝自動計算。MUTCD 只有 [8] 的二手描述。",
    },
    Cite {
        key: "p:ped",
        title: "行人專用時相",
        refs: &[],
        note: "預設 20 s 是模型假設；只算時間成本，不模擬行人。",
    },
    Cite {
        key: "p:flow",
        title: "車流與轉向比例",
        refs: &[],
        note: "每個進口同一個流量（主要道路／次要道路各一個），轉向比例套到所有進口。流量掃描沒有做，比較頁只用每進口 500 或 250–300 veh/h 這幾組。",
    },
    Cite {
        key: "p:speed",
        title: "速限與進口長度",
        refs: &[],
        note: "路口內直行速度上限 50 km/h、左轉 6 m/s、右轉 5 m/s 是模型選擇與假設。進口長度只影響車輛從生成到停止線的距離。",
    },
    Cite {
        key: "p:drive_left",
        title: "靠左行駛",
        refs: &[],
        note: "靠左行駛只是把輸出左右鏡像，不影響任何數字。",
    },
];

pub fn cite(key: &str) -> Option<&'static Cite> {
    CITES.iter().find(|c| c.key == key)
}

/// 模板的出處 key。
pub fn tpl_key(id: &str) -> String {
    format!("tpl:{id}")
}

/// 底部「參數與出處」表：名稱、值、說明。節錄自 LAB-MODEL.md §4。
pub const PARAMS: &[(&str, &str, &str)] = &[
    (
        "跟車模型 IDM",
        "a=1.8 m/s²、T=1.1 s、s0=2 m、b=2 m/s²",
        "IDM 出自 [3]。a 與 T 是校正值：為了讓佇列第 5–12 台中位車間距約 2.0 s；[4] 範例為 a=0.73、T=1.5，與本值不同",
    ),
    (
        "起步反應",
        "第一台 1.0 s、後車 0.5 s",
        "模型假設，沒找到來源",
    ),
    (
        "黃燈煞得住門檻",
        "3.05 m/s²（10 ft/s²）",
        "[6][7] 的黃燈公式用此量級的減速度；FHWA 原書章節沒取得",
    ),
    (
        "飽和流量",
        "1800 veh/h/ln（車間距約 2 s）",
        "模型選擇；[1] 的 1,900 是另一個基準",
    ),
    ("臨界空檔（主道左轉）", "4.1 s", "[2]（二手，引 HCM）"),
    (
        "臨界空檔（次道左轉／直行／右轉）",
        "7.1／6.5／6.2 s",
        "[2]（少於 4 車道的值）",
    ),
    (
        "圓環進口臨界空檔",
        "4.9 s",
        "未查證；[10] 現場值 4.76 s 只作對照",
    ),
    (
        "擋視線看漏機率（非偏心式）",
        "0.35",
        "模型假設，未查證；偏心式的結果直接受它影響",
    ),
    ("偏心式臨界空檔減少", "0.3 s", "模型假設，未查證"),
    (
        "危險空檔門檻",
        "3.0 s",
        "模型假設；直接決定「危險空檔」次數",
    ),
    (
        "衝突重疊半徑",
        "3.25 m",
        "模型假設（約半個車寬加半個車長的量級），未查證",
    ),
    (
        "Webster 週期",
        "C=(1.5L+5)/(1−Y)，40–120 s",
        "[5]（二手）；夾限是模型假設",
    ),
    ("黃燈", "Y = t + v/(2×3.05)，t≈1 s", "[6][7][8]；省略坡度項"),
    (
        "全紅",
        "(L+6 m)/v，夾在 1–4 s",
        "[7]；W=6 m 與夾限是模型假設",
    ),
    (
        "感應式",
        "最短綠 8 s、最長綠 45 s、斷流 3 s",
        "模型假設，各值皆未查證",
    ),
    (
        "路口內速度",
        "直行上限 50 km/h、左轉 6 m/s、右轉 5 m/s、環道 7 m/s",
        "模型選擇與假設；[11] 的 20–25 mph 是單車道進口設計速度，不是環道速度",
    ),
    ("車長與車道寬", "4.5 m、3.5 m", "模型假設，未查證"),
];

/// 模型限制：照 LAB-MODEL.md §7、§8。
pub const LIMITS: &[&str] = &[
    "偏心式左轉的好處來自模型假設：被設定成「不會被對向左轉車擋視線」而且臨界空檔少 0.3 s，這兩個數字都沒有出處。所以衝突變少是「假設成立的話」，不是證明偏心式比較安全。",
    "無管制路口的「衝突」是暴露量，不是事故率。模型裡車輛不會互相閃避，衝突數只表示有幾次兩台車同時進到同一個交會點附近（3.25 m 內），數字大小不能當成事故預測。",
    "日本與台灣的同型路口數字完全一樣。日本靠左行駛在模型裡只是鏡像，參數沿用台灣同一套，所以比較表看不出「日本設計」或「台灣設計」本身的差異。",
    "模型只有小客車，一條車道一條線、沒有換道與超車。機車、自行車、行人、公車、大型車都不存在，所以機車二段式左轉待轉區、荷蘭保護型路口、日本原付二段右轉都沒做，也沒有數字。",
    "行人專用時相（スクランブル）只算車輛多等了多久；行人的好處模型量不到，不能因為車輛延滯增加就說它不好。",
    "圓環的「危險空檔」次數很高，主要是因為進口臨界空檔扣掉耐心後常低於 3 s 的門檻，反映的是門檻設定，不要拿來跟號誌路口的危險空檔比。",
    "渦輪式圓環是簡化版（依進口車道決定環道車道），沒有照 Fortuijn 的容量與安全數據校正。",
    "「模型假設」的參數沒有做敏感度分析；流量只有每進口 500 或 250–300 veh/h 這幾組，沒有掃描；每個情境只跑 5 個種子，衝突這種 0–3 次的小數字沒做顯著性檢定。",
    "智慧配時（感應式）只在這組對稱、中等流量下比較過，它的優勢要在不對稱需求才會出現，比較頁沒有跑不對稱流量。",
    "這一頁所有數字都是這個模型在瀏覽器裡跑出來的結果，不是實地量測。",
];

#[cfg(test)]
mod tests {
    use super::*;
    use signalforge_shared::lab::map::templates;

    #[test]
    fn 每個模板都有出處說明() {
        for t in templates() {
            assert!(cite(&tpl_key(t.id)).is_some(), "模板 {} 沒有出處", t.id);
        }
    }

    #[test]
    fn 出處引用的文獻編號都存在() {
        for c in CITES {
            for &n in c.refs {
                assert!(ref_by_n(n).is_some(), "{} 引用了不存在的 [{n}]", c.key);
            }
        }
        // 編號連續、不重複
        for (i, r) in REFS.iter().enumerate() {
            assert_eq!(usize::from(r.n), i + 1);
        }
    }

    #[test]
    fn 出處key不重複() {
        let mut keys: Vec<_> = CITES.iter().map(|c| c.key).collect();
        keys.sort_unstable();
        let n = keys.len();
        keys.dedup();
        assert_eq!(n, keys.len());
    }
}
