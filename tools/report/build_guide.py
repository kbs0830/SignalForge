"""產生「使用說明」：python3 build_guide.py [--no-pdf] [--public] [--html]
  （無旗標）  內部版 docx＋pdf（含「後台」「錄影」章節，給組員）。內容是 docs/USER-GUIDE.md 的精簡版（Word 3 到 5 頁）。
  --public    公開版 docx＋pdf，輸出到 private/public/：不含「後台」「錄影」章節，章節重新編號，內文指到它們的句子改寫。
  --html      產 crates/dashboard/guide.html（內容同公開版，來源是 docs/USER-GUIDE.md，版型沿用 docs.html）。
截圖用 figures/ 裡的 shot_*.png。PDF 用真的 Word 匯出（word_export.ps1）；Word 正在執行就只產 docx，不碰它。

公開版的排除規則（兩邊共用）：
  1. 章節標題符合 EXCLUDE_TITLE（後台、錄影）的整節拿掉，後面的章節編號接續。
  2. REWRITES 逐句改寫保留章節裡提到後台的句子；表格裡第一欄以「後台」開頭的列整列拿掉。
  3. 產出後用 FORBID 掃一遍文字，還有殘留就中止，不會默默輸出。"""
import html as _html
import json
import re
import subprocess
import sys

from docx import Document
from docx.enum.table import WD_TABLE_ALIGNMENT
from docx.enum.text import WD_ALIGN_PARAGRAPH
from docx.shared import Cm, Pt

import docx_lib as L
from common import FIG, HERE, PRIV, PUBLIC, ROOT

EXCLUDE_TITLE = re.compile(r"後台|錄影|錄 ?\d+ ?分鐘")
FORBID = re.compile(r"後台|錄影|示範影片|錄 ?\d+ ?分鐘|第 ?\d+ ?節|@nkust|/admin")

# (舊句, 新句)：docx 與 USER-GUIDE.md 的用字略有不同，兩種都列；沒出現的略過
REWRITES = [
    ("給兩種人看：錄 1 分鐘示範影片的組員，和報告當天上台操作網站的組員。只需要會開瀏覽器；要操作首頁的按鈕，需要用高科大的 Google 帳號登入。", "給想操作這個網站的人看。只需要會開瀏覽器；要操作首頁的按鈕，需要用高科大的 Google 帳號登入。"),
    ("給錄 1 分鐘示範影片的組員，和報告當天上台操作網站的組員。只需要會開瀏覽器；要操作首頁的按鈕，需要用高科大的 Google 帳號登入。", "給想操作這個網站的人。只需要會開瀏覽器；要操作首頁的按鈕，需要用高科大的 Google 帳號登入。"),
    ("登入後控制區上方顯示「已登入（操作員）」與「你的操作會記錄帳號與時間」；多出「後台」（開管理頁）和「登出」兩顆按鈕。", "登入後控制區上方顯示「已登入」與「你的操作會記錄帳號與時間」；多出「登出」按鈕。"),
    ("每一次操作都會記錄帳號與時間，後台的操作紀錄看得到；公開頁面", "每一次操作都會記錄帳號與時間；公開頁面"),
    ("- 登入後多出「後台」和「登出」兩顆按鈕：「後台」開管理頁（見第 4 節），「登出」結束登入。", "- 登入後多出「登出」按鈕，按了結束登入。"),
    ("每一次操作都會記錄帳號與時間，後台的操作紀錄裡看得到；公開頁面不會顯示任何人的帳號。", "每一次操作都會記錄帳號與時間；公開頁面不會顯示任何人的帳號。"),
    ("用高科大的 Google 帳號（@nkust.edu.tw 網域）登入", "用高科大的 Google 帳號登入"),
    ("要等管理人員解鎖（見第 4 節）", "要等管理人員解鎖"),
    ("登入後控制區上方顯示「已登入（操作員）」，並寫著「你的操作會記錄帳號與時間」；站長登入則顯示站長身分。", "登入後控制區上方顯示「已登入」，並寫著「你的操作會記錄帳號與時間」。"),
    ("給兩種人看：錄 1 分鐘示範影片的組員，和報告當天上台操作網站的組員。只需要會開瀏覽器。", "給想操作這個網站的人看。只需要會開瀏覽器。"),
    ("給錄 1 分鐘示範影片的組員，和報告當天上台操作網站的組員。只需要會開瀏覽器。", "給想操作這個網站的人。只需要會開瀏覽器。"),
    ("頁首有四個連結：「即時路況」（首頁）、「路口實驗室」、「技術文件」、「簡報」。後兩個會另開新分頁。",
     "頁首有五個連結：「即時路況」（首頁）、「路口實驗室」、「技術文件」、「使用說明」、「簡報」。後三個會另開新分頁。"),
    ("頁首四個連結：「即時路況」（首頁）、「路口實驗室」、「技術文件」、「簡報」。後兩個另開新分頁。",
     "頁首五個連結：「即時路況」（首頁）、「路口實驗室」、「技術文件」、「使用說明」、「簡報」。後三個另開新分頁。"),
    ("路名牌和四個連結", "路名牌和五個連結"),
    ("要請有後台權限的人解鎖（見第 4 節）", "要等管理人員解鎖"),
    ("要請有後台權限的人解鎖", "要等管理人員解鎖"),
    ("後台把前台控制鎖住時", "管理人員把控制鎖住時"),
    ("後台鎖住時，", "管理人員鎖住控制時，"),
    ("後台鎖定了前台控制", "管理人員鎖定了控制"),
    ("後台鎖住了前台控制。請有後台權限的人解鎖", "管理人員鎖住了控制。等管理人員解鎖"),
    ("請有後台權限的人解鎖", "等管理人員解鎖"),
    ("如果有剩餘秒數，是後台按了「模擬感知層斷線」", "如果有剩餘秒數，是在做斷線測試"),
    ("有秒數就等它結束；沒有就檢查樹莓派（見後台的「Raspberry Pi」區塊）", "有秒數就等它結束；沒有就稍等，或通知管理人員"),
    ("帶「模擬斷線剩 N 秒」是後台按了模擬，等它結束；沒有秒數就檢查後台的「Raspberry Pi」區塊", "帶「模擬斷線剩 N 秒」是在做斷線測試，等它結束；沒有秒數就稍等，或通知管理人員"),
]


