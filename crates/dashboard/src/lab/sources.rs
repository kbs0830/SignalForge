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
        note: "第 65、174-2、191 條條文已讀（§10）；第 170 條與《道路交通安全規則》第 99 條沒讀到原文，不引用",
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
        note: "公告；道路交通法原文未取得（只用於原付二段階右折的施行日期）",
    },
    Ref {
        n: 18,
        title: "設置規則條文（同 [9]）：第 65 條兩段左（右）轉、第 174-2 條機慢車停等區、第 191 條待轉區線",
        url: "https://law.moj.gov.tw/LawClass/LawAll.aspx?PCode=K0040014",
        note: "條文已讀：停等區縱深 2.5–6 m；待轉區劃在停止線前端，沒有給固定距離",
    },
    Ref {
        n: 19,
        title: "Twaddle & Grigoropoulos (2016) 自行車速度、加減速度模型，Transportation Research Record",
        url: "https://trid.trb.org/View/1392269",
        note: "間接來源（搜尋摘要）：文獻回顧的平均加速度 0.23–1.07 m/s²，原文未讀",
    },
    Ref {
        n: 20,
        title: "Parkin & Rotheram (2010) 自行車設計速度與加速度，Transport Policy 17(5)",
        url: "https://ideas.repec.org/a/eee/trapol/v17y2010i5p335-341.html",
        note: "間接來源（搜尋摘要）：平路 85 百分位速度 22 km/h，原文未讀",
    },
    Ref {
        n: 21,
        title: "Wikipedia：Protected intersection（保護型路口）",
        url: "https://en.wikipedia.org/wiki/Protected_intersection",
        note: "二級來源（搜尋摘要）：過街退縮建議約 5 m；CROW 原文未取得",
    },
    Ref {
        n: 22,
        title: "原付二段階右折解說（motor-fan.jp 等一般文章）",
        url: "https://motor-fan.jp/headline/1296390/",
        note: "二級來源：法定時速 30 km/h、多通行帯道路適用；道路交通法第 34 條原文未讀到",
    },
    Ref {
        n: 23,
        title: "內政部《市區道路及附屬工程設計規範》（車道寬）",
        url: "https://www.nlma.gov.tw/uploads/files/f12fc14604b223b3a54ee077adab5e97.pdf",
        note: "只讀到 13 頁修正頁摘錄：一般路段每車道標準 3.25 m、最小 2.80 m；全文未取得，適用範圍需對照全文",
    },
    Ref {
        n: 24,
        title: "交通部《道路交通標誌標線號誌設置規則》第 231 條（黃燈、全紅）",
        url: "https://laws.gov.taipei/Law/File/0000372609",
        note: "條文原文已讀：黃燈依速限（≤ 50 km/h 3 s、51–60 為 4 s、≥ 61 為 5 s），全紅 ≥ 1 s；PDF 沒寫版本日期",
    },
    Ref {
        n: 25,
        title: "交通部運輸研究所《2022 年臺灣公路容量手冊》第 2、13、14、15、18 章",
        url: "https://www.iot.gov.tw/",
        note: "運研所官網（網址是首頁，「臺灣公路容量分析專區」的確切網址沒有記錄）；原文已讀；沒有固定飽和流率與起動損失；章節與頁碼見 references-addendum §3",
    },
    Ref {
        n: 26,
        title: "全國法規資料庫：《道路交通安全規則》第 102 條第 1 項第 8 款（對向左右轉車進入同一車道，右轉車讓左轉車先行；進入二以上車道時右轉進外側、左轉進內側）",
        url: "https://law.moj.gov.tw/LawClass/LawSingle.aspx?pcode=K0040013&flno=102",
        note: "條文文字由專題組員提供，網址尚未在寫程式時實際開啟核對；只用在八車道題目的合流規則",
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
        refs: &[1, 5, 6, 7, 23, 24, 25],
        note: "固定配時：週期用 Webster 公式 [5]（二手來源），黃燈依設置規則第 231 條 [24]（速限 50 km/h 為 3 s），全紅依 [24][7]，飽和流量取 1800 veh/h/ln（模型選擇；容量手冊 [25] 不採固定飽和流率）。車道寬 3.25 m 取自設計規範 [23]；車長 4.5 m 與手冊 [25] 提到的小車車長（約 4.5 m）相符，但不是量測值。",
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
        refs: &[2, 25],
        note: "次要道路停車再開，找主要道路的空檔。次道左轉 4.7 s、直行 4.0 s、右轉 2.5 s 取自容量手冊表 14.5 [25]（臺灣小型車實測），「停」管制再乘 1.07／1.18／1.0；日本模板沿用同一組（沒有該國的值，標為假設）。改用臺灣值後兩向停車延滯從 67.5 降到 42.6 s，所以這個路口的絕對數字對臨界空檔很敏感。",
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
    // ---- 機車、自行車與設施 ----
    Cite {
        key: "tpl:tw_moto_none",
        title: "台灣：機車（無待轉區、無停等區，對照）",
        refs: &[2, 5],
        note: "機車占 40%，在汽車車道旁的次車道並行，不被汽車擋住（模型簡化，沒有鑽車縫）。左轉機車直接左轉。機車車長 2 m、加速度 3 m/s² 都是模型假設，沒找到可引用的台灣量測值。這一組是下面兩個設施的對照。",
    },
    Cite {
        key: "tpl:tw_moto_box",
        title: "台灣：機車停等區",
        refs: &[18],
        note: "設置規則第 174-2 條：機慢車停等區縱深 2.5–6 m，設在停止線後方 [18]；這裡取 3 m（範圍內的選擇）。模型是機車停在原停止線、汽車停止線後退 3 m。因為模型裡機車本來就不被汽車擋住，停等區看不出效益；真實的機車鑽車縫與停等區的互動，模型沒有。",
    },
    Cite {
        key: "tpl:tw_moto_two_stage",
        title: "台灣：機車兩段式左轉待轉區",
        refs: &[18],
        note: "第 65 條與第 191 條 [18]：機車先駛到前方路口的待轉區等待，等該方向號誌允許直行再續駛；條文沒給待轉區距停止線的固定距離，模型取 2 m（假設）。待轉區旁的橫向來向不算衝突。「危險空檔」下降是機制的必然結果（左轉機車不再參與找空檔），不是安全證據。",
    },
    Cite {
        key: "tpl:nl_conventional",
        title: "荷蘭：一般路口（對照）",
        refs: &[21, 19, 20],
        note: "單車道加左轉專用道，自行車占 30%、有自行車專用道，沒有護島與退縮。右轉車有 20%（P_BIKE_BLIND，模型假設，未查證）的機率沒看到直行自行車。自行車加速度 1.0 m/s² 取文獻回顧區間 [19][20] 的上緣；速度上限 18 km/h 是假設。",
    },
    Cite {
        key: "tpl:nl_protected_intersection",
        title: "荷蘭：保護型路口",
        refs: &[21],
        note: "自行車專用道＋轉角護島＋汽車停止線後退 5 m。5 m 取自 [21]（二級來源）的過街退縮建議，這裡轉成「汽車停止線後退」是詮釋，不是原文做法。護島路口的自行車衝突為 0，完全來自「有護島就看得到自行車（右轉死角機率 0）」這個假設，不是模型證明了護島的效果。模型沒有退縮空間讓右轉車先轉彎再等候，所以延滯可能被高估。",
    },
    Cite {
        key: "tpl:jp_genpatsu_none",
        title: "日本：原付（無二段階右折，對照）",
        refs: &[22],
        note: "靠左行駛，原付占 30%、時速上限 30 km/h（[22]，二級來源）；直接右轉。原付的其他參數沿用機車的模型假設。",
    },
    Cite {
        key: "tpl:jp_genpatsu_two_stage",
        title: "日本：原付二段階右折",
        refs: &[17, 22],
        note: "原付二段階右折自 1986 年施行 [17]；法定 30 km/h 與適用路口 [22] 為二級來源，道路交通法原文未讀到，模型對所有號誌路口都套用。靠左行駛在模型內是左右鏡像的二段式左轉，與台灣的差別只剩原付 30 km/h 與比例 30%。",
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
        refs: &[23, 25],
        note: "車道寬 3.25 m：《市區道路及附屬工程設計規範》一般路段標準值 [23]（只讀到修正頁摘錄，適用範圍未對照全文）；容量手冊的適用範圍 2.8–3.4 m [25]。車輛固定車道、沒有換道。",
    },
    Cite {
        key: "p:left",
        title: "左轉處理",
        refs: &[2, 9],
        note: "共用車道的左轉車停下等空檔時會擋住同車道直行車。許可式左轉的空檔門檻用容量手冊 [25] 對號誌路口許可左轉的建議值 3.75 s（原本用 [2] 的 4.1 s，美國值）。偏心式的看漏機率 0.35 與臨界空檔少 0.3 s 沒有出處；[9] 的待轉區等設施本模型沒實作。",
    },
    Cite {
        key: "p:control",
        title: "管制方式",
        refs: &[2],
        note: "臨界空檔：次道左轉 4.7、直行 4.0、右轉 2.5 s（容量手冊表 14.5 [25]，臺灣小型車；停管制再乘 1.07／1.18）；讓路標誌臨界空檔再減 1.0 s（模型假設）。無管制：沒有停止線與標誌，先到先走，車輛不互相閃避，所以衝突只是暴露量。",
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
        refs: &[24, 7, 6, 8],
        note: "空白＝自動：黃燈依設置規則第 231 條 [24] 按速限查表（≤ 50 km/h 為 3 s，51–60 為 4 s，≥ 61 為 5 s）；全紅 (W+L)/V，L 取 6 m（[24] 允許），W 用最長動線長，夾在 1–4 s。填了數字就照填。「黃燈煞得住」的 3.05 m/s² 門檻來自 [6][7] 的 ITE 公式量級。",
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
        key: "p:moto_share",
        title: "機車比例",
        refs: &[25],
        note: "容量手冊 [25] 的機車當量：直行機車約 0.42 台小車（表 13.1），模型沒有當量，機車在次車道並行、不占汽車容量。把各進入點車流的一部分汽車換成機車，總流量與到達時間不變。模板用台灣 40%、日本 30%，是模板設定不是量測值。機車與汽車只在路口內的衝突點互動，進口段沒有鑽車縫與機車—汽車衝突。",
    },
    Cite {
        key: "p:bike_share",
        title: "自行車比例",
        refs: &[19, 20],
        note: "同機車比例：換掉一部分汽車。模板用荷蘭 30%（模板設定）。自行車車長 1.8 m 是假設；加速度 1.0 m/s² 取 [19][20] 回顧區間（0.23–1.07）的上緣；速度上限 5 m/s（18 km/h）是假設，[20] 的 22 km/h 只作對照。自行車只直行。",
    },
    Cite {
        key: "p:moto_vmax",
        title: "機車速度上限",
        refs: &[22],
        note: "空白＝不限（跟汽車一樣）。日本原付法定 30 km/h 見 [22]（二級來源）。",
    },
    Cite {
        key: "p:two_stage",
        title: "機車兩段式左轉待轉區",
        refs: &[18],
        note: "第 65、191 條 [18]：機車先直行到橫向來向的待轉區停等，橫向直行綠燈才續駛。待轉區距停止線 2 m 是假設（條文沒給固定距離）；待轉區沒有容量上限，位置是一個點。只對號誌路口有效。",
    },
    Cite {
        key: "p:advance_stop",
        title: "停等區縱深（汽車停止線後退）",
        refs: &[18, 21],
        note: "台灣設置規則第 174-2 條停等區縱深 2.5–6 m [18]；荷蘭的退縮約 5 m 出自 [21]（二級來源，是「過街點退縮」，這裡轉成汽車停止線後退是詮釋）。模型只允許 0–6 m。機車、自行車停在原停止線，汽車停在其後。0＝沒有。",
    },
    Cite {
        key: "p:bike_lane",
        title: "自行車專用道",
        refs: &[19, 20],
        note: "每個來向多一條自行車直行動線（最外側車道外再 1 m，假設）；同來向右轉汽車與對向左轉汽車要讓直行自行車，臨界空檔 3.0 s（假設，未查證）。",
    },
    Cite {
        key: "p:protected_corner",
        title: "轉角護島",
        refs: &[21],
        note: "有護島時右轉車看得到直行自行車，沒有護島時有 20% 的機率「沒看到」（P_BIKE_BLIND，模型假設，未查證）。這是自行車衝突差距的唯一來源；護島的幾何（轉彎半徑、島上候駛區）沒有模擬。需要先勾選自行車專用道。",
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
        "模型選擇；[1] 的 1,900 是另一個基準；容量手冊 [25] 不採固定飽和流率，邊際疏解約 1.7–1.9 s／輛，略快於模型",
    ),
    (
        "臨界空檔（主道左轉）",
        "3.4 s（非號誌）／3.75 s（號誌許可左轉）",
        "容量手冊 [25]：非號誌表 14.5（臺灣小型車 3.4 s）、號誌許可左轉 §13.5.7 建議 3.75 s；原本用 [2] 的 4.1 s",
    ),
    (
        "臨界空檔（次道左轉／直行／右轉）",
        "4.7／4.0／2.5 s",
        "容量手冊表 14.5 [25] 的臺灣小型車值（停管制再乘 1.07／1.18）；原本用 [2] 的美國值 7.1／6.5／6.2 s，改用後兩向停車的延滯大幅下降",
    ),
    (
        "圓環進口臨界空檔",
        "4.9 s",
        "未查證；[10] 現場值 4.76 s 只作對照；容量手冊第 15 章 [25] 是交織段法，沒有臨界空檔",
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
    (
        "黃燈",
        "依速限：≤ 50 km/h 3 s、51–60 4 s、≥ 61 5 s",
        "[24] 設置規則第 231 條；改前是 ITE 公式 3.5 s",
    ),
    (
        "全紅",
        "(L+6 m)/v，夾在 1–4 s",
        "[24] 第 231 條（≥ 1 s，L 得採 6 m）、[7]；上限 4 s 是模型假設",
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
    (
        "車長與車道寬",
        "4.5 m、3.25 m",
        "車道寬 [23] 設計規範標準值（摘錄頁）；車長與 [25] 的「小車車長約 4.5 m」相符，不是量測值",
    ),
    (
        "機車",
        "車長 2 m、加速度 3 m/s²、靜止間距 1 m",
        "模型假設；容量手冊 [25] 只說機車長度「不到 2 m」，沒有加速度。手冊的機車當量 0.42（表 13.1）模型沒有：機車不占汽車容量",
    ),
    (
        "自行車",
        "車長 1.8 m、加速度 1.0 m/s²、速度上限 5 m/s、靜止間距 1 m",
        "加速度取 [19][20] 回顧區間 0.23–1.07 的上緣；其餘模型假設",
    ),
    (
        "自行車右轉死角機率（無護島）",
        "0.2",
        "模型假設，未查證；護島路口設為 0。決定一般路口與護島路口自行車衝突的差距",
    ),
    ("汽車讓直行自行車的臨界空檔", "3.0 s", "模型假設，未查證"),
    (
        "待轉區位置",
        "橫向來向停止線前 2 m",
        "[18] 條文只說劃在停止線前端，沒給固定距離；2 m 是假設",
    ),
    (
        "停等區縱深",
        "台灣 3 m、荷蘭汽車停止線後退 5 m",
        "台灣在 [18] 的 2.5–6 m 範圍內；荷蘭 5 m 取自 [21]（二級來源），轉成汽車停止線後退是詮釋",
    ),
    ("自行車道位置", "最外側車道外 1 m", "模型假設"),
];

/// 模型限制：照 LAB-MODEL.md §7、§8。
pub const LIMITS: &[&str] = &[
    "偏心式左轉的好處來自模型假設：被設定成「不會被對向左轉車擋視線」而且臨界空檔少 0.3 s，這兩個數字都沒有出處。所以衝突變少是「假設成立的話」，不是證明偏心式比較安全。",
    "無管制路口的「衝突」是暴露量，不是事故率。模型裡車輛不會互相閃避，衝突數只表示有幾次兩台車同時進到同一個交會點附近（3.25 m 內），數字大小不能當成事故預測。",
    "日本與台灣的同型路口數字完全一樣。日本靠左行駛在模型裡只是鏡像，參數沿用台灣同一套，所以比較表看不出「日本設計」或「台灣設計」本身的差異。",
    "機車與自行車在所屬車道旁的次車道並行：只跟同類的前車，不被汽車擋住，與汽車只在路口內的衝突點互動。沒有鑽車縫、換道、並排、進口段的機車—汽車衝突，也沒有自行車左轉與行人；所以「機車不被汽車擋住」的好處是模型直接給的。公車、大型車也不存在。",
    "機車兩段式左轉：「危險空檔」下降是機制的必然結果（左轉機車不再參與許可式左轉的空檔接受），不是安全證據；總衝突次數很小、沒做檢定，代價是左轉機車要繞到待轉區等橫向綠燈、延滯變長。",
    "機車停等區在本模型看不出效益，而且這個結果依賴「機車不被汽車擋住」的假設（停等區只是把機車停止線前移、汽車停止線後退）；真實的機車鑽車縫與停等區的互動，模型沒有。",
    "荷蘭保護型路口：自行車衝突的差距（護島 0 對一般路口約 1）完全來自 P_BIKE_BLIND（0.2，模型假設、未查證）：護島路口被設成沒有右轉死角。這不是模型證明了護島的效果。模型沒有退縮空間與島上候駛區，所以保護型路口的延滯可能被高估。",
    "各國並列（C 組 light_vehicle）四列的流量、車道與車種組成都不同（台灣每進口 500 veh/h 機車 40%、日本原付 30%、荷蘭每進口 400 veh/h 自行車 30%），只是並列，不是設計優劣的排名。日本原付二段階右折與台灣兩段式左轉的差別只剩 30 km/h 與比例。",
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
