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
cargo test -p signalforge-shared -p signalforge-controller
cargo clippy -p signalforge-shared -p signalforge-controller --all-targets -- -D warnings
cargo fmt --all
```

根目錄 `Cargo.toml` 的 `default-members` 不含 `dashboard`（它只編 WASM），所以不要用 `--workspace` 跑 test／clippy。

## 啟動 controller

```
cargo build -p signalforge-controller
target\debug\signalforge-controller.exe
```

- 必須在 repo 根目錄執行：設定檔與靜態檔路徑是相對的。
- 用背景方式執行；結束時只停自己啟動的那個行程，不要動別的。
- 預設 `http://127.0.0.1:8787`。

## 設定

- 檔案：`config/signalforge.toml`
- 環境變數覆寫：`SF__區段__欄位=值`（例如 `SF__SIM__SEED=42`）
- `SF_CONFIG`：指定設定檔路徑

## 打 API 範例

```
curl -s http://127.0.0.1:8787/api/state
curl -s -N --max-time 3 http://127.0.0.1:8787/api/stream
curl -s -X POST -H 'content-type: application/json' -d '{"direction":"east_west"}' http://127.0.0.1:8787/api/control/ambulance
```

- JSON 列舉值是 snake_case。
- 救護車與情境切換有 20 秒全站冷卻（429 ＋ `Retry-After`）；`reset` 不會清掉冷卻，自己也有 20 秒冷卻。本機彩排想關掉冷卻可設環境變數 `SF__LIMITS__COOLDOWN_S=0`。
- 其他端點：`/api/health`、`/api/control/*`（共五支）。同一 IP 連打超過 burst 10 次會 429。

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
- 正式跑用 `cargo build --release -p signalforge-controller` 的 `target\release\signalforge-controller.exe`。

## 驗證畫面

動到畫面要實際開瀏覽器看，桌機與手機尺寸都要，不能只看編譯通過。

- 內建瀏覽器面板不在前景時 rAF 會被降速（畫面上的幀率會掉到 30 左右），**量幀率要用前景的瀏覽器**（例如 Playwright）。
- Playwright 會在目前目錄寫 `.playwright-mcp/`，已列入 `.gitignore`。

## 不要用的埠

3000、3100、3200–3299（同一台桌機上 kbs0830 正式站與它的測試站在用）。controller 預設 8787 沒問題。
