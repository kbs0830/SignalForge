# SUMO 對照驗證工具

把實驗室模型（`crates/shared/src/lab/`）的路口，用 Eclipse SUMO 以相同幾何、車道、轉向、號誌時相與流量重建，比較兩邊的延滯、通過量、最大排隊。
方法、結果與限制見 [`docs/lab/sumo-validation.md`](../../docs/lab/sumo-validation.md)。

## 需求

- Eclipse SUMO（pip 套件，含執行檔與 `traci`／`sumolib`）：`python3 -m pip install --user eclipse-sumo`。本次用 1.29.0。
  `import sumo; sumo.SUMO_HOME` 是安裝位置；腳本會把 `SUMO_HOME/tools` 加進 `sys.path`，不需另外安裝 `traci`。
- Rust（cargo）。Git Bash：`export PATH="$HOME/.cargo/bin:$PATH"`。
- 只依賴 Python 標準庫（不需要 numpy／scipy）。

## 一鍵重跑

```
python3 tools/sumo/run_all.py <工作目錄> 1.0     # 流量倍率 1.0（模板預設車流）
python3 tools/sumo/run_all.py <工作目錄> 0.3     # 流量倍率 0.3（輕載對照）
```

工作目錄放中間檔（不要放進 repo），會產生：

| 檔案 | 內容 |
|---|---|
| `ours_x<倍率>.json` | 我們的模型：每個情境的地圖、車流、時相、`run_batch` 結果（5 個種子） |
| `net_x<倍率>/` | SUMO 的 `*.nod.xml`／`*.edg.xml`／`*.con.xml`／`*.tll.xml`／`*.net.xml` 與 netconvert 日誌 |
| `sumo_runs_x<倍率>.json` | 每個（情境、跟車模型、種子）的 SUMO 指標 |
| `summary_x<倍率>.json` | 跨種子的平均與標準差（我們／SUMO-IDM／SUMO-Krauss／SUMO-IDM+tc4.1） |
| `report_x<倍率>.md` | 比較表、排序一致性 |

整套約 4–5 分鐘（4 個行程平行，每個倍率 10 個情境 × 3 種跟車設定 × 5 個種子）。結果是決定性的：同種子重跑得到逐位相同的數字（已驗證）。

`results/` 是本次跑出的結果（摘要 JSON、每個種子的原始結果、報告），供審核。

## 檔案

| 檔案 | 作用 |
|---|---|
| `ours/` | 獨立的小 Rust 程式（自帶 `[workspace]`，不屬於根 workspace，不改 `crates/`）。輸出情境清單、地圖、車流、時相（`LabSim::layout().phases`）與 `run_batch` 結果。種子固定 20261222–20261226。 |
| `sumo_net.py` | 從 JSON 產生 SUMO plain XML 並呼叫 `netconvert`。 |
| `sumo_run.py` | 產生車流（泊松到達、轉向機率、期望速度個體差）、用 TraCI 跑 SUMO、計算與模型同定義的指標。 |
| `sumo_report.py` | 合併兩邊結果、產生比較表與排序一致性。 |
| `run_all.py` | 一次串起上面四步。 |

## 重要的實作細節（踩過的）

1. **netconvert 會重排號誌的 `linkIndex`**，plain XML 裡的 `linkIndex` 不保證沿用。所以 `sumo_net.py` 先建一次網（不帶號誌邏輯）讀回實際編號，再依實際編號寫 `tlLogic` 狀態字串，並檢查兩次建置的編號一致。
2. **靠左行駛要自己把 y 座標翻轉，再加 `--lefthand`。** 只加 `--lefthand` 不會鏡像拓樸，只會把車道排到另一側，結果是「左轉專用道」變成不穿越對向的短左轉，與模型的鏡像語意不同。
3. SUMO 車道 0 是最右，模型車道 0 是最左，所以 SUMO 車道 = 車道數 − 1 − 模型車道。
4. netconvert 會把進口邊從路口邊界切掉一段，所以先量切掉多少，再把外端節點外移，讓進口長度等於模型的 150 m。
5. 路口內動線速度用 connection 的 `speed` 屬性對齊模型（直行 min(限速, 13.9)、左轉 6、右轉 5 m/s，環道 7 m/s），並關掉 netconvert 預設的轉彎限速（`--junctions.limit-turn-speed -1`）。
6. 車流用 `departSpeed="max"`、`departLane="free"`：SUMO 預設的 `departSpeed=0` 會讓每台車從靜止起跑，多出約 4 秒的假延滯；`free` 對應模型的「選最少車的可用車道」。
