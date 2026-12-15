# 技術版本＋特色對照表

> 規格第 0 節與驗收清單要求的交付物。
> 目前狀態：**已開工（2026-12-15）。後端與前端版本都是 `Cargo.lock` 與實際建置的值。** 其餘（尚未加入依賴的）仍是 2026-12-15 查 crates.io 與各專案 GitHub release 的查詢值。完成時回來補上「這一版新在哪」。

## 1. 版本表

「特色」欄只寫已確認的事實；標「待補」的是還沒讀該版 release notes，不先亂寫。

**已對照 Cargo.lock，版本與下表一致（實際值）：** Tokio 1.54.2、Axum 0.8.9、tower-http 0.7.1、governor 0.10.4、toml 1.2.3、tracing 0.1.45、serde 1.0.230、serde_json 1.0.157、Leptos 0.8.23、wasm-bindgen 0.2.130、web-sys 0.3.107。Rust 1.100.1、Trunk 0.22.2 為已安裝的實際版本。前端已建置確認：Tailwind 4.3.5（Trunk 建置輸出）、gloo-net 0.8.0。sqlx、duckdb、dimpl、coap-lite、minicbor、OpenTelemetry 系列、cloudflared 尚未加入依賴，仍為查詢值。

### 語言與執行環境

| 技術 | 最新穩定版 | 發布日 | 用在哪 | 特色（報告可講） |
|---|---|---|---|---|
| Rust | 1.100.1 | 2026-11-27 | 全部 | Edition 2024。所有權與型別系統在編譯期擋掉資料競爭與空指標；`enum` ＋ `match` 窮舉檢查，號誌狀態漏處理一種就編不過。本版新增重點待補 |
| Tokio | 1.54.2 | 2026-12-11 | 感知層、運算層 | 非同步執行環境。狀態機由單一 task 擁有、指令走 channel，不需要鎖 |

### 運算層

| 技術 | 最新穩定版 | 發布日 | 用在哪 | 特色 |
|---|---|---|---|---|
| Axum | 0.8.9 | 2026-04-14 | HTTP API、SSE、靜態檔 | 與 Tokio 同一團隊；內建 SSE 與 keep-alive；0.8 起路徑參數寫成 `/{id}` |
| tower-http | 0.7.1 | 2026-08-31 | 壓縮、靜態檔服務 | WASM 產物壓縮傳輸 |
| governor | 0.10.4 | 2025-12-16 | 每 IP 限流 | 防濫用做在 controller 本身，不依賴 Cloudflare 方案 |
| sqlx | 0.9.1 | 2026-11-18 | SQLite（WAL）即時紀錄 | async、搭配 `migrations/` 管 schema |
| duckdb（crate） | 1.20001.0 | 2026-11-20 | 實驗分析、Parquet／CSV 匯出 | 欄式分析引擎，直接輸出 Parquet。對應 DuckDB 2.0.1（由版號規則與同日發布推定，開工時用 `select version()` 確認） |
| toml | 1.2.3 | 2026-11-25 | 設定檔 | TOML ＋ 環境變數覆寫 |

### 通訊（裝置段）

| 技術 | 最新穩定版 | 發布日 | 用在哪 | 特色 |
|---|---|---|---|---|
| dimpl | 0.9.0 | 2026-10-25 | DTLS 1.3 | 純 Rust、整個 crate 禁用 unsafe；Sans-IO 設計，自己掌握 UDP；內建重播防護 |
| coap-lite | 0.13.3 | 2025-05-10 | CoAP 訊息編解碼 | 輕量，適合嵌入式；傳輸層自己接在 DTLS 上 |
| minicbor | 2.3.1 | 2026-10-18 | CBOR payload | 整數鍵編碼，比 JSON 小。實際大小會在儀表板實測顯示 |

### 前端

| 技術 | 最新穩定版 | 發布日 | 用在哪 | 特色 |
|---|---|---|---|---|
| Leptos | 0.8.23 | 2026-10-31 | 儀表板 | Rust 編成 WASM；細粒度響應式，沒有虛擬 DOM。0.9.0-rc2 是預覽版，不採用 |
| Trunk | 0.22.2 | 2026-11-18 | WASM 打包 | 自動處理 wasm-bindgen、wasm-opt、Tailwind |
| Tailwind CSS | 4.3.5 | 2026-11-06 | 樣式 | v4 新引擎；設定寫在 CSS 裡，不需要 JS 設定檔 |
| wasm-bindgen | 0.2.130 | 2026-10-30 | Rust ↔ 瀏覽器 | — |
| web-sys | 0.3.107 | 2026-10-30 | Canvas 2D、`requestAnimationFrame`、EventSource | 直接呼叫瀏覽器 API，不經 JS 圖表庫 |

