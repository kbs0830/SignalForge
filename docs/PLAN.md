# SignalForge 施工計畫

> 依據：[SPEC.md](SPEC.md)（最終規格 v6）。本檔記錄施工順序、每階段怎麼驗證、進度，以及規格沒寫死而在施工時補上的定案。
> 最後更新：2026-12-16（進度已對照 git 歷史補齊，見第 11 節；下面第 1 節各列保留當時的記述，與第 11 節衝突時以第 11 節為準。原 12-15 的記述：**後端改成車道模型**：每來向 1–3 條車道、左／直／右轉、許可式左轉，號誌仍是南北、東西兩時相，細節見定案 #42–#49；儀表板的畫面還沒跟上。**Tunnel 上線**：https://traffic.kbs0830.com 經 HTTP/3 對外，桌機開機常駐；**階段 3 完成並驗證**：批次實驗引擎、SQLite＋DuckDB、Parquet／CSV 匯出、管理 token 保護的實驗 API、儀表板「對照實驗」區塊；兩個情境智慧模式都優於固定模式（單一種子 20261222），同參數重跑結果相同。階段 2 的「拔網路線」實機斷線測試仍沒做。下一步是階段 4）
> **規格變更（使用者 2026-12-15 決定）**：單一號誌路口改成真實的高雄中正路交流道（兩個路口＋連接段），後端已完成，儀表板暫時是文字狀態頁、待重寫；SPEC.md 未改，詳見第 9 節。第 5 節 #42–#55 中與單一路口、車道數、左右轉有關的定案，被第 9 節取代。

## 1. 現況

| 項目 | 狀態 |
|---|---|
| 最終規格 v6 | 已入 repo（[SPEC.md](SPEC.md)） |
| 課程 PDF 核對 | 完成。評分比例與規格第 1 節一致；多出兩件事見下方 |
| 最新穩定版查詢 | 完成（2026-12-15），見 [TECH-VERSIONS.md](TECH-VERSIONS.md) |
| DTLS 1.3 可行性 | **已實測（本機與 Pi 實機）**：`dimpl` 0.9.0 的 `Dtls::new_13` 雙向憑證握手可用。Pi 到桌機：DTLS 1.3；排隊上報 CBOR 73–79 位元組（同一筆 JSON 375–381，約省 80%；**舊的單隊伍模型的數字**，車道模型的大小見定案 #46）、回應 28–29 位元組；區網的 CoAP 往返約 7–12 ms。封包擷取：在 Pi 的網卡上擷取 29.8 秒、48 個 datagram（含一次完整的重新握手）：明文紀錄只有 ClientHello ×2（第二個帶 cookie）、HelloRetryRequest、ServerHello，`supported_versions` 提供與選定的都只有 `0xFEFC`；其餘全部是 unified header 的密文紀錄；明文的應用資料紀錄 0 筆；`sensors`、`queue`、`event`、`health` 等字串出現 0 次 |
| 桌機開發工具鏈 | **已裝好並實際編譯通過**，見第 3.1 節 |
| 階段 1 後端 | 完成並驗證（階段 2 已把行程內鷹架換成 CoAP） |
| 階段 1 儀表板 | 完成並驗證（`crates/dashboard`，桌機與手機尺寸都實際開過） |
| 階段 2 程式 | **完成並驗證（本機）**：`crates/link`、`crates/simulator` 新增，controller 改收 CoAP，`scaffold.rs` 已刪除。測試共 192 個全過（shared 30、controller 51、link 75〔單元 46、CoAP 整合 17、DTLS 整合 12〕、simulator 7、dashboard 29），clippy `-D warnings` 無警告 |
| 階段 2 Pi 部署 | **完成並驗證**（2026-12-15）：`signalforge-simulator` 服務在 Pi 上執行、開機自動啟動，已連上桌機。在 Pi 上停掉服務後 5.8 秒 controller 判定感知離線（兩台機器各自的時鐘）；重新啟動後 0.7 秒握手完成、1.8 秒恢復在線，握手次數加一。連線中實體記憶體約 2.2 MB、CPU 約 0.4%；部署前後 `fr24feed` 都是 `connected`、`rx_connected: 1`，可用記憶體維持約 735 MB。桌機防火牆規則由使用者以管理員建立（UDP 5684 輸入、私人網路、只收同一區網），controller 以 `SF__COAP__BIND=0.0.0.0:5684` 啟動 |
| DTLS server 阻斷服務風險 | **已修正並測試**（三項）：偽造來源的握手占滿名額；新舊連線並存時的封包分派；已通過 cookie 的握手池沒有每個來源 IP 的上限。殘留限制見階段 2 |
| Pi 架構 | **已確認**：Raspberry Pi 3 Model B Rev 1.2，核心與使用者空間都是 aarch64，Debian 12，glibc 2.36，記憶體 906 MB（可用約 740 MB），UDP 5684 未占用，`fr24feed` 執行中且已連線（唯讀檢查，沒改任何東西） |
| 階段 3 | **完成並驗證**（2026-12-15）：新增 `crates/controller/src/experiment/{mod,batch,store,analysis,auth}.rs` 與 `crates/controller/migrations/0001_experiments.sql`。測試共 261 個全過（controller 101、shared 31、link 81〔單元 46、sf-keygen 6、CoAP 17、DTLS 12〕、simulator 7、dashboard 41），clippy `-D warnings` 無警告。實驗結果見階段 3 的驗證 |
| 階段 6（提前做） | **上線並驗證**（2026-12-15）：https://traffic.kbs0830.com 經 SignalForge 專用的 Cloudflare Tunnel（token 模式、獨立設定檔，不動 kbs0830 的 Cloudflared 服務）；開機常駐用兩個排程工作（S4U、一般權限）。剩：手機行動網路實測、限流與冷卻在外部實際觸發一次 |
| 車道模型（後端） | **完成並驗證（本機）**（2026-12-15）：`shared`（來向、轉向、車道、許可式左轉、到達率以每車道計）、`controller`（關鍵車道配時、批次實驗與 SQLite／Parquet／CSV 加來向車道轉向欄位、依轉向分的平均等待、`0002_lanes.sql`、外部訪客不顯示感知層區網位址）、`simulator`（設定）、CoAP 的 `QueueReport`／`HealthReport` 新欄位。測試：shared 49、controller 114、link 81、simulator 8、dashboard 41 全過，clippy 無警告。用 debug 版、別的埠（HTTP 18787、UDP 15684、獨立資料夾）實跑 controller＋simulator：DTLS 1.3 連上、`/api/state` 有車道資料、`/api/experiments/run` 無 token 回 401。**儀表板畫面尚未改**（只做到編得過、測試過）；Pi 上的 simulator 還沒更新；既有實驗紀錄是舊模型產生的，與車道模型的數字不可直接比較，要用新模型重跑 |
| 階段 4（OpenTelemetry） | **程式完成並本機驗證**（2026-12-15，見 §10.5、§10.7）：trace 與 metrics、`traceparent` 經 CBOR 跨裝置串成同一條（in-memory exporter 測試）。**沒做**：OTLP 後端實機接收、trace 截圖；Pi 上的 simulator 部署新版後的 Pi 數值也沒在實機看過 |
| 階段 5（CI） | **workflow 已入 repo**：`.github/workflows/ci.yml`（fmt／clippy／test、simulator 的 aarch64 musl、controller Windows x64、儀表板 WASM；產物上傳）。問題紀錄 #4 記錄 CI 對依賴套件開最佳化後該洪水測試通過。**沒查到紀錄**：最近一次 Actions 是否全綠、CI 產物在 Pi 上實際執行 |
| 階段 7 | **進行中**：講稿、分鏡、簡報大綱在 `docs/presentation/`；網頁簡報在 `crates/dashboard/slides/`、技術文件頁 `crates/dashboard/docs.html`；期末報告與簡報的產生腳本在 `tools/report/`。**未完成**：demo 影片（簡報裡仍是「待填」）、寄信 |

課程 PDF 比規格多出的兩件事：

1. **投影片也要在報告前一天（12/21）寄到老師信箱**，不只影片。規格只寫了影片。
2. 課程講的物聯網三層是「感知層、網路層、應用層」，而且要求**以網路層技術為主軸**。規格的三層叫「感知／運算／展示」。報告與投影片要用課程的說法對應，並把網路層（CoAP over DTLS 1.3、HTTP＋SSE、QUIC／HTTP/3）當主軸講，對照表已寫在 README。

## 2. 時程

今天 12/15（二），報告 12/22（二），可用 7 天。口頭報告佔 30%，講稿與影片從 12/18 起與施工平行，不壓到最後。

| 日期 | 目標 |
|---|---|
| 12/15（二） | 主文件、施工計畫、推上 GitHub；安裝工具鏈；階段 1 動工 |
| 12/16（三） | 階段 1 完成：狀態機、API、SSE、儀表板動畫在本機可操作 |
| 12/17（四） | 階段 2：CoAP over DTLS 1.3 ＋ CBOR 兩行程互通；階段 5：CI 產出 Pi 執行檔；Pi 部署、確認雷達共存 |
| 12/18（五） | 階段 3：實驗引擎、DuckDB、Parquet／CSV、對照圖。講稿與影片腳本開始 |
| 12/19（六） | 階段 4：OpenTelemetry；階段 6：Tunnel 上線、手機驗證、斷線測試 |
| 12/20（日） | 畫面與動畫收尾、驗收清單逐項過；錄 demo 影片、上字幕；投影片 |
| 12/21（一） | **影片與投影片寄老師**；筆電離線備援演練；全組彩排 |
| 12/22（二） | 現場報告（10:30，最後一組） |

## 3. 開工前置

### 3.1 桌機工具鏈（已完成，2026-12-15）

開工前檢查：`rustc`、`cargo`、`rustup`、`trunk`、`cmake` 都沒有，也沒有 Visual Studio／Build Tools。已有 `git`、`gh`、`cloudflared`、`duckdb` CLI、Node。現在已全部裝好，`擋住開工` 的狀態解除。

| 項目 | 結果 |
|---|---|
| Visual Studio Build Tools 2026，「使用 C++ 的桌面開發」 | 已裝，18.13 |
| Rustup | 已裝，1.29.3 |
| Rust stable | 1.100.1 |
| target | `wasm32-unknown-unknown`、`aarch64-unknown-linux-gnu` 已加；階段 2 實際用 `aarch64-unknown-linux-musl`（靜態連結，見第 5 節 #34） |
| Trunk | 0.22.2 |

注意：Claude Code 的 shell 裡 `cargo` 不在 PATH，要先補路徑，見 `.claude/skills/signalforge-dev/SKILL.md`。

### 3.2 之後各階段需要使用者處理的事

| 階段 | 事項 | 原因 |
|---|---|---|
| 2 | 開 Windows 防火牆 UDP 5684 入站 | 要管理員權限 |
| 2 | 提供 Pi 的 SSH 連線方式，確認可以部署 | Pi 上有 FR24 雷達，動之前先確認 |
| 2、3 | 設定環境變數：DTLS 金鑰路徑、對端憑證指紋、管理 token | 機密不經對話。金鑰由工具產生到 `secrets/`，不會印出來 |
| 6 | 在 Cloudflare 建立 Tunnel、綁 traffic.kbs0830.com | 憑證在 Cloudflare 後台 |
| 6 | 匯入工作排程器 XML | 要管理員權限 |
| 7 | 寄影片與投影片給老師 | 寄信前由使用者確認收件人與格式 |

## 4. 七個階段

每階段的「驗證」做完才算完成；回報格式固定為：做了什麼、如何驗證、剩什麼。

### 階段 1 — 狀態機 ＋ API ＋ SSE ＋ Leptos WASM 儀表板

- [x] workspace：`Cargo.toml`（resolver 3、Edition 2024、依賴版本集中在 `workspace.dependencies`）、release profile（LTO；WASM 另有 `wasm-release` profile 做體積最佳化）。`default-members` 不含 dashboard（它只編 WASM）。`rust-toolchain.toml` 已建立。wasm-opt 由 Trunk 在 release 建置時執行：WASM 由 2,410,937 降到 475,666 bytes，br 傳輸 193,708 bytes
- [x] `shared`：共用型別、模擬核心（Poisson 到達、逐台 FIFO、ChaCha8 固定種子）、感知節點邏輯、Pi↔controller 訊息、API 資料格式
- [x] `controller` 狀態機：純邏輯模組（`machine.rs`），由單一 Tokio task 擁有（`engine.rs`），指令走 channel
- [x] `controller` HTTP：除實驗以外的 API、SSE（state／event／health、防緩衝標頭）、每 IP 限流、救護車與情境 20 秒冷卻、serve 儀表板靜態檔（壓縮傳輸）。規格第 6 節的實驗相關 API 屬階段 3，未做
- [x] `dashboard`：Leptos CSR ＋ Tailwind v4；Canvas 2D 路口場景；tick 之間位置內插；數據卡、控制區、即時折線圖、連線狀態、救護車橫幅與方向箭頭、「系統特色」區塊；實測的推播延遲與幀率。25 個測試通過。實驗對照圖表屬階段 3，未做
- [x] 這階段還沒有 Pi：controller 內用行程內的模擬 task 餵資料當開發鷹架（`scaffold.rs`），**階段 2 接上 CoAP 後移除**，不留第二條資料路徑（階段 2 已刪除）

驗證（2026-12-15 後端實測結果）：
- [x] 狀態機單元測試：`shared` 20 個、`controller` 40 個通過。含「隨機亂按 20 萬秒不出現衝突綠燈」的安全不變量測試、同種子逐位元相同、號誌切法不改變到達序列、下行指令編號在任一邊重啟後不漏套用也不重複套用
- [x] `cargo clippy ... -D warnings` 無警告，`cargo fmt` 已跑
- [x] API 實際用 curl 打過：`/api/state`、`/api/stream`（SSE 具名事件 state／event／health，標頭 `Cache-Control: no-cache, no-transform` 與 `X-Accel-Buffering: no`）、`/api/health`、五支 `/api/control/*`。冷卻回 429＋`Retry-After: 20`；同一 IP 連打第 11 次起 429；帶 `CF-Connecting-IP` 的請求另計；`Accept-Encoding: br` 有壓縮
- [x] SSE 斷線重連實測：停掉 controller 後頁首變「重連中」、出現斷線橫幅、畫面停在最後一筆；重新啟動後自動回到「已連線」，不用重新整理
- [x] 瀏覽器實際開畫面（1440×900 與 375×812）：路口動畫、倒數、數據卡、控制區、折線圖、事件紀錄、救護車橫幅、冷卻提示都正常；手機無橫向溢出；主控台無錯誤
- [x] 動畫流暢度：桌機 Chromium（240 Hz 螢幕）連續 8 秒共 1920 幀，沒有任何一幀超過 12 ms；每幀繪製與更新 0.5–0.8 ms。同機 SSE 推播延遲 0–2 ms
- [ ] 尚未驗證：真實手機裝置、`prefers-reduced-motion`、跨網路的推播延遲與 HTTP/3（要等階段 6 經 Tunnel）

