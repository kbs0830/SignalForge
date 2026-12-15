---
name: signalforge-dev
description: SignalForge 專案怎麼編譯、測試、啟動 controller、打 API、建置儀表板；要編譯、跑測試、啟動 controller、驗證 API 或建置 dashboard 時使用。
---

# SignalForge 開發與驗證

在 repo 根目錄操作。禁止事項與專案規則見 `CLAUDE.md`，這裡只放指令。

## 先補 PATH（cargo 不在 Claude Code 的 shell 裡）

- PowerShell：`$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"`
- Git Bash：`export PATH="$HOME/.cargo/bin:$PATH"`

## 測試與靜態檢查（已驗證）

```
cargo fmt --all
cargo clippy -p signalforge-shared -p signalforge-controller -p signalforge-link -p signalforge-simulator --all-targets -- -D warnings
cargo test -p signalforge-shared -p signalforge-controller -p signalforge-link -p signalforge-simulator
```

`link` 的測試較久（含 DTLS 與 CoAP 整合測試），建議用獨立建置目錄 `CARGO_TARGET_DIR=<repo>/target/link`，才不會跟 controller 的建置互相卡。

根目錄 `Cargo.toml` 的 `default-members` 不含 `dashboard`（它只編 WASM），所以不要用 `--workspace` 跑 test／clippy。

## 產生金鑰（只需一次）

```
cargo run -p signalforge-link --bin sf-keygen
```

寫到 `secrets/controller.env` 與 `secrets/simulator.env`（已 gitignore，不要印出內容）。已存在會拒絕覆寫，除非加 `--force`。

## 啟動 controller 與 simulator

```
cargo build --release -p signalforge-controller -p signalforge-simulator
target\release\signalforge-controller.exe --env-file secrets\controller.env
target\release\signalforge-simulator.exe --env-file secrets\simulator.env
```

- 必須在 repo 根目錄執行：設定檔與靜態檔路徑是相對的。
- 用背景方式執行；結束時只停自己啟動的那個行程，不要動別的。
- controller：HTTP `127.0.0.1:8787`、CoAP `127.0.0.1:5684`（**UDP 5684**）。沒有 DTLS 金鑰會直接結束。
- 看連線狀態：`curl -s http://127.0.0.1:8787/api/health`（`sensor.transport`）。
- 停掉 simulator 約 5 秒後儀表板顯示「感知離線」，重開自動恢復；先開哪個都行。
- 要讓區網的 Pi 連進來：controller 設 `SF__COAP__BIND=0.0.0.0:5684`，並放行防火牆 UDP 5684（要管理員）。

## 對照實驗（階段 3）

```powershell
# 產生管理 token（寫入 secrets/controller.env，不印值；已存在不動）
cargo run -p signalforge-link --bin sf-keygen -- --admin-token

# token 從 env 檔讀進變數，不印出
$t = (Select-String -Path secrets\controller.env -Pattern '^SF_ADMIN_TOKEN=').Line.Split('=',2)[1]
Invoke-RestMethod -Method Post http://127.0.0.1:8787/api/experiments/run -Headers @{Authorization="Bearer $t"} -ContentType application/json -Body '{"scenario":"peak_asymmetric","seed":20261222}'

# 列表（最新 200 筆，含 run_enabled）與匯出
curl -s http://127.0.0.1:8787/api/experiments
curl -s -o v.csv "http://127.0.0.1:8787/api/experiments/1/export?format=csv&table=vehicles"
curl -s -o t.parquet "http://127.0.0.1:8787/api/experiments/1/export?format=parquet&table=ticks"

# DuckDB CLI 讀 Parquet
duckdb -c "select count(*) from 'x.parquet'"
```

- 實驗端點（命令列用的公開路徑 `POST /api/experiments/run`，要 token）：token 未設定或少於 32 字元回 403、錯 token 401、同時只跑一個回 409；情境只接受 `peak_asymmetric`、`off_peak_balanced`（突發壅塞回 400）；時長 60–3600 秒。
- 資料在 `data/signalforge.db`（已 gitignore），匯出檔在 `data/experiments/<id>/`。
- controller release 冷編譯約 6 分鐘（含 DuckDB，執行檔約 51 MB）；執行中時 Windows 不能覆寫 exe，重建前先停掉自己啟動的 controller。

## 交叉編譯給 Pi（aarch64，已驗證可編）

```
cargo build --release -p signalforge-simulator --target aarch64-unknown-linux-musl
```

產物：`target/aarch64-unknown-linux-musl/release/signalforge-simulator`（約 2.6 MB，靜態連結）。`.cargo/config.toml` 已設 `linker = "rust-lld"`。部署步驟見 `deploy/pi/README.md`。

## 設定

- 檔案：`config/signalforge.toml`
- 環境變數覆寫：`SF__區段__欄位=值`（例如 `SF__COAP__BIND=0.0.0.0:5684`）
- simulator 的參數另用 `SF_SIM_SERVER`、`SF_SIM_SEED`、`SF_SIM_SCENARIO`；兩個執行檔都支援 `--env-file <路徑>` 與 `SF_ENV_FILE`
- `SF_CONFIG`：指定設定檔路徑