def rewrite_public(t):
    for a, b in REWRITES:
        t = t.replace(a, b)
    return t


def check_public(text, what):
    m = FORBID.search(text)
    if m:
        raise RuntimeError(f"{what}：公開版還有殘留「{m.group(0)}」，請補 REWRITES 或排除規則")


OUT_DOCX = PRIV / "SignalForge_使用說明.docx"
OUT_PDF = PRIV / "SignalForge_使用說明.pdf"
PUB_DOCX = PUBLIC / "SignalForge_使用說明_公開版.docx"
PUB_PDF = PUBLIC / "SignalForge_使用說明_公開版.pdf"
GUIDE_MD = ROOT / "docs" / "USER-GUIDE.md"
GUIDE_HTML = ROOT / "crates" / "dashboard" / "guide.html"
DOCS_HTML = ROOT / "crates" / "dashboard" / "docs.html"


def build(out, public=False):
    """public=True：不含「後台」「錄影」章節，章節重新編號，內文裡指到它們的句子改寫。"""
    sec = [0]

    def H(title):
        sec[0] += 1
        L.heading(doc, f"{sec[0]}. {title}", 2)

    pub = rewrite_public if public else (lambda t: t)
    doc = Document()
    L.setup(doc)
    doc.styles["Normal"].font.size = Pt(10.5)  # 3 到 5 頁：比報告的 11 pt 小一點
    n = {"fig": 0, "tab": 0}

    def P(t, **k):
        k.setdefault("indent", False)
        return L.para(doc, pub(t), **k)

    def ITEMS(items, numbered=False):
        for i, t in enumerate(items, 1):
            t = pub(t)
            p = L.para(doc, f"{i}. {t}" if numbered else f"・{t}", indent=False, space_after=2)
            p.paragraph_format.left_indent = Cm(0.8)
            p.paragraph_format.first_line_indent = Cm(-0.5)

    def PICS(pairs, caption_text):
        """一列並排的圖：pairs = [(檔名, 寬 cm)]，共用一行圖說。"""
        t = doc.add_table(rows=1, cols=len(pairs))
        t.alignment = WD_TABLE_ALIGNMENT.CENTER
        t.autofit = False
        for c, (name, w) in zip(t.rows[0].cells, pairs):
            c.width = Cm(w + 0.4)
            p = c.paragraphs[0]
            p.alignment = WD_ALIGN_PARAGRAPH.CENTER
            p.paragraph_format.keep_with_next = True
            p.add_run().add_picture(str(FIG / name), width=Cm(w))
        for col, (name, w) in zip(t.columns, pairs):
            col.width = Cm(w + 0.4)
        n["fig"] += 1
        L.caption(doc, "圖", n["fig"], caption_text)

    def TABLE(header, rows, widths, caption_text):
        rows = [[pub(c) for c in r] for r in rows if not (public and r[0].startswith("後台"))]
        n["tab"] += 1
        L.table_caption(doc, n["tab"], caption_text)
        L.table(doc, header, rows, widths, size=9.5)
        doc.add_paragraph().paragraph_format.space_after = Pt(2)

    # ---- 標題與第 1 節
    L.heading(doc, "SignalForge 使用說明", 1)
    P("給錄 1 分鐘示範影片的組員，和報告當天上台操作網站的組員。只需要會開瀏覽器；要操作首頁的按鈕，需要用高科大的 Google 帳號登入。按鈕名稱用「」框起來，和畫面上的字一樣。")
    H("這是什麼")
    ITEMS(["中正交流道（兩個相鄰路口）的智慧紅綠燈展示網站：即時路口動畫、排隊數字和控制按鈕。",
           "網址 https://traffic.kbs0830.com ，手機、平板、電腦都能開，不用安裝。不登入只能看，要按首頁的控制按鈕得先登入（見下一節）。",
           "頁首五個連結：「即時路況」（首頁）、「路口實驗室」、「技術文件」、「使用說明」、「簡報」。後三個另開新分頁。",
           "所有人看到的是同一個路口。你按了按鈕，別人的畫面也會跟著變。"])

    # ---- 登入
    H("登入才能操作")
    ITEMS(["沒登入的訪客只能看畫面：控制區所有按鈕是灰的，最上面顯示「登入」。路口實驗室不用登入。",
           "按「登入」，用高科大的 Google 帳號登入。登入後控制區上方顯示「已登入（操作員）」與「你的操作會記錄帳號與時間」；多出「後台」（開管理頁）和「登出」兩顆按鈕。",
           "每一次操作都會記錄帳號與時間，後台的操作紀錄看得到；公開頁面不會顯示任何人的帳號。帳號可以被站長停用，被停用的帳號按按鈕會被擋下。"])

    # ---- 第 2 節
    H("首頁（即時路況）")
    PICS([("shot_dash_desktop.png", 9.6), ("shot_dash_mobile.png", 3.0)],
         "首頁。左：電腦版，地圖在左、控制與最近事件在右，下方是即時數據；右：手機版，控制區排在地圖下面")
    P("畫面由上到下：頁首（右上角「已連線」）；地圖（左上角標籤是「改善前」或「改善後」，右上角是「匝道回堵 N 秒」；上方「全景」「西側路口」「東側路口」切換鏡頭，電腦版另有「＋」「－」「重設」，手機用手指拖曳與雙指縮放）；「控制」；「最近事件」（按「全部事件」展開）；"
      "即時數據；「資料怎麼來的」；摺疊的「系統細節」；「實驗結果」（事先跑好的固定配時對智慧配時比較，只能看）。")
    P("地圖上的車照停止線走：紅燈不越線，黃燈結束後來不及進方框的車停在線前等下一輪綠燈（畫面通過的車數因此比沒有停止線少約 5%）。救護車來時，同車道的車往路邊讓，救護車通過前不起步；行人走完整條斑馬線。")
    P("即時數據的意思：「西側排隊」「東側排隊」是兩個路口排隊的車輛數；「平均等待」是通過車輛的累計平均等待秒數（模擬秒，切換「車流」後重新累計，短時間內變動不大）；「連接段」是兩路口之間路段的占用／容量；"
      "「匝道回堵」是下匝道排隊超過停等區的累計秒數（現況每車道停等區 9 輛、改善後 18 輛，是專題的假設值）；數據帶另外列出西側與東側的平均等待；「排隊走勢，模擬近 3 分鐘」是西、東兩條折線。")
    TABLE(["列", "按鈕", "按了會怎樣", "再按的間隔"], [
        ["號誌", "「智慧配時」", "依排隊調整綠燈，並讓救護車優先", "無"],
        ["號誌", "「固定配時」", "每個時相固定秒數，不讓路給救護車", "無"],
        ["速度", "「1×」「2×」「4×」「8×」「16×」「32×」", "整個模擬加速，燈號、排隊、等待仍是模擬秒；16×、32× 要樹莓派感知層是新版才能用", "無"],
        ["車流", "「尖峰」「離峰」「突發壅塞」", "換車流量；突發壅塞是下匝道暫時暴增，之後自動回尖峰", "20 秒"],
        ["道路", "「改善前」「改善後」", "切換現況（四個時相分開放行）與改善後（右轉專用道加右轉箭頭、加長停等區）；兩種配置週期都是 121 秒", "20 秒"],
        ["", "「救護車　下匝道」", "放救護車，從路線起點開進來，約 8 秒後到停止線，從下匝道直行，只過西側路口", "20 秒，路上有救護車時不能再放"],
        ["", "「救護車　中正一路」", "放救護車一路往東，過兩個路口", "同上"],
        ["", "「行人」", "改善前：西側路口全紅；改善後：只暫停右轉。按後顯示「行人已受理」", "無"],
        ["", "「重置車輛」", "清掉路上的車與累計數字，設定不變。要按兩次：第一次變「再按一次確認」，4 秒內再按才送出", "有冷卻（顯示「重置車輛冷卻 N 秒」）"],
        ["進階設定", "三條滑桿、「隨機行人」「隨機救護車」、「套用」「還原」", "改完不會生效，按「套用」才一起送出，「還原」放棄", "「套用」與「道路」共用 20 秒"],
    ], [1.5, 4.2, 7.0, 3.3], "首頁控制區（亮綠底的是目前選項）")
    P("按了沒反應的原因：", bold=True, keep=True, space_after=2)
    ITEMS(["冷卻中：按鈕下方出現「冷卻 N 秒」，倒數結束才能按。冷卻是現實秒，開 32× 不會變短。「車流」「道路」「救護車」三組各自計算。",
           "按太快：限流每個帳號各自計算，每分鐘最多 60 次、瞬間最多 10 次，超過會跳出「操作太頻繁，請稍後再試」。",
           "沒登入或被停用：按鈕是灰的，最上面顯示「登入」；登入過期會提示「登入已過期，請重新登入」。",
           "控制已鎖定：後台鎖住時，控制區最上面出現提示「控制已鎖定：展示中，控制已鎖定」，所有控制按鈕變灰不能按，要請有後台權限的人解鎖。",
           "救護車按鈕灰色：下方寫「已有救護車事件進行中，結束後才能再叫。」或「救護車冷卻 N 秒」。"])

    # ---- 第 3 節
    H("路口實驗室")
    P("頁首點「路口實驗室」，或網址後面加 #/lab。這一頁在你自己的瀏覽器裡計算，不會動到首頁的路口，沒有冷卻，可以隨便按。")
    PICS([("shot_lab_overview.png", 7.0), ("shot_lab_compare.png", 7.0)],
         "路口實驗室。左：上半部是題目、控制列、A／B 並排的兩張圖與目前差距（此圖選的是「中正路交流道」，速度 16×）；右：往下捲是這一題的結論與摺疊區")
    ITEMS(["選題目：最上面一排按鈕，每顆是一組「A 對 B」，一進來預設第一個。順序：「智慧號誌：固定配時 對 智慧配時」、「路邊臨停」（直接停在車道上 對 停進避車灣）、「左轉車道」（直左共用 對 左轉專用道）、「圓環」（一般 對 渦輪式）、「左轉時相」（許可式 對 保護式）、「要不要號誌」（兩向停車 對 智慧號誌路口）、「機車左轉」（兩段式待轉 對 直接左轉）、「六岔路口」（圓環 對 智慧號誌）、「八車道幹道」（停車再開 對 智慧號誌）、「中正路交流道」（現況 對 分流時相）、「自己選」。",
           "號誌都是智慧（感應式）號誌：有車才放行、沒車的時相跳過；有左轉專用道的是保護式左轉（左轉專用號誌），左轉時相也感應。只有第一題的 A 邊是固定配時，當對照。六岔路口、八車道幹道、要不要號誌三題維持許可式左轉，因為每個進口只有一條左轉直行共用車道，保護式要輪流放行，量過沒有改善。",
           "「智慧號誌」這一題：幹道每進口 5 車道、支道每進口 3 車道（假設）；固定配時用 Webster 法，感應式每時相最大綠燈是當下流量 Webster 綠燈的 1.5 倍。模型結果（5 個種子各 600 秒平均）：流量 50%、100% 感應式平均等待較短（21.7 對 24.8 秒、29.7 對 32.0 秒），130%、200% 差距在標準差之內，打平（37.2 對 37.7 秒、59.3 對 60.1 秒）。",
           "自己選兩個：按「自己選」，A、B 各一個下拉選單。各模板車流不一定相同，不同時不能直接比。",
           "尖峰離峰：「車流」列的「離峰」「平常」「尖峰」，倍率 ×0.5、×1.0、×1.3，是假設值，預設「平常」；旁邊的「－」「＋」自己調車流量，30% 到 200%，每次 10%。",
           "倍速：「速度」列的「1×」「4×」「16×」「32×」。「暫停」（暫停後變「繼續」）、「重來」從頭開始。",
           "看數字：兩邊各有「已通過」「平均延滯」「目前排隊」「衝突」；圖下方的粗體字是目前差距，時間太短會寫「資料還不夠，再跑一會兒才有意義。」；兩邊已通過的車數差很多時會多一句提醒，要連通過輛數一起看。",
           "這一題的結論：選到「路邊臨停」「圓環」「六岔路口」「八車道幹道」時，頁面下方另外算這一題自己的結論（離峰、平常、尖峰各一組），不隨「車流」按鈕變；是 5 個固定種子各 600 秒的模型結果，不是實地量測；不穩定的組會直接寫「不下結論」。通用的「結論」區塊已經拿掉。",
           "已知限制：「中正路交流道」現況在 200% 嚴重壅塞，靠保險放行才不卡死（過飽和，不是畫面當掉）；「機車左轉」兩段式在 200% 時路口內有機車停很久，待轉區站滿溢出模型沒算；「要不要號誌」與「八車道幹道」200% 時支道的車過不去，頁面會寫白話提醒。所有數字是模型結果，不是實測。",
           "你在這一頁的操作（選題目、車流、速度、暫停、重來）會被記成「實驗室操作」，登入的人記帳號、沒登入的記「訪客」，只記動作；紀錄只有管理人員看得到。",
           "底下四個摺疊區：「全部比較（標誌標線、燈號控制、各國設計）」、「自己設計一個路口」（填完按「放到右邊比較」）、「模型說明與限制」、「參考資料出處」。"])

    if not public:  # 後台、錄影兩節只給組員，公開版不含
        # ---- 第 4 節
        H("後台")
        ITEMS(["網址 https://traffic.kbs0830.com/admin ，要直接輸入，首頁沒有連結。用高科大的 Google 帳號（@nkust.edu.tw 網域）或站長登入，其他帳號進不去（顯示找不到頁面）；首頁登入後的「後台」按鈕也會帶你過來。",
               "身分有兩種：站長是全部管理；操作員（高科大帳號）是唯讀，看得到站長區塊，但按鈕按了不會送出請求；首頁的控制按鈕則和站長一樣可用。頁首有「登出」。",
               "頁面最下方的「登入與操作紀錄」列出每一次登入與操作的帳號、時間與內容（含被拒絕的嘗試），登入的人都看得到。分五個分頁：「全部」「登入」「即時路況操作」「後台操作」「實驗室操作」（登入者記帳號、訪客記「訪客」；訪客紀錄另存、只留最近 2000 筆，訪客端點每個來源每分鐘 30 筆、瞬間 10 筆），每頁最新 50 筆、每 10 秒更新。站長可在「站長後台」停用或恢復某個帳號的操作（站長自己不能被停用）。",
               "頁面每 2 秒更新，可看「桌機主機」、「Raspberry Pi」（溫度、負載、Wi-Fi、雷達狀態、資料幾秒前）、「controller 與連線」（感知層在線、模式、配置、公開控制冷卻、限流被擋次數等）。"])
        PICS([("shot_admin.png", 10.0)], "後台（本機開啟，登入欄顯示「本機」）。右上角的大按鈕是前台鎖定開關，下方是「管理操作」")
        ITEMS(["頁首大按鈕：「前台控制開放中（點此鎖定）」按下去鎖住前台所有人的控制；「展示中：前台控制已鎖定（點此解鎖）」按下去恢復。",
               "以下管理操作只有站長按得動（操作員按了沒有作用）。後台操作不受 20 秒冷卻與鎖定影響，但同一種操作 2 秒內不能重複（會顯示「操作太快，請稍候一下再按」）。",
               "「套用配時」：先選三個下拉選單（固定配時綠燈、智慧配時最長綠燈、固定配時東側相位差），再按，從下一個時相生效；「帶入目前值」改回實際值。",
               "「模擬感知層斷線」：前台出現「感知層離線」橫幅，約 10 秒，之後 60 秒冷卻。",
               "「重置展示」要按兩下：第一次按變成「再按一次確認重置」，4 秒內再按才執行。重置後模擬從頭開始，模式、車流、道路、配時回預設（智慧配時、尖峰、改善後），速度回 1×。",
               "「執行實驗」：選情境、配置、秒數（60 到 3600）、種子後執行，跑完才回應。"])

        # ---- 第 5 節
        H("錄 1 分鐘示範影片")
        P("簡報「示範影片」那一頁訂的四步，照順序錄。模型改版（2026-12-17）之後，各步的秒數與數字沒有重新量過，這裡只寫操作順序和該看到的現象，實際長度以錄之前自己按一遍為準；車流每次不同，數字會有出入。", keep=True)
        P("錄影前：", bold=True, keep=True, space_after=2)
        ITEMS(["用電腦瀏覽器開首頁並先登入（沒登入按鈕是灰的）。視窗要夠寬才看得到地圖右邊的控制區；視窗不夠高時地圖下面那排即時數據會被切到，先確認要拍的東西都在畫面裡。",
               "請有權限的人開後台：確認「公開控制冷卻（救護車／情境）」是 0 ／ 0 秒、前台控制開放中，再按「重置展示」（兩下確認）。重置後是智慧配時、尖峰、改善後、1×。重置不會清掉前台已在跑的冷卻，車流也從零開始累積：等 1 分鐘左右、路口有車在排隊再開錄。也可以只按首頁的「重置車輛」清掉路上的車。",
               "首頁右上角是「已連線」，控制區顯示「已登入」，地圖上方沒有「感知層離線」的提示條，沒有「控制已鎖定」。錄影期間不要有別人同時操作。",
               "速度：想在短時間內看到「匝道回堵」變化可以開「4×」，其餘步驟用「1×」。冷卻是現實秒，開倍速不會變短。"], numbered=True)
        P("操作順序：", bold=True, keep=True, space_after=2)
        TABLE(["步驟", "操作", "畫面上該看到什麼"], [
            ["① 看即時路口與排隊", "停在「全景」不按按鈕；想特寫就按「西側路口」或「東側路口」，再按回「全景」",
             "車流與燈號；「西側排隊」「東側排隊」的輛數；「排隊走勢，模擬近 3 分鐘」兩條折線"],
            ["② 切換改善前、改善後，看匝道回堵", "按「改善前」；等「道路」列的「冷卻 N 秒」倒數完，按「改善後」",
             "地圖左上角標籤變「改善前」（現況是四個時相分開放行、停等區較短）。看右上角與數據帶的「匝道回堵」秒數；尖峰車流下現況可能累積，但不保證在錄影時間內出現。換成「改善後」後不再增加，數字不會自動歸零。20 秒冷卻不能跳過，剪輯時處理"],
            ["③ 切換智慧、固定配時", "按「固定配時」，停 15 秒左右，再按「智慧配時」。這一列沒有冷卻",
             "一分鐘內不一定看得出差別；「平均等待」是累計平均，幾乎不動。要講差多少，用頁面下方「實驗結果」的數字"],
            ["④ 放救護車，看優先通行", "先確認是「智慧配時」（固定配時不優先），按「救護車　中正一路」",
             "救護車從路線起點開進來，約 8 秒後到停止線（等待從到停止線起算）；地圖上方出現提示條「救護車通過中……號誌正在讓路」，地圖上有「救護車」標籤，路口資訊牌寫「救護車優先」。「救護車　下匝道」只經過西側路口，畫面比較短"],
        ], [3.6, 5.2, 7.2], "示範影片四步")
        P("錄完後請有權限的人在後台再「重置展示」一次，恢復預設。")

    # ---- 第 6 節
    H("常見狀況")
    TABLE(["看到的畫面", "意思與處理"], [
        ["彈出「冷卻中，請 N 秒後再試」或「操作太頻繁，請稍後再試」", "前者：冷卻全站共用，別人剛按過，等 N 秒；後者：你的網路出口 1 分鐘內按太多次，停幾秒再按"],
        ["控制區最上面出現「控制已鎖定」，按鈕變灰", "後台鎖住了前台控制。請有後台權限的人解鎖"],
        ["地圖上方出現「感知層離線：排隊數字是最後一筆，號誌退回固定秒數。」", "樹莓派這端沒有回報；帶「模擬斷線剩 N 秒」是後台按了模擬，等它結束；沒有秒數就檢查後台的「Raspberry Pi」區塊"],
        ["控制按鈕是灰的，最上面寫「登入」", "沒登入、登入過期，或帳號被站長停用。按「登入」用高科大 Google 帳號登入；被停用的找站長"],
        ["橫幅「即時連線中斷」，右上角「重連中」", "畫面停在最後一筆，不是現在的狀態。會自動重試，一直沒好就重新整理"],
        ["後台顯示找不到頁面或「登入已失效」", "沒登入，或帳號不是高科大帳號也不是站長；登入過期就重新整理"],
    ], [6.5, 9.5], "常見狀況")
    doc.save(out)



