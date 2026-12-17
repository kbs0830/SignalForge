# 期末報告與簡報產生器

一行重產三個檔案（輸出到被 gitignore 的 `docs/presentation/private/`）：

    python3 tools/report/build_all.py

加 `--fetch` 會先從正式站重讀對照實驗結果（只送 GET，取實驗編號 45–64；網址、`--ids`、`--file` 見 `fetch_experiments.py` 開頭說明），並解析 `docs/experiments/` 內 left-phase 的三個文字檔（左轉車等待、一小時對照、過載恢復）。彙整用 `tools/experiments/summarize.py`。

只產報告（不產簡報）：`python3 tools/report/build_all.py --report-only`。用真的 Word 排版並匯出 PDF（`word_export.ps1`，同時讀回標題頁碼填目錄，迭代到一致）；Word 已被使用者開著時不碰它，退回 LibreOffice。這台沒有標楷體，字型維持微軟正黑體。

流程：畫圖（matplotlib）、產生 docx、用 Word 匯出 PDF 並讀回標題頁碼填目錄（迭代到一致；Word 開著就退回 LibreOffice）、產生 pptx、更新 `figures-todo.md`。

- 數字都在 `data.json`，每筆附出處，標「待更新」的是還在變的數字。`experiments`、`leftphase`、`longrun`、`recover` 四個區塊由 `fetch_experiments.py` 產生，不要手改。
- 封面與分工表的姓名學號，執行時從 `docs/presentation/private/members.md` 讀，腳本不含個資。
- 截圖用 `node tools/report/capture_shots.js --out <資料夾>` 自動截（需要 playwright-core 與本機 Chrome，用 NODE_PATH 指到它的 node_modules；只送 GET，不按控制按鈕），其餘要人工，清單見 `figures-todo.md`。`admin`、`jaeger_trace`、`devtools_h3` 要用 `--only` 明確指定，並給 `--local <本機 controller 網址>`、`--jaeger <本機 Jaeger 網址>`（只送 GET）；h3 是用 Chrome 重新整理 5 次記下各請求的協定，寫成 `h3-meta.json` 後由 `build_figures.py` 畫成表格圖，不是開發者工具截圖。
- 截圖放 `docs/presentation/private/figures/shot_<鍵>.png`，重跑會自動取代版位，清單見 `figures-todo.md`。
- 需要 python-docx、python-pptx、matplotlib、pymupdf 與 LibreOffice（`soffice`）。
- 字型：docx 預設用微軟正黑體，因為 LibreOffice 轉 PDF 時無法使用標楷體。要改標楷體，改 `docx_lib.py` 的 `CJK`，頁碼要重算，正式提交的 PDF 建議從 Word 匯出。

## 給組員的兩份素材（2026-12-17）

簡報與示範影片由組員自己做，這裡只產素材，輸出同樣在 `docs/presentation/private/`：

- 流程圖：`python3 tools/report/build_flowcharts.py`，畫五張到 `figures/fig_flow_*.png`（資料路徑、智慧配時的判斷、救護車優先、斷線與重連、對照實驗流程）。每張圖的秒數與門檻的出處寫在各函式上方的註解。`build_all.py` 產簡報前會先跑它。
- 簡報素材包：`python3 tools/report/build_kit.py`，產生 `SignalForge_簡報素材包.docx`：架構圖、流程圖、特色與選用工具的原因、改前改後對照、實驗結果圖、畫面截圖、結論句、參考資料。數字取自 `data.json`，參考資料清單執行時從 `build_report.py` 讀出，不另外維護一份。
- 使用說明：`python3 tools/report/build_guide.py`，產生 `SignalForge_使用說明.docx` 與 `.pdf`（加 `--no-pdf` 只產 docx）。文字版在 [docs/USER-GUIDE.md](../../docs/USER-GUIDE.md)，兩邊內容要一起改。

## 公開版（網站下載區用）

網站與 repo 公開，所以另有一套不含學號、不含給組員章節的版本：

```
python3 tools/report/build_all.py --public    # 一次全產，並複製到 crates/dashboard/downloads/
python3 tools/report/build_guide.py --public  # 使用說明公開版 docx＋pdf（private/public/）
python3 tools/report/build_guide.py --html    # crates/dashboard/guide.html（來源 docs/USER-GUIDE.md，要提交）
python3 tools/report/publish_downloads.py     # 複製兩份 PDF 並寫 manifest.json（頁數、大小）
```

- 期末報告公開版：封面組員表與分工表拿掉學號欄，其餘相同；不影響含學號的原版。
- 使用說明公開版：排除標題含「後台」「錄影」的章節（目前是第 4、5 節），章節重新編號；其餘章節裡提到後台的句子用 `build_guide.py` 的 `REWRITES` 改寫，表格第一欄以「後台」開頭的列整列拿掉；產出後用 `FORBID` 掃描，有殘留就中止。`USER-GUIDE.md` 增刪章節或加了提到後台的句子時，要同步檢查這兩處。
- PDF 與 `manifest.json` 不進版控；`guide.html` 進版控。
- 公開版 PDF 要過圖片文字辨識掃描：`python3 tools/report/ocr_scan.py <pdf>...`（tesseract eng+chi_tra，約 200 dpi，樣式同 `privacy_scan.py` 加本機電腦名稱與 .local／.lan／tailscale／ts.net；只印頁碼與種類，有命中結束碼 1，約 5 分鐘）。`publish_downloads.py` 複製前會自動跑，有命中就不複製。
- 期末報告公開版保留 Raspberry Pi 機殼照（`docs/presentation/img/pi-case.jpg`，已去掉 EXIF、可公開）。看得到窗外的陽台天線照只在本機 `private/`，任何公開版都不可以用。
