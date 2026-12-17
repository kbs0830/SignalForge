# SignalForge 訊號鍛造場

**邊緣運算智慧號誌系統** — 感知層、運算層、前端全部用 Rust 寫的智慧紅綠燈。

| | |
|---|---|
| 線上展示 | https://traffic.kbs0830.com （2026-12-15 上線，桌機開機自動啟動） |
| 課程 | 115 學年第一學期「智聯網系統設計與應用實務」期末專題（高科大智慧商務系） |
| 報告日 | 2026-12-22（demo 影片與投影片都要在 12-21 前寄給老師） |
| 目前狀態 | **階段 1–3 完成並驗證**，階段 4（OpenTelemetry）、階段 5（GitHub Actions CI）、階段 6（Tunnel 上線）程式與設定已完成，細節與沒驗證到的部分見 [docs/PLAN.md](docs/PLAN.md) 第 1、11 節。狀態機、HTTP API、SSE、WASM 儀表板；Raspberry Pi 上的 simulator 以 CoAP over DTLS 1.3 ＋ CBOR 連上桌機的 controller，實機測過離線判定與自動重連，封包擷取確認線上只有 DTLS 1.3，雷達不受影響。系統現在是**高雄中正路交流道**（兩個路口＋連接段，改善前後兩種配置），不是單一路口；號誌以**動線（來向→去向）為單位**放行，有左轉專用時相與右轉箭頭（現況 3 個時相、改善後 4 個；固定週期 87／121 秒；時相順序與左轉綠燈 15 秒是模型假設，右轉箭頭是本專題的設計，不是現場現況），通訊格式 `PROTO_VER` 3。對照實驗（批次引擎、SQLite＋DuckDB、Parquet／CSV 匯出、儀表板對照圖）用 5 個事先固定的種子重跑 20 組：智慧配時的平均等待 20／20 組都比固定配時短（短 17–45%）；改善後（標誌標線）交織衝突 10／10 組歸零、下匝道右轉的等待明顯下降，但**改善後的整體平均等待 20／20 組都比現況長**（多一個時相、週期變長），智慧配時也沒有減少現況的交織衝突；一小時後固定配時的排隊在尖峰現況持續累積、智慧配時穩定，200% 車流過載後智慧配時 10／10 回得來、固定配時只有 4／10。數字與限制見 [docs/PLAN.md](docs/PLAN.md) §9.12，原始結果在 `docs/experiments/interchange-multiseed-2026-12-16-left-phase.json`（加入左轉專用時相之前的舊結果 `interchange-multiseed-2026-12-16.json` 保留）。即時地圖的箭頭燈與正式站換版在 12-16 下午完成（PLAN 第 11 節）。另有**路口實驗室**（`#/lab`，模板路口、機車與自行車、各國設計比較）與用 Eclipse SUMO 的對照驗證（`docs/lab/`、`tools/sumo/`；模型與 SUMO 在號誌路口接近，`simple_cross` 仍差很多、未解決）。後台（Cloudflare Access 的 Google 登入）12-17 實際登入確認可用。2026-12-17 起程式與文件定稿，之後只修問題。**尚未**：demo 影片（組員製作）、寄出影片與投影片、手機行動網路實測、實際拔網路線的斷線測試。進度看 [docs/PLAN.md](docs/PLAN.md) |

## 這是什麼

高雄中正路交流道（兩個路口加連接段）的號誌控制系統。Raspberry Pi 模擬路口車流並上報各車道排隊狀況，桌機依排隊長度動態決定綠燈秒數，同時處理救護車優先與行人時相，結果即時推到網頁儀表板。任何人用手機開網址就能看到路口動畫，也能自己按按鈕叫救護車、切情境。

同一套模擬核心另外拿來跑「固定配時 vs 智慧配時」對照實驗：同一顆亂數種子、結果可重現，數字不是另外寫的。

## 系統特色

