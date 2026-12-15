# 技術版本＋特色對照表

> 規格第 0 節與驗收清單要求的交付物。
> 目前狀態：**階段 3 完成（2026-12-15）。dimpl、coap-lite、minicbor（階段 2）與 sqlx、duckdb（階段 3）已實際使用並跑過。** 後端與前端版本是 `Cargo.lock` 與實際建置的值；尚未加入依賴的（cloudflared）仍是 2026-12-15 查 crates.io 與各專案 GitHub release 的查詢值。完成時回來補上「這一版新在哪」。

## 1. 版本表

「特色」欄只寫已確認的事實；標「待補」的是還沒讀該版 release notes，不先亂寫。

**已對照 Cargo.lock，版本與下表一致（實際值）：** Tokio 1.54.2、Axum 0.8.9、tower-http 0.7.1、governor 0.10.4、toml 1.2.3、tracing 0.1.45、serde 1.0.230、serde_json 1.0.157、Leptos 0.8.23、wasm-bindgen 0.2.130、web-sys 0.3.107。Rust 1.100.1、Trunk 0.22.2 為已安裝的實際版本。前端已建置確認：Tailwind 4.3.5（Trunk 建置輸出）、gloo-net 0.8.0。dimpl 0.9.0、coap-lite 0.13.3、minicbor 2.3.1 已加入並實際使用（階段 2）。sqlx 0.9.1、duckdb 1.20001.0 已加入並實際使用（階段 3）；dev-dependency tower 0.5.3。OpenTelemetry 系列 0.33.1／0.34.0 已加入並實際跑過（階段 4 基礎建設，匯出到自寫的最小 OTLP 接收器驗證）；cloudflared 尚未列入依賴，仍為查詢值。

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
| sqlx | 0.9.1（已使用） | 2026-11-18 | SQLite（WAL）實驗紀錄 | features：`runtime-tokio`、`sqlite-bundled`、`migrate`、`macros`；只用執行期 `sqlx::query`，`macros` 只為 `migrate!`；schema 在 `crates/controller/migrations/` |
| duckdb（crate） | 1.20001.0（已使用） | 2026-11-20 | 實驗分析、Parquet／CSV 匯出 | features：`bundled`、`parquet`。實際 DuckDB 版本 `SELECT version()` = v2.0.1；Parquet 靜態連結（`duckdb_extensions()` 顯示 `STATICALLY_LINKED`），連線關閉 extension 自動安裝與載入。controller release 執行檔 51.4 MB（加入前約 6.6 MB），release 冷編譯約 5 分 50 秒 |
| tower（dev） | 0.5.3 | — | controller 測試 | 只在 dev-dependencies，features：`util` |
| toml | 1.2.3 | 2026-11-25 | 設定檔 | TOML ＋ 環境變數覆寫 |
| rsa | 0.10.0（已使用） | 2026-11-08 | 後台登入：驗 Cloudflare Access 簽的 JWT（RS256） | 純 Rust（RustCrypto），`default-features = false`、只開 `std`＋`pkcs1v15`，只做驗簽不做解密與簽章；與已有的 sha2 0.11 同一個 RustCrypto 世代，不需要 C 工具鏈（不拉 ring／aws-lc），也不影響 simulator 的 aarch64-musl 靜態連結 |
| ureq | 3.6.0（已使用） | 2026-12-05 | 後台登入：抓 Cloudflare 的公鑰集（JWKS） | 同步、依賴少的 HTTP 客戶端，放在 `spawn_blocking` 裡跑，逾時 5 秒、快取一小時。TLS 用 `native-tls`（Windows 走 SChannel），不用預設的 rustls（會拉 aws-lc-rs，要 C 編譯器與 NASM）；只在 controller（桌機），Pi 的執行檔沒有它 |
| sysinfo | 0.40.5（已使用） | 2026-11-30 | 後台：桌機主機數值（CPU、記憶體、controller 自身 CPU／RSS、運行時間、cloudflared 有沒有在跑） | 跨平台（Windows x64、ARM64 筆電都能用）；只開 `system` feature（CPU、記憶體、行程），不拉 disk／network／component；背景專屬執行緒每 2 秒取樣，不佔 tokio 的 worker；不回傳主機名稱、路徑與命令列 |

