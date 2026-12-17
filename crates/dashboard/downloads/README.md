# downloads

網站「技術文件」頁上方提供下載的兩份公開版 PDF。**PDF 與 `manifest.json` 不進版控**（見 `.gitignore`），建置前由腳本複製進來：

```
python3 tools/report/build_all.py --public     # 產公開版並複製（需要 Word 或 LibreOffice）
python3 tools/report/publish_downloads.py      # 只複製已經產好的兩份公開版 PDF
```

| 檔名 | 內容 |
|---|---|
| `SignalForge-user-guide.pdf` | 使用說明（公開版，不含給組員的章節） |
| `SignalForge-report.pdf` | 期末報告（公開版，不含學號） |
| `manifest.json` | 每份 PDF 的頁數與位元組數，技術文件頁讀它顯示；沒有這個檔時頁面只顯示連結 |

這個資料夾沒有 PDF 時前端照樣能建置，只是下載連結會是 404。
