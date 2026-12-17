---
name: signalforge-report
description: 重產 SignalForge 的期末報告（Word／PDF）、參考版簡報（pptx）、簡報素材包、使用說明，以及重讀正式站實驗數字與截圖。數字或畫面有變、要更新交付文件時使用。
---

# 重產報告與簡報素材

指令都在 `tools/report/`（說明見 `tools/report/README.md`）。需要 python-docx、python-pptx、matplotlib、pymupdf、LibreOffice（`soffice`）；桌機已裝，A14 要先確認。在 repo 根目錄執行。

## 鐵則

- **數字的唯一來源是 `tools/report/data.json`**。`experiments`、`leftphase`、`longrun`、`recover` 四塊由 `fetch_experiments.py` 產生，**不可手改**；標「待更新」的是還在變的數字。實驗數字從正式站用 **GET** 重讀，不可編造、不可挑種子。
- 輸出在 `docs/presentation/private/`（不進版控）；公開版在 `private/public/`。網站與 repo 都是公開的：**公開版不可有學號**，產完用 pymupdf 掃 PDF 全文確認，再跑 `tools/dev/privacy_scan.py`。`downloads/*.pdf` 與 `manifest.json` 不進版控，部署前要先跑 `--public`。在 git worktree 裡腳本會自動去主工作目錄找 `private/`。
- 姓名學號只從 `docs/presentation/private/members.md` 讀（腳本執行時讀）。**任何時候都不可以把姓名、學號貼到對話或寫進 repo。** 分工頁與封面有姓名：看圖時不要把內容轉述到對話。
- 簡報與示範影片是組員的工作，這裡只產素材與參考版，不主動加功能。

## 指令

| 要什麼 | 指令 |
|---|---|
| 一次重產報告＋簡報 | `python3 tools/report/build_all.py` |
| 先從正式站重讀實驗（編號 45–64，只送 GET）再產 | `python3 tools/report/build_all.py --fetch` |
| 只產報告（不產簡報） | `python3 tools/report/build_all.py --report-only` |
| 只重讀實驗數字 | `python3 tools/report/fetch_experiments.py [網址] [--ids 45-64] [--file <原始結果檔>]`（`--file` 不連線） |
| 簡報素材包 docx | `python3 tools/report/build_kit.py` |
| 使用說明 docx＋pdf | `python3 tools/report/build_guide.py`（加 `--no-pdf` 只產 docx） |
| **公開版全套**（期末報告無學號欄、使用說明無後台與錄影章節、`guide.html`，並複製 PDF 到網站下載區） | `python3 tools/report/build_all.py --public` |
| 只產使用說明公開版 docx＋pdf／網頁 | `python3 tools/report/build_guide.py --public`／`--html`（`--html` 從 `docs/USER-GUIDE.md` 產 `crates/dashboard/guide.html`，要提交） |
| 只把已產好的公開版 PDF 複製到 `crates/dashboard/downloads/` 並寫 `manifest.json` | `python3 tools/report/publish_downloads.py` |
| 公開版 PDF 的圖片文字辨識隱私掃描（複製進下載區前自動跑） | `python3 tools/report/ocr_scan.py <pdf>...`（有命中結束碼 1；只印頁碼與種類） |
| 五張流程圖 | `python3 tools/report/build_flowcharts.py`（`build_all.py` 產簡報前會先跑） |
| 自動截圖（只送 GET，不按控制鈕） | `NODE_PATH=<含 playwright-core 的 node_modules> node tools/report/capture_shots.js --out <資料夾>` |

- `capture_shots.js` 的 `admin`、`jaeger_trace`、`devtools_h3` 要用 `--only` 明確指定，並給 `--local <本機 controller 網址>`、`--jaeger <本機 Jaeger 網址>`。截圖放 `docs/presentation/private/figures/shot_<鍵>.png`，重跑自動取代版位；要人工的清單在 `tools/report/figures-todo.md`。
- 使用說明的文字版在 `docs/USER-GUIDE.md`，**兩邊內容要一起改**。
- `build_all.py` 用真的 Word 匯出 PDF 並讀回標題頁碼填目錄（迭代到一致）；Word 已被開著就退回 LibreOffice，目錄頁碼會和 Word 開起來的不同。字型是微軟正黑體（這台沒有標楷體）。

## 用真的 Word／PowerPoint 之前

```
Get-Process WINWORD,POWERPNT -ErrorAction SilentlyContinue
```

有輸出就是使用者開著，**不要動**（會被關掉或衝突），改走 LibreOffice 或請使用者先關。

## 產出後一定要逐頁看

1. pptx：`powershell -NoProfile -ExecutionPolicy Bypass -File tools/dev/export_pptx.ps1 -Pptx <pptx 絕對路徑> -OutDir <暫存資料夾>/slides`，得到 `s01.png`…
2. PDF：`pymupdf` 轉圖：

```python
import pymupdf, sys
doc = pymupdf.open(sys.argv[1])
for i, p in enumerate(doc, 1):
    p.get_pixmap(dpi=60).save(f"{sys.argv[2]}/p{i:02d}.png")
```

3. 多頁先拼成總覽圖再看（做法見 `signalforge-browser-verify`），有問題的那一頁再單獨放大。
4. 檢查：表格有沒有斷頁、圖有沒有跑版或被裁掉、目錄頁碼對不對，PDF 與簡報文字裡有沒有殘留「待填」「待更新」：

```python
import pymupdf, sys
for i, p in enumerate(pymupdf.open(sys.argv[1]), 1):
    t = p.get_text()
    for w in ("待填", "待更新"):
        if w in t: print(f"第 {i} 頁有「{w}」")
```

## 回報

做了什麼（跑了哪些指令）、如何驗證（看了幾頁、有沒有殘留字樣、`--fetch` 的結果與 repo 備份是否逐筆相同）、剩什麼（例如封面的組別、指導老師仍缺）。不要在回報裡寫任何姓名學號。