### 階段 2 — Pi 模擬器：CoAP over DTLS 1.3 ＋ CBOR

- [x] **先做最小握手**：兩個行程用 `dimpl` 的 `Dtls::new_13` 互通，雙向憑證可用，不需要回報阻礙
- [x] DTLS 傳輸（`crates/link`）：Tokio `UdpSocket` ＋ dimpl 0.9.0（`rust-crypto`，純 Rust）。ECDSA P-256 自簽憑證、雙向驗證、SHA-256 指紋釘選；金鑰與對端指紋由環境變數注入；`sf-keygen` 產生兩端的 env 檔到 `secrets/`
- [x] CoAP：`coap-lite` 0.13.3 只做編解碼；confirmable ＋ piggyback 回應；Content-Format `application/cbor`；事件與健康回報用 RFC 7252 退避重傳（2 秒起、每次加倍、最多重傳 4 次）；每秒排隊上報不重傳（第 5 節 #29）
- [x] 資源 `/sensors/queue`（每秒）、`/sensors/event`（即時）、`/sensors/health`（每 10 秒）；`crates/shared` 的 Pi↔controller 訊息改 CBOR（`minicbor` 2.3.1，整數鍵）
- [x] 下行：回應帶目前燈號、`desired_scenario`、`reset_command_id`；simulator 套用後回報 `applied_command_id`。救護車與情境切換的下行指令實測送到 simulator 並被套用
- [x] 上報帶 `seq` 與時間戳，controller 丟棄遲到封包
- [x] 離線判定與重連：simulator 連續 5 秒沒收到回應就重新握手；controller 端停掉 simulator 約 5 秒後儀表板顯示「感知離線」，重開自動恢復
- [x] `crates/simulator`：獨立執行檔 `signalforge-simulator`，模擬參數（種子、情境）由環境變數 `SF_SIM_*` 設定
- [x] controller：刪除行程內鷹架 `scaffold.rs`，新增 `coap.rs`；缺 DTLS 金鑰就直接結束，沒有任何後備路徑
- [x] 儀表板：系統特色第 03 項與健康狀態卡片顯示連線的實測值
- [x] 交叉編譯：`cargo build --release -p signalforge-simulator --target aarch64-unknown-linux-musl`（`.cargo/config.toml` 設 `linker = "rust-lld"`）從 Windows 直接產出 aarch64 靜態連結 ELF，約 2.6 MB，不需要 C 工具鏈
- [x] **Pi 部署**：執行檔、env 檔（root、600）、systemd unit 已裝到 Pi 並啟動（2026-12-15），部署前列過服務清單、確認 UDP 5684 沒人用，部署後雷達狀態不變；已連上桌機。步驟寫在 [deploy/pi/README.md](../deploy/pi/README.md)；unit 的上限：`Nice=10`、`CPUQuota=30%`、`LimitAS=128M`（Pi 的核心沒開 memory cgroup，`MemoryMax` 不生效，見第 5 節 #35）。**注意**：桌機的區網位址是 DHCP 給的，位址變了要改 Pi 上 env 檔的 `SF_SIM_SERVER` 並重啟服務
- [x] DTLS server 的阻斷服務風險（三項都已修正並測試）：(1) 新握手分成「尚未通過 cookie」（上限 128、存活 5 秒、每個來源 IP 最多 8 個）與「已通過 cookie」（上限 64、每個來源 IP 最多 4 個）兩個池子，滿了踢最舊的而不是拒絕新來的；(2) 新舊連線並存時，epoch 位元為 2 的紀錄兩條會話都給（dimpl 對解不開的紀錄只靜默丟棄，已讀原始碼確認），分派規則是純函式；(3) 已通過 cookie 的池子全域滿了優先踢占最多名額的來源。測試：300 個偽造來源灌握手時合法握手仍成功、既有連線不受影響；把 AEAD 上限調低強制 KeyUpdate 到 epoch 6，新握手並存時資料全部送達（改回舊規則這個測試會失敗）。**殘留限制**：能回應 cookie 且擁有很多不同 IP 的攻擊者仍可能填滿已通過 cookie 的池子；能偽造確切「IP:埠」的攻擊者可在 5 秒內占住該位址的新握手位置。兩者都只會造成連不上，不能解密或注入資料

驗證（2026-12-15 本機實測）：
- [x] DTLS 1.3 證據（測試裡夾一個 UDP 轉送器，錄下每個 datagram 後斷言）：ClientHello 的 `supported_versions` 只有 `0xFEFC`；HelloRetryRequest 與 ServerHello 選的都是 `0xFEFC`；握手後的應用資料都是 unified header（第一個位元組 `& 0xE0 == 0x20`）；整個過程找不到明文的路徑字串與 payload；DTLS 1.2 的 client 連不上；client 或 server 任一邊釘錯指紋都握手失敗、上層收不到資料；每個 datagram 重送兩次（重播）也只交付一次
- [x] 不降級的做法：只用 `Dtls::new_13`；關掉全部 DTLS 1.2 cipher suite；握手完成後再檢查協商版本；PSK 只支援 1.2，所以用憑證加指紋釘選
- [x] 兩個獨立行程實跑（release 版，本機）：握手成功，雙方回報 DTLS 1.3；`/api/health` 的 `sensor.transport` 有值。排隊上報 CBOR 61–71 位元組，同一筆用 JSON 約 360–371 位元組（約省 81%）；回應 27–28 位元組；本機 CoAP 往返約 0.2–0.3 ms
- [x] 恢復與順序：停掉 simulator 約 5 秒後顯示「感知離線」，重開後自動恢復、握手次數加一；先開 simulator 再開 controller 也能連上；controller 中途重啟，simulator 自動重新握手
- [x] 測試共 192 個全過（shared 30、controller 51、link 75〔單元 46、CoAP 整合 17、DTLS 整合 12〕、simulator 7、dashboard 29），clippy `-D warnings` 無警告
- [x] 儀表板在 1440×900 與 375×812 都實際看過，無橫向溢出
- [x] Pi 到桌機的實機連線（2026-12-15）：DTLS 1.3；排隊上報 CBOR 73–79 位元組（同一筆 JSON 375–381，約省 80%）、回應 28–29 位元組；區網的 CoAP 往返約 7–12 ms；儀表板顯示的對端是 Pi 的位址與憑證指紋
- [x] 實機離線與重連：在 Pi 上停掉服務後 5.8 秒 controller 判定感知離線（兩台機器各自的時鐘）；重新啟動後 0.7 秒握手完成、1.8 秒恢復在線，握手次數加一
- [x] 封包擷取（Pi 上沒有 `tcpdump`，改用 [deploy/pi/capture](../deploy/pi/capture) 的腳本以 AF_PACKET 擷取，不需安裝套件）：在 Pi 的網卡上擷取 29.8 秒、48 個 datagram（含一次完整的重新握手）：明文紀錄只有 ClientHello ×2（第二個帶 cookie）、HelloRetryRequest、ServerHello，`supported_versions` 提供與選定的都只有 `0xFEFC`；其餘全部是 unified header 的密文紀錄；明文的應用資料紀錄 0 筆；`sensors`、`queue`、`event`、`health` 等字串出現 0 次。擷取檔在 `captures/`（含區網位址，不進版控）
- [x] 執行檔在 Pi 上的資源用量、部署前後 FR24 雷達狀態不變
- [ ] **尚未驗證**：實際拔掉 Pi 網路的斷線測試（目前是用停掉服務來模擬）；桌機區網位址變動後的處理只寫了步驟、沒演練

### 階段 3 — 實驗引擎 ＋ DuckDB ＋ Parquet／CSV ＋ 對照圖

- [x] 批次引擎（`batch.rs`）：與即時模式同一份 `Intersection` 與 `Machine`，虛擬時鐘、不 sleep；每秒順序與即時模式的差別見第 5 節 #40
- [x] 同種子跑固定與智慧各一次（預設 600 秒，可設 60–3600 秒）；情境：尖峰不對稱、離峰均衡（突發壅塞回 400，不進穩態對照）
- [x] 指標：平均等待、等待分布、總通過、未駛離、最大排隊、救護車通過時間；百分位數用 DuckDB `quantile_cont`，Rust 端同樣的線性內插，兩邊交叉比對
- [x] 每秒時序與逐台紀錄寫 SQLite（WAL，`data/signalforge.db`，controller 重開後實驗仍在）；DuckDB 做分析並匯出 Parquet ＋ CSV（`data/experiments/<id>/`）。sqlx 0.9.1、duckdb 1.20001.0（實際 DuckDB v2.0.1，Parquet 靜態連結，連線關閉 extension 自動安裝與載入）
- [x] API：`POST /api/experiments/run`（管理 token 規則見第 5 節 #39）、`GET /api/experiments`（最新 200 筆，含 `run_enabled`）、`GET /api/experiments/{id}/export?format=csv|parquet&table=vehicles|ticks`
- [x] 儀表板「對照實驗」區塊：差異卡（標明越小／越大越好、改善／變差，變差照實顯示）、每項指標各自比例尺的對照長條圖、等待分布直方圖、未駛離車數、實測運算耗時、四個下載連結、以表格查看全部數字；系統特色第 08 項接最新實驗的實測值。WASM 574 KB

驗證（2026-12-15 實測，種子 20261222、600 秒、救護車每 120 秒、release 版）：
- [x] 同參數重跑，指標相同、CSV 逐位元組相同
- [x] Parquet 與 SQLite 筆數對得上（實驗 1）：vehicles 480＝480、ticks 1200＝1200；DuckDB CLI 讀 Parquet 算的平均等待 71.868／29.004 與 API 相同
- [x] 智慧模式沒有優勢的情境：**本次兩個情境智慧都比較好，沒有這種情況**。只跑了這一個種子，沒有挑種子
- [x] 儀表板 1440×900 與 375×812 實際看過，無橫向溢出、無主控台錯誤
- [x] 測試共 261 個全過、clippy `-D warnings` 無警告（細目見第 1 節）

實驗結果：

| 情境 | 模式 | 到達 | 通過 | 未駛離 | 平均等待（秒） | p90（秒） | 最大排隊 南北／東西 | 救護車平均通過秒數 |
|---|---|---|---|---|---|---|---|---|
| 尖峰不對稱 | 固定 | 236 | 182 | 54 | 71.9 | 153.9 | 58／6 | 11.5 |
| 尖峰不對稱 | 智慧 | 236 | 227 | 9 | 29.0 | 47.0 | 22／8 | 1.5 |
| 離峰均衡 | 固定 | 139 | 136 | 3 | 16.6 | 36.0 | 8／7 | 11.5 |
| 離峰均衡 | 智慧 | 139 | 138 | 1 | 10.5 | 20.3 | 6／6 | 3.25 |

- 分析：尖峰時固定模式南北向每 68 秒週期只有 30 秒綠燈，容量約 0.22 輛/秒，低於到達率 0.30，所以排隊持續成長；離峰兩向到達率 0.12 都在容量內，差距小很多
- 尖峰固定模式有 54 台未駛離，沒算進平均等待，所以它的平均等待其實是**低估**（不利於智慧的方向）
- 救護車：固定模式依定案 ★1 不給優先，所以通過時間長
- 實測耗時（release，一次 600 秒×兩模式）：批次模擬 0.17–0.27 ms、寫 SQLite 3–4 ms、DuckDB 分析與匯出 41–58 ms；倍速顯示實測值（百萬倍等級），規格的「最高 100 倍」照第 5 節 #16 以實測顯示
- controller release 執行檔 51.4 MB（加 DuckDB 前約 6.6 MB）；release 冷編譯約 5 分 50 秒。A14 ARM64 上編 DuckDB 未驗證。Pi 的 simulator 不受影響
- [ ] **尚未做**：多個種子的穩健性（目前只一個種子，若要做要全部照實列出）；實驗執行中即時號誌與 SSE 延遲是否受影響沒量；匯出端點沒有限流（公開唯讀）

### 階段 4 — OpenTelemetry 全鏈路追蹤

- [x] `tracing` ＋ OpenTelemetry（OTLP 匯出）；端點由環境變數設定（§10.5，沒設 `OTEL_EXPORTER_OTLP_ENDPOINT` 就不匯出）
- [x] trace（程式與測試完成，沒在 OTLP 後端實機看過）：CoAP 上報 → 狀態機決策 → SSE 推播。Pi 到 controller 之間用 CBOR 欄位帶 W3C trace context，讓跨裝置的 span 接成同一條
- [x] metrics：tick 耗時、SSE 訂閱數、CoAP 重傳次數、排隊長度（§10.5）

驗證：在 OTLP 後端看到一條從 Pi 到 controller 的 trace，截圖留給報告用。（要在桌機裝一個看 trace 的後端，裝之前先問使用者。）

### 階段 5 — GitHub Actions 交叉編譯

- [x] workflow（`.github/workflows/ci.yml`）：fmt、clippy、test；simulator 交叉編譯 Pi target；controller Windows x64；dashboard WASM；產物上傳
- [x] Pi 的 target：已確認 aarch64，用 `aarch64-unknown-linux-musl`（靜態連結）

驗證：Actions 通過；在 Pi 上實際執行 CI 產物。

### 階段 6 — Tunnel 上線

- [x] Tunnel 設定：Cloudflare 後台建立的 `signalforge` tunnel（token 模式），公開網址 `traffic.kbs0830.com → http://127.0.0.1:8787`；token 在 `secrets/tunnel.env`（不進版控）；連接器用 [deploy/tunnel/cloudflared.yml](../deploy/tunnel/cloudflared.yml) 指定設定檔，不讀 `~/.cloudflared/config.yml`、不裝成 Windows 服務
- [x] 常駐：[deploy/windows/run-signalforge.ps1](../deploy/windows/run-signalforge.ps1)（當掉 5 秒後重開，log 在 `data/logs/`）＋ [install-tasks.ps1](../deploy/windows/install-tasks.ps1)（兩個開機排程，使用者以管理員安裝）。更新 controller 前要先停 `SignalForge-Controller` 排程
- [x] 另開獨立 Tunnel，不動 kbs0830 正式站既有的設定：全程 `Cloudflared` 服務照常執行，kbs0830.com 回 200

驗證：
- [x] 桌機 Chrome 開外部網址：整頁與資源的 `nextHopProtocol` 都是 `h3`；alt-svc 為 `h3=":443"`。Tunnel 連到 Cloudflare 走 QUIC（台北、高雄機房各兩條），金鑰交換優先 X25519MLKEM768
- [x] SSE 經 Tunnel 沒被緩衝：4 秒內收到 4 筆 state；儀表板實測推播延遲約 144 ms（桌機經外部網址）
- [x] 經外部網址：實驗端點不帶 token 回 401；限流只對來自本機 cloudflared 的連線採信 `CF-Connecting-IP`（有測試）；匯出端點也走每 IP 限流
- [x] 常駐腳本：照排程方式（Windows PowerShell 5.1）實跑；強制結束 controller 後 5 秒自動重開；log 內沒有 token；安裝排程後重開也連上 Pi
- [ ] 手機用行動網路開網址
- [x] 外部網址實測：同時送 20 個控制請求，10 個 200、10 個 429，controller log 記到的是訪客公網 IP（不是 127.0.0.1）；連按兩次 reset，第一次 200 回到初始狀態、第二次 429 冷卻 20 秒。reset 維持公開（定案 #41）

