---
name: signalforge-browser-verify
description: 用腳本開瀏覽器實測 SignalForge 畫面（桌機 1440 與手機 375×812）：按按鈕、讀頁面數字、截圖、回報主控台錯誤與橫向捲動。動到前端、要驗收畫面、要照使用說明排練操作順序時使用。
---

# 瀏覽器實測

CLAUDE.md 要求「動到畫面要實際開瀏覽器看，桌機與手機都要」。這份寫怎麼用腳本做，不靠人工點。測試站怎麼起見 `signalforge-test-stack`。

## 環境

- `playwright-core` 加本機 Chrome：`chromium.launch({ channel: 'chrome', headless: true })`。
- `NODE_PATH` 指到裝有 `playwright-core` 的 `node_modules`（目前裝在當次暫存資料夾的 `pw/node_modules`）。沒有就**先問使用者能不能裝**，不要自己裝套件。
- Playwright 會在目前目錄寫 `.playwright-mcp/`，已列入 `.gitignore`。

## 範本

`tools/dev/verify_example.js`：

```
NODE_PATH=<含 playwright-core 的 node_modules> node tools/dev/verify_example.js <網址> <輸出資料夾> --wait 40
```

- 做的事：桌機 1440 寬開首頁、等 N 秒、讀「西側排隊／東側排隊／平均等待」與選中的按鈕與冷卻字樣、截一屏與整頁；再用手機 375×812（含觸控）截圖；最後印橫向捲動與主控台錯誤數。
- 加自己的步驟：複製範本到暫存資料夾改，不要改範本。步驟寫在檔案中間的註解範例位置，用 `page.getByRole('button', { name: /.../ })` 找按鈕、`page.evaluate(() => document.body.innerText)` 讀數字；每按一下就印一行（時間、做了什麼、看到什麼）。
- 範本內建只讀保護：網址主機不是 `127.0.0.1` 或 `localhost` 時，不該做任何點擊或非 GET。自己加步驟時也要守住（用範本的 `interactive()` 判斷）。

## 規矩

1. **正式站與對外網址只能開頁面、讀文字、截圖**，不可以按控制按鈕、不可以送 POST。要按按鈕只能在本機測試站。
2. 桌機與手機尺寸都要看；回報**主控台錯誤數**與**有沒有橫向捲動**。
3. 版面用資料最多的情況驗（8 倍速、事件多、文字換行），不要只看剛載入的畫面（問題紀錄 #45）。「按下去之後」的狀態要看（例如兩段確認的按鈕）。
4. **無頭瀏覽器量不到真實幀率**（rAF 被降速），幀率只能引用頁面自己量的數字，不要在腳本裡自己算。
5. 冷卻 20 秒現實秒、重置後等 40–60 秒才有車：腳本要等，不要把「等不到」當成壞掉。
6. 感知層沒上線時的數字不能用（`signalforge-test-stack` 第 4 步）。
7. 檢查工具擋掉 Cloudflare 分析信標會造成一個主控台錯誤，回報時註明，不算頁面錯誤。

## 看截圖省用量

整頁截圖很長時先切段或縮小再看。多張截圖先拼成總覽圖再看，不要一張張全尺寸讀。用 `pymupdf`（桌機已裝）拼圖：

```python
import pymupdf, sys, glob
files = sorted(glob.glob(sys.argv[1] + "/*.png"))[:12]   # 輸入資料夾
cols, w = 4, 480                                           # 每張縮成寬 480
imgs = [pymupdf.Pixmap(f) for f in files]
cells = []
for p in imgs:
    s = w / p.width
    cells.append((p, int(p.width * s), int(p.height * s)))
rowh = [max(c[2] for c in cells[i:i + cols]) for i in range(0, len(cells), cols)]
doc = pymupdf.open()
page = doc.new_page(width=w * cols, height=sum(rowh))
y = 0
for r, i in enumerate(range(0, len(cells), cols)):
    for k, (p, cw, ch) in enumerate(cells[i:i + cols]):
        page.insert_image(pymupdf.Rect(k * w, y, k * w + cw, y + ch), pixmap=p)
    y += rowh[r]
page.get_pixmap().save(sys.argv[2])                        # 輸出的總覽圖
```

需要看細節的那一張再單獨讀，或用 `zoom` 裁一塊。

## 回報格式

每個檢查點一行：做了什麼操作、看到什麼數字（例：「按 4×、改善前，20 秒後交織衝突 7 次」）。最後列出**沒驗證到的**（例如沒量幀率、沒測行動網路、沒在正式站按按鈕）。
