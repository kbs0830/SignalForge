"""需要補的畫面截圖。docx、pptx 與 figures-todo.md 都從這裡讀。
截好後存成 docs/presentation/private/figures/shot_<鍵>.png，重跑 build_all.py 會自動換掉版位。"""
# 每項：(名稱, 網址或來源, 視角, 圖說, 用在, 取得方式)。能自動截的用 capture_shots.js，其餘人工。
SHOTS = {
    "dash_desktop": ("儀表板總覽（桌機）", "https://traffic.kbs0830.com 首頁", "桌機 1440x900，從頁首路名牌到路口地圖與數字帶，一屏", "圖 儀表板總覽（桌機）", "報告 3.1 節、簡報第 10 頁", "自動：capture_shots.js"),
    "dash_mobile": ("儀表板（手機尺寸）", "https://traffic.kbs0830.com 首頁", "375x812 手機尺寸，頁面頂端到路口地圖", "圖 儀表板（手機尺寸）", "報告 3.1 節、簡報第 10 頁", "自動：capture_shots.js"),
    "map_west_left": ("改善後左轉時相（箭頭燈亮）的西側路口特寫", "https://traffic.kbs0830.com 首頁，點「西側路口」", "改善後、西側路口信號為「左轉專用＋右轉箭頭」綠燈，路口特寫，資訊牌時相列看得到", "圖 改善後左轉時相：西側路口的箭頭燈亮", "報告 5.1 節", "自動：capture_shots.js（等 /api/state 進入該時相）"),
    "map_west_through": ("直行時相的西側路口特寫", "https://traffic.kbs0830.com 首頁，點「西側路口」", "改善後、西側路口信號為「中正一路直行」綠燈，路口特寫", "圖 直行時相：西側路口", "報告 5.1 節", "自動：capture_shots.js"),
    "dash_before_after": ("改善前與改善後並排", "https://traffic.kbs0830.com，切換配置按鈕", "同一時刻、同一視角，改善前（現況）與改善後（分隔島加分流時相）各一張並排，標出交織處", "圖 改善前與改善後的路口畫面", "報告 6.2 節（可選）", "人工：要在測試環境切換配置（正式站不可送 POST）"),
    "dash_exp": ("對照實驗區塊", "https://traffic.kbs0830.com，往下捲到對照實驗", "由數據產生的結論句加對照長條圖，桌機一屏", "圖 儀表板的對照實驗區塊", "報告 6.7 節（可選）", "自動：capture_shots.js"),
    "dash_perf": ("效能數字區", "https://traffic.kbs0830.com，效能卡片", "推播延遲、幀率、運算耗時三格同時入鏡（新畫面要重量）", "圖 儀表板顯示的實測效能", "簡報第 10 頁（可選）", "自動：capture_shots.js"),
    "devtools_h3": ("瀏覽器開發者工具顯示 h3", "https://traffic.kbs0830.com，F12 的 Network 分頁", "Protocol 欄顯示 h3，同時看得到 /api/stream 的 EventStream 項目", "圖 開發者工具顯示的協定是 h3", "報告 4.3 節（可選）", "人工：F12 的 Network 分頁"),
    "jaeger_trace": ("Jaeger 的跨裝置 trace", "本機 Jaeger 網頁介面，搜尋 sensor.report", "一條從 Pi 的 sensor.report 接到 coap.on_queue、engine.report 的 trace，展開 span 樹（要在 Pi 實機上跑，尚未有）", "圖 Jaeger 顯示的跨裝置 trace", "報告 4.5 節", "人工：要先有 Pi 實機加 Jaeger 的 trace，尚未有"),
    "lab_overview": ("路口實驗室畫面", "https://traffic.kbs0830.com，路口實驗室", "選一個模板（例如偏心式左轉十字路口）正在跑的畫面，桌機一屏", "圖 路口實驗室的模擬畫面", "報告 7.1 節", "自動：capture_shots.js"),
    "lab_compare": ("路口實驗室的比較與結論", "https://traffic.kbs0830.com，路口實驗室的比較表", "標誌標線與燈號控制兩組比較表與結論句（模型改完後重量）", "圖 路口實驗室的比較表與結論", "報告 7.6 節", "自動：capture_shots.js"),
    "admin": ("後台頁面", "https://traffic.kbs0830.com/admin（要登入）", "桌機一屏，登入信箱要遮掉，看得到桌機與 Pi 數值、鎖定按鈕", "圖 後台頁面", "報告第 9 節", "人工：要登入，信箱要遮掉"),
    "demo_video": ("Demo 影片（簡報頁）", "影片檔", "1 分鐘 demo 影片，上字幕；簡報放影片檔或影片截圖", "Demo 影片", "簡報第 11 頁", "人工：影片尚未完成"),
}