### 階段 7 — 影片、講稿、投影片

- [ ] 約 1 分鐘 demo 影片腳本、錄製、上字幕
- [ ] 五人講稿（30 分鐘含影片 1 分鐘），特色逐項對應儀表板的「系統特色」區塊
- [ ] 投影片：三層對應（用課程的說法）、三種通訊、實驗表格與圖、技術延伸（規格第 11 節）
- [ ] 12/21 前寄出影片與投影片

## 5. 施工定案（規格沒寫死的部分）

以下是規格沒有明講、施工時需要一個答案的地方。標 ★ 的兩項會影響展示行為，請確認；其餘照這裡做，有意見再改。

| # | 議題 | 定案 | 理由 |
|---|---|---|---|
| ★1 | 固定模式要不要做救護車優先 | **不做**。固定模式是純傳統定時號誌（對照組），救護車照正常週期等綠燈；儀表板會明講「固定模式不提供優先」 | 規格第 9 節把「救護車通過時間」列為兩模式的對照指標，兩邊都優先就比不出差異 |
| ★2 | 行人時相插在哪 | **下一次時相切換的全紅之後**，不是等整個週期跑完 | 規格寫「下一週期」。固定模式一個週期 68 秒，按了要等一分鐘以上才看到，一分鐘的影片拍不進去 |
| 3 | 救護車在車陣裡怎麼通過 | 模擬核心把救護車排到該方向隊首（前車讓道），綠燈後駛離並經 `/sensors/event` 回報通過；controller 收到就提前結束優先時相，15 秒是上限 | 規格寫「15 秒或收到通過訊號」。若排在隊尾，前面超過 7 台車時 15 秒走不完 |
| 4 | 被中斷方向的補償綠燈 | 該方向下一個綠燈 = max(正常算出的秒數, 被中斷時剩餘秒數)，上限 60 | 規格只寫「補償」 |
| 5 | 狀態機放哪個 crate | 型別在 `shared`（WASM 也要用），轉移邏輯在 `controller` 的純模組，即時與批次共用 | 實驗與展示必須是同一份決策邏輯 |
| 6 | 全紅之後去哪 | 由狀態機內部欄位記錄，規格的 `SignalState` enum 不改 | — |
| 7 | 感知離線時號誌怎麼運作 | 智慧模式改用固定秒數繼續輪轉，儀表板標示「感知離線」；恢復後回到動態配時 | 號誌不能因為感測器斷線就停住；這是失效安全，不是技術降級 |
| 8 | DTLS 1.3 用憑證還是 PSK | 憑證（ECDSA P-256）＋雙向指紋釘選；曲線用 P-256。dimpl 不做 PKI 驗證，指紋自己比；重播防護是 dimpl 內建、永遠開啟 | dimpl 的 PSK 只支援 DTLS 1.2 |
| 9 | CoAP 函式庫 | `coap-lite` 只負責訊息編解碼，傳輸與重傳自己接在 dimpl 上 | 需要自己掌握 UDP 才能接 DTLS 1.3 |
| 10 | CBOR 函式庫 | `minicbor`（整數鍵，payload 精簡） | 維護活躍；payload 大小可以實測後顯示在儀表板 |
| 11 | SQLite 函式庫 | `sqlx`（async，搭配 `migrations/`） | 與 Tokio 一致 |
| 12 | DuckDB 怎麼讀到資料 | controller 把實驗資料寫進 DuckDB 再分析匯出；DuckDB 用 bundled 編譯，不在執行期下載 extension | 展示現場不依賴外網 |
| 13 | 推播延遲怎麼量 | 先用 `/api/health` 的伺服器時間估出瀏覽器與桌機的時鐘差，再算延遲 | 手機與桌機時鐘不同步，直接相減會得到假數字 |
| 14 | 限流用哪個 IP | 連線來自本機（cloudflared）時採信 `CF-Connecting-IP`，否則用連線位址 | 經 Tunnel 的請求在 controller 看起來全部來自本機 |
| 15 | 20 秒冷卻的範圍 | 全站共用，不是每 IP 各算；回 429 與 `Retry-After`，按鈕顯示倒數 | 目的是防展示被打亂，換一支手機就能繞過的冷卻沒有用 |
| 16 | 「批次加速最高 100 倍」 | 批次用虛擬時鐘全速跑，實際倍率以實測顯示 | 10 分鐘的模擬不需要刻意放慢 |
| 17 | 路由寫法 | Axum 0.8 寫成 `/api/experiments/{id}/export`，對外網址與規格相同 | 0.8 的路徑參數語法 |
| 18 | 亂數怎麼做 | 位元流用 `rand_chacha` 的 ChaCha8；Poisson 取樣自己實作（Knuth 法），指數函式用純 Rust 的 `libm`；**不用** `rand`／`rand_distr`。到達與隨機事件用不同亂數串流 | 同種子在 Pi、桌機逐位元相同，不受各平台 C 函式庫捨入差異影響；號誌怎麼切都不改變到達序列，是對照實驗的前提（有測試） |
| 19 | 提早結束綠燈的條件 | 本向清空時，要對向有車或有行人在等才結束；兩向都沒車就留在綠燈不空轉。`timing.early_end_requires_demand = false` 可改回規格字面行為 | 沒車時切換只是白白多一輪黃燈與全紅 |
| 20 | 救護車優先結束後的接續 | 若正常週期本來就輪到同一方向，直接接該方向綠燈，不多插一次黃燈與全紅 | 避免同方向綠燈被無意義地切斷 |
| 21 | 行人時相前後 | 行人時相結束後有 1 秒全紅才放行車輛；同一次車輛綠燈之間不連續給兩次行人時相 | 安全間隔；避免行人時相霸佔路口 |
| 22 | 下行指令防漏防重 | 下行指令用遞增編號＋雙方的 boot id；任一邊重啟後編號重新算，不會漏套用或重複套用（有測試） | Pi 或 controller 單邊重啟是常態，不能因此誤套 reset 或情境 |
| 23 | 實作現況對 ★ 的影響 | ★1、★2 已照預設實作；★1 可用 `timing.fixed_mode_ambulance_priority` 切換 | 使用者尚未確認，見第 7 節 |
| 24 | reset 與冷卻的關係 | reset 不清掉救護車與情境的冷卻，自己也受同一個全站冷卻（`limits.cooldown_s`） | 公開展示時防止先 reset 再繞過冷卻，以及連續 reset 一直清空模擬 |
| 25 | 限流 key 怎麼取 | 對 IPv6 取 /64 前綴，IPv4-mapped IPv6 轉回 IPv4，IPv4 不變 | IPv6 使用者通常握有整段 /64，用完整位址當 key，換位址就是新額度 |
| 26 | 金鑰與指紋怎麼注入 | 環境變數 `SF_DTLS_CERT_B64`、`SF_DTLS_KEY_B64`、`SF_DTLS_PEER_SHA256`；`sf-keygen` 產生兩端的 env 檔到 `secrets/`（不進版控）；兩個執行檔都支援 `--env-file <路徑>` 與 `SF_ENV_FILE` | 機密不進 repo、不經對話 |
| 27 | 模擬參數放哪 | 種子與情境移到 simulator，環境變數 `SF_SIM_SERVER`、`SF_SIM_SEED`、`SF_SIM_SCENARIO`；controller 的 `[sim]` 只留初始配時模式與期望情境。情境以 controller 為準：感知層連上或重連時若不一致，controller 經下行指令讓它改過來 | 車流由感知層產生；情境是展示的一部分，要有單一權威 |
| 28 | CoAP 訊息範圍 | 不做 separate response、Observe、block-wise；單一訊息上限 1100 位元組（實際訊息不到 100 位元組） | 訊息很小，不需要這些機制 |
| 29 | 重傳策略 | 每秒排隊上報用 CON 但**不重傳**（900 ms 內沒回應就放棄，下一秒有更新的一筆）；事件與健康回報用 RFC 7252 退避重傳（2 秒起、每次加倍、最多重傳 4 次）。同時在途的 CON 因此超過 RFC 預設的 NSTART=1，這是刻意的 | 過時的排隊數字重傳沒有意義；事件不能丟 |
| 30 | 重複偵測 | server 以（對端位址、Message ID）偵測重複，重傳的請求不重複處理、原樣重送上次的回應；對端重新握手後清掉快取 | 事件（救護車、行人）不能因重傳而處理兩次 |
| 31 | 斷線重連 | 感知層連續 5 秒沒收到回應就丟掉連線重新握手，重試間隔 1、2、4 秒、上限 5 秒；斷線期間節點照常 tick（節點自己會停止放行） | 對應規格的雙向 5 秒離線判定 |
| 32 | controller 的 CoAP 綁定 | 預設只綁 `127.0.0.1:5684`；要讓區網的 Pi 連進來改成 `0.0.0.0:5684`（環境變數 `SF__COAP__BIND`） | 預設不對區網開放 |
| 33 | 缺金鑰時 | controller 與 simulator 都直接結束，不留明文或降級後備 | 不做保底降級 |
| 34 | Pi 的執行檔怎麼編 | `aarch64-unknown-linux-musl` 靜態連結，linker 用 `rust-lld` | 不受 Pi 上 glibc 版本影響，不需要 C 工具鏈 |
| 35 | Pi 上的記憶體上限 | `LimitAS=128M`（位址空間硬上限），`MemoryMax=128M` 仍留著 | Pi 的核心預設沒有啟用 memory cgroup（`cgroup.controllers` 裡沒有 memory），`MemoryMax` 不會生效；啟用要改開機參數並重開機，會動到雷達，所以不做 |
| 36 | DTLS server 的握手名額 | 尚未通過 cookie：全域 128、每個來源 IP 8、存活 5 秒；已通過 cookie：全域 64、每個來源 IP 4。滿了踢最舊的（已通過 cookie 的池子優先踢占最多名額的來源） | 偽造來源的握手不能擋住合法握手；單一主機不能占滿名額 |
| 37 | 實驗的救護車與隨機事件 | 救護車用固定時刻表，預設每 120 秒一台、南北東西輪流（600 秒實驗為 t=120、240、360、480 共 4 台），兩模式完全相同；不放隨機行人與隨機救護車。`ambulance_every_s` 為 0 或 ≥10 | 對照實驗兩邊吃到完全相同的事件，差異只來自配時邏輯 |
| 38 | 實驗結束時還在排隊的車 | 列入逐台紀錄（沒有駛離時間），不算進等待統計，數量列為「未駛離」 | 照實顯示；這會讓排隊持續成長的一方（固定模式）平均等待被低估，不利於智慧模式的方向，不是美化 |
| 39 | 管理 token 規則 | `POST /api/experiments/run` 需 `Authorization: Bearer <管理 token>`；token 來自環境變數或 `--env-file` 的 `SF_ADMIN_TOKEN`；未設定或少於 32 字元時端點關閉（403）；錯 token 一律 401（常數時間比對）；同時只跑一個（409）；走每 IP 限流，不受 20 秒冷卻影響。`sf-keygen --admin-token` 產生，寫入 `secrets/controller.env`，不印值，已存在不動 | 規格要求實驗端點必須驗證或關閉；其餘控制端點展示期間不驗 token |
| 40 | 批次每秒順序與即時模式的差別 | 每秒順序：救護車時刻 → `sim.tick(綠燈方向)` → 救護車通過事件 → `machine.tick(排隊)`。與即時模式唯一差別：即時模式燈號經網路最多晚 1 秒到 Pi，批次在同一秒內交接；兩個模式在批次裡用同一種交接方式，比較仍公平 | 實驗與展示共用同一份決策邏輯；細節寫在 `batch.rs` 模組說明 |
| 41 | 重置模擬是否需要管理 token | 維持公開（使用者 2026-12-15 決定）：靠每 IP 限流（每分鐘 60、瞬間 10）與 20 秒全站冷卻；只有執行實驗需要 token |
| 42 | 規格的「綠燈每 2 秒放行 1 輛」怎麼解讀 | 解讀為**每條車道**每 2 秒 1 輛（每條車道 0.5 輛/秒）。每來向 `lanes_per_approach`（1–3，預設 2）條車道，一軸 = 2 × 這個數；2 條車道時一軸飽和放行 4 輛／2 秒（有測試）。號誌仍是南北、東西兩時相，不加保護左轉時相。行人時相是全紅專用時相，不處理右轉讓行人 | 真實路口是多車道並行放行，整軸單一隊伍每 2 秒 1 輛會讓容量被低估；規格的 2 秒是飽和車頭時距，本來就是每車道的數字 |
| 43 | 車道用途與轉向比例 | 車道 0 = 最內側。1 條：左／直／右共用；2 條：0＝左＋直、1＝直＋右；3 條：0＝左、1＝直、2＝直＋右。轉向比例 `[sim] turn_left`（0.20）、`turn_right`（0.15），其餘直行；載入設定時驗證（各 0–1、相加 < 1，車道 1–3）。每台到達的車：同軸兩個來向各 50%，直行在可走的車道中選隊伍較短的（同長選編號小的）。救護車停在該軸某來向（獨立亂數串流抽）的 0 號車道隊首，轉向一律直行 | 預設值取常見的市區路口比例；救護車在 0 號車道最前面，與舊模型「排到隊首」同義 |
| 44 | 許可式左轉 | 每條車道各自計時，隊首車依自己的間隔放行；綠燈剛亮第一輛仍等一個間隔。同軸對向來向的任何車道裡還有**直行或右轉**車在排隊時，左轉車的間隔改用 `[sim] left_turn_headway_s`（預設 4 秒），否則用一般的 2 秒；同一車道 FIFO，所以共用車道的隊首左轉車會擋住後面的直行車（預期行為）。判斷在每秒放行前一次做完，不受同秒車道處理順序影響 | 以最簡單、可測試的規則表達「左轉要等對向空檔」；不模擬對向車流的實際間隙 |
| 45 | 到達率以每車道計、亂數串流 | 情境的 `base_lambda()` 與 `surge_lambda` 改為**每條車道**的到達率，每軸實際到達率 = 它 × 每軸車道數（預設尖峰南北 0.30 × 4 = 1.2 輛/秒）。到達台數仍用串流 0、每秒南北東西各抽一次，**抽法與舊模型完全相同**（有測試：把每軸 λ 指定成舊值，同種子逐 tick 的到達台數與舊程式實跑的結果一致）；來向與轉向用新的串流 2（每台車抽兩次）、救護車停哪個來向用串流 3，都不擾動既有串流。車輛編號仍依到達順序 | 每條車道的飽和度與舊模型一樣；到達台數不變才能和之前的實驗種子對照 |
| 46 | CoAP 新欄位與大小（維持 DTLS 1.3＋CBOR，沒有 JSON 路徑） | `QueueReport` 新增（舊編號不動）：n16 `lanes_per_approach`、n17 `lane_queues`（每條車道的排隊台數，依 北、南、東、西 ×（車道 0…）攤平）、n18 `lane_heads`（每條車道前 8 台的轉向，2 位元一台打包成一個 16 位元整數）、n19 `departed`（這一秒駛離的車：`[來向, 車道, 轉向]` 的 3 元素陣列，都是小整數）；都用 `#[cbor(default)]`，沒有這些欄位的舊格式也解得開。`HealthReport` 新增 n6–n9：感知層實際的車道數、左轉／右轉比例（千分比整數）、左轉間隔。實測大小（`cargo test -p signalforge-shared 編碼大小 -- --nocapture`）：一般（2 車道，排隊短）CBOR 115 B／JSON 576 B；每道 6 台 133 B／611 B；飽和（2 車道、每道 200 台、4 台駛離）151 B／716 B；飽和（3 車道、每道 300 台、6 台駛離）191 B／849 B；上限測試要求 < 1000 B。（舊單隊伍模型：CBOR 73–79 B／JSON 375–381 B，見上方 DTLS 可行性那列，僅作歷史） | 儀表板要畫每條車道的車；仍遠小於單一訊息上限 1100 B |
| 47 | 智慧配時的「關鍵車道」 | `green = clamp(base + 關鍵車道台數 × per_vehicle_s, min, max)`；提前切換比較**對向軸的關鍵車道**台數是否 > `early_switch_queue`；本向清空（`queue == 0`）的判斷同樣用關鍵車道（關鍵車道為 0 即整軸為 0）。關鍵車道 = 該軸（兩個來向的所有車道）排最長的那條車道的台數。參數值（10、2、10–60、15）不變，固定配時不受影響。即時模式（`QueueReport::critical_lane_queues`）與批次實驗（`Intersection::critical_queues`）算的是同一個數字；`Machine::tick` 的型別沒變，吃的是這兩個數字。沒有車道資訊的舊格式上報退回整軸台數 | 綠燈要放光的是最長的那條車道，整軸總和會高估需求（車道越多越明顯） |
| 48 | 統計、實驗與資料表 | 每軸統計維持（每軸排隊 = 各車道加總）。`Departure` 與逐台紀錄加來向、車道、轉向；`ModeMetrics.avg_wait_by_turn` 加左／直／右的平均等待（只算已駛離的一般車輛）；`ExperimentSummary` 記錄 `lanes_per_approach`、`turn_left`、`turn_right`、`left_turn_headway_s`（舊紀錄沒有就是 `None`）。SQLite 用新的 `0002_lanes.sql`（`experiments` 加四欄、`experiment_vehicles` 加 `approach`、`lane`、`turn`，舊列是 NULL；0001 沒動）；DuckDB 與 Parquet／CSV 的 `vehicles` 在 `direction` 後面加 `approach`、`lane`、`turn`。批次實驗的車道與轉向設定來自 controller 的 `[sim]`，即時模式以感知層回報的為準（健康回報帶設定，不一致時 controller 記警告） | 舊實驗是單隊伍模型的結果，與新模型不可直接比較，要重跑 |
| 49 | 公開網址看不到感知層的區網位址 | `/api/health` 與 SSE 的 `health` 事件裡，`transport.peer` 對外部訪客顯示 `區網裝置`。判斷方式與限流相同：連線來自 loopback 且帶 `CF-Connecting-IP` 標頭 = 外部訪客；本機直接開（沒有該標頭）照常顯示。SSE 是每條連線各自判斷。有測試（HTTP、SSE、判斷函式） | 區網位址不該經 Tunnel 對外 |
| 50 | 即時車流設定 `POST /api/control/traffic` | 一次送整組、一起生效：`volume_pct` 50–200（間隔 25，乘在情境到達率上）、`turn_left_pct`／`turn_right_pct` 各 0–40 且相加 ≤ 70、`lanes_per_approach` 1–3、`random_pedestrians`（每秒機率 1/90）、`random_ambulances`（每秒機率 1/240，已有救護車事件時不產生）。不合法回 400 `invalid_request`，訊息具體（例如「左轉＋右轉不可超過 70%（目前 80%）」），且不吃冷卻。全站冷卻 20 秒（與情境、救護車、重置各自獨立），冷卻中 429 `cooldown` ＋ `retry_after_s`。型別在 `shared::traffic::TrafficSettings`（`LiveState.traffic_desired`＝按下去的）。事件紀錄寫「車流設定：流量 150%、左轉 25%、右轉 15%、每向 3 車道」（有開隨機事件再加「、隨機行人」等），類別沿用 `Scenario`（沒有新增 `EventKind`，免得儀表板的 match 不完整） | 規格第 5 節的互動控制；使用者 2026-12-15 要求畫面可控制項目更豐富 |
| 51 | 車流設定怎麼到 Pi、Pi 怎麼回報（維持 DTLS 1.3＋CBOR） | 用既有下行指令機制：`CommandKind::SetTraffic`（編號 3，內容就是 `TrafficSettings` 的 CBOR map），與 `SetScenario` 一樣只留最新一筆、Pi 確認前每筆回應都重送。Pi（`SensorNode`）套用後，在 `QueueReport` 新欄位 `traffic_applied`（編號 20，`#[cbor(default)]`，`Option`）回報**實際套用中**的設定，對應 `LiveState.traffic_applied`；舊版 Pi 沒有這個欄位就是 `None`。Pi 還沒套用前儀表板看到的 `traffic_applied` 仍是舊值。controller 若收過上報而沒帶 `traffic_applied`（舊版 Pi，不認得新指令、會讓整筆回應解不開），`traffic` 端點回 409 `sensor_outdated` 而不送指令；**部署順序：先更新 Pi 的模擬器，再更新 controller**（本次沒有部署 Pi）。感知層重啟時：使用者調過的設定補送（同情境），沒調過就採用 Pi 自己的設定當期望值。使用者調整後 `expected_sim`（只用於「與 controller `[sim]` 不同」的警告）同步更新，不誤報 | 不留 JSON 或明文路徑；舊欄位缺漏時能解碼（有測試） |
| 52 | 執行中改車道數：排隊車輛的重新分配 | `Intersection::set_lanes`：每個來向把所有排隊中的車依到達順序（車輛編號遞增）重新分到新車道，轉向不變；每台依新車道數的用途表（定案 #43 的 `allowed_lanes`）挑「可走車道裡目前最短、同長選編號小」的車道，與正常到達同一規則。等待中的救護車固定回 0 號車道隊首。每來向總排隊台數、累計統計（到達、通過、等待總和、最大排隊）、亂數串流都不動，既有車道保留放行計時、新車道從 0 起算。流量倍率只改 λ（`SimConfig.volume`，預設 1.0），轉向比例與隨機事件機率直接換掉設定值。車輛守恆、順序、用途、救護車位置都有測試 | 使用者要求「執行中改車道數，累計統計不歸零」 |
| 53 | 配時設定 `POST /api/control/timing` | `fixed_green_s` 15–60（間隔 5）、`smart_max_green_s` 30–90（間隔 10，且不得小於智慧的最短綠燈 `min_green_s`）。只在 controller 的狀態機生效：綠燈秒數本來就在時相開始時才計算，所以進行中的時相不變、**從下一個時相開始**。全站冷卻 20 秒（獨立計算）。`LiveState.timing` 顯示目前生效值 | 規格第 6 節的配時參數可調 |
| 54 | 模擬感知層斷線 `POST /api/control/sensor-outage` | 無 body。controller 在 `link` 的 DTLS server 加了「入口閘門」（`DtlsServer::inbound_gate`／`CoapServer::inbound_gate`，一個 `AtomicBool`）：閘門關著時 socket 收到的所有 datagram 在進入 DTLS 之前就丟掉（握手封包與資料封包一視同仁），不是在應用層裝作沒收到。持續 10 秒（`[limits] outage_s`），全站冷卻 60 秒（`outage_cooldown_s`，獨立計算，斷線中再按也是 429）；`LiveState.outage_left_s` 為剩餘秒數。實測：5 秒後 `sensor.online=false`，Pi 因連續 5 秒沒回應丟掉連線、重試握手（斷線期間被丟），結束後握手成功、`transport.handshakes` 加一。事件紀錄寫「模擬斷線開始」「模擬斷線結束」（類別 `Sensor`）。閘門的結束檢查在每秒 tick，最多晚 1 秒 | 展示規格第 5 節的 5 秒離線判定與自動重連 |
| 55 | 重置的範圍、冷卻露出、對照實驗 | `reset` 除了原有行為，也把車流設定恢復成設定檔 `[sim]` 的值（流量 100%、隨機事件關）並下行給 Pi（`Reset` 後接 `SetTraffic`），配時設定恢復成設定檔 `[timing]` 的 `fixed_green_s`／`max_green_s`（先改設定再重置狀態機，初始綠燈才用預設秒數）；重置後 `traffic_desired` 回預設、視為「沒調過」。`Cooldowns` 新增 `traffic_s`、`timing_s`、`outage_s`、`reset_s`（後者補上原本沒露出的重置冷卻），全部 `serde(default)`；`LiveState` 新增 `traffic_desired`、`traffic_applied`、`timing`、`outage_left_s`，也都 `serde(default)`。**對照實驗（`/api/experiments/run`）不受即時設定影響**：批次用設定檔 `[sim]` 的車道與轉向，`volume` 固定 1.0、隨機事件關（`experiment_sim_config`），所以調流量、轉向、車道、配時都不會改變實驗結果 | 實驗要可重現，不能被展示時的調整污染 |
| 56 | 智慧配時在過載時退不回來（2026-12-16 查出） | 正式站連跑數小時後下匝道排上千輛、各時相綠燈都只有最短綠燈。重現與原因（閉迴路模擬，同一套 `Machine`＋`coord::observe`＋`Interchange`）：車流 100% 穩態不會發生；**過載一陣子（150–200%、感知離線、重啟等）造成積壓後，三個時相佇列都 > 15**，舊規則「別的時相 > 15 就提前切換」讓每個時相只拿最短綠燈（約 10 秒），一輪約 42 秒（每時相 10 秒綠＋4 秒黃與全紅），下匝道一輪最多放 15 輛（3 車道 × 5 輛）≈ 0.36 輛/秒，剛好等於到達量，**放行量約等於到達量、佇列永遠退不掉**；另外連接段優先的時相綠燈強制給滿 60 秒又不能提早結束，佇列很短也佔著。修法：(1) 提前切換加條件「本時相需求已 ≤ `early_switch_queue`」，兩邊都擠就各自把照需求算好的綠燈（10＋2×需求，上限 `smart_max_green_s`）走完；(2) 連接段優先只決定順序與免被提前切換，綠燈秒數照公式算，清空了照樣提早結束。規格 6.2「對向排隊 > 15 提前切換」的原意是讓不擠的綠燈讓給很擠的，兩邊都擠時不適用，此為規格沒寫死的補充。100% 穩態結果幾乎不變（平均等待差 < 1 秒）；過載 200%×10 分鐘後，改善後智慧配時 2 小時內退不回（結束時還排 772 輛）→ 約 47 分鐘退回平常水準。測試：`experiment/overload.rs` | 規格只寫提前切換的條件，沒說兩邊都擠時怎麼辦；沒有這條件，智慧配時在過載時比固定配時還差。`early_switch_queue` 仍是設定值 |
| 57 | 倍速（1×／2×／4×／8×，2026-12-16） | **定義**：倍速 k 的意思是「每一步仍然代表模擬的 1 秒，但現實時間每 1000/k 毫秒走一步」。燈號秒數、排隊、等待時間、歷史曲線的 x 軸都是模擬秒，不變；只有現實時間過得快。**範圍是整條即時鏈路**：Pi 的 simulator 每 1000/k 毫秒跑一步並上報，controller 的引擎 tick 也每 1000/k 毫秒一步（號誌狀態機每個 tick 推進模擬 1 秒，不快的話燈號會與車流脫節），瀏覽器照 SSE 收到的狀態畫。**協定**：`ReportAck` 新增 CBOR 編號 5 的 `speed`（u8，同版本內往後加欄位，`PROTO_VER` 仍是 2）；controller **每一筆回應都帶**目前要的倍速，Pi 重連後第一筆回應就對齊，不需要另一套同步流程。只認 1、2、4、8，缺欄位（舊格式）或其他值解碼時一律當 1（`decode_ack`）。HTTP 側 `LiveState.speed`、`Health.controller.speed`（JSON，缺值預設 1）。**為什麼不違反規格**：裝置段仍然只有 CoAP over DTLS 1.3 ＋ CBOR，倍速只是回應裡多一個整數欄位；即時推播仍是 SSE；沒有 WebSocket、MQTT、明文或 JSON 路徑，也沒有降級。**端點**：`POST /api/control/speed`，body `{"speed": 1|2|4|8}`，其他值或壞 body 回 400 `invalid_request`。放在公開控制路由底下，與切換智慧／固定配時（`/api/control/mode`）**完全同一組保護**：每 IP 限流（預設瞬間 10 次、每分鐘 60 次）、後台鎖定時回 423；跟 mode 一樣沒有額外冷卻（測試以兩個獨立應用各連打 13 次、狀態碼序列完全相同來驗證）。`POST /api/admin/reset` 把倍速拉回 1×。**節拍**：simulator 收到的倍速與目前不同就換新的 interval，上報期限改為 `min(900 ms, 節拍 × 0.9)`（1×／2×／4×／8× ＝ 900／450／225／112.5 ms）；斷線時退回 1×，連上後以第一筆回應為準。計時器用 `MissedTickBehavior::Skip` 而不是 `Delay`：Windows 計時器解析度約 15 毫秒，`Delay` 每次晚到都順延後面全部，實測 8× 8 秒只走 57～58 步（理想 64），`Skip` 維持格線、實測 64 步。**維持現實時間的計時**：感知離線判定（5 秒沒上報）、控制冷卻（20 秒等）、救護車事件逾時（180 秒）、模擬斷線的 10 秒與冷卻、Pi 重連的 5 秒與退避、健康回報（每 10 現實秒，不是每 10 步）、Pi 主機取樣（每 10 秒）、引擎的健康狀態發布（每 5 現實秒）、uptime、推播延遲與幀率量測。**用模擬秒的**：號誌狀態機、兩路口協調、救護車優先的延遲進入計數、排隊歷史（以步計，容量 `history_len` ＝ 300 模擬秒）、事件裡的等待秒數。**限制**：Pi 節點「失聯 5 步後停止放行」是以步（模擬秒）計的，8× 時等於現實 0.6 秒；實際斷線時 simulator 在判定斷線前仍用舊倍速，判定後才退回 1×。儀表板的走勢圖標示「模擬近 3 分鐘」，8× 時對應現實約 23 秒；地圖動畫的時間縮放由動畫那邊接（`Sig::speed()`）。實驗（`/api/experiments*`）是批次，不受倍速影響 | 使用者：「倍速也很重要，發表時間沒有那麼多」；現場只有幾分鐘，要把整套真實系統加速 |
| 58 | 動線級時相：左轉專用時相與右轉箭頭（2026-12-16） | **來源與定位**：使用者指出現場（中正路交流道）有左轉專用時相；**時相順序與秒數沒有取得交通局的時制計畫，是模型假設**；**右轉箭頭與左轉時相重疊是本專題的設計，不是交通局方案的內容**。**放行單位從「來向」改成「動線」（來向 × 去向）**：`geo::MoveSet(u16)`，bit ＝ 來向編號 × 4 ＋ 去向編號；`PhaseDef { key, label, arms, moves, primary }`，`primary` 決定這個時相的需求與是否跳過，`moves − primary` 是搭便車的重疊動線。時相表依路口產生（W、E 用同一組輔助函式鏡像，不是兩份手抄表）：**現況 3 個**（`main` 外部主線全部＋被供車主線直行｜`left` 被供車主線左轉｜`side` 平面側車道＋下匝道），**改善後 4 個**（`main`｜`left` 左轉＋下匝道右轉＋平面側車道右轉｜`frontage`｜`off_ramp`）。鍵值穩定：`main`、`side`、`frontage`、`off_ramp` 沒改名，新增 `left`。右轉箭頭放在 `left` 的理由：這兩條右轉只待在路口的一個角落，跟左轉、跟外部主線既不交叉、也不匯入同一個出口；它跟被供車主線的直行匯入同一個出口，所以不能放在 `main`。**動線衝突表**（`geo::moves_conflict`，自己判斷的簡化幾何，沒有現場量測）：交叉或匯入同一個出口算衝突；同來向的動線分流不算；例外：下匝道右轉與平面側車道右轉各有右轉車道，匯入段在改善後加長（§9.2），視為匯入而不是衝突，由右轉匯入間隔處理。測試保證每個時相裡的動線兩兩不衝突（現況 `side` 例外：兩股同時放行本來就是現況的問題，交織衝突照舊計數），閉迴路與 1 萬秒隨機操作都檢查「任何時刻放行集合不衝突」。**Pi 端放行**：一條車道只有隊首車的（來向，去向）在放行集合裡才走，不在就擋住整條車道（混合車道被前車擋住）；「綠燈剛亮第一輛等一個間隔」改成以**車道是否有任何動線放行**判斷（車道一關就歸零），所以同來向別的動線先亮不會讓另一組車道免等；右轉在 `left` 時相放行時沿用該配置的右轉匯入間隔，改善後的行人觸動對 `left` 裡的右轉一樣有效。救護車進下游路口改排進「能走它去向的車道」隊首（E.Eb 的 0 號車道現在是左轉專用）。**線上格式**：`JunctionSignal.release`（CBOR 編號 1）從來向遮罩 `ArmSet`（u8）改成動線集合 `MoveSet`（u16，一個整數）；`PROTO_VER` 2 → **3**（不相容改版，版本不合沿用既有處理：丟棄、回 4.00、計數，有測試；版本 2 的封包被拒，沒有舊格式路徑）。仍是 CoAP over DTLS 1.3 ＋ CBOR。**固定配時**：`main`／`side`／`frontage`／`off_ramp` 用 `fixed_green_s`（30），`left` 用新設定 `fixed_left_green_s`（預設 **15 秒，模型假設**）；固定週期現況 87 秒、改善後 121 秒（原 68／102）；E 相對 W 的 `fixed_offset_s` 邏輯照舊（有測試，週期變了也成立）。**智慧配時**：時相需求只看 `primary` 動線所在的車道（混合車道整條算，`geo::primary_lanes`，即時引擎、批次實驗、模擬核心共用）；`left` 的需求＝左轉車道排隊，需求 0 就跳過（既有規則），搭便車的右轉不算需求；最短綠燈、提前切換、回堵感知、公平保護都對新時相表成立（有測試）。**連接段優先**：被供車來向跨兩個時相（直行在 `main`、左轉在 `left`）。規則：來向總排隊 ≥ 容量 × 60% 才啟動（沿用）；啟動後給「該來向關鍵車道較長的那個時相」，平手給 `main`。理由：左轉車道排滿會占用連接段儲車位，不能被餓死。**救護車**：改依路線實際要走的動線找時相（`geo::phase_of_move`；`coord::ambulance_phase_w`／`_e` 都改用它）：下匝道直行往平面道路 → 下匝道所在的時相（改善後是 `off_ramp`），東行 → `main`，E 的優先時相是 `main` 而不是左轉專用時相。`geo::phase_of_arm` 保留，語意是「第一個以這個來向為主要動線的時相」，只剩測試使用。**畫面用的燈頭**：`geo::heads(junction, layout)` 把一個來向裡「在哪些時相放行」相同的動線分成一組，每組一個燈頭 `HeadDef { arm, kind: Round｜LeftArrow｜RightArrow, moves, lanes }`；`geo::head_aspect` 回 綠／黃／紅（黃＝正要結束的時相裡的動線；行人、全紅、別的時相＝紅）。例：改善後 W 的下匝道有一個圓形燈頭（直行平面道路）與一個右轉箭頭燈頭（往西，`left` 時相時前者紅、後者綠）；Wb 有圓形（直行）與左轉箭頭。混合車道（平面側車道 L2、下匝道 L1）會同時列在兩個燈頭的 `lanes`。**API**：`/api/geometry` 的 `PhaseView` 加 `moves` 與 `primary`（`[{arm, dest}]`，舊欄位 `arms` 保留）；`release_mask`、`PhaseDef.arms`、`PhaseView.arms`、`IntersectionState.release`（來向遮罩）保留給儀表板，語意變成「有任何動線放行的來向」（`left` 時相會同時亮 Wb、平面側車道、下匝道；畫箭頭請改用 `heads`／`head_aspect`）。**行為變化與測試**：時相數 2／3 → 3／4，所有相關測試改成新期望值；v/c 驗算公式的週期改用實際各時相綠燈加黃燈全紅（現況 87、改善後 121 秒）；過載恢復與一小時不發散兩個回歸測試的門檻改成新模型的實測，見 §9.10。 | 使用者直接點名的缺陷：左轉與對向直行的衝突原本完全沒模擬，畫面上左轉車直接穿過對向直行車流。**這個改動讓同樣的到達率下系統明顯更擠**（§9.10），到達率沒有調整，是否要重新校準由使用者決定 |

