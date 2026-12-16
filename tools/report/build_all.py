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
        fetch_experiments.main()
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
    for f in (build_figures.fig_arch, build_figures.fig_bench, build_figures.fig_payload, build_figures.fig_export,
              build_figures.fig_wait, build_figures.fig_conflict_amb, build_figures.fig_overload,
              build_figures.fig_lab_a, build_figures.fig_lab_b):
        f()


def write_todo():
    lines = ["# 要補的畫面截圖", "",
             "產生檔案：`python3 tools/report/build_all.py`。把截圖存成 `docs/presentation/private/figures/shot_<鍵>.png`（PNG），重跑就會自動取代 Word 與簡報裡的版位。",
             "截圖前新畫面要定稿。畫面上有姓名、信箱、位址的地方要遮掉。", "",
             "| 鍵（檔名 shot_鍵.png） | 要截什麼 | 網址或來源 | 視角 | 用在 |", "|---|---|---|---|---|"]
    use = {"dash_desktop": "簡報第 10 頁", "dash_mobile": "簡報第 10 頁", "dash_before_after": "簡報第 2 頁（可選）", "dash_exp": "報告 6.5 節、簡報第 12 頁（可選）",
           "dash_perf": "簡報第 10 頁（可選）", "devtools_h3": "報告 4.3 節、簡報第 7 頁（可選）", "jaeger_trace": "報告 4.5 節",
           "lab_overview": "報告 7.1 節", "lab_compare": "報告 7.6 節", "admin": "報告第 9 節", "demo_video": "簡報第 11 頁"}
    for k, (n, url, view, _) in SHOTS.items():
        lines.append(f"| {k} | {n} | {url} | {view} | {use.get(k, '')} |")
    (HERE / "figures-todo.md").write_text("\n".join(lines) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
