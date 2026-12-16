# 要補的畫面截圖

產生檔案：`python3 tools/report/build_all.py`。截圖存成 `docs/presentation/private/figures/shot_<鍵>.png`（PNG），重跑就會自動取代 Word 與簡報裡的版位。
畫面上有姓名、信箱、位址的地方要遮掉。

## 自動截圖（正式站只送 GET）

    NODE_PATH=<有 playwright-core 的 node_modules> node tools/report/capture_shots.js --out docs/presentation/private/figures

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
| dash_before_after | 改善前與改善後並排 | https://traffic.kbs0830.com，切換配置按鈕 | 同一時刻、同一視角，改善前（現況）與改善後（分隔島加分流時相）各一張並排，標出交織處 | 報告 6.2 節（可選） | 人工：要在測試環境切換配置（正式站不可送 POST） |
| dash_exp | 對照實驗區塊 | https://traffic.kbs0830.com，往下捲到對照實驗 | 由數據產生的結論句加對照長條圖，桌機一屏 | 報告 6.7 節（可選） | 自動：capture_shots.js |
| dash_perf | 效能數字區 | https://traffic.kbs0830.com，效能卡片 | 推播延遲、幀率、運算耗時三格同時入鏡（新畫面要重量） | 簡報第 10 頁（可選） | 自動：capture_shots.js |
| devtools_h3 | 瀏覽器開發者工具顯示 h3 | https://traffic.kbs0830.com，F12 的 Network 分頁 | Protocol 欄顯示 h3，同時看得到 /api/stream 的 EventStream 項目 | 報告 4.3 節（可選） | 人工：F12 的 Network 分頁 |
| jaeger_trace | Jaeger 的跨裝置 trace | 本機 Jaeger 網頁介面，搜尋 sensor.report | 一條從 Pi 的 sensor.report 接到 coap.on_queue、engine.report 的 trace，展開 span 樹（要在 Pi 實機上跑，尚未有） | 報告 4.5 節 | 人工：要先有 Pi 實機加 Jaeger 的 trace，尚未有 |
| lab_overview | 路口實驗室畫面 | https://traffic.kbs0830.com，路口實驗室 | 選一個模板（例如偏心式左轉十字路口）正在跑的畫面，桌機一屏 | 報告 7.1 節 | 自動：capture_shots.js |
| lab_compare | 路口實驗室的比較與結論 | https://traffic.kbs0830.com，路口實驗室的比較表 | 標誌標線與燈號控制兩組比較表與結論句（模型改完後重量） | 報告 7.6 節 | 自動：capture_shots.js |
| admin | 後台頁面 | https://traffic.kbs0830.com/admin（要登入） | 桌機一屏，登入信箱要遮掉，看得到桌機與 Pi 數值、鎖定按鈕 | 報告第 9 節 | 人工：要登入，信箱要遮掉 |
| demo_video | Demo 影片（簡報頁） | 影片檔 | 1 分鐘 demo 影片，上字幕；簡報放影片檔或影片截圖 | 簡報第 11 頁 | 人工：影片尚未完成 |

## 目前還缺（2026-12-16 重拍後）

自動截圖的 8 張都能在主 checkout 重跑補上（dash_desktop、dash_mobile、map_west_left、map_west_through、dash_exp、dash_perf、lab_overview、lab_compare）。
要人工的：dash_before_after（要切配置，正式站不送 POST，需在測試環境）、devtools_h3、jaeger_trace（要 Pi 實機 trace）、admin（要登入）、demo_video（影片未完成）。