## 6. 風險

| 風險 | 對策 |
|---|---|
| 工具鏈未裝，Build Tools 要管理員 | 已解除（第 3.1 節，2026-12-15） |
| dimpl 的 DTLS 1.3 雙向憑證 | **已解決**：本機握手與測試證據齊全（階段 2 驗證）。仍待：在 Pi 上執行、`tcpdump` 實機擷取 |
| DTLS server 的阻斷服務風險 | **已修正**（偽造來源占滿名額、新舊連線並存的分派、已通過 cookie 的池子缺每 IP 上限）。殘留：擁有很多真實 IP 的攻擊者、能偽造確切 IP:埠的攻擊者仍能讓握手失敗，不能解密或注入 |
| DuckDB 首次從原始碼編譯很久 | 實測（桌機）：controller release 冷編譯約 5 分 50 秒，執行檔 51.4 MB。CI 加快取。A14 ARM64 上編 DuckDB 未驗證 |
| Pi 可能是 32 位元系統 | **已解決**：確認為 aarch64（Debian 12），CI target 用 `aarch64-unknown-linux-musl` |
| 公開網址被亂按 | 限流、冷卻、reset |
| 報告當天家裡網路或桌機出狀況 | 筆電可獨立跑 controller ＋ simulator；影片墊底 |
| 口頭報告佔 30% 卻排在最後 | 12/18 起講稿與影片腳本與施工平行 |

