# 要補的畫面截圖

產生檔案：`python3 tools/report/build_all.py`。把截圖存成 `docs/presentation/private/figures/shot_<鍵>.png`（PNG），重跑就會自動取代 Word 與簡報裡的版位。
截圖前新畫面要定稿。畫面上有姓名、信箱、位址的地方要遮掉。

| 鍵（檔名 shot_鍵.png） | 要截什麼 | 網址或來源 | 視角 | 用在 |
|---|---|---|---|---|
| dash_desktop | 儀表板總覽（桌機） | https://traffic.kbs0830.com 首頁 | 桌機 1440x900，從頁首路名牌到路口地圖與數字帶，一屏 | 簡報第 10 頁 |
| dash_mobile | 儀表板（手機尺寸） | https://traffic.kbs0830.com 首頁 | 375x812 手機尺寸，頁面頂端到路口地圖 | 簡報第 10 頁 |
| dash_before_after | 改善前與改善後並排 | https://traffic.kbs0830.com，切換配置按鈕 | 同一時刻、同一視角，改善前（現況）與改善後（分隔島加分流時相）各一張並排，標出交織處 | 簡報第 2 頁（可選） |
| dash_exp | 對照實驗區塊 | https://traffic.kbs0830.com，往下捲到對照實驗 | 由數據產生的結論句加對照長條圖，桌機一屏 | 報告 6.5 節、簡報第 12 頁（可選） |
| dash_perf | 效能數字區 | https://traffic.kbs0830.com，效能卡片 | 推播延遲、幀率、運算耗時三格同時入鏡（新畫面要重量） | 簡報第 10 頁（可選） |
| devtools_h3 | 瀏覽器開發者工具顯示 h3 | https://traffic.kbs0830.com，F12 的 Network 分頁 | Protocol 欄顯示 h3，同時看得到 /api/stream 的 EventStream 項目 | 報告 4.3 節、簡報第 7 頁（可選） |
| jaeger_trace | Jaeger 的跨裝置 trace | 本機 Jaeger 網頁介面，搜尋 sensor.report | 一條從 Pi 的 sensor.report 接到 coap.on_queue、engine.report 的 trace，展開 span 樹（要在 Pi 實機上跑，尚未有） | 報告 4.5 節 |
| lab_overview | 路口實驗室畫面 | https://traffic.kbs0830.com，路口實驗室 | 選一個模板（例如偏心式左轉十字路口）正在跑的畫面，桌機一屏 | 報告 7.1 節 |
| lab_compare | 路口實驗室的比較與結論 | https://traffic.kbs0830.com，路口實驗室的比較表 | 標誌標線與燈號控制兩組比較表與結論句（模型改完後重量） | 報告 7.6 節 |
| admin | 後台頁面 | https://traffic.kbs0830.com/admin（要登入） | 桌機一屏，登入信箱要遮掉，看得到桌機與 Pi 數值、鎖定按鈕 | 報告第 9 節 |
| demo_video | Demo 影片（簡報頁） | 影片檔 | 1 分鐘 demo 影片，上字幕；簡報放影片檔或影片截圖 | 簡報第 11 頁 |