## 打 API 範例

```
curl -s http://127.0.0.1:8787/api/state
curl -s -N --max-time 3 http://127.0.0.1:8787/api/stream
curl -s -X POST -H 'content-type: application/json' -d '{"direction":"east_west"}' http://127.0.0.1:8787/api/control/ambulance
```

- JSON 列舉值是 snake_case。
- 公開控制端點（每 IP 限流）：`/api/control/{mode,scenario,ambulance,pedestrian,traffic}`。救護車與情境切換有 20 秒全站冷卻（429 ＋ `Retry-After`）；同一 IP 連打超過 burst 10 次會 429。
- **後台鎖定時**公開控制端點回 `423 Locked`（`error: "locked"`，訊息「展示中，控制已鎖定」）；`LiveState.controls_locked` 為 `true`。
- 其他公開端點：`/api/health`、`/api/geometry`、`/api/experiments`（列表）、`/api/experiments/{id}/export`。
- **timing、sensor-outage、reset 已不在公開端點**，搬到後台 `/api/admin/*`。

## 後台（`/admin`、`/api/admin/*`）

```
# 本機直接打（loopback ＋ Host 是 127.0.0.1:埠 ＋ 沒有 cf-* 標頭 ＝ 放行，不需 JWT）
curl -s http://127.0.0.1:8787/api/admin/overview
curl -s -X POST -H 'content-type: application/json' -d '{"locked":true}' http://127.0.0.1:8787/api/admin/lock
curl -s -X POST -H 'content-type: application/json' -d '{"fixed_green_s":45,"smart_max_green_s":80,"fixed_offset_s":20}' http://127.0.0.1:8787/api/admin/timing
curl -s -X POST http://127.0.0.1:8787/api/admin/sensor-outage
curl -s -X POST http://127.0.0.1:8787/api/admin/reset
curl -s -X POST -H 'content-type: application/json' -d '{"scenario":"peak_asymmetric","seed":1,"duration_s":60}' http://127.0.0.1:8787/api/admin/experiments/run
# 模擬外部請求：加 cf-connecting-ip 就不算本機，沒有有效的 Access JWT 一律 404
curl -s -o /dev/null -w '%{http_code}\n' -H 'cf-connecting-ip: 203.0.113.9' http://127.0.0.1:8787/api/admin/overview
```

- 驗證：Cloudflare Access 的 JWT（`Cf-Access-Jwt-Assertion`）；`CF_ACCESS_TEAM`、`CF_ACCESS_AUD`、`ADMIN_EMAIL` 放在 `secrets\controller.env`（`--env-file` 讀進來）或環境變數，**不要印出內容**。沒設齊時外部一律 404，只有本機能進。驗不過一律 404，不透露有後台。
- 後台操作不受 20 秒冷卻與控制鎖限制，但同一種操作 2 秒內再來回 `429 too_fast`。
- `/admin` 是單一 HTML（`crates/controller/assets/admin.html`，`include_str!` 內嵌）；改了要重編 controller。每 2 秒輪詢 `/api/admin/overview`。
- Pi 數值（溫度、時脈、負載、Wi-Fi、FR24）由 simulator 經 CoAP `sensors/health` 回報；Windows 上跑 simulator 讀不到，`pi.reporting` 是 `false`。降頻旗標這台 Pi 沒有 `get_throttled`，`pi.throttle.available` 是 `false`（畫面顯示「此裝置不提供」，不是 0）。

## 儀表板建置（已驗證）

```
cd crates/dashboard
trunk build --release
```

- 產物在 `crates/dashboard/dist`（不進版控），由 controller 同源 serve；重建後重新整理頁面即可，controller 不用重啟。
- 一律用根目錄的 `wasm-release` profile，並跑 wasm-opt。開發時要快：`trunk serve --cargo-profile dev`（8080，`/api/` 轉給 8787）。
- 儀表板的檢查要另外跑，而且建議用獨立的 target 目錄（`CARGO_TARGET_DIR=<repo>/target/dash`），才不會和 controller 的建置互相重編：
  `cargo clippy -p signalforge-dashboard --target wasm32-unknown-unknown -- -D warnings`、`cargo test -p signalforge-dashboard`（純邏輯測試在主機上跑）。
- controller 執行中時 Windows 不能覆寫它的 exe：要重建 controller 先停掉自己啟動的那個行程。

## 驗證畫面

動到畫面要實際開瀏覽器看，桌機與手機尺寸都要，不能只看編譯通過。

- 內建瀏覽器面板不在前景時 rAF 會被降速（畫面上的幀率會掉到 30 左右），**量幀率要用前景的瀏覽器**（例如 Playwright）。
- Playwright 會在目前目錄寫 `.playwright-mcp/`，已列入 `.gitignore`。

## 不要用的埠

3000、3100、3200–3299（同一台桌機上 kbs0830 正式站與它的測試站在用）。controller 預設 8787 沒問題。