| # | 特色 | 一句話說明 |
|---|---|---|
| 1 | Rust 全棧 | Pi 模擬器、桌機控制器、瀏覽器前端（WASM）同一種語言，型別共用一份 |
| 2 | 邊緣運算三層分工 | Pi 只做感知（負載輕、與雷達站共存），配時與實驗放桌機，Cloudflare 只當展示入口 |
| 3 | CoAP over DTLS 1.3 + CBOR | IoT 裝置段的標準協定，加密用最新的 DTLS 1.3（沒有降級路徑），payload 是二進位 CBOR；一般情況的排隊上報 CBOR 188 位元組，同一筆 JSON 981 位元組（PLAN §9.7；本機測試量到，不是 Pi 實機） |
| 4 | HTTP/3 + QUIC | 對外走 Cloudflare Tunnel（QUIC 傳輸），邊緣自動提供 HTTP/3 |
| 5 | SSE 即時推播 | 伺服器單向推播號誌與排隊狀態，斷線自動重連，不需要 WebSocket |
| 6 | 動態配時演算法 | 綠燈秒數依關鍵車道排隊長度計算，沒有需求的時相（例如沒有左轉車的左轉專用時相）整個跳過，對向塞車提前切換、本向清空提早結束；放行單位是動線，同一時相內的動線不衝突 |
| 7 | 救護車優先 | 黃燈 3 秒、全紅 1 秒的安全過渡後給救護車方向綠燈，結束後補償被中斷的方向 |
| 8 | 實驗可重現 | 固定種子、逐台車輛時間戳，匯出 Parquet 與 CSV |
| 9 | 即時倍速 | 1×／2×／4×／8× 切換（`POST /api/control/speed`）：Pi 與控制器真的每 1000/k 毫秒走一步（每步仍是模擬 1 秒），不是只有動畫加速；倍速放在每次 CoAP 回覆裡，Pi 重連後自動對齊。實測 Pi 實機 8× 為 7.97 步/秒 |

## 架構

```
感知層 — Raspberry Pi（與 FR24 雷達共存）
  Rust 車流模擬器：兩路口各來向各車道的排隊與動線、行人按鈕、救護車事件、健康回報
        │ CoAP over DTLS 1.3（UDP 5684，CBOR）上報排隊與事件
        │ ▲ 下行走同一筆 CoAP 回應：目前放行的動線集合、目標情境、reset 指令（PROTO_VER 3）
        ▼
運算層 — 本機桌機
  Rust Axum + Tokio
   ├─ CoAP 接收器
   ├─ 號誌狀態機（enum + match，編譯期窮舉檢查）
   ├─ 動態配時、救護車優先、行人時相
   ├─ 實驗批次引擎（與即時模式共用模擬核心，固定種子）
   ├─ SQLite（WAL）＋ DuckDB 分析／Parquet 匯出
   └─ HTTP API ＋ SSE ＋ 儀表板靜態檔
        │ Cloudflare Tunnel（QUIC）
        ▼
展示層 — traffic.kbs0830.com（HTTP/3）
  Leptos WASM 儀表板：路口動畫、倒數、排隊、控制按鈕、圖表
```

### 對應課程的物聯網三層

課程題目要求說明「感知層、網路層、應用層」，並以**網路層技術為主軸**。本系統的對應：

| 課程的說法 | 本系統 |
|---|---|
| 感知層 | Raspberry Pi 車流模擬器（排隊、行人按鈕、救護車事件） |
| 網路層（主軸） | ① CoAP over DTLS 1.3（UDP，Pi ↔ 桌機）② HTTP REST ＋ SSE（桌機 ↔ 瀏覽器）③ Cloudflare Tunnel 的 QUIC 與邊緣 HTTP/3 |
| 應用層 | 號誌狀態機與配時演算法、對照實驗分析、網頁儀表板 |

禁用 WebSocket 與 MQTT：伺服器單向推播 SSE 就夠用；CoAP 是 IoT 裝置段的標準協定，更切合網路層主軸。

## 技術選型

版本是 2026-12-15 查到的最新穩定版，實際用到的版本以 `Cargo.lock` 為準。完整對照表與查證紀錄見 [docs/TECH-VERSIONS.md](docs/TECH-VERSIONS.md)。

