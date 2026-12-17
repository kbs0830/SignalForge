---
name: signalforge-deploy
description: 把新版換上 SignalForge 正式站（桌機 controller、前端）與樹莓派上的 simulator：換版前確認、順序、開機自動啟動機制、換版後驗證與退回。只整理 repo 紀錄裡已有的做法，找不到依據的步驟會標出來。要換版前使用，而且一定先問使用者。
---

# 換版（正式站與樹莓派）

**只根據 repo 的紀錄整理**（`docs/PLAN.md`、`docs/ISSUES-LOG.md`、`deploy/pi/README.md`、`deploy/windows/*.ps1`）。標「（未在紀錄中找到，執行前先確認）」的不要猜，問使用者。

## 0. 換版前

- **先跟使用者確認**：要換什麼、什麼時候。正式站會中斷數秒到數分鐘；報告當天桌機不編譯（問題紀錄 #39）。
- 沒有管理員權限：排程、防火牆、服務這類要請使用者用管理員視窗做，再回查結果。
- 先在測試站驗過（`signalforge-test-stack`），先過 `signalforge-ship` 的檢查。
- 兩邊的通訊格式版本（`PROTO_VER`）不同時，**兩邊要一起換**；舊的一邊會被拒絕（回「協定版本不符」），沒有降級路徑。

## 1. 前端

- 排程啟動的 controller 讀 `data/live-dist`（`run-signalforge.ps1` 設 `SF__SERVER__STATIC_DIR`），不進版控。**絕不在主工作目錄跑不帶 `--dist` 的 `trunk build`**；先建到暫存資料夾再搬（問題紀錄 #1）。
- 建置：`cd crates/dashboard && nice -n 19 trunk build --release --dist <暫存資料夾>/dist-<名稱>`。
- 換上去：把建好的內容放進 `data/live-dist`；controller 不用重啟，重新整理頁面即可。
- 2026-12-17 查證：`data/live-dist` 與 `crates/dashboard/dist` 內容完全相同，正式站送出的頁面雜湊和兩者一致，從內容分不出正在讀哪一個。換版時**兩個資料夾都換**（#15 的做法），換完用頁面雜湊確認正式站送出的是新版。
- 備份舊 dist 的做法：（未在紀錄中找到，執行前先確認）。紀錄只有 #15 把新版前端同時放進新、舊兩個資料夾的做法。
- 舊前端接新後端先在測試埠確認不會出錯（PLAN 12-16 換版的做法）。

## 2. controller（桌機）

- 編譯：`nice -n 19 cargo build --release -p signalforge-controller -p signalforge-simulator`（兩個一起編，格式版本才一致）。
- **執行中的 exe 在 Windows 不能覆寫。** 紀錄的做法：先把執行中的 exe 改名（Windows 允許），再 `cargo build --release`；常駐腳本偵測到 `target\release` 的 exe 比行程新、且 15 秒內沒再變動，就自動結束舊行程並重開（`run-signalforge.ps1` 的 `Test-Updated`）。PLAN 另寫「更新 controller 前要先停 `SignalForge-Controller` 排程」，兩種寫法並存；實際用哪一種：（未在紀錄中找到，執行前先確認）。
- 改了常駐腳本本身（不是 exe），要**重啟排程**，只換 exe 沒用（問題紀錄 #15）；重啟排程要管理員，請使用者做。
- 停止：只停自己啟動的行程或排程；啟動前腳本會清掉 `target\release` 底下的同名遺留行程。
- 開機自動啟動：`deploy/windows/install-tasks.ps1`（管理員執行一次）註冊三個排程 `SignalForge-Controller`、`SignalForge-Tunnel`、`SignalForge-Jaeger`（開機觸發、S4U、一般權限；Tunnel 延遲 20 秒）。`run-signalforge.ps1` 負責當掉 5 秒後重開、記錄在 `data\logs\`。Tunnel 是 SignalForge 專用的，**不動 kbs0830 的 Cloudflared 服務**。
- 開機啟動修正後用真的重開機驗證：尚未做過（問題紀錄 #43）；重開機要使用者決定時間。

## 3. 樹莓派的 simulator

步驟的完整版在 `deploy/pi/README.md`，這裡列順序與重點：

1. **先列基準**：`systemctl list-units --type=service --state=running`、`ss -lunp | grep 5684`（**UDP 5684 不可被占用**）、`systemctl status fr24feed`、`free -m`。
2. 交叉編譯：`nice -n 19 cargo build --release -p signalforge-simulator --target aarch64-unknown-linux-musl`（約 4 MB 的靜態執行檔）。
3. 舊版留為 `.prev`（可退回），再 `sudo install` 新執行檔；env 檔放 `/etc/signalforge/simulator.env`（root、600）；寫檔後 `sync`；`sudo systemctl restart signalforge-simulator`。只動 `signalforge-simulator`，**不動 fr24feed 與 watchdog**。
4. 怎麼把檔案傳到 Pi、怎麼 SSH：連線方式見使用者層級 skill `kbs-radar-check`；傳檔指令本身（未在紀錄中找到，執行前先確認）。
5. 順序：問題紀錄 #31 與定案 #51 寫「先換 Pi，再換 controller」（新 Pi 遇舊 controller 缺欄位當預設值）；PLAN 12-16 實際換版是「controller → Pi → 前端」，格式版本不同的那次舊 Pi 被拒到新行程握手成功為止。**格式版本不同時兩邊一起換**；只加欄位的相容改動用 #31 的順序。
6. Pi 的位址是 DHCP：桌機區網位址變了要改 Pi 上 `SF_SIM_SERVER` 為 `<桌機的區網位址>:5684` 再重啟服務。controller 要以 `SF__COAP__BIND=0.0.0.0:5684` 綁區網（排程腳本已設）。

## 4. 換版後確認

- 健康：`curl -s http://127.0.0.1:8787/api/health | python3 tools/dev/health.py`，感知層 online、DTLS 1.3（只送 GET，不印位址與指紋）。
- 對外：對外網址回 200；開頁面讀文字與截圖（只讀，`signalforge-browser-verify`）。
- 控制器記錄：`data\logs\controller.log`、`run.log`，看有沒有警告；握手次數、重連。
- 資料：實驗紀錄筆數與換版前相同（紀錄裡是 64 筆）。
- Pi：`systemctl status signalforge-simulator` active；`fr24feed` 仍 connected（與基準相同）；執行中服務數與基準相同；UDP 5684 只有自己的行程；可用記憶體沒掉。
- 後台頁面的 Pi 卡有數值。

## 5. 退回

- Pi：把 `.prev` 換回去再重啟服務（#31）。
- 前端：用備份或舊資料夾換回（備份位置與做法：未在紀錄中找到，執行前先確認）。
- controller：換回舊 exe 的做法：（未在紀錄中找到，執行前先確認）。
- 完全移除 Pi 上的服務：`deploy/pi/README.md` 第 6 節，移除後確認雷達仍在線。

## 6. 記錄

換版與遇到的問題照 `signalforge-ship` 記進 `docs/ISSUES-LOG.md` 與 `docs/PLAN.md`（做了什麼、如何驗證、沒驗證的）。
