"""一行重產三個檔案：python3 build_all.py [--fetch] [--report-only] [--public]
--public：只產公開版（期末報告無學號、使用說明無後台與錄影章節、guide.html），並複製 PDF 到 crates/dashboard/downloads/。
--fetch：先從 controller 重讀對照實驗（只讀 GET）。順序：圖 -> docx 與 pdf（用 Word，目錄頁碼迭代到一致；Word 開著就退回 LibreOffice）-> pptx -> figures-todo.md"""
import subprocess
import sys
import re
import shutil
from pathlib import Path

import pymupdf

from common import PRIV, PUBLIC, HERE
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


def word_pass(docx, pdf, js):
    """用真的 Word 匯出 PDF 並回傳 (標題頁碼, 總頁數)。Word 已在跑時回傳 None。"""
    r = subprocess.run(["pwsh", "-NoProfile", "-File", str(HERE / "word_export.ps1"), str(docx), str(pdf), str(js)],
                       capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=600)
    if r.returncode == 3:
        return None
    if r.returncode != 0:
        raise RuntimeError(r.stdout + r.stderr)
    import json
    j = json.loads(Path(js).read_text(encoding="utf-8"))
    return j["pages"], j["total"]


def report_only(public=False):
    """只產報告（docx 與 pdf），不產簡報。優先用真的 Word 排版與匯出 PDF；Word 已被使用者開著就退回 LibreOffice。
    public=True：公開版（表格不含學號），輸出到 private/public/，不動原本含學號的版本。"""
    build_figures_all()
    outdir = PUBLIC if public else PRIV
    outdir.mkdir(parents=True, exist_ok=True)
    suffix = "_公開版" if public else ""
    docx = outdir / f"SignalForge_期末報告{suffix}.docx"
    pdf = outdir / f"SignalForge_期末報告{suffix}.pdf"
    js = outdir / "report_pages.json"
    kw = {"public": True} if public else {}
    heads, ph = build_report.build(str(docx), **kw)
    res = word_pass(docx, pdf, js)
    if res is None:
        print("Word 已在執行，改用 LibreOffice（排版與 Word 不同）")
        to_pdf(docx, outdir)
        pages, n = find_pages(pdf, heads)
        heads, ph = build_report.build(str(docx), pages, **kw)
        to_pdf(docx, outdir)
        print("LibreOffice 頁數", n, "版位", ph)
        return
    pages, total = res
    for _ in range(3):
        heads, ph = build_report.build(str(docx), pages, **kw)
        pages2, total = word_pass(docx, pdf, js)
        if pages2 == pages:
            break
        pages = pages2
    print("Word 頁數", total, "目錄頁碼與實際一致：", pages2 == pages, "版位", ph)


def public_all():
    """公開版全套：期末報告（無學號）、使用說明（無後台與錄影章節）docx＋pdf、guide.html，再複製進 downloads/。"""
    report_only(public=True)
    import build_guide
    build_guide.main(["--public"])
    build_guide.main(["--html"])
    import publish_downloads
    publish_downloads.main()


def main():
    if "--public" in sys.argv:
        public_all()
        return
    if "--report-only" in sys.argv:
        report_only()
        return
    if "--fetch" in sys.argv:
        import fetch_experiments
        fetch_experiments.main([])  # 不把 build_all 自己的參數傳下去
    # 報告與 --report-only 走同一條路：優先用真的 Word 排版與匯出，目錄頁碼才會和 Word 開起來一致
    report_only()
    build_flowcharts_all()
    import build_deck
    build_deck.build(str(PRIV / "SignalForge_簡報.pptx"))
    write_todo()


def build_flowcharts_all():
    """簡報與素材包用的流程圖（報告本身不用）。"""
    import build_flowcharts as bf
    for f in (bf.flow_a, bf.flow_c, bf.flow_d, bf.flow_e, bf.flow_f):
        f()


def build_figures_all():
    for f in (build_figures.fig_phases, build_figures.fig_arch, build_figures.fig_bench, build_figures.fig_payload, build_figures.fig_export,
              build_figures.fig_wait, build_figures.fig_conflict_amb, build_figures.fig_overload,
              build_figures.fig_lab_a, build_figures.fig_lab_b, build_figures.fig_h3):
        f()


def write_todo():
    lines = ["# 要補的畫面截圖", "",
             "產生檔案：`python3 tools/report/build_all.py`。截圖存成 `docs/presentation/private/figures/shot_<鍵>.png`（PNG），重跑就會自動取代 Word 與簡報裡的版位。",
             "畫面上有姓名、信箱、位址的地方要遮掉。", "",
             "## 自動截圖（正式站只送 GET）", "",
             "    NODE_PATH=<有 playwright-core 的 node_modules> node tools/report/capture_shots.js --out docs/presentation/private/figures",
             "",
             "後台、Jaeger、h3 三張要明確指定：`--only admin,jaeger_trace,devtools_h3 --local <本機 controller 網址> --jaeger <本機 Jaeger 網址>`（只送 GET，紀錄寫到 `shots-meta-local.json`）；h3 先寫 `h3-meta.json`，再由 `build_figures.py` 畫成表格圖。",
             "可加 `--only 鍵,鍵`、`--scale 1`（簡報用 1440x900 與 375x812 原尺寸）、`--base <網址>`。同時寫出 `shots-meta.json`（截圖當下的速度、配置、時相、「資料怎麼來的」那一列的實測值、瀏覽器版本）。",
             "地圖特寫（map_west_left、map_west_through）會輪詢 /api/state 等西側路口進入指定時相才截，不會切換任何控制。截圖前先確認正式站是「改善後」配置，否則左轉時相沒有右轉箭頭。",
             "簡報的兩張圖（`crates/dashboard/slides/img/dash-after.webp`、`dash-mobile.webp`）用 `--scale 1` 截後轉成 WebP（quality 80）。", "",
             "## 全部清單", "",
             "| 鍵（檔名 shot_鍵.png） | 要截什麼 | 網址或來源 | 視角 | 用在 | 取得方式 |", "|---|---|---|---|---|---|"]
    for k, v in SHOTS.items():
        n, url, view, _cap, use, how = v
        lines.append(f"| {k} | {n} | {url} | {view} | {use} | {how} |")
    lines += ["", "## 目前還缺（2026-12-16 晚）", "",
              "自動截圖的 8 張都能在主 checkout 重跑補上（dash_desktop、dash_mobile、map_west_left、map_west_through、dash_exp、dash_perf、lab_overview、lab_compare）。",
              "已補：admin（桌機本機 /admin）、devtools_h3（用 Performance API 與 CDP 實測的協定表，不是開發者工具截圖；第一次載入是 h2，重新整理後是 h3）。",
              "jaeger_trace 只拿到控制器端的 trace（coap.on_queue 接 engine.report），沒有 Pi 的 sensor.report，跨裝置的 trace 要等 Pi 實機匯出 trace 才有。",
              "仍要人工的：dash_before_after（要切配置，正式站不送 POST，需在測試環境）、demo_video（影片未完成）、DevTools Network 分頁的真截圖（可選）。"]
    (HERE / "figures-todo.md").write_text("\n".join(lines) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