## 7. 待使用者確認

1. ~~Pi 展示方式~~：**定案留家**，經 Tunnel 展示，不做筆電備援（使用者 2026-12-15：「不用備援」）。
2. **固定模式不做救護車優先**（第 5 節 ★1）。
3. **行人時相插在下一次時相切換**（第 5 節 ★2）。
4. ~~12/22 的報告時段~~：**10:30，最後一組**（使用者 2026-12-15）。
5. 老師信箱與影片格式，寄出前再確認一次。

## 8. 驗收

驗收清單在規格第 15 節，共 14 項。各項在對應階段的「驗證」完成後回到規格勾選，12/20 逐項過一次。


## 9. 規格變更：中正路交流道（2026-12-15）

使用者決定把「單一號誌路口」改成真實的高雄中正路交流道，盡量 1:1。**SPEC.md 不改**，這裡是唯一紀錄。
參考來源：高雄市政府交通局公開的「中正路交流道改善構想與設計」構想圖（臉書貼文圖，北在上方）與其文字說明（中山高速公路高架、中正一路從底下穿過；北來向有平面側車道與下匝道兩股車；調查：下匝道約 60% 右轉進中正一路，平面側車道南向約 75% 要左偏直行上國道；兩股車在路口前交織；改善：彩色標線、分隔島、增加右轉匯入長度、斜坡道行人觸動號誌、號誌分流時相）。範圍：西側路口 W（主角，照圖細做）、東側路口 E（鏡像簡化），兩者之間是中正一路在高速公路底下的連接段；最西邊的體育場路路口當邊界不建模。設計與程式：`shared::geo`（資料表）、`shared::sim::Interchange`、`controller::machine`／`coord`、`controller::experiment`。

### 9.1 從圖上讀出的幾何（車道數與用途；全部是資料表 `geo.rs`，不寫死在邏輯裡）

車道 0＝行車方向的最左邊。**圖的解析度只夠看出大致的車道數與箭頭種類，下表的車道數與每車道用途是我的判斷值（標 ※）**，不是逐線量測。

| 路口 | 來向 | 車道 | 圖上依據／判斷 |
|---|---|---|---|
| W | Eb 中正一路東行（從西，外部） | 4：L0–L2 直行；L3 直行＋右轉（往南） | 圖左下方東行側約 4–5 條車道，有直行與右轉箭頭 ※ |
| W | Wb 中正一路西行（從連接段） | 3：L0 左轉（往南）；L1、L2 直行 | 西行側約 3 條車道 ※；左轉往武營路／三多路 |
| W | Frontage 平面側車道（從北，南行） | 3：L0 直行上國道；L1 上國道＋武營路；L2 武營路＋右轉中正一路 | 圖中線段：綠＝上國道（靠東）、藍＝三多路、紅＝右轉；3 條 ※ |
| W | OffRamp 下匝道（從北，南行，靠高速公路） | 3：L0 武營路；L1 武營路＋右轉；L2 右轉 | 右轉車道在最靠西側（緊鄰平面側車道 L0，即交織處）；3 條 ※ |
| E | Eb（從連接段） | 3：L0 左轉（往北）；L1、L2 直行 | 把 W 轉 180 度鏡像 ※ |
| E | Wb（從東，外部） | 4：L0–L2 直行；L3 直行＋右轉（往北） | 同上 ※ |
| E | Frontage（從南，北行） | 3：L0 上國道；L1 上國道＋北行平面；L2 北行平面＋右轉（往東） | 鏡像 ※ |
| E | OffRamp（從南，北行） | 3：L0 北行平面；L1 北行平面＋右轉；L2 右轉 | 鏡像 ※ |

去向（Dest）：West／East＝往中正一路西／東駛離（W 的 East 與 E 的 West 是進連接段）；Surface＝平面道路（W＝武營路／三多路往南；E＝東側便道往北）；OnRamp＝直行上國道。

看不清楚而自己判斷的部分：
1. 各來向車道數（見上，※）。
2. **下匝道的左轉**：交通局說明沒提、圖上彩色導引線也沒有左轉線，所以**不開放**（下匝道只有右轉與直行）。
3. 西側便道南段圖上看不出單行或雙向，照單行南向處理；W 的南邊出口（武營路、上匝道）視為不會堵的出口，不建車道。
4. 平面側車道除了上國道（75%）以外，剩下的 25% 我切成直行武營路 20%、右轉中正一路 5%（預設 75／20／5，`frontage_rest_right_share = 0.2`）。
5. 中正一路東行、西行的「轉向」只做通往南／北的那一支（東行右轉、西行左轉），比例 15%（`eb_turn_share`）；不做往北的東行左轉。
6. 東側路口 E 是鏡像簡化：沒有斜坡道與行人觸動；E 的兩股匝道車流用與 W 相同的 60%／75%。
7. 連接段：兩路口間圖上約 60–70 公尺，行駛時間 8 秒（約 30 km/h）、每車道儲車量 9 台（66 m ÷ 7 m/台）、東行西行各 3 車道（容量 27 台）。**占用＝連接段上行駛中的車＋下游被供車來向（E.Eb／W.Wb）的排隊**；占用滿了，上游通往連接段的車（W.Eb 往東、E.Wb 往西）在停止線等（車道 FIFO，隊首被擋整條擋）。固定與智慧一樣會回堵。

### 9.2 兩種配置與交織／匯入建模（`layout`，即時可切、也是實驗參數）

放行：每條車道各自計時，車道亮起（該車道有任何動線放行）後第一輛要等一個間隔，基本間隔 2 秒（`discharge_headway_s`）；隊首車的動線不在放行集合裡就不能走（定案 #58）。
- **before（現況）**：下匝道與平面側車道同一時相、沒有分隔島。
  - 右轉匯入：往中正一路的右轉（下匝道右轉、平面側車道右轉）基本間隔 3 秒（`right_merge_headway_before_s`，匯入段短）。
  - 交織：交織動線＝（下匝道右轉）與（平面側車道直行上國道）。某條交織動線的隊首車，若**另一個來向**也還有交織動線的車在排隊，放行間隔取 max(基本間隔, 4 秒)（`weave_headway_s`）。
  - **交織衝突次數**（事故風險代理指標）：同一秒內兩個來向各有一台交織動線的車駛離，計 1 次。
- **after（改善後）**：實體分隔島＋分流時相（平面側車道一個時相、下匝道一個時相），平面側車道與下匝道的**直行與交織動線**各自一個時相，所以交織衝突結構上為 0（有測試）；兩條右轉另外在左轉專用時相以右轉箭頭搭便車放行（定案 #58），不含交織動線，不改變這個結論；匯入段加長，右轉間隔恢復 2 秒（`right_merge_headway_after_s`）。
- 這些數字的理由：2 秒＝規格的飽和車頭時距；3 秒是「匯入段短、右轉要找空檔」的簡單加成；4 秒＝交織時兩股互讓的簡單加成。都是**可解釋的假設值，不是校準值**，沒有實測資料支持，報告時要這樣講。
- 行人觸動（只在 W）：before＝既有的行人時相（W 全紅 `pedestrian_s`＝15 秒，下次時相切換後插入）；after＝按下後立刻讓 W 的兩條右轉動線（下匝道右轉、平面側車道右轉）停 `ped_hold_s`＝12 秒，路口其他動線照常（行人按鈕與隨機行人共用同一個入口；已在停止中再按視為受理）。

### 9.3 多時相號誌與兩路口協調