### 通訊（裝置段）

| 技術 | 最新穩定版 | 發布日 | 用在哪 | 特色 |
|---|---|---|---|---|
| dimpl | 0.9.0（已使用，feature `rust-crypto`） | 2026-10-25 | DTLS 1.3 | 純 Rust、整個 crate 禁用 unsafe；Sans-IO 設計，自己掌握 UDP；內建重播防護（實測：每個 datagram 重送兩次只交付一次）。用 `rust-crypto` 所以 Pi 的 aarch64 musl 交叉編譯不需要 C 工具鏈 |
| coap-lite | 0.13.3（已使用） | 2025-05-10 | CoAP 訊息編解碼 | 只用 Packet 的編解碼，不用它的明文 UDP 傳輸；傳輸、重傳、重複偵測自己接在 DTLS 上 |
| minicbor | 2.3.1（已使用） | 2026-10-18 | CBOR payload | 整數鍵編碼。實測排隊上報 61–71 位元組，同一筆 JSON 約 360–371 位元組（約省 81%）；儀表板顯示實測值 |
| p256 | 0.14.0 | — | 產生與簽署 ECDSA P-256 自簽憑證 | 純 RustCrypto；dimpl 內建的產生器綁 aws-lc-rs，所以自己產生 |
| x509-cert | 0.3.1 | — | 組 X.509 自簽憑證 | 純 Rust，用 `builder` feature |
| sha2 | 0.11.3 | — | SHA-256 憑證指紋 | 指紋釘選的比對 |
| base64 | 0.23.1 | — | env 檔裡憑證與私鑰的編碼 | `SF_DTLS_CERT_B64`、`SF_DTLS_KEY_B64` |
| getrandom | 0.4.4 | — | CoAP Message ID 與 token 的亂數 | 純 Rust 呼叫作業系統亂數來源 |
| thiserror | 2.0.21 | — | 錯誤型別 | — |

上表階段 2 新增的依賴版本是根目錄 `Cargo.toml` 指定的值；`Cargo.lock` 實際解析的版本以該檔為準。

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
| tracing-subscriber | 0.3.24（Cargo.toml 指定） | — | 日誌輸出與 `EnvFilter` | simulator 與 controller 共用 |
| opentelemetry／opentelemetry_sdk／opentelemetry-otlp | 0.33.1（Cargo.lock 實際值） | 2026-10-09 | traces、metrics，經 OTLP HTTP／protobuf 匯出（`crates/link/src/telemetry.rs`） | 廠商中立的標準，跨 Pi 與桌機串成同一條 trace。**只用 `http-proto` ＋ 阻塞式 reqwest、不開 gRPC 與任何 TLS 後端**：不拉 tonic／prost／h2／ring，Windows x64 與 aarch64-musl 靜態連結都編得過（simulator 的 Pi 執行檔 2.60 → 4.27 MB）；批次匯出（span 佇列 512、批次 128、每 5 秒；metrics 每 10 秒），佇列滿了丟棄新 span，不阻塞主流程。**只有設了標準環境變數 `OTEL_EXPORTER_OTLP_ENDPOINT` 才啟用**，沒設時維持原本的 tracing 輸出 |
| tracing-opentelemetry | 0.34.0（Cargo.lock 實際值） | 2026-09-23 | 把 tracing 的 span 接到 OpenTelemetry | 現有的 `#[tracing::instrument]` 與 `tracing::info_span!` 直接變成 OTLP span；跨裝置用 W3C traceparent 的二進位形式（26 位元組）接成同一條 trace |

### 其他

