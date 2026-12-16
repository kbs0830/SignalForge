"""一行重產三個檔案：python3 build_all.py [--fetch]
--fetch：先從 controller 重讀對照實驗（只讀 GET）。順序：圖 -> docx（兩遍，目錄頁碼）-> pdf -> pptx -> figures-todo.md"""
import subprocess
import sys
import re
import shutil
from pathlib import Path

import pymupdf

from common import PRIV, HERE
import build_figures
import build_report
from shots import SHOTS

SOFFICE = shutil.which("soffice") or r"C:\Program Files\LibreOffice\program\soffice.exe"


def to_pdf(src: Path, outdir: Path):
    subprocess.run([SOFFICE, "--headless", "--convert-to", "pdf", "--outdir", str(outdir), str(src)],
                   check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=300)


def norm(s):
    return re.sub(r"\s+", "", s)


def find_pages(pdf, headings):
    doc = pymupdf.open(pdf)
    texts = [norm(p.get_text()) for p in doc]
    pages, cur = {}, 2  # 0 封面，1 目錄；索引從 2 起
    for lvl, h in headings:
        key = norm(h)
        for i in range(cur, len(texts)):
            if key in texts[i]:
                pages[h] = i  # 封面是第 0 頁，正文頁碼從目錄頁算 1，所以顯示 i
                cur = i
                break
        else:
            pages[h] = 0
    return pages, len(doc)


def main():
    if "--fetch" in sys.argv:
        import fetch_experiments
        fetch_experiments.main([])  # 不把 build_all 自己的參數傳下去
    build_figures_all()
    docx = PRIV / "SignalForge_期末報告.docx"
    pdf = PRIV / "SignalForge_期末報告.pdf"
    heads, ph = build_report.build(str(docx))
    to_pdf(docx, PRIV)
    pages, n = find_pages(pdf, heads)
    heads, ph = build_report.build(str(docx), pages)
    to_pdf(docx, PRIV)
    pages2, n2 = find_pages(pdf, heads)
    if pages2 != pages:
        heads, ph = build_report.build(str(docx), pages2)
        to_pdf(docx, PRIV)
        pages3, n2 = find_pages(pdf, heads)
        print("目錄頁碼第二遍有變，已重建；最後核對一致：", pages3 == pages2)
    print("docx/pdf 頁數", n2, "版位", ph)
    import build_deck
    build_deck.build(str(PRIV / "SignalForge_簡報.pptx"))
    write_todo()


def build_figures_all():
    for f in (build_figures.fig_phases, build_figures.fig_arch, build_figures.fig_bench, build_figures.fig_payload, build_figures.fig_export,
              build_figures.fig_wait, build_figures.fig_conflict_amb, build_figures.fig_overload,
              build_figures.fig_lab_a, build_figures.fig_lab_b):
        f()


def write_todo():
    lines = ["# 要補的畫面截圖", "",
             "產生檔案：`python3 tools/report/build_all.py`。截圖存成 `docs/presentation/private/figures/shot_<鍵>.png`（PNG），重跑就會自動取代 Word 與簡報裡的版位。",
             "畫面上有姓名、信箱、位址的地方要遮掉。", "",
             "## 自動截圖（正式站只送 GET）", "",
             "    NODE_PATH=<有 playwright-core 的 node_modules> node tools/report/capture_shots.js --out docs/presentation/private/figures",
             "",
             "可加 `--only 鍵,鍵`、`--scale 1`（簡報用 1440x900 與 375x812 原尺寸）、`--base <網址>`。同時寫出 `shots-meta.json`（截圖當下的速度、配置、時相、「資料怎麼來的」那一列的實測值、瀏覽器版本）。",
             "地圖特寫（map_west_left、map_west_through）會輪詢 /api/state 等西側路口進入指定時相才截，不會切換任何控制。截圖前先確認正式站是「改善後」配置，否則左轉時相沒有右轉箭頭。",
             "簡報的兩張圖（`crates/dashboard/slides/img/dash-after.webp`、`dash-mobile.webp`）用 `--scale 1` 截後轉成 WebP（quality 80）。", "",
             "## 全部清單", "",
             "| 鍵（檔名 shot_鍵.png） | 要截什麼 | 網址或來源 | 視角 | 用在 | 取得方式 |", "|---|---|---|---|---|---|"]
    for k, v in SHOTS.items():
        n, url, view, _cap, use, how = v
        lines.append(f"| {k} | {n} | {url} | {view} | {use} | {how} |")
    lines += ["", "## 目前還缺（2026-12-16 重拍後）", "",
              "自動截圖的 8 張都能在主 checkout 重跑補上（dash_desktop、dash_mobile、map_west_left、map_west_through、dash_exp、dash_perf、lab_overview、lab_compare）。",
              "要人工的：dash_before_after（要切配置，正式站不送 POST，需在測試環境）、devtools_h3、jaeger_trace（要 Pi 實機 trace）、admin（要登入）、demo_video（影片未完成）。"]
    (HERE / "figures-todo.md").write_text("\n".join(lines) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