| 層 | 技術 | 版本 |
|---|---|---|
| 語言 | Rust stable，Edition 2024 | 1.100.1 |
| 感知層 | Tokio，Raspberry Pi 原生執行檔（aarch64 musl 靜態連結） | Tokio 1.54 |
| 運算層 | Axum ＋ Tokio ＋ tower-http | Axum 0.8.9 |
| 前端 | Leptos（Rust → WASM）＋ Tailwind CSS v4，Trunk 打包 | Leptos 0.8.23／Tailwind 4.3.5／Trunk 0.22.2 |
| 動畫與圖表 | Canvas 2D（web-sys）＋ `requestAnimationFrame`，不用 JS 圖表庫 | web-sys 0.3.107 |
| 通訊一 | CoAP over DTLS 1.3（UDP 5684），CBOR payload | dimpl 0.9.0／coap-lite 0.13.3／minicbor 2.3.1 |
| 通訊二 | HTTP REST（控制）＋ SSE（即時推播） | Axum 內建 |
| 對外 | Cloudflare Tunnel（QUIC）＋ 邊緣 HTTP/3 | cloudflared 2026.12.0 |
| 資料 | SQLite（WAL）即時紀錄；DuckDB 實驗分析，匯出 Parquet／CSV | sqlx 0.9.1／DuckDB 2.0.1 |
| 可觀測性 | tracing ＋ OpenTelemetry（OTLP） | OpenTelemetry 0.33.1 |
| 設定 | TOML ＋ 環境變數覆寫 | toml 1.2.3 |

## 專案結構

```
signalforge/
├─ Cargo.toml              workspace
├─ crates/
│  ├─ shared/              模擬核心＋共用型別（Pi、桌機、WASM 三邊共用）
│  ├─ link/                裝置段傳輸：DTLS 1.3 ＋ CoAP ＋ sf-keygen（產生金鑰）
│  ├─ simulator/           Pi 感知層模擬器（獨立執行檔 signalforge-simulator）
│  ├─ controller/          本機運算層＋儀表板靜態檔
│  │  ├─ src/experiment/   對照實驗：批次引擎、SQLite、DuckDB 分析與匯出、管理 token 驗證
│  │  └─ migrations/       SQLite schema
│  └─ dashboard/           Leptos WASM 前端
├─ config/                 controller 設定檔
├─ data/                   執行期資料（SQLite、實驗匯出檔；已 gitignore）
├─ deploy/
│  ├─ pi/                  Pi 用 systemd unit 與部署步驟（README.md）
│  ├─ windows/             桌機常駐腳本與工作排程安裝（階段 6）
│  ├─ tunnel/              Cloudflare Tunnel 設定與說明
│  └─ jaeger/              看 trace 的本機後端（階段 4）
├─ docs/
│  ├─ SPEC.md              最終規格 v6（唯一依據）
│  ├─ PLAN.md              施工計畫、進度、施工定案
│  ├─ TECH-VERSIONS.md     技術版本＋特色對照表
│  ├─ ISSUES-LOG.md        開發問題紀錄（報告「困難與解決」的素材）
│  ├─ LAB-MODEL.md         路口實驗室模型說明與比較結果
│  ├─ lab/                 SUMO 對照驗證、文獻補查
│  ├─ experiments/         對照實驗原始結果（JSON／文字）
│  └─ reference/           課程期末專題說明 PDF
tools/
├─ experiments/            對照實驗結果彙整腳本（summarize.py）
├─ sumo/                   SUMO 對照驗證工具與結果
└─ report/                 期末報告與簡報的產生腳本
```

## 開發環境

需要的工具：

- Rust stable（rustup），target：`wasm32-unknown-unknown`、Pi 用的 `aarch64-unknown-linux-musl`（Pi 已確認為 aarch64 Debian 12；musl 靜態連結，用 Rust 內建的 `rust-lld`，不需要 C 工具鏈）
- Windows：Visual Studio Build Tools 的「使用 C++ 的桌面開發」工作負載（Rust 連結器與之後 DuckDB／SQLite 的 C/C++ 編譯都需要）
- Trunk（打包 WASM，會自動抓 Tailwind CLI 與 wasm-opt）
- cloudflared（階段 6）

指令（在 repo 根目錄；以下已實際跑過）：

