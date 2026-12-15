# SignalForge — 智慧紅綠燈系統最終規格（給 Claude）

> 專案名稱：**SignalForge**（訊號鍛造場）｜副標：邊緣運算智慧號誌系統
> 網址：https://traffic.kbs0830.com
> 版本：最終版 v6（2026-12-15，全最新技術版；取代 v5 以前所有版本與補充檔，只看這一份）
> 報告日期：**2026-12-22**；demo 影片 **12/21 前**寄老師信箱。

---

## 0. 給 Claude 的執行原則（先讀這節）

- 依本規格施工，選型已定案。**禁止 WebSocket、禁止 MQTT。**
- 全部採用最新技術與最新穩定版寫法，不做保底降級，不以工時為由換舊技術。開工時先查官方文件／crates.io 的最新穩定版：Rust 最新 stable + Edition 2024、Tokio、Axum、Leptos、Tailwind CSS v4、DuckDB、OpenTelemetry 皆用當下最新穩定版，`Cargo.lock` 入版控；禁止抄舊教學的 deprecated API。完成時交付「技術版本＋特色對照表」，列出實際版本、為什麼新、效能或功能好在哪，供報告直接講。
- **特色、畫面、動畫、速度、Rust 是最高優先**（詳第 16 節）：特色要明講、畫面要好看豐富、動畫要流暢、要跑得快、全棧 Rust 不可稀釋。
- 報告 12/22，影片 12/21 前寄。
- 每階段回報：做了什麼、如何驗證、剩什麼。
- 實驗數字以實際執行為準，**不可編造、不可挑種子美化**。
- 憑證與 token 不經對話傳遞，由使用者在環境變數或 Cloudflare 後台設定。
- Pi 部署不得影響既有 FR24 雷達服務，動 systemd 前先確認服務清單。
- 待使用者確認一件事：報告當天 Pi 帶去學校還是留家（第 13 節）。未確認前，架構以「Pi 留家」為預設，同時 controller 要能在筆電跑一份當備援。

## 1. 背景與評分權重

- 課程：智聯網系統設計與應用實務期末專題（高科大智慧商務系）
- 交付：約 1 分鐘 demo 影片（上字幕，12/21 前寄老師）＋ 12/22 現場報告 30 分鐘（含展示影片）＋討論 5 分鐘；五人講稿時間要把影片的 1 分鐘算進去
- 5 位組員都要上台報告負責部分

評分（課程 PDF 原文換算）：

| 項目 | 佔總分 | 對應做法 |
|---|---|---|
| 口頭報告 | 30% | 五人講稿、demo 流程、影片字幕。單項最大，排程不可壓到最後 |
| 兩種通訊方式以上 | 18%（完整性 60%×30%） | CoAP＋HTTP/SSE，實際三種 |
| 三層整合 | 18% | Pi 感知／本機運算／Cloudflare 展示 |
| 展示效果（含影片） | 18% | traffic.kbs0830.com 即時動畫，老師手機可開 |
| 實驗數據分析 | 6% | 同種子對照實驗，CSV＋圖表先通 |
| 技術延伸性 | 10% | 第 11 節，寫進報告即可 |

定案：最新技術、特色呈現、畫面動畫與速度同時拉滿，不互相降級。DTLS 1.3、CBOR、Leptos WASM、DuckDB、Parquet、OpenTelemetry 皆為正式規格；口頭報告佔 30%，特色講稿與影片排程同步進行、不可壓到最後。

## 2. 技術選型（定案）

| 層 | 技術 |
|---|---|
| 感知層 | Rust + Tokio，Raspberry Pi 原生執行檔（與雷達共存） |
| 運算層 | Rust + Axum + Tokio，本機桌機 |
| 前端 | Leptos 最新穩定版（Rust → WASM）+ Tailwind CSS v4，由 controller 直接 serve 靜態檔 |
| 動畫／圖表 | Rust WASM + Canvas 2D（web-sys）+ `requestAnimationFrame`；不引入大型 JS 圖表庫稀釋全棧 Rust 賣點 |
| 通訊一 | CoAP over DTLS 1.3（UDP 5684，CBOR payload） |
| 通訊二 | HTTP REST（控制）＋ SSE（即時推播） |
| 對外 | Cloudflare Tunnel（QUIC 傳輸）＋ HTTP/3 邊緣自動啟用 |
| 資料 | SQLite（WAL）存即時紀錄；DuckDB 做實驗分析，Parquet＋CSV 匯出 |
| 可觀測性 | tracing 結構化日誌 + OpenTelemetry traces／metrics（OTLP） |
| 設定 | TOML + 環境變數覆寫 |

