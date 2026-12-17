---
name: signalforge-ship
description: SignalForge 提交與推送前的檢查：依改到的東西跑 fmt／clippy／test、實測 API 與畫面、CoAP 互通，跑隱私掃描，更新問題紀錄與進度。要 commit、要 push、要說「做好了」之前使用。
---

# 提交與推送前

repo 是**公開的**。「做好了」之前要實際跑過，不是只改完檔案。具體指令看 `signalforge-dev`，完成的定義在 `CLAUDE.md`。cargo／trunk 一律加 `nice -n 19`；編譯會吃滿 CPU，正式站在同一台機器上（問題紀錄 #39）。

## 1. 依改到的東西選檢查

| 改了什麼 | 要跑 |
|---|---|
| 任何 Rust（shared、controller、link、simulator） | `cargo fmt --all`；`cargo clippy -p signalforge-shared -p signalforge-controller -p signalforge-link -p signalforge-simulator --all-targets -- -D warnings`；`cargo test -p signalforge-shared -p signalforge-controller -p signalforge-link -p signalforge-simulator` |
| `crates/dashboard` | `cargo clippy -p signalforge-dashboard --target wasm32-unknown-unknown -- -D warnings`；`cargo test -p signalforge-dashboard`（建議 `CARGO_TARGET_DIR=<repo>/target/dash`）；前端建置只能用 `--dist` 建到暫存資料夾（`signalforge-test-stack`） |
| API | 在**測試站**實際打一次，看回應與狀態碼 |
| 畫面 | 測試站實際開瀏覽器，桌機 1440 與手機 375×812 都看（`signalforge-browser-verify`） |
| CoAP／DTLS／CBOR | 兩個行程互通：`sf-keygen`（金鑰已在就不用）、編 release、分別用 `--env-file` 啟動，`/api/health` 的 `sensor.transport` 要是 DTLS 1.3；停掉再開 simulator 要自動重連 |

- 量時間的測試（例如「8 倍速時上報不逾期」）在編譯同時跑可能因被搶 CPU 而失敗；先用一般優先權單獨重跑再判斷（問題紀錄 #39 後續）。
- 看「略過幾個」，不只看「0 失敗」。
- 絕不降成明文或 DTLS 1.2；做不到就回報阻礙與證據。

## 2. 隱私掃描（有命中不可推）

```
git add <要提交的檔案>
python3 tools/dev/privacy_scan.py
```

- 掃暫存區與尚未推送的新增行：IPv4、使用者資料夾路徑、信箱、長十六進位、JWT、憑證指紋欄位、暫存資料夾名稱、硬碟型號、組員學號（姓名只提醒）。結束碼 1 = 有命中。
- 命中就改成佔位符（`<Pi 的位址>`、`$HOME`…）或移出 repo，再重掃。輸出已遮罩，不要把命中的原文貼到對話。
- 產生的 Word／PDF／PPTX、`secrets/`、`data/`、`docs/presentation/private/` 都不進版控；`git status` 確認沒有它們。

## 3. 紀錄

- **每個踩到的問題**都記進 `docs/ISSUES-LOG.md`：現象、原因、處理（有的加怎麼確定的、沒驗證的、教訓）。這是報告「困難與解決」的素材。
- **每完成一階段**更新 `docs/PLAN.md`：做了什麼、如何驗證、剩什麼；勾選項目同步。
- **`docs/SPEC.md` 不可以改**。與規格衝突以規格為準。
- 加依賴或升版時同步 `docs/TECH-VERSIONS.md`，版號先查 crates.io 的最新穩定版。

## 4. commit 與推送

- commit 訊息用繁體中文，說做了什麼與為什麼。
- 派工來的分支要 rebase 或照合併順序處理，不可直接 merge 舊 worktree 分支（repo 歷史曾改寫過）。
- **推送是對外動作**：使用者沒說要推就先問；推之前再跑一次隱私掃描。不可 `git push --force`，除非使用者明說。
- 推完用 `gh run list` 看 CI 是否成功。

## 回報

做了什麼、如何驗證（每項檢查的實際結果與數字）、剩什麼；沒驗證到的照實寫。

## 速查：哪些指令從哪裡來

- 測試站與暫存資料夾：`signalforge-test-stack`；實測腳本：`signalforge-browser-verify`。
- 要換上正式站或樹莓派：不在這份範圍，見 `signalforge-deploy`，而且要先問使用者。
- 派工與審查：`signalforge-dispatch`。工人說「通過」仍要抽查一兩項。
- 提交前 `git status` 看一眼有沒有不該有的檔案（`.playwright-mcp/`、`*.docx`、`*.pdf`、`*.pptx`、`*.env`）。
- 量時間的測試失敗、或編譯同時跑測試時，先確認機器沒被別的編譯占滿，再判斷是不是程式錯誤。
