"""PDF 圖片文字辨識隱私掃描：python3 ocr_scan.py <pdf> [<pdf> ...] [--dpi 200]
把每頁轉成圖，用 tesseract（eng+chi_tra）辨識，套 tools/dev/privacy_scan.py 同一組樣式，
另加：這台電腦的名稱（只比對）、.local／.lan／tailscale／ts.net 這類主機名稱字樣。
只印頁碼與命中的種類，不印命中的字串。有命中結束碼 1，tesseract 不在也算失敗（結束碼 2）。
文件用的位址（127.0.0.1、0.0.0.0、203.0.113.x 等）不算（沿用 privacy_scan 的排除）。"""
import importlib.util
import os
import re
import shutil
import socket
import subprocess
import sys
import tempfile
from pathlib import Path

import pymupdf

ROOT = Path(__file__).resolve().parents[2]
_spec = importlib.util.spec_from_file_location("privacy_scan", ROOT / "tools" / "dev" / "privacy_scan.py")
_ps = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(_ps)

EXTRA = [
    ("主機名稱字樣", re.compile(r"\.local\b|\.lan\b|tailscale|ts\.net", re.I)),
    ("信箱（一般）", re.compile(r"[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+\.[A-Za-z]{2,}")),
]


def tesseract():
    t = shutil.which("tesseract") or r"C:\Program Files\Tesseract-OCR\tesseract.exe"
    return t if Path(t).exists() or shutil.which("tesseract") else None


def scan_pdf(pdf, dpi=200):
    """回傳 [(頁碼, 種類)]；辨識失敗丟錯。"""
    tess = tesseract()
    if not tess:
        raise RuntimeError("找不到 tesseract")
    env = dict(os.environ)
    env.setdefault("TESSDATA_PREFIX", str(Path(os.environ.get("LOCALAPPDATA", "")) / "tessdata"))
    host = socket.gethostname().lower()
    hits = []
    with pymupdf.open(pdf) as doc, tempfile.TemporaryDirectory() as tmp:
        for i, page in enumerate(doc, 1):
            png = Path(tmp) / f"p{i}.png"
            page.get_pixmap(dpi=dpi).save(png)
            r = subprocess.run([tess, str(png), "stdout", "-l", "eng+chi_tra", "--psm", "11"],
                               capture_output=True, text=True, encoding="utf-8", errors="replace", env=env, timeout=300)
            if r.returncode != 0:
                raise RuntimeError(f"tesseract 失敗（第 {i} 頁）")
            text = r.stdout
            kinds = set()
            for name, rx in _ps.PATTERNS + EXTRA:
                if rx.search(text):
                    kinds.add(name)
            if host and len(host) >= 4 and host in text.lower().replace(" ", ""):
                kinds.add("本機電腦名稱")
            hits += [(i, k) for k in sorted(kinds)]
    return hits


def main(argv=None):
    argv = sys.argv[1:] if argv is None else argv
    dpi = 200
    if "--dpi" in argv:
        k = argv.index("--dpi"); dpi = int(argv[k + 1]); del argv[k:k + 2]
    bad = 0
    for f in argv:
        try:
            hits = scan_pdf(f, dpi)
        except RuntimeError as e:
            print(Path(f).name.encode("unicode_escape").decode(), "錯誤:", e)
            return 2
        print(f"{Path(f).name}：", "OCR 掃描乾淨（0 命中）" if not hits else "；".join(f"第 {p} 頁 {k}" for p, k in hits))
        bad += len(hits)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