禁止 WebSocket、MQTT。理由：SSE 足夠伺服器單向推播；CoAP 是 IoT 裝置段標準協定，切合課程網路層主軸。

部署定案（避免路由衝突）：儀表板靜態檔由 Axum controller 直接 serve，整站經 Tunnel 以 traffic.kbs0830.com 對外，單一 origin，無 CORS 問題。**不用 Cloudflare Pages**，同一 hostname 不能同時綁 Pages 與 Tunnel。

控制 API 定案：demo 期間控制按鈕不驗 token（要給老師按），但防濫用做在 Axum 本身、不依賴 Cloudflare 方案：控制端點每 IP 限流，救護車與情境切換加 20 秒冷卻，避免公開網址被連按打亂展示。**但 `POST /api/experiments/run` 必須驗證或 demo 期間關閉**，公開批次運算端點會被觸發打爆本機。

HTTP/3 不需施工，Tunnel + Cloudflare 邊緣自動啟用；驗收時 devtools 有顯示 h3 就記錄，沒顯示不算失敗、不准為此卡住展示（瀏覽器與網路環境會影響協商結果）。

## 3. 系統架構

```
感知層 — Raspberry Pi（與雷達共存）
  Rust 車流模擬器：南北／東西排隊、行人按鈕、救護車事件、健康回報
        │ CoAP over DTLS 1.3 (UDP 5684, CBOR) 上報排隊與事件
        │ ▲ 下行走 CoAP 回應 payload（同為 CBOR）：controller 在回應裡帶目前燈號、
        │   目標情境與 reset 指令（不另開 Observe、不要求 Pi 開 server）
        ▼
運算層 — 本機桌機（重度運算）
  Rust Axum + Tokio
   ├─ CoAP 接收器
   ├─ 號誌狀態機（enum + match，編譯期完整）
   ├─ 動態配時演算法、救護車優先、行人時相
   ├─ 實驗批次引擎（shared 模擬核心，固定種子）
   ├─ SQLite (WAL) + DuckDB 分析／Parquet 匯出
   └─ HTTP API + SSE + 儀表板靜態檔
        │ Cloudflare Tunnel (QUIC)
        ▼
展示層 — traffic.kbs0830.com（HTTP/3）
  Leptos WASM 儀表板：路口動畫、倒數、排隊、控制按鈕、圖表
```

分工理由（講稿要點）：Pi 做課程要求的實體感知設備，負載輕、與雷達站共存；配時與實驗批次運算放桌機；Cloudflare 只做展示入口，報告當天開網址即可。這是標準邊緣運算分工。

## 4. 共用模擬核心（shared crate，重要）

- 車流模擬邏輯（到達、通過、排隊扣減）抽成 `shared` crate。
- Pi 即時模式與本機實驗批次模式共用同一份邏輯，否則實驗數字與即時展示對不起來。
- 排隊扣減歸屬：模擬核心負責，controller 只接收排隊狀態並做配時決策；綠燈通過速率在核心內計算。
- **車輛必須逐台建模（FIFO 佇列，每台記 arrival_time、departure_time），不能只有排隊總數。** 平均等待、等待分布、救護車通過時間都要靠逐台時間戳算；只有總數的話這三個指標算不出來，實驗那 6% 會交不出來。
- 固定亂數種子，實驗可重現。

## 5. 感知層規格（Pi）