# ====================== 網頁版（guide.html）======================

def public_md_text():
    """讀 docs/USER-GUIDE.md，套用公開版規則，回傳 (標題, 前言段落 list, [(章節標題, 內容行 list)])。"""
    text = GUIDE_MD.read_text(encoding="utf-8").replace("\r\n", "\n")
    parts = re.split(r"^## ", text, flags=re.M)
    head, secs = parts[0], parts[1:]
    intro = [rewrite_public(x.strip()) for x in head.split("\n\n")[1:] if x.strip()]  # 第一段是 # 標題
    kept = []
    for sec in secs:
        title, _, body = sec.partition("\n")
        title = re.sub(r"^\d+\.\s*", "", title.strip())
        if EXCLUDE_TITLE.search(title):
            continue
        body = "\n".join(
            rewrite_public(ln) for ln in body.split("\n")
            if not (ln.startswith("|") and ln.split("|")[1].strip().startswith("後台"))
        )
        kept.append((rewrite_public(title), body.strip("\n").split("\n")))
    return intro, kept


def inline(t):
    t = _html.escape(t, quote=False)
    t = re.sub(r"(https?://[A-Za-z0-9._~:/?#@!$&'*+,;=%\-]+)", r'<a href="\1">\1</a>', t)
    t = re.sub(r"\*\*(.+?)\*\*", r"<strong>\1</strong>", t)
    t = re.sub(r"`([^`]+)`", r"<code>\1</code>", t)
    return t