| 技術 | 最新穩定版 | 發布日 | 用在哪 |
|---|---|---|---|
| rand_chacha／rand_core／libm | 0.10.0／0.10.1／0.2.16（Cargo.lock 實際值） | — | 固定種子的可重現亂數：ChaCha8 位元流，Poisson 取樣（Knuth 法）自己實作，指數函式用純 Rust 的 libm。**不用** `rand`／`rand_distr`，讓同種子在 Pi 與桌機逐位元相同（PLAN 第 5 節 #18） |
| serde／serde_json | 1.0.230／1.0.157 | 2026-12-08／2026-12-07 | HTTP API 的 JSON |
| cloudflared | 2026.12.0 | 2026-12-03 | Tunnel（QUIC）。桌機已安裝，實際裝的版本還沒查 |

## 2. DTLS 1.3 查證紀錄

規格第 5 節要求：選 crate 前先確認它真的支援 DTLS 1.3，不是只支援 1.2。

**結論：採用 `dimpl` 0.9.0，2026-12-15 已實際握手並驗證。**

### 2.1 文件層級查證（讀 crates.io 0.9.0 的官方 README 與 feature 清單）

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

### 2.2 實際驗證結果（2026-12-15）

測試裡夾一個 UDP 轉送器，錄下每個 datagram 後斷言：

| 驗證項目 | 結果 |
|---|---|
| ClientHello 的 `supported_versions` | 只有 `0xFEFC`（DTLS 1.3） |
| HelloRetryRequest 與 ServerHello 選的版本 | 都是 `0xFEFC` |
| 握手後的應用資料 | 都是 unified header（第一個位元組 `& 0xE0 == 0x20`） |
| 線上有沒有明文 | 整個過程找不到明文的路徑字串與 payload |
| DTLS 1.2 的 client | 連不上 |
| 指紋釘選 | client 或 server 任一邊釘錯指紋，握手失敗、上層收不到資料 |
| 重播 | 每個 datagram 重送兩次，也只交付一次 |

不降級的做法：只用 `Dtls::new_13`；關掉全部 DTLS 1.2 cipher suite；握手完成後再檢查協商版本。

兩個獨立行程（release 版，本機）實跑：握手成功，雙方回報 DTLS 1.3，`/api/health` 的 `sensor.transport` 有值。

**尚未驗證：**

- （已驗證，2026-12-15）在 Pi 上執行並連上桌機：DTLS 1.3；排隊上報 CBOR 73–79 位元組（同一筆 JSON 375–381，約省 80%）、回應 28–29 位元組；區網的 CoAP 往返約 7–12 ms
- （已驗證，2026-12-15）封包擷取：在 Pi 的網卡上擷取 29.8 秒、48 個 datagram（含一次完整的重新握手）：明文紀錄只有 ClientHello ×2（第二個帶 cookie）、HelloRetryRequest、ServerHello，`supported_versions` 提供與選定的都只有 `0xFEFC`；其餘全部是 unified header 的密文紀錄；明文的應用資料紀錄 0 筆；`sensors`、`queue`、`event`、`health` 等字串出現 0 次。Pi 上沒有 `tcpdump`，用 `deploy/pi/capture/sniff.py`（AF_PACKET）擷取、`pcap_check.py` 分析
- DTLS server 的阻斷服務風險已修正並測試（偽造來源的握手占滿名額；新舊連線並存時的封包分派；已通過 cookie 的握手池缺每個來源 IP 的上限）。殘留限制寫在 PLAN 階段 2

其他 DTLS 實作（`openssl`、`boring`、`wolfssl`、`webrtc-dtls`）沒有逐一查證是否支援 1.3，因為 dimpl 已符合需求而且是純 Rust。

## 3. 查詢方式

- Rust crate：crates.io API 的 `max_stable_version` 與 `updated_at`
- Rust、Tailwind、Trunk、Leptos、DuckDB、cloudflared：各自 GitHub repo 的 latest release
- 升版或加依賴時重查，並更新本表