- 每秒更新南北、東西排隊車輛數；到達為 Poisson 分布；綠燈通過每 2 秒 1 輛（可設定）。
- 情境預設：尖峰不對稱（南北 λ=0.30、東西 λ=0.10 輛/秒；注意通過速率 0.5 輛/秒，兩向所需綠燈占比合計須小於 100%，否則排隊無限增長、實驗無意義）、離峰均衡（兩向 λ=0.12）、突發壅塞（單向 λ 升至 0.8、持續 60 秒後自動回到尖峰值；這是暫態情境，只用來展示壅塞形成與恢復時間，不可用於穩態對照實驗，否則該向所需綠燈占比 160%、排隊必然無限增長）。
- 事件：行人按鈕、救護車優先（指定方向）；來源為儀表板按鈕或隨機觸發。
- CoAP 資源：`/sensors/queue`、`/sensors/event`、`/sensors/health`；POST CBOR（Content-Format `application/cbor`），回應同為 CBOR；排隊每秒、事件即時、健康每 10 秒；confirmable message 逾時退避重傳。
- **下行燈號回送（必做，做法定案）**：排隊扣減在 Pi 模擬核心，燈號決策在 controller。Pi 每秒 POST `/sensors/queue`，controller 在 **CoAP 回應 payload（CBOR）** 裡帶回目前燈號狀態，Pi 依綠燈方向扣減排隊。選這個做法的理由：不用 CoAP Observe、不用 Pi 開 server、Pi 在 NAT 後或校園網路也通（連線永遠由 Pi 發起）。代價是燈號最多晚 1 秒到 Pi，1 秒 tick 的模擬可接受，講稿要能解釋。
- **情境切換與 reset 走同一條下行**：儀表板按情境／reset 是打 controller 的 HTTP API，Pi 不會自動知道。controller 把 `desired_scenario` 與 `reset_command_id` 放進 CoAP 回應，Pi 套用後在下一次上報帶 `applied_command_id` 確認；儀表板顯示 Pi 實際套用的情境，不顯示按下去的情境。沒有這段，情境按鈕按了畫面會騙人。
- **上報帶序號與時間戳**：每筆排隊上報帶遞增 `seq` 與 Pi 時間戳，controller 丟棄序號較舊的遲到封包（UDP 不保證順序），避免排隊數字倒退。
- CoAP over DTLS 1.3 + CBOR 為正式方案，直接實作，不留明文或 JSON 路徑。DTLS 金鑰／PSK 由環境變數注入、不入 repo；啟用 replay protection。選 crate 前先驗證它真的支援 DTLS 1.3（不是只支援 1.2），驗證結果寫進回報；若生態系無可用實作，明確回報阻礙與證據，不可默默降級成明文或 DTLS 1.2。
- **離線判定（雙向）**：controller 超過 5 秒未收到 Pi 上報，判定感知離線，儀表板顯示「感知離線」，不可停在舊數據裝正常。反過來 Pi 超過 5 秒沒收到 controller 回應，停止排隊扣減（不知道燈號就不能假設綠燈），恢復連線後以 controller 回應的燈號為準繼續。
- Pi 共存要求：systemd service 設定 `Nice=10`、`CPUQuota=30%`、`MemoryMax=128M`、`Restart=on-failure`；UDP 5684 確認未被占用；部署後觀察雷達上傳不中斷。

## 6. 運算層規格（本機）

### 6.1 狀態機

```rust
enum SignalState {
    NorthSouthGreen { remaining: u8 },
    NorthSouthYellow { remaining: u8 },
    EastWestGreen { remaining: u8 },
    EastWestYellow { remaining: u8 },
    PedestrianPhase { remaining: u8 },
    AmbulancePriority { direction: Direction, remaining: u8 },
    AllRed { remaining: u8 },
}
```

- 黃燈 3 秒、全紅淨空 1 秒；每秒 tick，變更經 SSE 推播。
- 狀態機由單一 Tokio task 擁有，指令經 mpsc channel 送入，無鎖設計。

### 6.2 動態配時（智慧模式）

```
green_seconds = clamp(10 + queue * 2, 10, 60)
```

- 對向排隊 > 15 輛提前切換；本向排隊 = 0 且達最小綠燈 10 秒提早結束。
- 規則衝突時的優先序定案：救護車優先 > 已排入的行人時相 > 提前切換；提前切換與提早結束都必須先滿足最小綠燈 10 秒（救護車除外，照 6.3 的黃燈＋全紅過渡）。`green_seconds` 在時相開始時依當下排隊算一次，時相中不因排隊變化延長，避免綠燈被無限拉長、對照實驗不公平。
- 固定模式（對照組）：兩向各 30 秒。

### 6.3 救護車優先