def render_list(items, i, indent):
    tag = "ul" if items[i][1] == "-" else "ol"
    out = [f'<{tag} class="l">' if tag == "ol" else "<ul>"]
    while i < len(items) and items[i][0] == indent:
        out.append("<li>" + inline(items[i][2]))
        i += 1
        if i < len(items) and items[i][0] > indent:
            sub, i = render_list(items, i, items[i][0])
            out.append(sub)
        out.append("</li>")
    out.append(f"</{tag}>")
    return "".join(out), i


def render_table(rows):
    cells = [[c.strip() for c in r.strip().strip("|").split("|")] for r in rows]
    header, body = cells[0], cells[2:]  # cells[1] 是 |---|
    out = ['<div class="tw"><table><thead><tr>' + "".join(f"<th>{inline(h)}</th>" for h in header) + "</tr></thead><tbody>"]
    for r in body:
        out.append("<tr>" + "".join(f'<td data-label="{_html.escape(header[k] if k < len(header) else "")}">{inline(c)}</td>' for k, c in enumerate(r)) + "</tr>")
    out.append("</tbody></table></div>")
    return "".join(out)


def render_blocks(lines):
    out, i, n = [], 0, len(lines)
    item = re.compile(r"^(\s*)(-|\d+\.)\s+(.*)$")
    while i < n:
        ln = lines[i]
        if not ln.strip():
            i += 1
        elif ln.startswith("### "):
            out.append(f"<h3>{inline(ln[4:].strip())}</h3>")
            i += 1
        elif ln.startswith("|"):
            j = i
            while j < n and lines[j].startswith("|"):
                j += 1
            out.append(render_table(lines[i:j]))
            i = j
        elif item.match(ln):
            items = []
            while i < n and item.match(lines[i]):
                m = item.match(lines[i])
                items.append((len(m.group(1)), m.group(2) if m.group(2) == "-" else "1.", m.group(3)))
                i += 1
            html_, _ = render_list(items, 0, items[0][0])
            out.append(html_)
        else:
            j = i
            buf = []
            while j < n and lines[j].strip() and not lines[j].startswith(("|", "### ")) and not item.match(lines[j]):
                buf.append(lines[j].strip())
                j += 1
            out.append(f"<p>{inline(''.join(buf))}</p>")
            i = j
    return "\n".join(out)


