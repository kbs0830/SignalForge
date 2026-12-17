"""把 private/public/ 的兩份公開版 PDF 複製到 crates/dashboard/downloads/（網址不含中文），並寫 manifest.json。
用法：python3 tools/report/publish_downloads.py
PDF 與 manifest.json 不進版控；Trunk 建置時整個 downloads/ 資料夾原樣複製到輸出根目錄。"""
import json
import shutil
import sys

import pymupdf

import ocr_scan

from common import PUBLIC, ROOT

DEST = ROOT / "crates" / "dashboard" / "downloads"
FILES = [  # (manifest 鍵, 來源檔名, 下載檔名)
    ("user-guide", "SignalForge_使用說明_公開版.pdf", "SignalForge-user-guide.pdf"),
    ("report", "SignalForge_期末報告_公開版.pdf", "SignalForge-report.pdf"),
]


def main():
    # 複製前先對來源 PDF 做圖片文字辨識的隱私掃描：有命中（或辨識失敗）就不複製
    srcs = [PUBLIC / f[1] for f in FILES if (PUBLIC / f[1]).exists()]
    if srcs and ocr_scan.main([str(x) for x in srcs]) != 0:
        print("圖片文字掃描有命中或失敗，沒有複製任何 PDF")
        sys.exit(1)
    DEST.mkdir(parents=True, exist_ok=True)
    manifest, missing = {}, []
    for key, src_name, dst_name in FILES:
        src = PUBLIC / src_name
        if not src.exists():
            missing.append(src_name)
            continue
        dst = DEST / dst_name
        shutil.copyfile(src, dst)
        with pymupdf.open(dst) as doc:
            pages = len(doc)
        manifest[key] = {"file": dst_name, "pages": pages, "bytes": dst.stat().st_size}
        print("複製", dst_name, f"{pages} 頁", f"{dst.stat().st_size / 1024:.0f} KB")
    (DEST / "manifest.json").write_text(json.dumps(manifest, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    if missing:
        print("找不到（先跑 build_all.py --public）：", ", ".join(missing))
        sys.exit(1)


if __name__ == "__main__":
    main()