記錄事件 → 當前綠燈轉黃 3 秒 → 全紅 1 秒 → 指定方向綠燈 15 秒或收到通過訊號 → 恢復週期，被中斷方向補償綠燈。
- 邊界情況定案：黃燈或全紅期間觸發，等當前過渡完成後直接給救護車方向綠燈；行人時相期間觸發，行人時相縮短至最少 5 秒後轉救護車優先；救護車方向已是綠燈，直接延長至 15 秒。

### 6.4 行人時相

按鈕排入佇列，下一週期插入 15 秒行人綠燈，兩向紅燈；連續按壓不重複排入。

### 6.5 實驗引擎

批次加速模擬（最高 100 倍），同種子跑固定與智慧兩模式，輸出每秒排隊、等待分布、通過量、最大排隊，存 SQLite、以 DuckDB 分析，匯出 Parquet＋CSV。

## 7. API 規格

| 方法 | 路徑 | 用途 |
|---|---|---|
| GET | `/api/state` | 狀態快照 |
| GET | `/api/stream` | SSE 推播（state／event／health） |
| POST | `/api/control/mode` | 切換固定／智慧 |
| POST | `/api/control/scenario` | 切換情境 |
| POST | `/api/control/ambulance` | 救護車優先（body: direction） |
| POST | `/api/control/pedestrian` | 行人按鈕 |
| POST | `/api/control/reset` | 重置模擬（經 CoAP 回應下行到 Pi，彩排與展示重跑用） |
| POST | `/api/experiments/run` | 執行對照實驗（情境、種子、時長） |
| GET | `/api/experiments` | 實驗列表與摘要 |
| GET | `/api/experiments/:id/export?format=csv\|parquet` | 匯出 |
| GET | `/api/health` | Pi 與本機健康狀態 |

## 8. 前端規格

- 十字路口俯視動畫：道路、車輛排隊圖示、燈號倒數、行人標示；救護車優先有方向箭頭與提示橫幅。
- 數據卡：兩向排隊、模式、累計通過、平均等待、Pi 健康狀態。
- 控制區：模式、情境、救護車（南北／東西）、行人按鈕。
- 圖表：排隊即時折線、實驗對照長條圖。
- 深色主題、手機可用、SSE 斷線自動重連並顯示連線狀態。
- SSE 每 15 秒送 comment ping 心跳，避免 Cloudflare Tunnel 中間層切斷連線；回應標頭加 `Cache-Control: no-cache, no-transform` 與 `X-Accel-Buffering: no`，防止中間層緩衝導致畫面延遲或凍結。
- 前端以 Leptos WASM 實作，路口場景與即時圖表用 Canvas 2D + `requestAnimationFrame` 繪製。狀態每秒 tick 一次，動畫必須在兩次 tick 之間做位置內插（車輛平滑移動、倒數進度條連續變化），不可一秒跳一格。
- 效能要可證明：儀表板顯示實測的 SSE 推播延遲、動畫幀率、實驗運算耗時（全部實測、不可寫死假數字）；WASM 產物做 release 最佳化與壓縮傳輸。

## 9. 實驗設計

- 情境至少兩種：尖峰不對稱、離峰均衡。
- 同種子跑固定與智慧各 10 分鐘模擬時間。
- 指標：平均等待、總通過、最大排隊、救護車通過時間。
- 儀表板圖表＋簡報表格呈現，附 Parquet＋CSV。
- 智慧模式若在某情境無優勢，如實報告並分析原因。

## 10. 專案結構與部署

```
signalforge/
├─ Cargo.toml（workspace）
├─ crates/
│  ├─ shared/      # 模擬核心＋共用型別
│  ├─ simulator/   # Pi 感知層
│  ├─ controller/  # 本機運算層＋儀表板靜態檔
│  └─ dashboard/   # Leptos WASM 前端
├─ migrations/
└─ deploy/
   ├─ signalforge-simulator.service   # Pi 用（systemd）
   ├─ controller-windows-task.xml      # 本機桌機是 Windows，用工作排程器開機啟動＋失敗重啟，不要寫 systemd
   └─ cloudflared-config.yml
```

部署順序：GitHub Actions 交叉編譯 Pi（aarch64，先在 Pi 上 `uname -m` 確認架構）→ controller 本機先通 → Pi 模擬器部署 CI 產物 → Tunnel 綁 traffic.kbs0830.com → 手機驗證 → 拔 Pi 網路測斷線提示與重連。controller 在 Windows 桌機以工作排程器常駐；筆電備援版同一顆執行檔直接跑即可，不需安裝。

