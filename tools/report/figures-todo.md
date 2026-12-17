# 要補的畫面截圖

產生檔案：`python3 tools/report/build_all.py`。截圖存成 `docs/presentation/private/figures/shot_<鍵>.png`（PNG），重跑就會自動取代 Word 與簡報裡的版位。
畫面上有姓名、信箱、位址的地方要遮掉。

## 自動截圖（正式站只送 GET）

    NODE_PATH=<有 playwright-core 的 node_modules> node tools/report/capture_shots.js --out docs/presentation/private/figures

後台、Jaeger、h3 三張要明確指定：`--only admin,jaeger_trace,devtools_h3 --local <本機 controller 網址> --jaeger <本機 Jaeger 網址>`（只送 GET，紀錄寫到 `shots-meta-local.json`）；h3 先寫 `h3-meta.json`，再由 `build_figures.py` 畫成表格圖。
可加 `--only 鍵,鍵`、`--scale 1`（簡報用 1440x900 與 375x812 原尺寸）、`--base <網址>`。同時寫出 `shots-meta.json`（截圖當下的速度、配置、時相、「資料怎麼來的」那一列的實測值、瀏覽器版本）。
地圖特寫（map_west_left、map_west_through）會輪詢 /api/state 等西側路口進入指定時相才截，不會切換任何控制。截圖前先確認正式站是「改善後」配置，否則左轉時相沒有右轉箭頭。
簡報的兩張圖（`crates/dashboard/slides/img/dash-after.webp`、`dash-mobile.webp`）用 `--scale 1` 截後轉成 WebP（quality 80）。

## 全部清單

| 鍵（檔名 shot_鍵.png） | 要截什麼 | 網址或來源 | 視角 | 用在 | 取得方式 |
|---|---|---|---|---|---|
| dash_desktop | 儀表板總覽（桌機） | https://traffic.kbs0830.com 首頁 | 桌機 1440x900，從頁首路名牌到路口地圖與數字帶，一屏 | 報告 3.1 節、簡報第 10 頁 | 自動：capture_shots.js |
| dash_mobile | 儀表板（手機尺寸） | https://traffic.kbs0830.com 首頁 | 375x812 手機尺寸，頁面頂端到路口地圖 | 報告 3.1 節、簡報第 10 頁 | 自動：capture_shots.js |
| map_west_left | 改善後左轉時相（箭頭燈亮）的西側路口特寫 | https://traffic.kbs0830.com 首頁，點「西側路口」 | 改善後、西側路口信號為「左轉專用＋右轉箭頭」綠燈，路口特寫，資訊牌時相列看得到 | 報告 5.1 節 | 自動：capture_shots.js（等 /api/state 進入該時相） |
| map_west_through | 直行時相的西側路口特寫 | https://traffic.kbs0830.com 首頁，點「西側路口」 | 改善後、西側路口信號為「中正一路直行」綠燈，路口特寫 | 報告 5.1 節 | 自動：capture_shots.js |
| dash_before_after | 改善前與改善後並排 | https://traffic.kbs0830.com，切換配置按鈕 | 同一時刻、同一視角，改善前（現況）與改善後（右轉專用道加箭頭、加長停等區）各一張並排，標出下匝道停等區 | 報告 6.2 節（可選） | 人工：要在測試環境切換配置（正式站不可送 POST） |
| dash_exp | 對照實驗區塊 | https://traffic.kbs0830.com，往下捲到對照實驗 | 由數據產生的結論句加對照長條圖，桌機一屏 | 報告 6.7 節（可選） | 自動：capture_shots.js |
| dash_perf | 效能數字區 | https://traffic.kbs0830.com，效能卡片 | 推播延遲、幀率、運算耗時三格同時入鏡（新畫面要重量） | 簡報第 10 頁（可選） | 自動：capture_shots.js |
| devtools_h3 | 瀏覽器實測的請求協定（表格圖） | https://traffic.kbs0830.com，真的 Chrome 重新整理 5 次 | 各請求的 nextHopProtocol 與 CDP 回應協定排成表格，不是開發者工具截圖 | 報告 4.3 節 | 自動：capture_shots.js --only devtools_h3，再跑 build_figures.py 畫表（沒有開發者工具的 Network 截圖，需要的話人工補） |
| jaeger_trace | Jaeger 的 trace 時間軸 | 本機 Jaeger 網頁介面，找同時有 sensor.report 與 coap.on_queue 的 trace | 桌機上的感知層模擬器與控制器兩個行程串成的 trace（兩邊都要設 OTEL_EXPORTER_OTLP_ENDPOINT）。樹莓派實機的 trace 尚未有，因為 Jaeger 只聽本機 | 報告 4.5 節 | 自動：capture_shots.js --only jaeger_trace；跨裝置 trace 要等 Pi 實機匯出 trace，尚未有 |
| lab_overview | 路口實驗室畫面 | https://traffic.kbs0830.com，路口實驗室 | 選一個模板（例如偏心式左轉十字路口）正在跑的畫面，桌機一屏 | 報告 7.1 節 | 自動：capture_shots.js |
| lab_compare | 路口實驗室的比較與結論 | https://traffic.kbs0830.com，路口實驗室的比較表 | 標誌標線與燈號控制兩組比較表與結論句（模型改完後重量） | 報告 7.6 節 | 自動：capture_shots.js |
| admin | 後台頁面 | 桌機本機的 /admin（本機身分，不用登入） | 桌機一屏，看得到桌機與 Pi 數值、鎖定按鈕 | 報告第 9 節 | 自動：capture_shots.js --only admin --local <本機 controller 網址>，只送 GET |
| demo_video | Demo 影片（簡報頁） | 影片檔 | 1 分鐘 demo 影片，上字幕；簡報放影片檔或影片截圖 | 簡報第 11 頁 | 人工：影片尚未完成 |

## 目前還缺（2026-12-16 晚）

自動截圖的 8 張都能在主 checkout 重跑補上（dash_desktop、dash_mobile、map_west_left、map_west_through、dash_exp、dash_perf、lab_overview、lab_compare）。
已補：admin（桌機本機 /admin）、devtools_h3（用 Performance API 與 CDP 實測的協定表，不是開發者工具截圖；第一次載入是 h2，重新整理後是 h3）。
jaeger_trace 只拿到控制器端的 trace（coap.on_queue 接 engine.report），沒有 Pi 的 sensor.report，跨裝置的 trace 要等 Pi 實機匯出 trace 才有。
仍要人工的：dash_before_after（要切配置，正式站不送 POST，需在測試環境）、demo_video（影片未完成）、DevTools Network 分頁的真截圖（可選）。