```powershell
# PowerShell：cargo 不一定在 PATH
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"

cargo fmt --all
cargo clippy -p signalforge-shared -p signalforge-controller -p signalforge-link -p signalforge-simulator --all-targets -- -D warnings
cargo test -p signalforge-shared -p signalforge-controller -p signalforge-link -p signalforge-simulator

# 產生 DTLS 金鑰（只需一次；已存在會拒絕覆寫，除非 --force）。寫到 secrets/（不進版控）
cargo run -p signalforge-link --bin sf-keygen

# 啟動（都在根目錄；設定檔與靜態檔路徑是相對的）
cargo build --release -p signalforge-controller -p signalforge-simulator
target\release\signalforge-controller.exe --env-file secrets\controller.env
target\release\signalforge-simulator.exe --env-file secrets\simulator.env
```

- controller：HTTP `127.0.0.1:8787`、CoAP `127.0.0.1:5684`（UDP）。沒有 DTLS 金鑰會直接結束，不留明文後備。
- 連線狀態：`curl -s http://127.0.0.1:8787/api/health`（看 `sensor.transport`）。

執行對照實驗（需要管理 token；未設定或少於 32 字元時端點關閉）：

```powershell
# 產生管理 token（寫入 secrets/controller.env，不印值；已存在不動）
cargo run -p signalforge-link --bin sf-keygen -- --admin-token

# 從 env 檔讀進變數（不印出），再執行實驗
$t = (Select-String -Path secrets\controller.env -Pattern '^SF_ADMIN_TOKEN=').Line.Split('=',2)[1]
Invoke-RestMethod -Method Post http://127.0.0.1:8787/api/experiments/run -Headers @{Authorization="Bearer $t"} -ContentType application/json -Body '{"scenario":"peak_asymmetric","seed":20261222}'
```

- 結果存在 `data/signalforge.db`，匯出檔在 `data/experiments/<id>/`；`GET /api/experiments` 列出，`GET /api/experiments/{id}/export?format=csv|parquet&table=vehicles|ticks` 下載。
- controller release 冷編譯約 6 分鐘（含 DuckDB），執行檔約 51 MB。
- 交叉編譯給 Pi：`cargo build --release -p signalforge-simulator --target aarch64-unknown-linux-musl`，部署步驟見 [deploy/pi/README.md](deploy/pi/README.md)。

- 根目錄 `Cargo.toml` 的 `default-members` 不含 `dashboard`（它只編 WASM）。儀表板建置：在 `crates/dashboard` 執行 `trunk build --release`，產物在 `crates/dashboard/dist`，由 controller 同源提供。
- 設定檔 `config/signalforge.toml`；環境變數 `SF__區段__欄位=值` 可覆寫，`SF_CONFIG` 指定設定檔路徑。simulator 的參數用 `SF_SIM_SERVER`、`SF_SIM_SEED`、`SF_SIM_SCENARIO`。
- 開發與驗證的詳細步驟見 `.claude/skills/signalforge-dev/SKILL.md`。

機密不進 repo：DTLS 金鑰（`SF_DTLS_CERT_B64`、`SF_DTLS_KEY_B64`、`SF_DTLS_PEER_SHA256`，由 `sf-keygen` 產生的 env 檔載入）、管理 token、Tunnel 憑證都由環境變數或 Cloudflare 後台設定。

## 分工

| # | 負責範圍 |
|---|---|
| 1 | 感知層：Pi 模擬器、CoAP、雷達共存 |
| 2 | 運算層：狀態機、配時演算法、實驗引擎 |
| 3 | 前端：儀表板動畫與圖表 |
| 4 | 整合部署：Tunnel、子網域、驗證 |
| 5 | 數據與報告：實驗、分析、影片、簡報 |

## 文件

- [docs/SPEC.md](docs/SPEC.md) — 最終規格 v6，所有施工的唯一依據
- [docs/PLAN.md](docs/PLAN.md) — 施工計畫、時程、每階段驗證方式、待確認事項
- [docs/TECH-VERSIONS.md](docs/TECH-VERSIONS.md) — 技術版本＋特色對照表、DTLS 1.3 查證紀錄
- [docs/USER-GUIDE.md](docs/USER-GUIDE.md) — 使用說明：首頁、路口實驗室、後台怎麼操作，錄示範影片的操作順序
- [docs/ISSUES-LOG.md](docs/ISSUES-LOG.md) — 開發問題紀錄（現象、原因、處理）
- [docs/LAB-MODEL.md](docs/LAB-MODEL.md)、[docs/lab/sumo-validation.md](docs/lab/sumo-validation.md) — 路口實驗室模型與 SUMO 對照驗證