## 11. 技術延伸（寫進報告，不施工）

實體感測（Pi + YOLO 車輛偵測，介面不變）、多路口綠波、AI 配時預測、夜間閃黃燈節能、V2X 救護車提前請求。

## 12. 施工分級與順序（取代一切舊版順序）

全部最新技術，一次到位，不分級、不保底：

1. 狀態機 + API + SSE + Leptos WASM 儀表板
2. Pi 模擬器 CoAP over DTLS 1.3 + CBOR，確認與雷達共存
3. 實驗引擎（shared 核心）+ DuckDB 分析 + Parquet/CSV 匯出 + 對照圖
4. OpenTelemetry 全鏈路追蹤
5. GitHub Actions 交叉編譯 Pi（aarch64）
6. Tunnel 上線 traffic.kbs0830.com，手機驗證
7. 錄 demo 影片（約 1 分鐘、上字幕，12/21 前寄）、五人講稿分工

## 13. 待確認事項

- Pi 展示方式：留家（CoAP 走 LAN，現架構直接通，現場開網址）或帶去學校（校園網路連回家，UDP 大概率被擋，需 WireGuard/Tailscale 或筆電跑 controller 備援）。使用者確認後再定案，預設留家。
- 老師信箱與影片格式依課程 PDF，寄出前由使用者確認。

## 14. 五人分工

1. 感知層：Pi 模擬器、CoAP、雷達共存
2. 運算層：狀態機、配時演算法、實驗引擎
3. 前端：儀表板動畫與圖表
4. 整合部署：Tunnel、子網域、驗證
5. 數據與報告：實驗、分析、影片、簡報

## 15. 驗收清單

- [ ] traffic.kbs0830.com 公開可開，HTTPS（h3 有顯示就記錄，沒顯示不算失敗）
- [ ] Pi 與雷達共存，雷達上傳不中斷
- [ ] CoAP over DTLS 1.3 + CBOR 上報可展示（解碼後 log；封包擷取應只看到加密的 DTLS，證明不是明文）
- [ ] 技術版本＋特色對照表已交付，版本為開工當下最新穩定版
- [ ] 動畫、倒數、排隊即時更新；車輛與倒數在 tick 之間內插、不跳格，幀率與推播延遲為儀表板實測顯示
- [ ] 「系統特色」區塊在儀表板上逐項呈現，講稿逐項對應
- [ ] 固定／智慧切換正確
- [ ] 救護車優先含黃燈與全紅過渡
- [ ] 行人時相正確插入
- [ ] 實驗可重現，圖表與 Parquet／CSV 可匯出
- [ ] 手機版面正常
- [ ] demo 影片約 1 分鐘、已上字幕、12/21 前寄出
- [ ] 離線備援：筆電可獨立跑 controller + 模擬器，現場無網路也能展示；影片為最終墊底
- [ ] Pi 斷線時儀表板顯示感知離線，恢復後自動重連

---

## 16. 展示與特色要求（使用者定案，最高優先）

- **特色要講出來**：儀表板與報告都要明確呈現本系統特色，不可只做功能不講賣點。特色清單：Rust 全棧、邊緣運算三層分工、CoAP over DTLS 1.3 + CBOR、HTTP/3 + QUIC、SSE 即時推播、動態配時演算法、救護車優先、實驗可重現。儀表板要有「系統特色」區塊逐項展示，報告講稿逐項對應。
- **畫面要好看豐富**：深色主題、十字路口俯視場景完整呈現（道路、斑馬線、車輛、行人、燈號、建築或綠地點綴），數據卡、圖表、狀態橫幅齊全，資訊密度高但不雜亂。手機與桌機都好看。
- **要有動畫**：車輛移動與排隊動畫、燈號切換過渡、倒數進度條、救護車優先特效、圖表即時更新動畫。動畫流暢不卡頓。
- **要跑得快**：Rust 原生效能，狀態推播低延遲，動畫維持流暢幀率，實驗批次運算快速完成。效能數據（推播延遲、運算耗時）可顯示在儀表板上作為特色證明。
- **Rust 很重要**：全棧 Rust 是本專案核心賣點，感知、運算、前端 WASM 全部 Rust，報告要強調型別安全狀態機、原生效能、單一語言全棧。