- `SignalState` 改成多時相：`Green/Yellow{phase,remaining}`、`AllRed`、`Pedestrian`、`Ambulance{phase}`；時相是資料表 `geo::phases(junction, layout)`，放行單位是動線（定案 #58）：before 3 時相（P0 `main` 中正一路直行｜P1 `left` 左轉專用｜P2 `side` 平面側車道＋下匝道）、after 4 時相（P0 `main`｜P1 `left` 左轉專用＋右轉箭頭｜P2 `frontage` 平面側車道｜P3 `off_ramp` 下匝道）。W、E 各一台 `Machine`；Pi 只收 `JunctionSignal{state, release, ped_hold_s}`（`release`＝目前放行的動線集合 `MoveSet`，controller 依 layout 算好，Pi 不需要知道時相表；`PROTO_VER` 3）。切換 layout 時兩台狀態機重建並回初始。
- **固定配時**：每時相 `fixed_green_s`（預設 30；左轉專用時相用 `fixed_left_green_s`，預設 15，模型假設）＋黃 3＋全紅 1，輪轉；E 相對 W 晚 `fixed_offset_s`（預設 10 秒，約連接段行駛時間，0–60／5）：重置、切模式、切 layout 時 E 的初始狀態快轉到對應位置；offset 之後被改時，在 W 下一次回到 P0 綠燈起點時才對齊 E（不在中途跳位）。
- **智慧配時**（兩路口協調，公式沿用 #47）：時相需求＝該時相主要動線所在車道（混合車道整條算）裡排最長的車道台數；綠燈＝clamp(10＋需求×2, 最短 10, `smart_max_green_s`)；
  - **需求為 0 的時相跳過**（不給綠燈也不給黃燈）；全部為 0 時留在目前綠燈。
  - **回堵感知**：連接段占用 ≥ 容量時，隊首要進連接段的車道不計需求；綠燈中有效需求為 0 且別的時相有需求 → 滿最短綠燈後提早結束。
  - **連接段優先**：被連接段供車的來向（W.Wb、E.Eb）排隊 ≥ 連接段容量的 60%（`link_priority_ratio`），下一個綠燈優先給它所在時相（這個來向跨 `main` 與 `left`，給關鍵車道較長的那個，平手給 `main`；定案 #58）、不被提前切換（綠燈秒數照需求算、清空照樣提早結束，見定案 #56）。我加了公平保護：被跳過的時相下一輪一定補上，免得被餓死（有測試）。
  - 別的時相需求 > 15、**本時相需求已 ≤ 15**、且滿最短綠燈 → 提前切換（沿用，但加了「本時相已不擠」的條件，見定案 #56）。
- 狀態機推廣後，既有的規則（#2 行人時相、#4 補償、#7 離線退固定秒數、#20 接續、#21 全紅間隔）都保留，測試移植成多時相版，另有 1 萬秒隨機安全不變量測試。
- 兩路口的協調邏輯在 `coord::observe`（輸入兩路口＋連接段，輸出兩個 `Obs`），即時引擎與批次實驗共用同一個函式。

### 9.4 到達率與 v/c

到達率是「每進入點、每條車道」的值，實際率＝它 × 該來向車道數 × 流量倍率；每秒固定順序抽 6 次 Poisson（W.Eb、W.Frontage、W.OffRamp、E.Wb、E.Frontage、E.OffRamp，串流 0）；路線（去向，含通過連接段後在下游路口的去向）在到達當下一次抽完（串流 2，每台抽 2 個數），所以號誌怎麼切都不影響到達序列（有測試）。

| 進入點（輛/秒/車道） | peak_asymmetric | off_peak_balanced | surge |
|---|---|---|---|
| W.OffRamp 下匝道 | 0.12 | 0.05 | 60 秒內 0.30，之後回尖峰值 |
| W.Frontage 平面側車道 | 0.10 | 0.045 | 同尖峰 |
| W.Eb | 0.10 | 0.05 | 同尖峰 |
| E.Wb | 0.10 | 0.05 | 同尖峰 |
| E.OffRamp | 0.06 | 0.04 | 同尖峰 |
| E.Frontage | 0.05 | 0.035 | 同尖峰 |

定法（**先依 v/c 目標定、不為了讓智慧模式好看去調**）：固定配時每時相綠 30 秒、週期（before 2 時相）68 秒；一條車道一個週期放行 `floor(30/間隔)` 輛（2 秒 15、3 秒 10、4 秒 7）。關鍵車道 v/c＝每週期到達 ÷ 每週期放行：
- 尖峰 before：關鍵車道（平面側車道上國道）v/c＝**1.093**（7.65 輛 ÷ 7）；下匝道右轉車道 1.049 → 落在目標 1.0–1.15（交織動線在兩股都有車時放行 7 輛／週期）。
- 離峰 before：**0.492**（目標約 0.5）。
- 尖峰 after（3 時相週期 102 秒）：0.765。
- **加入左轉專用時相後（定案 #58）上面三個數字都變了**：固定週期現況 87 秒、改善後 121 秒（左轉專用綠燈 15 秒），同樣的到達率下 v/c 變成：尖峰 before **1.40**、離峰 before **0.63**、尖峰 after **0.91**（`驗算_*` 測試，公式不變、週期改用實際各時相綠燈加黃燈全紅）。到達率沒有重新校準；「尖峰 before 落在目標 1.0–1.15」這個設計目標已經不成立，由使用者決定要不要重新定到達率。
- 這是公式算的（測試：`驗算`），實測由 sim 的最短隊伍選車道決定，不完全平均分攤；公式用 15 輛（2 秒）而不是舊估計的 14，差 1 輛。
- surge 對應「南向下匝道暴增」：W.OffRamp 每車道 0.30。
- **容量上限與車流量倍率**（2026-12-16 用 `geo`／`sim` 的參數算，每臂依車道用途做 Hall 條件檢查）：尖峰 100% 時，西側各臂需要的綠燈時間比例：before 東行 0.20、西行 0.29、平面側車道 0.45、下匝道 0.43；after 東行 0.20、西行 0.29、平面側車道 0.23、下匝道 0.24。固定配時 v/c：before 平面側車道 1.02、下匝道 0.98；after 西行 0.98（西行直行只有 2 條車道，連接段供車的 85% 要走這兩條）、其餘 ≤ 0.82。關鍵流量比總和 Y：before 0.74、after 0.75，小於最長綠週期（128／192 秒）可用的 0.94，所以**100% 時最佳控制下不過飽和**；但 Y 乘上倍率超過 0.94 就過飽和（約 124–127%）。儀表板倍率可調到 200%，125% 以上不論怎麼配時佇列都會一直長（實測持續 125% 一小時，智慧配時結束時仍排 490–624 輛）。

### 9.5 救護車

`direction` 沿用兩個值當路線：`north_south`＝W.OffRamp 0 號車道隊首、直行武營路（Surface）；`east_west`＝W.Eb 0 號車道隊首→W 直行→連接段→E.Eb 0 號車道隊首→E 直行。救護車不受連接段容量與放行間隔限制。智慧模式逐路口優先：W 立即請求對應時相（依救護車實際要走的動線找：north_south＝下匝道直行往平面道路所在的時相，before 是 `side`、after 是 `off_ramp`；east_west＝`main`）；east_west 在 W 通過（`is_final=false`）後延遲 `max(0, link_travel_s−4)` 秒對 E 的 `main` 請求，讓它到達時已是綠燈；最後一個路口通過才算完成。固定模式不優先（沿用 ★1）。`last_ambulance_transit_s` 現在是各路口等燈秒數的加總。

### 9.6 即時控制與設定

`POST /api/control/traffic`（整組送、一起生效；驗證、20 秒全站冷卻、限流、409 `sensor_outdated` 都沿用 #50、#51）：`volume_pct`（50–200／25）、`offramp_right_pct`（0–100，預設 60）、`frontage_onramp_pct`（0–100，預設 75）、`layout`（`before`／`after`，預設 `after`）、`random_pedestrians`、`random_ambulances`。拿掉 `lanes_per_approach` 與左右轉比例。`POST /api/control/timing`：`fixed_green_s`（15–60／5）、`smart_max_green_s`（30–90／10）、`fixed_offset_s`（0–60／5）。`mode`、`scenario`、`ambulance`、`pedestrian`、`sensor-outage`、`reset` 作用在整座交流道；reset 同樣把 layout 回設定檔預設。`GET /api/geometry`：兩個路口的來向、車道數、每車道去向、兩種 layout 的時相、連接段參數、路線類別標籤。`LiveState` 改成 `intersections: [W, E]` ＋ `link` ＋ `weaving_conflicts` ＋ 共用欄位；排隊歷史是兩個路口各自的總排隊（`HistoryPoint{tick,w,e}`）。設定檔參數見 `config/signalforge.toml` 的 `[timing]`、`[sim]`。

### 9.7 CoAP 版本與大小（維持 DTLS 1.3＋CBOR，沒有 JSON 路徑）

不相容改版，協定版本 `PROTO_VER = 2`，欄位 `proto_ver` 用 CBOR map 編號 23（舊格式的編號 0 是 `boot_id`，可能剛好是 2，所以不用 0）。所有收訊息都走 `wire::decode_report／ack／event／health`：先掃頂層 map 取版本（沒有該欄位＝版本 0＝舊格式），不是 2 就回 `UnsupportedVersion`，**不嘗試解碼內容、不會解成錯誤資料**；controller 端記 `warn`、`SensorHealth.reports_version_rejected` 加一並回 4.00；Pi 端對舊 controller 的回應同樣 warn 並丟棄。有測試（手工造舊版、版本 0／1／3／255、未來格式都被拒；正確版本往返）。
一個感知節點（Pi）模擬整座交流道：上報兩個路口各一份（每來向每車道台數、每車道前 8 台去向〔2 位元一台打包〕、這一秒駛離〔[來向, 車道, 去向]〕、累計到達／通過／等待／最大排隊）＋連接段兩方向（行駛中、占用、滿載累計秒數）＋交織衝突累計＋實際套用設定；下行兩個路口各自的 `JunctionSignal`＋指令。實測大小：

| 內容 | CBOR | 同內容 JSON |
|---|---|---|
| QueueReport 一般（尖峰、after、跑到第 300 秒，W 排隊 140、E 排隊 65） | 188 B（第 200–600 秒 400 筆：最小 169、平均 185、最大 226） | 981 B |
| QueueReport 飽和（26 條車道全部排 300 台以上且去向各異、每路口每秒駛離 7 台、累計值取最大、救護車在場、設定全開） | **422 B**（上限 1100） | 1765 B |
| ReportAck（一筆指令） | 62 B | 314 B |

實跑（debug、本機）：上報 CBOR 154 B 對 JSON 837 B，ack 53 B，RTT 約 0.9 ms（本機）。

### 9.8 實驗指標改版

整座交流道一起跑，請求加 `layout`（預設 `after`）；`ExperimentSummary.model`：舊紀錄 `"intersection"`、新紀錄 `"interchange"`，並記 layout、車流與配時設定、連接段參數。舊紀錄（#1–#4）保留可讀（新欄位為 NULL／預設）。指標：每台車在各停止線排隊秒數的總和（平均／p50／p90／p99／最大／直方圖，只算已駛離的一般車，未駛離列數量）、每路口最大排隊、**連接段滿載秒數**（兩方向）、**交織衝突次數**、各路線（12 種 `RouteClass`）平均等待、救護車。新 migration `0003_interchange.sql`（0001、0002 沒動；因 SQLite 不能放寬 NOT NULL／CHECK，ticks 與 vehicles 用重建資料表，舊列原封複製）；DuckDB／Parquet／CSV 匯出加對應欄位。
- 實驗**不放行人按鈕**（行人處理本身就是 before／after 的差異來源，放進去會混淆）；救護車固定時刻表（每 120 秒一台，兩條路線輪流，600 秒共 4 台）。實驗用的配時取設定檔值（固定 30、智慧上限 60、offset 10）；`ExperimentRequest` 尚未開放調這些欄位。
- 實測（debug、seed 20261222、600 秒；每格是 固定／智慧；數字照實，沒有挑種子、沒有調參數）：
  **注意（2026-12-16）**：這是加入左轉專用時相（定案 #58）之前的結果，待重跑；數字是舊時相表（現況 2 個、改善後 3 個）下的實測，新模型的第一份數字見定案 #58。

| 指標 | peak／before | peak／after | off_peak／after |
|---|---|---|---|
| 到達／駛離／未駛離 | 1104／1053／51 ‧ 1104／1070／34 | 1104／1015／89 ‧ 1104／1044／60 | 569／537／32 ‧ 569／545／24 |
| 平均等待（秒） | 26.24／19.21 | 40.66／29.37 | 29.57／20.37 |
| p50 | 21／18 | 40／28 | 28／19 |
| p90 | 57.8／39.0 | 73／57 | 66／38 |
| p99 | 119.5／56 | 119／77 | 73.6／58.1 |
| 最大 | 130／63 | 147／90 | 80／94 |
| 每路口最大排隊 W／E | 59／28 ‧ 49／28 | 78／52 ‧ 67／38 | 34／25 ‧ 26／26 |
| 連接段滿載秒 東行／西行 | 0／0 ‧ 0／2 | 0／68 ‧ 10／0 | 0／0 ‧ 0／0 |
| 交織衝突 | 78／78 | 0／0 | 0／0 |
| 救護車平均／最長（秒） | 12.0／34 ‧ 3.0／4 | 41.0／68 ‧ 4.0／4 | 41.0／68 ‧ 1.75／4 |

  各路線平均等待（秒）：before 固定下 w_frontage_on_ramp（平面側車道上國道）81.85、智慧 30.3；after 固定 32.85、智慧 27.02。批次耗時：模擬 21–25 ms、寫 SQLite 13–21 ms、DuckDB 分析與匯出約 0.4–0.5 秒。
- **照實的結論**：
  1. 智慧配時在三組實驗的平均、p90、p99 都優於固定；例外：before 的 w_eb 路線智慧（24.35 秒）比固定（16.02 秒）慢，離峰的最大等待智慧（94 秒）高於固定（80 秒）。
  2. **after 並非全面優於 before**：同一個種子下，after 的平均等待（固定 40.66、智慧 29.37）比 before（26.24、19.21）更長。after 贏的是**交織衝突 78 → 0**，以及平面側車道上國道這條路線（固定 81.85 → 32.85 秒）；原因推測是 3 時相週期較長（102 秒對 68 秒），但這只是推論，沒有另做實驗驗證。報告不能寫「改善後等待更短」，要寫「消除交織衝突、特定路線明顯改善，但在這組車流與固定 30 秒配時下整體平均等待變長」。
  3. before 兩個模式交織衝突都是 78 只是終值巧合（累計曲線不同）。
  4. ~~只有一個種子~~ → 已做多種子，見下方「多種子重跑」。上面單一種子的「平面側車道上國道 81.85 → 32.85」是該種子的極端值，不要再引用。

#### 多種子重跑（2026-12-15，主 session；**修正智慧配時之前**）

> **注意（2026-12-16）**：這是加入左轉專用時相（定案 #58）之前的結果，待重跑；數字是舊時相表（現況 2 個、改善後 3 個）下的實測，新模型的第一份數字見定案 #58。

`4defd77` 的 controller（release），600 秒，種子 **20261222–20261226 連續五個**（事先固定、沒有挑），救護車每 120 秒。原始結果：`docs/experiments/interchange-multiseed-2026-12-15.json`（同一種子重跑與工人回報的數字完全相同，可重現）。每格是 5 種子平均［最小–最大］，順序：before 固定｜before 智慧｜after 固定｜after 智慧。