GUIDE_CSS = """
/* 使用說明專用：清單與手機上的表格 */
ol.l{list-style:decimal}
li>ul,li>ol{margin:4px 0 6px}
.lead strong,p strong{color:var(--asphalt)}
@media (max-width:639px){
  .tw{overflow:visible;border-top:2px solid var(--asphalt);border-bottom:1px solid var(--kerb)}
  table{min-width:0;display:block}
  thead{display:none}
  tbody,tr,td{display:block}
  tr{padding:8px 0;border-bottom:1px solid var(--kerb)}
  tr:last-child{border-bottom:0}
  td{border:0;padding:3px 12px}
  td::before{content:attr(data-label);display:block;font-size:13px;font-weight:700;color:var(--asphalt2);line-height:1.4}
  td[data-label=""]::before{display:none}
}
"""


def build_html():
    intro, secs = public_md_text()
    docs = DOCS_HTML.read_text(encoding="utf-8")
    style = re.search(r"<style>\n(.*?)</style>", docs, re.S).group(1)
    marker = "/* ===== 亮點與技術選型"
    assert marker in style, "docs.html 的樣式區塊結構變了，找不到截斷標記"
    style = style.split(marker)[0]
    style = re.sub(r"/\* 下載區塊.*?(?=@media \(prefers-reduced-motion)", "", style, flags=re.S)
    icon = re.search(r'<link rel="icon" href="[^"]+" />', docs).group(0)
    toc = "\n".join(f'      <li><a href="#s{k}"><span class="n">{k:02d}</span>{inline(t)}</a></li>' for k, (t, _) in enumerate(secs, 1))
    body = []
    for k, (t, lines) in enumerate(secs, 1):
        body.append(f'<section id="s{k}">\n<h2><span class="num">{k:02d}</span>{inline(t)}</h2>\n{render_blocks(lines)}\n</section>')
    lead = "\n".join(f'  <p class="lead">{inline(x)}</p>' for x in intro)
    out = f'''<!DOCTYPE html>
<html lang="zh-Hant">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover" />
<meta name="color-scheme" content="light" />
<meta name="theme-color" content="#E9EBE8" />
<title>SignalForge 使用說明｜邊緣運算智慧號誌系統</title>
{icon}
<!-- 由 tools/report/build_guide.py --html 從 docs/USER-GUIDE.md 產生，請改來源再重產，不要直接改這個檔 -->
<style>
{style}{GUIDE_CSS}</style>
</head>
<body>
<header class="site">
  <a class="roadsign" href="/" aria-label="回即時路況"><span class="roadsign-in" style="display:block"><span class="rs-t" style="display:block">中正交流道 智慧號誌</span><span class="rs-e" style="display:block">SignalForge Zhongzheng Interchange</span></span></a>
  <nav aria-label="頁面">
    <a href="/">即時路況</a>
    <a href="/#/lab">路口實驗室</a>
    <a href="/docs.html">技術文件</a>
    <a href="/guide.html" aria-current="page">使用說明</a>
    <a href="/slides/">簡報</a>
  </nav>
</header>

<div class="layout">
<nav aria-label="目錄">
  <details class="toc" id="toc" open>
    <summary></summary>
    <ol>
{toc}
    </ol>
  </details>
</nav>

<main>
<header class="hero">
  <div class="eyebrow">使用說明</div>
  <h1>SignalForge 使用說明</h1>
{lead}
  <div class="badges">
    <a class="badge" href="/downloads/SignalForge-user-guide.pdf" download>下載 PDF 版</a>
  </div>
</header>

{chr(10).join(body)}

<footer>SignalForge 使用說明｜按鈕名稱以畫面上的字為準。 <a href="/">← 回即時路況</a></footer>
</main>
</div>

<script>
(function () {{
  var toc = document.getElementById('toc');
  if (window.innerWidth < 980) toc.removeAttribute('open');
  var links = Array.prototype.slice.call(document.querySelectorAll('.toc a'));
  links.forEach(function (a) {{
    a.addEventListener('click', function () {{
      if (window.innerWidth < 980) toc.removeAttribute('open');
    }});
  }});
  if (!('IntersectionObserver' in window)) return;
  var map = {{}};
  links.forEach(function (a) {{ map[a.getAttribute('href').slice(1)] = a; }});
  var io = new IntersectionObserver(function (es) {{
    es.forEach(function (e) {{
      if (e.isIntersecting) {{
        links.forEach(function (l) {{ l.classList.remove('on'); }});
        var a = map[e.target.id]; if (a) a.classList.add('on');
      }}
    }});
  }}, {{ rootMargin: '-10% 0px -80% 0px' }});
  Object.keys(map).forEach(function (id) {{ var s = document.getElementById(id); if (s) io.observe(s); }});
}})();
</script>
</body>
</html>
'''
    text = re.sub(r"<[^>]+>", " ", re.sub(r"<style>.*?</style>|<script>.*?</script>|<!--.*?-->", "", out, flags=re.S))
    check_public(text, "guide.html")
    GUIDE_HTML.write_text(out, encoding="utf-8", newline="\n")
    print("html", GUIDE_HTML.relative_to(ROOT), f"{len(secs)} 節", [t for t, _ in secs])


