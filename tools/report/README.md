# 期末報告與簡報產生器

一行重產三個檔案（輸出到被 gitignore 的 `docs/presentation/private/`）：

    python3 tools/report/build_all.py

加 `--fetch` 會先從正式站重讀對照實驗結果（只送 GET，取實驗編號 45–64；網址、`--ids`、`--file` 見 `fetch_experiments.py` 開頭說明），並解析 `docs/experiments/` 內 left-phase 的三個文字檔（左轉車等待、一小時對照、過載恢復）。彙整用 `tools/experiments/summarize.py`。

流程：畫圖（matplotlib）、產生 docx（兩遍，第二遍填入目錄頁碼）、用 LibreOffice 轉 PDF、產生 pptx、更新 `figures-todo.md`。

- 數字都在 `data.json`，每筆附出處，標「待更新」的是還在變的數字。`experiments`、`leftphase`、`longrun`、`recover` 四個區塊由 `fetch_experiments.py` 產生，不要手改。
- 封面與分工表的姓名學號，執行時從 `docs/presentation/private/members.md` 讀，腳本不含個資。
- 截圖用 `node tools/report/capture_shots.js --out <資料夾>` 自動截（需要 playwright-core 與本機 Chrome，用 NODE_PATH 指到它的 node_modules；只送 GET，不按控制按鈕），其餘要人工，清單見 `figures-todo.md`。
- 截圖放 `docs/presentation/private/figures/shot_<鍵>.png`，重跑會自動取代版位，清單見 `figures-todo.md`。
- 需要 python-docx、python-pptx、matplotlib、pymupdf 與 LibreOffice（`soffice`）。
- 字型：docx 預設用微軟正黑體，因為 LibreOffice 轉 PDF 時無法使用標楷體。要改標楷體，改 `docx_lib.py` 的 `CJK`，頁碼要重算，正式提交的 PDF 建議從 Word 匯出。