| 指標 | 尖峰不對稱 | 離峰均衡 |
|---|---|---|
| 平均等待（秒） | 24.9［23–26］｜20.5［18–23］｜41.5［38–46］｜32.2［29–36］ | 14.7［13–16］｜11.5［10–13］｜31.4［29–35］｜20.1［19–21］ |
| p90（秒） | 52.5｜42.4｜75.6｜62.4 | 34.4｜23.3｜66.2｜38.0 |
| 最大等待（秒） | 110.6｜73.4｜134.0｜98.2 | 41.8｜43.2｜89.6｜71.8 |
| 未駛離（台） | 56.2｜48.4｜87.8｜67.2 | 10.2｜11.0｜30.8｜20.4 |
| 交織衝突（次） | 81.0［77–87］｜86.4［78–91］｜**0**｜**0** | 32.6｜36.2｜**0**｜**0** |
| 救護車平均（秒） | 12.0｜2.9｜41.0｜3.0 | 12.0｜2.4｜41.0｜2.0 |
| 西側路口最大排隊（台） | 58.8｜51.2｜79.4｜71.0 | 20.0｜17.4｜33.8｜26.6 |
| 連接段滿載秒（兩向合計） | 0｜5.4［0–25］｜56.0［0–212］｜26.4［8–67］ | 0｜0｜0｜0 |

尖峰各路線平均等待（秒，5 種子平均；before 固定／智慧 → after 固定／智慧）：西側平面側車道上國道 48.5／29.4 → 31.8／29.4；西側下匝道右轉中正一路 45.4／28.9 → 37.8／34.1；其餘十條路線 after 都比 before 長；中正一路東行（西側進入）before 智慧 22.1 比固定 16.1 慢。

#### 2026-12-16 修正智慧配時後重跑

> **注意（2026-12-16）**：這是加入左轉專用時相（定案 #58）之前的結果，待重跑；數字是舊時相表（現況 2 個、改善後 3 個）下的實測，新模型的第一份數字見定案 #58。

修正內容見定案 #56 與問題紀錄 #26。重跑條件與上表相同（600 秒、種子 20261222–20261226、救護車每 120 秒、兩種情境 × 兩種配置，在正式站執行；重跑前先呼叫重置端點清掉積壓的約 1,800 輛），實驗 id 25–44（同一組設定取 id 最大者）。原始結果：`docs/experiments/interchange-multiseed-2026-12-16.json`；所有彙整數字由 `python3 tools/experiments/summarize.py` 從這份 JSON 算出（`--compare` 可與 12-15 版逐格比對）。格式同上：5 種子平均［最小–最大］，順序：before 固定｜before 智慧｜after 固定｜after 智慧。

| 指標 | 尖峰不對稱 | 離峰均衡 |
|---|---|---|
| 平均等待（秒） | 24.9［23–26］｜20.5［18–23］｜41.5［38–46］｜**32.0**［29–36］ | 14.7［13–16］｜11.5［10–13］｜31.4［29–35］｜20.1［19–21］ |
| p90（秒） | 52.5｜42.4｜75.6｜**62.2** | 34.4｜23.3｜66.2｜38.0 |
| 最大等待（秒） | 110.6｜73.4｜134.0｜**99.0** | 41.8｜43.2｜89.6｜71.8 |
| 未駛離（台） | 56.2｜48.4｜87.8｜**66.2** | 10.2｜11.0｜30.8｜20.4 |
| 交織衝突（次） | 81.0［77–87］｜86.4［78–91］｜**0**｜**0** | 32.6［27–38］｜36.2［32–39］｜**0**｜**0** |
| 救護車平均（秒） | 12.0｜2.9｜41.0｜3.0 | 12.0｜2.4｜41.0｜2.0 |
| 西側路口最大排隊（台） | 58.8｜51.2｜79.4｜**70.8** | 20.0｜17.4｜33.8｜26.6 |
| 連接段滿載秒（兩向合計） | 0｜5.4［0–25］｜56.0［0–212］｜**23.0**［0–67］ | 0｜0｜0｜0 |

**哪些格變了**：表中 8 格（2 情境 × 改善前後 × 固定智慧）的 5 種子平均裡，只有「尖峰、改善後、智慧配時」這一格的數字動了，而且只在其中 3 個種子：20261222 的智慧平均等待 29.4 → 28.5 秒、20261223 的 31.7 → 32.0、20261226 的 30.5 → 30.4；5 種子平均 32.2 → 32.0（範圍 29–36 沒變），p90 62.4 → 62.2、最大等待 98.2 → 99.0、未駛離 67.2 → 66.2、西側最大排隊 71.0 → 70.8、連接段滿載 26.4［8–67］→ 23.0［0–67］。其餘 7 格的平均等待與 12-15 相同（逐種子比對：20 次實驗、40 個結果裡，平均等待有變的只有上述 3 個）（`summarize.py --compare` 只標出這一格）。尖峰改善後的逐路線等待也有微小差異（西側平面側車道上國道智慧 29.4 → 29.0 秒、西側下匝道右轉智慧 34.1 → 34.5 秒）。

**為什麼只有一格變**：（推論，沒有逐項隔離驗證）修正的是「兩邊都擠時不提前切換」「連接段優先不強制給滿綠燈」，這些條件只在多個時相同時過載、或連接段優先觸發時才改變決策；600 秒實驗從空路口開始，大部分格子不會進入這些條件，只有尖峰改善後（三時相、最擠）的智慧配時偶爾碰到，所以只有這一格的決策序列有差異。**600 秒實驗從空路口開始，看不到「積壓後退不回來」這個缺陷**，所以 12-15 的 600 秒結果在缺陷存在時也是對的，不是被缺陷污染的數字；缺陷要靠過載後恢復與長時間的測試才看得到（問題紀錄 #26）。

> **注意（2026-12-16）**：這是加入左轉專用時相（定案 #58）之前的結果，待重跑；數字是舊時相表（現況 2 個、改善後 3 個）下的實測，新模型的第一份數字見定案 #58。

**3600 秒對照**（同一套設定，用 `cargo test -p signalforge-controller 長時間對照 -- --ignored --nocapture` 實際跑出，原樣輸出存於 `docs/experiments/overload-longrun-2026-12-16.txt`；5 種子平均，固定／智慧，結束佇列＝結束時兩路口總排隊）：

| 情境・配置 | 時長 | 平均等待（秒） | p90（秒） | 結束佇列（台） | 未駛離（台） |
|---|---|---|---|---|---|
| 尖峰・改善前 | 600 | 24.9／20.5 | 52.5／42.4 | 56.2／38.2 | 56.2／48.4 |
| 尖峰・改善前 | 3600 | 48.1／22.8 | 152.0／45.8 | 137.8／41.0 | 137.8／46.8 |
| 尖峰・改善後 | 600 | 41.5／32.0 | 75.6／62.2 | 87.8／61.4 | 87.8／66.2 |
| 尖峰・改善後 | 3600 | 56.0／34.2 | 118.4／64.4 | 106.8／56.6 | 126.4／68.2 |
| 離峰・改善前 | 600 | 14.7／11.5 | 34.4／23.3 | 10.2／8.4 | 10.2／11.0 |
| 離峰・改善前 | 3600 | 15.1／11.4 | 35.4／23.2 | 12.8／10.2 | 12.8／13.0 |
| 離峰・改善後 | 600 | 31.4／20.1 | 66.2／38.0 | 30.8／18.2 | 30.8／20.4 |
| 離峰・改善後 | 3600 | 33.1／21.0 | 67.0／41.5 | 21.8／14.0 | 24.8／15.0 |

3600 秒的 600 秒列與上面的多種子表一致（交叉驗證）。重點：尖峰時固定配時隨時間惡化（改善前 24.9 → 48.1 秒、結束佇列 138 台；改善後 41.5 → 56.0 秒），智慧配時尖峰改善前 20.5 → 22.8、改善後 32.0 → 34.2 秒，沒有發散；離峰兩者都穩定。過載後恢復的測試（`過載後智慧配時退得回來_現況與改善後都是`，200% 流量 10 分鐘再回 100%，門檻改善前 3600 秒、改善後 5400 秒）通過，但它通過時不印出恢復秒數，所以**這次沒有新的恢復時間實測值**；問題紀錄 #26 的 47 分鐘與 25 分鐘是修正當時的紀錄。

**照實的結論（以多種子為準；數字是 12-15 修正前的版本，方向與 12-16 重跑一致，只有尖峰改善後智慧一格差 0.2 秒，以 12-16 為準）**：
1. **智慧配時 vs 固定配時**：20 組（2 情境 × 2 配置 × 5 種子）智慧的平均等待**全部**比固定短；救護車平均 2–3 秒對固定的 12／41 秒。例外：離峰 before 的最大等待智慧略高（43.2 對 41.8），before 的中正一路東行路線智慧較慢。
2. **改善後（after）vs 改善前（before）**：交織衝突 **10／10 組全部歸零**；交織的兩條路線（西側平面側車道上國道、西側下匝道右轉）在固定配時下等待縮短（48.5 → 31.8、45.4 → 37.8 秒）。但**整體平均等待 20／20 組都是 after 較長**（尖峰固定 24.9 → 41.5、智慧 20.5 → 32.0；12-15 修正前是 32.2）。推測原因是分流後多一個時相、週期從 68 秒變 102 秒，這是推論，沒有另做實驗驗證。
3. 報告說法：改善方案的效果是**消除交織衝突（安全）並縮短交織路線的等待**，代價是其他方向等待變長；**不能說「改善後整體等待更短」**。智慧配時可以說在兩種配置、兩種情境下都穩定優於固定配時。

### 9.9 儀表板與驗證現況

- 儀表板**暫時簡化成文字狀態頁**（顯示連線、tick、模式、情境、layout、感知層與傳輸、兩路口時相與剩餘秒數、每來向排隊、連接段占用、交織衝突、救護車、推播延遲），標明「儀表板重寫中」；刪除了舊的 scene、draw、lanegeo、ui、experiment、exp_fmt、chart、gfx；保留 net、perf、anim、link_fmt。控制按鈕與實驗區塊暫時沒有（後端端點都在）。**公開網址上的畫面因此是簡化版，重寫前不要拿去展示。**
- 驗證：fmt、clippy（四個 crate＋dashboard wasm32，`-D warnings`）無警告；測試 shared 87、controller 152、link 46＋6＋17＋11、simulator 5＋3、dashboard 8。
- **DTLS 洪水測試**：工人回報 `dtls_interop` 的「偽造來源的 ClientHello 洪水」逾時失敗，當時有多個工人同時編譯。2026-12-15 主 session 在負載較低時重跑：改版前（`0f751e3`）與目前版本都是 12/12 通過，判定為高負載下的時序敏感，不是程式錯誤。CI 若遇到再處理。
- 實跑（debug、埠 18787／15684、scratchpad 資料夾）：DTLS 1.3 連上；traffic 切 layout（before↔after）、timing、兩種救護車、行人都成功；停掉 simulator 再開後自動重連（握手次數 1→2）。

### 9.10 動線級時相之後的第一份實驗數字（2026-12-16，Claude 子代理，**待主 session 以正式流程重跑**）

來源：`experiment::overload::左轉專用時相對照表`（`cargo test -p signalforge-controller --bin signalforge-controller 左轉專用時相對照表 -- --nocapture`，批次程式路徑 `run_batch`，不經 HTTP；debug 版）。條件：種子 20261222–20261226 連續五個（事先固定、沒有挑）、每次 600 秒、救護車每 120 秒、預設配時（`fixed_left_green_s = 15`）、沒有調任何參數。每格是 **固定／智慧** 的 5 種子平均。「最大排隊」＝兩個路口總排隊在 600 秒內的最大值；「左轉等待」＝被供車來向左轉車（W.Wb、E.Eb 的 0 號車道）在該路口停止線的平均等待（括號是每次實驗的左轉車台數）；「`left` 被跳過」＝每次 `main` 綠燈結束後，下一個綠燈不是 `left` 的比例（兩個路口合計）；「`left` 占用」＝`left` 的綠燈與黃燈秒數占總秒數的比例。

| 情境・配置 | 平均等待（秒） | p90（秒） | 最大排隊（台） | 通過量（台） | 交織衝突（次） | 左轉等待（秒）（台數） | `left` 被跳過 | `left` 占用 |
|---|---|---|---|---|---|---|---|---|
| 尖峰・現況 | 50.4／41.7 | 108.4／87.0 | 156.8／125.8 | 937／971 | 80.2／85.0 | 27.0／26.1（56／53） | 0%／33.9% | 21.0%／17.4% |
| 尖峰・改善後 | 54.9／45.9 | 115.5／93.6 | 154.6／125.6 | 927／967 | 0／0 | 32.3／40.4（47／48） | 0%／34.9% | 15.0%／14.6% |
| 離峰・現況 | 26.5／18.6 | 53.2／36.8 | 50.4／35.6 | 529／533 | 38.6／40.2 | 21.0／18.5（27／27） | 0%／49.1% | 21.0%／18.1% |
| 離峰・改善後 | 36.9／26.4 | 83.5／55.7 | 56.4／43.0 | 506／527 | 0／0 | 22.7／25.5（25／27） | 0%／44.7% | 15.0%／14.8% |

照實的觀察（沒有逐項隔離驗證的標 (?)）：
1. **整體比加入左轉專用時相之前慢很多**。對照 §9.8 的 12-16 重跑（舊時相表，平均等待 固定／智慧）：尖峰現況 24.9／20.5 → 50.4／41.7，尖峰改善後 41.5／32.0 → 54.9／45.9，離峰現況 14.7／11.5 → 26.5／18.6，離峰改善後 31.4／20.1 → 36.9／26.4。(?) 原因推測：左轉專用時相讓固定週期多了 19 秒（現況 68 → 87、改善後 102 → 121），同樣的到達率下 v/c 上升（見 §9.4）；智慧配時的最短綠燈 10 秒加黃燈全紅 4 秒，對只有一兩台的左轉車也要付。
2. **智慧配時在四種組合都比固定好**（平均等待 −17%／−16%／−30%／−28%），沒有出現智慧較差的格子。左轉車本身的平均等待，智慧在尖峰改善後（40.4 vs 32.3 秒）反而比固定長，其餘三格差不多：智慧配時因為跳過 `left`（約 34–49%）讓左轉車等得更久，換來其他來向的等待下降。
3. **`left` 在智慧配時下有 34–49% 的機會被跳過**（需求為 0＝左轉車道沒車）；固定配時不跳過（0%，測試守住）。
4. 長時間：尖峰 100% 車流不含救護車時，智慧配時兩種配置都穩定在總排隊約 60–160 台（3 小時），固定配時持續成長（3 小時 1200–1400 台）；但**每 120 秒一台救護車**時，一小時結束時智慧配時佇列 5 種子平均 245（現況）／212（改善後）台、單一種子最大 355（改善後種子 20261224）；加入之前 5 種子平均是 47／68 台（§9.8 的 3600 秒表）。仍比固定（同 5 種子 460–570 台）短。**過載後恢復變得很慢**：200% 車流 10 分鐘後回 100%，智慧配時要 5–6.5 小時才退回，或 8 小時還沒退完（加入之前是 25–47 分鐘）。(?) 推測：週期多了左轉專用時相的損失時間後，100% 車流下的剩餘容量很小，積壓退得慢。對應的兩個回歸測試門檻（`尖峰一小時智慧配時佇列不發散`、`過載後智慧配時退得回來`）已改成新模型的實測值並在測試註解寫明，不是目標值。
5. 這是 debug 版、單一次跑的第一份數字；正式流程的結果若不一致，以正式流程為準並回頭查。