### 可觀測性

| 技術 | 最新穩定版 | 發布日 | 用在哪 | 特色 |
|---|---|---|---|---|
| tracing | 0.1.45 | 2026-12-14 | 結構化日誌 | — |
| opentelemetry／opentelemetry_sdk／opentelemetry-otlp | 0.33.1 | 2026-10-09 | traces、metrics（OTLP） | 廠商中立的標準，跨 Pi 與桌機串成同一條 trace |
| tracing-opentelemetry | 0.34.0 | 2026-09-23 | 把 tracing 的 span 接到 OpenTelemetry | — |

### 其他

| 技術 | 最新穩定版 | 發布日 | 用在哪 |
|---|---|---|---|
| rand_chacha／rand_core／libm | 0.10.0／0.10.1／0.2.16（Cargo.lock 實際值） | — | 固定種子的可重現亂數：ChaCha8 位元流，Poisson 取樣（Knuth 法）自己實作，指數函式用純 Rust 的 libm。**不用** `rand`／`rand_distr`，讓同種子在 Pi 與桌機逐位元相同（PLAN 第 5 節 #18） |
| serde／serde_json | 1.0.230／1.0.157 | 2026-12-08／2026-12-07 | HTTP API 的 JSON |
| cloudflared | 2026.12.0 | 2026-12-03 | Tunnel（QUIC）。桌機已安裝，實際裝的版本還沒查 |

## 2. DTLS 1.3 查證紀錄

規格第 5 節要求：選 crate 前先確認它真的支援 DTLS 1.3，不是只支援 1.2。

**結論：採用 `dimpl` 0.9.0。** 查證方式是讀 crates.io 上 0.9.0 版的官方 README 與 feature 清單（2026-12-15）。

| 查到的事實 | 對本專案的意義 |
|---|---|
| 提供四個建構子，其中 `Dtls::new_13` 明確指定 DTLS 1.3；另有 `new_12`、`new_12_psk`、`new_auto` | 用 `new_13`，不用 `new_auto`，連線不會被協商成 1.2 |
| DTLS 1.3 的加密套件：`TLS_AES_128_GCM_SHA256`、`TLS_AES_256_GCM_SHA384`、`TLS_CHACHA20_POLY1305_SHA256` | 全部是 AEAD |
| 金鑰交換 ECDHE（P-256／P-384）與 X25519；簽章 ECDSA P-256／P-384；不支援 RSA | 憑證用 ECDSA P-256 |
| PSK 只列在 DTLS 1.2 底下 | DTLS 1.3 走憑證，不走 PSK。規格寫「金鑰／PSK 由環境變數注入」，改成注入憑證金鑰與對端指紋 |
| 不做 PKI 驗證，握手時把對端憑證交給應用程式自己驗 | 自己做 SHA-256 指紋釘選 |
| 重播或視窗外的紀錄在內部丟棄 | 規格要求的 replay protection 內建 |
| 有 `rust-crypto` feature（純 Rust 加密）與預設的 `aws-lc-rs` | 用 `rust-crypto`：交叉編譯到 Pi 不需要 C 工具鏈 |
| MSRV 1.89，授權 MIT OR Apache-2.0 | — |
| 不支援 session resumption 與 renegotiation | 斷線後重新完整握手，本專案可接受 |

**還沒驗證、留到階段 2 第一件事：**

- 實際用 `Dtls::new_13` 完成雙向憑證握手並傳一筆資料
- 在 Pi 上執行
- 封包擷取確認協商結果是 DTLS 1.3

其他 DTLS 實作（`openssl`、`boring`、`wolfssl`、`webrtc-dtls`）沒有逐一查證是否支援 1.3，因為 dimpl 已符合需求而且是純 Rust。

## 3. 查詢方式

- Rust crate：crates.io API 的 `max_stable_version` 與 `updated_at`
- Rust、Tailwind、Trunk、Leptos、DuckDB、cloudflared：各自 GitHub repo 的 latest release
- 升版或加依賴時重查，並更新本表
