---
name: signalforge-test-stack
description: 在不碰正式站（8787／5684）的前提下，編出測試版前端與執行檔、用另一組埠與資料夾啟動 controller 加 simulator 當測試站。要實測畫面、API 或使用說明的操作順序，又不能動正式站時使用。
---

# 建測試站

目的：改了前端或後端，要在真的瀏覽器看，但正式站（桌機上 `127.0.0.1:8787`，對外是 Tunnel）不可以被影響。基本指令見 `signalforge-dev`，這裡只寫「怎麼避開正式站」。

`<暫存資料夾>` 一律用當次 session 的暫存資料夾；`<名稱>` 自己取（例如功能名），不同測試站不要共用。在 repo 根目錄、Git Bash 操作；先補 cargo 的 PATH（見 `signalforge-dev`）。

## 1. 編測試版前端

正式站的 controller 直接讀資料夾當靜態檔：排程啟動時讀 `data/live-dist`（`deploy/windows/run-signalforge.ps1` 設的），手動啟動而沒設環境變數時讀設定檔預設的 `crates/dashboard/dist`。兩個都當成正式站，都不可以當建置輸出。**在主工作目錄絕對不可以跑不帶 `--dist` 的 `trunk build`**：輸出會落在 `crates/dashboard/dist`，等於直接換掉正式站（排程版另設 `data/live-dist`，問題紀錄 #1；手動啟動的仍讀 `crates/dashboard/dist`，所以規矩一律照最嚴的）。

```
cd crates/dashboard && nice -n 19 trunk build --release --dist <暫存資料夾>/dist-<名稱>
```

## 2. 編測試版執行檔

```
CARGO_TARGET_DIR=G:/build/sf-release-out nice -n 19 cargo build --release -p signalforge-controller -p signalforge-simulator
```

- G 槽不在時的備援看 `signalforge-dev` 與記憶體裡的編譯快取筆記（C 槽備援快取）。
- **兩個執行檔一定要同一次編出來**：控制器與模擬器的通訊格式版本（`PROTO_VER`）不同，舊的模擬器會被拒絕（每筆上報回「協定版本不符」），感知層就一直離線（問題紀錄 #31 後續）。
- 判斷編譯成功看 `Finished` 那一行與 exe 的修改時間，不看整串指令的結束碼（問題紀錄 #45）。
- 把兩個 exe **複製**到 `<暫存資料夾>/bin/` 並改名再執行，不要直接執行建置目錄裡的，否則之後重編會因檔案被鎖（存取被拒）失敗：

```
mkdir -p <暫存資料夾>/bin
cp G:/build/sf-release-out/release/signalforge-controller.exe <暫存資料夾>/bin/controller-<名稱>.exe
cp G:/build/sf-release-out/release/signalforge-simulator.exe  <暫存資料夾>/bin/simulator-<名稱>.exe
```

## 3. 啟動（兩個都用背景工作）

從 repo 根目錄；環境變數蓋過設定檔，埠與資料夾都換成測試用的。`secrets/*.env` 只當 `--env-file` 參數傳，**不可以讀、不可以印內容**。

```
SF__SERVER__BIND=127.0.0.1:18787 SF__COAP__BIND=127.0.0.1:15686 \
SF__STORAGE__DATA_DIR=<暫存資料夾>/data-<名稱> SF__SERVER__STATIC_DIR=<暫存資料夾>/dist-<名稱> \
<暫存資料夾>/bin/controller-<名稱>.exe --env-file secrets/controller.env

SF_SIM_SERVER=127.0.0.1:15686 <暫存資料夾>/bin/simulator-<名稱>.exe --env-file secrets/simulator.env
```

- 記下兩個背景工作的代號；用完**只停自己啟動的**那兩個，不要用名稱殺行程（正式站也叫 controller）。
- 不可用的埠：3000、3100、3200–3299、8787、5684。測試站用 18787／15686；同時開兩個測試站就換成別的高位埠。

## 4. 確認感知層在線

```
curl -s http://127.0.0.1:18787/api/health | python3 tools/dev/health.py
```

要看到 `online: True`、`dtls: 1.3`（欄位值依輸出為準）。**感知層沒上線時，畫面上的排隊數字都是假的，不可以拿來下結論。** 沒上線先查控制器記錄有沒有「協定版本不符」。

## 5. 操作測試站

- 後台 API 在本機可直接打。非 GET 要帶標頭 `x-signalforge-admin: 1`；同一種操作 2 秒內重複回 429。常用：
  - `POST /api/admin/lock` `{"locked":false}`（鎖定時公開控制回 423）
  - `POST /api/admin/lab` `{"open":true}`（路口實驗室開關）
  - `POST /api/admin/reset`
- 公開控制（道路、車流、救護車、重置車輛各自一組）有 **20 秒現實秒**的冷卻，腳本要等，不是 bug。
- 重置後車流從零累積，**等 40–60 秒**路口才有車。
- 開瀏覽器看畫面與寫實測腳本：見 `signalforge-browser-verify`。

## 6. 收尾

停掉自己啟動的兩個背景工作；`<暫存資料夾>` 底下的檔案不進 repo。對正式站只能 GET。