## 10. 後台與可觀測性（2026-12-15）

目的：報告時展示「我能控制」，並看得到桌機主機與 Raspberry Pi 的各項數值。分工原則：**該抓去後段呈現的數值就由後端抓、經驗證後只給後台；該操控的就留在前端**。前台（公開儀表板）只留展示用的控制，管理類操作搬到後台。

### 10.1 端點清單

公開（不驗身分，`/api/control/*` 走每 IP 限流，鎖定時回 423）：

| 端點 | 說明 |
|---|---|
| `GET /api/state`、`/api/stream`（SSE）、`/api/health`、`/api/geometry` | 即時狀態；`LiveState.controls_locked` 讓前台顯示「展示中，控制已鎖定」 |
| `POST /api/control/{mode,scenario,ambulance,pedestrian,traffic}` | 模式、情境、救護車、行人、車流量與車道配置（before／after）。救護車、情境、車流設定仍有 20 秒全站冷卻 |
| `GET /api/experiments`、`/api/experiments/{id}/export` | 實驗列表與匯出（唯讀） |
| `POST /api/experiments/run` | **保留**，給命令列用：需管理 token（沒設定 403、錯 token 401）。後台另有免 token 的版本 |

後台（全部在 Cloudflare Access ＋ controller 再驗一次 JWT 之後；驗不過一律 404；本機直接開放行）：

| 端點 | 說明 |
|---|---|
| `GET /admin`（`/admin/`） | 後台頁面，單一 HTML（`crates/controller/assets/admin.html`，`include_str!` 內嵌，不載入外部資源） |
| `GET /api/admin/overview` | 主機快照、Pi 數值（含降頻旗標中文、資料時間與多舊）、controller 內部統計、引擎統計、登入身分 |
| `POST /api/admin/lock` `{locked}` | 鎖定／解鎖公開控制 |
| `POST /api/admin/timing`、`/sensor-outage`、`/reset` | 從公開端點搬過來（原 `/api/control/{timing,sensor-outage,reset}` 已移除，回 404／405） |
| `POST /api/admin/experiments/run` | 跑對照實驗，身分驗過就能跑，不需 token |

後台操作不受 20 秒冷卻與控制鎖限制（引擎收到 `admin` 標記），但每種操作 2 秒內不重複（`429 too_fast`）；沒有每 IP 限流。取代定案 #41（重置不再公開）。

### 10.2 鎖定行為

- `POST /api/admin/lock {locked:true}` 後，公開的 mode／scenario／ambulance／pedestrian／traffic 一律回 `423 Locked`（`error: "locked"`，訊息「展示中，控制已鎖定」），不占冷卻；後台操作照常。
- 鎖由引擎持有（單一 task，無鎖），重啟 controller 預設解鎖。`LiveState.controls_locked` 隨 SSE 推給前台。
- `LiveState` 與其他公開回應沒有後台才有的資料（有測試：`/api/state`、`/api/health` 不含 `temp_c10`、`cpu_usage_pct`、`email` 等）。`Cooldowns` 與 `timing`、`outage_left_s` 保留在 `LiveState`（前台仍顯示目前配時與斷線倒數，且不動 `crates/dashboard`）。

### 10.3 登入

Cloudflare Access（Google 登入，`@nkust.edu.tw` ＋站長）擋在前面，範圍 `traffic.kbs0830.com/admin`、`/admin/*`、`/api/admin`、`/api/admin/*`；controller 的 `admin_auth.rs` 再驗一次（RS256、iss、aud、exp、nbf、email）。`CF_ACCESS_TEAM`、`CF_ACCESS_AUD`、`ADMIN_EMAIL` 由 `--env-file secrets\controller.env` 或環境變數提供（行程環境變數優先）；沒設齊時外部一律 404、只有本機能進。

- **權限（使用者 2026-12-15 決定）**：`@nkust.edu.tw` 帳號與站長一樣**可以操作**（鎖定、配時、模擬斷線、重置、跑實驗），方便組員報告時操作。已知風險：任何高科大帳號登入後都能在報告時鎖定或重置畫面；自動安全審查建議 nkust 只讀，使用者選擇維持可操作。
- **CSRF**：本機請求免登入，桌機上的任意網頁都能對 `127.0.0.1:8787` 送表單，所以所有非 GET 的後台請求都要帶 `x-signalforge-admin: 1`，且 `Sec-Fetch-Site` 有的話必須是 `same-origin`，否則 403 `csrf`（`admin.rs` 的 `csrf_guard`，有測試）。

### 10.4 Pi 數值經 CoAP 回報（`HealthReport` n14 `pi`）

- 新增 `shared::pi::PiHealth`（整數、全部 `Option`、缺值不編碼）與 `RadarHealth`；`ThrottleFlags` 從 simulator 移到 `shared::pi`，controller 才能用 `describe()`。
- 欄位：`temp_c10`（0.1°C）、`throttled`（原始旗標）、`undervolt_alarm`、`arm_mhz`、`load_x100[3]`、`mem_total_mb`、`mem_avail_mb`、`uptime_s`、`wifi_link`、`wifi_dbm`、`radar{feed_connected, rx_connected, aircraft_tracked, shutdown_stuck}`。**沒有 `get_throttled` 檔的 Pi，`throttled` 是 `None`（畫面顯示「此裝置不提供」，不是 0）**。
- **協定版本維持 2**：`HealthReport.pi`（n14）與 `QueueReport.traceparent`（n15）都是同版本內往後加編號的選用欄位；舊封包解得開、舊 controller 會忽略新欄位。仍是 DTLS 1.3 ＋ CBOR，沒有 JSON 路徑。
- simulator 每 10 秒用 `spawn_blocking` 呼叫 `pi_metrics::read_all(&default_root(), RADAR_MONITOR_ADDR)`，最新一份帶進下一筆健康回報；Windows 上讀不到就全 `None`。controller 引擎只把 Pi 數值留在內部（`EngineStats`），**不進公開的 `Health`**，並記下收到的時間算「資料多舊」（超過 30 秒後台標紅）。
- 大小（實測，`cargo test -p signalforge-shared -- --nocapture`）：`HealthReport` 最壞（Pi 全欄位、數字取最大、版本字串 40 字）198 B，沒有 Pi 數值 115 B；`QueueReport` 飽和（含 26 B traceparent）451 B；上限 1100 B 都有測試。

### 10.5 OpenTelemetry 接線

只有設了 `OTEL_EXPORTER_OTLP_ENDPOINT` 才匯出（沒設時 span 不接 OpenTelemetry、沒有額外成本）。

| span | 在哪 | 屬性 |
|---|---|---|
| `sensor.report` | simulator `send_report`；內部 `inject_traceparent()` 把 26 位元組放進 `QueueReport.traceparent` | `seq` |
| `coap.on_queue` | controller，解碼後建立並 `set_remote_parent`（接到 Pi 的 span 底下） | `peer`、`seq` |
| `engine.report` | 引擎處理上報，掛在 `coap.on_queue` 底下（上報訊息帶著 span 過 channel） | `seq` |
| `engine.decision` | 每次時相切換或智慧配時決策（提前切換、提早結束、跳過、連接段優先、救護車、補償） | `junction`、`kind`、`mode`、`tick_us` |
| `sse.push` | 每次組一則 SSE 事件（每條連線各一） | `event`、`bytes` |

metrics（instrument 名稱）：`signalforge.tick.duration`（ms，controller 每個 tick、simulator 每個節點 tick）、`signalforge.sse.subscribers`（`SseGuard` 建立／Drop 成對加減）、`signalforge.queue.length`（屬性 `approach` ＝ `w.eb`、`w.wb`、`w.frontage`、`w.off_ramp`、`e.*`，每次收到上報更新）、`signalforge.coap.retransmits`（`CoapClient::post` 結束時回報重傳次數）。`controller`、`simulator` 不再直接依賴 `tracing-subscriber`。

### 10.6 Pi 沙箱

`deploy/pi/signalforge-simulator.service` 逐項檢查後**沒有放寬任何一項**，只加註解寫明理由：只讀 `/sys`、`/proc`（`ProtectSystem=strict`、`ProtectKernelTunables` 只是唯讀不是隱藏）；連 `127.0.0.1:8754` 是 AF_INET，沒有 `PrivateNetwork`／`IPAddressDeny`／`InaccessiblePaths`；不呼叫 `vcgencmd`。**尚未部署到 Pi**，部署後要看後台 Pi 卡有沒有數值。

### 10.7 驗證

- fmt、clippy（四個 crate，`--all-targets -D warnings`）無警告；測試 shared 90、controller 173、link 57＋6＋17＋12、simulator 18＋3，全過。新增測試：後台路由未驗證／tunnel 無 JWT／假 JWT 一律 404（本機放行）、鎖定時公開控制 423 與解鎖恢復、公開端點已無 timing／outage／reset、公開回應不含後台資料、Pi 數值與降頻旗標、後台配時不受冷卻但 2 秒防連點、後台跑實驗不需 token、CBOR 最壞大小與缺值不編碼、`traceparent` 經 `QueueReport` 的 CBOR 跨裝置串成同一條 trace（in-memory exporter）。
- 交叉編譯：`cargo build --release -p signalforge-simulator --target aarch64-unknown-linux-musl` 通過（4.36 MB）；`cargo tree -e normal` 沒有 openssl／native-tls／ring／aws-lc。
- 實跑（debug、HTTP 28787、UDP 25684、scratchpad 資料夾）：DTLS 1.3 連上；本機 `/api/admin/overview` 有桌機數值；加 `cf-connecting-ip` 打 `/admin`、`/api/admin/*` 回 404；鎖定後 mode／scenario／ambulance／pedestrian／traffic 回 423、公開 `/api/control/{timing,sensor-outage,reset}` 回 405、解鎖後恢復。後台頁面在桌機與 375×812 實開，按過鎖定、配時、模擬斷線、60 秒實驗（固定／智慧各到達 117 輛，通過 63／76）。
- **沒驗證到**：Pi 數值在 Windows 上全讀不到（顯示「尚未收到」），真實的 Pi 數值、FR24 欄位與 OTLP 匯出沒在實機上跑；`CF_ACCESS_*` 的 JWT 驗證只有單元測試，沒有真的經 Cloudflare 登入走一次。

## 11. 進度補記（2026-12-16，依 git 歷史與文件整理）

只寫 git 歷史與已入 repo 的文件裡查得到的事；沒有紀錄的不寫。

| 項目 | 狀態與出處 |
|---|---|
| 中正路交流道模型（兩路口＋連接段、改善前後兩種配置、多時相號誌） | 完成（第 9 節）；多種子對照實驗見 §9.8，修正智慧配時後重跑見同節「2026-12-16 修正智慧配時後重跑」 |
| 後台、Pi 數值、OpenTelemetry | 完成並本機驗證（第 10 節）；另有後台防護（CSRF、JWKS native-tls、對外 health 不帶憑證指紋，`ca2a0d8`、`1c2c56c`） |
| 技術文件頁與網頁簡報 | `4cfc6bf` 加亮點與實測圖表、HTML 簡報、量測腳本；12-16 起換成與首頁一致的淺色風格 |
| 跟車動畫（IDM）與外部審查 7 項 | `45d9369`（12-15） |
| 路口實驗室（`#/lab`） | 模擬核心 `e16619b`（`crates/shared/src/lab/`，模型說明 [LAB-MODEL.md](LAB-MODEL.md)）、網頁分頁 `1e6471c` |
| 機車與自行車 | 模型 `82a601a`（兩段式左轉待轉區、停等區、荷蘭保護型路口、日本原付二段階右折）、網頁接上 `865ee8d` |
| SUMO 對照驗證 | `30e47fc`：工具 `tools/sumo/`、結果與文獻補查附錄 `docs/lab/`；後來隨模型改版整套重跑 |
| 照法規改參數 | `1bb5028`：黃燈 3 秒（設置規則第 231 條）、車道寬 3.25 公尺，並對照 2022 年臺灣公路容量手冊 |
| 智慧配時修正 | `5890b2a`：過載後退不回來的缺陷（定案 #56、問題紀錄 #26）；修正後的 20 次重跑結果見 §9.8 |
| 即時頁改版 | `d65ac6b`：「標誌標線圖」風格、路名牌頁首、地圖為主、結論先行、數字帶與資料流；`31a7c97` 實驗彙整同一組設定只取最新一次 |
| 期末報告與簡報的產生腳本 | `2f957e8`：`tools/report/`，數字集中在 `data.json`，姓名學號只在本機私有檔（問題紀錄 #29） |
| 路口實驗室幾何與行為掃描 | `30e4b17`（幾何：共同中心線、路口多邊形、停止線、穿越道）、`30fb859`（掃描工具、8 項行為修正、臺灣臨界間距）、`f853d62`（重跑比較與 SUMO 對照）；問題紀錄 #27 |
| 即時地圖車輛動畫 | 綠燈起步與車卡在路口的問題：問題紀錄 #28（第二輪修正結果待補） |

### 2026-12-16 倍速上線

- **做了什麼**：即時系統倍速（1×／2×／4×／8×），Pi 的節拍、控制器引擎與地圖動畫一起加速（設計見定案 #57；`POST /api/control/speed`）。文件補了 README、技術文件頁（第 05 節）、網頁簡報儀表板那張；問題紀錄 #31–#33。
- **如何驗證**：本機兩個行程量到 1×＝0.97、2×＝1.95、4×＝4.07、8×＝8.08 步/秒，非法值回 400，4× 下停掉模擬器判離線、重開後第 2 次握手並回到 4×。Pi 3B 實機（Wi-Fi）4×＝4.01、8×＝7.97 步/秒，60 秒內 1 筆上報逾期警告，往返約 7–9.5 ms，FR24 服務仍是 active。Pi 上只量了 4× 與 8×。
- **剩什麼**：簡報與文件頁尚未放倍速的截圖；即時地圖加了「速度」列後 1440×900 首屏的數字帶被擠出畫面；Pi 在桌機忙碌時重連的原因未證實（問題紀錄 #33）。

**仍未完成**（查得到的）：demo 影片、寄出影片與投影片（12-21 前）、手機行動網路實測、實際拔網路線的斷線測試、OTLP 後端與 trace 截圖、CI 最近一次執行結果的確認、`simple_cross` 與 SUMO 的差距（[sumo-validation.md](lab/sumo-validation.md) §6.1，未解決）。