# ====================== 入口 ======================

def docx_text(path):
    d = Document(str(path))
    parts = [p.text for p in d.paragraphs]
    for t in d.tables:
        for r in t.rows:
            parts += [c.text for c in r.cells]
    return "\n".join(parts)


def export_pdf(docx, pdf, js):
    r = subprocess.run(["pwsh", "-NoProfile", "-File", str(HERE / "word_export.ps1"), str(docx), str(pdf), str(js)],
                       capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=600)
    if r.returncode == 3:
        print("Word 正在執行，沒有產 PDF（不碰使用者的 Word）")
    elif r.returncode != 0:
        raise RuntimeError(r.stdout + r.stderr)
    else:
        print(r.stdout.strip())


def main(argv=None):
    argv = sys.argv[1:] if argv is None else argv
    if "--html" in argv:
        build_html()
        return
    public = "--public" in argv
    out_docx, out_pdf = (PUB_DOCX, PUB_PDF) if public else (OUT_DOCX, OUT_PDF)
    out_docx.parent.mkdir(parents=True, exist_ok=True)
    build(str(out_docx), public=public)
    if public:
        check_public(docx_text(out_docx), "公開版 docx")
    print("docx", out_docx.name)
    if "--no-pdf" in argv:
        return
    export_pdf(out_docx, out_pdf, out_docx.parent / "guide_pages.json")


if __name__ == "__main__":
    main()
