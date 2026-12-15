# SignalForge 訊號鍛造場

**邊緣運算智慧號誌系統** — 感知層、運算層、前端全部用 Rust 寫的智慧紅綠燈。

| | |
|---|---|
| 線上展示 | https://traffic.kbs0830.com （階段 6 上線後開放） |
| 課程 | 115 學年第一學期「智聯網系統設計與應用實務」期末專題（高科大智慧商務系） |
| 報告日 | 2026-12-22（demo 影片與投影片都要在 12-21 前寄給老師） |
| 目前狀態 | 階段 1 完成並驗證：後端（狀態機、HTTP API、SSE）與 WASM 儀表板都實際跑過；Pi 模擬器、CoAP、實驗引擎尚未開始（2026-12-15）。進度看 [docs/PLAN.md](docs/PLAN.md) |

## 這是什麼

一個十字路口的號誌控制系統。Raspberry Pi 模擬路口車流並上報排隊狀況，桌機依排隊長度動態決定綠燈秒數，同時處理救護車優先與行人時相，結果即時推到網頁儀表板。任何人用手機開網址就能看到路口動畫，也能自己按按鈕叫救護車、切情境。

同一套模擬核心另外拿來跑「固定配時 vs 智慧配時」對照實驗：同一顆亂數種子、結果可重現，數字不是另外寫的。

## 系統特色

| # | 特色 | 一句話說明 |
|---|---|---|
| 1 | Rust 全棧 | Pi 模擬器、桌機控制器、瀏覽器前端（WASM）同一種語言，型別共用一份 |
| 2 | 邊緣運算三層分工 | Pi 只做感知（負載輕、與雷達站共存），配時與實驗放桌機，Cloudflare 只當展示入口 |
| 3 | CoAP over DTLS 1.3 + CBOR | IoT 裝置段的標準協定，加密用最新的 DTLS 1.3，payload 是二進位 CBOR |
| 4 | HTTP/3 + QUIC | 對外走 Cloudflare Tunnel（QUIC 傳輸），邊緣自動提供 HTTP/3 |
| 5 | SSE 即時推播 | 伺服器單向推播號誌與排隊狀態，斷線自動重連，不需要 WebSocket |
| 6 | 動態配時演算法 | 綠燈秒數依排隊長度計算，對向塞車提前切換、本向清空提早結束 |
| 7 | 救護車優先 | 黃燈 3 秒、全紅 1 秒的安全過渡後給救護車方向綠燈，結束後補償被中斷的方向 |
| 8 | 實驗可重現 | 固定種子、逐台車輛時間戳，匯出 Parquet 與 CSV |

## 架構

```
感知層 — Raspberry Pi（與 FR24 雷達共存）
  Rust 車流模擬器：南北／東西排隊、行人按鈕、救護車事件、健康回報
        │ CoAP over DTLS 1.3（UDP 5684，CBOR）上報排隊與事件
        │ ▲ 下行走同一筆 CoAP 回應：目前燈號、目標情境、reset 指令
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
| 感知層 | Tokio，Raspberry Pi 原生執行檔 | Tokio 1.54 |
| 運算層 | Axum ＋ Tokio ＋ tower-http | Axum 0.8.9 |
| 前端 | Leptos（Rust → WASM）＋ Tailwind CSS v4，Trunk 打包 | Leptos 0.8.23／Tailwind 4.3.5／Trunk 0.22.2 |
| 動畫與圖表 | Canvas 2D（web-sys）＋ `requestAnimationFrame`，不用 JS 圖表庫 | web-sys 0.3.107 |
| 通訊一 | CoAP over DTLS 1.3（UDP 5684），CBOR payload | dimpl 0.9.0／coap-lite 0.13.3／minicbor 2.3.1 |
| 通訊二 | HTTP REST（控制）＋ SSE（即時推播） | Axum 內建 |
| 對外 | Cloudflare Tunnel（QUIC）＋ 邊緣 HTTP/3 | cloudflared 2026.12.0 |
| 資料 | SQLite（WAL）即時紀錄；DuckDB 實驗分析，匯出 Parquet／CSV | sqlx 0.9.1／DuckDB 2.0.1 |
| 可觀測性 | tracing ＋ OpenTelemetry（OTLP） | OpenTelemetry 0.33.1 |
| 設定 | TOML ＋ 環境變數覆寫 | toml 1.2.3 |

## 專案結構（規劃）

```
signalforge/
├─ Cargo.toml              workspace
├─ crates/
│  ├─ shared/              模擬核心＋共用型別（Pi、桌機、WASM 三邊共用）
│  ├─ simulator/           Pi 感知層
│  ├─ controller/          本機運算層＋儀表板靜態檔
│  └─ dashboard/           Leptos WASM 前端
├─ migrations/             SQLite schema
├─ deploy/
│  ├─ signalforge-simulator.service   Pi 用 systemd unit
│  ├─ controller-windows-task.xml     桌機用工作排程器（開機啟動＋失敗重啟）
│  └─ cloudflared-config.yml
└─ docs/
   ├─ SPEC.md              最終規格 v6（唯一依據）
   ├─ PLAN.md              施工計畫、進度、施工定案
   ├─ TECH-VERSIONS.md     技術版本＋特色對照表
   └─ reference/           課程期末專題說明 PDF
```

## 開發環境

需要的工具：

- Rust stable（rustup），target：`wasm32-unknown-unknown`、Pi 用的 `aarch64-unknown-linux-gnu`（先在 Pi 上 `uname -m` 確認）
- Windows：Visual Studio Build Tools 的「使用 C++ 的桌面開發」工作負載（Rust 連結器與之後 DuckDB／SQLite 的 C/C++ 編譯都需要）
- Trunk（打包 WASM，會自動抓 Tailwind CLI 與 wasm-opt）
- cloudflared（階段 6）

指令（在 repo 根目錄；以下已實際跑過）：

```powershell
# PowerShell：cargo 不一定在 PATH
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"

cargo test -p signalforge-shared -p signalforge-controller
cargo clippy -p signalforge-shared -p signalforge-controller --all-targets -- -D warnings
cargo fmt --all

# 啟動 controller（預設 http://127.0.0.1:8787；要在根目錄執行，設定檔與靜態檔路徑是相對的）
cargo build -p signalforge-controller
target\debug\signalforge-controller.exe
```

- 根目錄 `Cargo.toml` 的 `default-members` 不含 `dashboard`（它只編 WASM）。儀表板建置：在 `crates/dashboard` 執行 `trunk build --release`，產物在 `crates/dashboard/dist`，由 controller 同源提供。
- 設定檔 `config/signalforge.toml`；環境變數 `SF__區段__欄位=值` 可覆寫，`SF_CONFIG` 指定設定檔路徑。
- 開發與驗證的詳細步驟見 `.claude/skills/signalforge-dev/SKILL.md`。

機密不進 repo：DTLS 金鑰、管理 token、Tunnel 憑證都由環境變數或 Cloudflare 後台設定。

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
