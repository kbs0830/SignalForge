"""提交與推送前的隱私掃描（repo 是公開的）。只讀 git，不連線，不需第三方套件。

    python3 tools/dev/privacy_scan.py

掃兩份差異裡「新增的行」（--unified=0，只看 + 開頭）：
  1. git diff --cached          （準備提交的）
  2. git diff origin/main..HEAD （已提交、還沒推送的）
命中時印「檔名:行號 樣式 遮罩後的字串」；結束碼 0 = 乾淨，1 = 有命中。

若 docs/presentation/private/members.md 存在，另外檢查：
  - 新增行含學號 -> 算失敗
  - 新增行含組員姓名 -> 只提醒（簡報網頁本來就有姓名），不算失敗
  輸出一律用〔組員 N〕代替姓名，學號只印遮罩。

樣式字串用拼接寫出，避免這支腳本掃到自己。
"""
import re
import subprocess
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]

# (名稱, 正規式)
PATTERNS = [
    ("IPv4", re.compile(
        r"(?<![\d.])(?!127\.|0\.0\.0\.0|203\.0\.113\.|198\.51\.100\.|192\.0\.2\.)"
        r"(?:25[0-5]|2[0-4]\d|1?\d?\d)(?:\.(?:25[0-5]|2[0-4]\d|1?\d?\d)){3}(?![\d.]*\d)")),
    ("Windows 使用者路徑", re.compile("C:" + r"[\\/]+Users", re.I)),
    ("macOS 使用者路徑", re.compile("/" + "Users/")),
    ("Git Bash 使用者路徑", re.compile("/c/" + "Users/", re.I)),
    ("信箱（gmail）", re.compile("@" + "gmail", re.I)),
    ("長十六進位（疑似指紋或金鑰）", re.compile(r"[0-9a-fA-F]{40,}")),
    ("JWT", re.compile("eyJ" + r"[A-Za-z0-9_-]{5,}")),
    ("憑證指紋欄位", re.compile("peer" + "_sha256")),
    ("暫存資料夾名稱", re.compile("scratch" + "pad", re.I)),
    ("編譯暫存目錄名稱", re.compile("sf-" + "build")),
    ("硬碟型號", re.compile("CT" + "1000|MX" + "500")),
]

STUDENT_ID = re.compile(r"\b[A-Za-z]\d{8,10}\b")


def mask(s: str) -> str:
    """遮掉中間，只留頭尾各 2 個字元。"""
    if len(s) <= 6:
        return s[0] + "*" * (len(s) - 1)
    return s[:2] + "*" * (len(s) - 4) + s[-2:]


def git(*args) -> str:
    r = subprocess.run(["git", *args], cwd=REPO, capture_output=True, text=True,
                       encoding="utf-8", errors="replace")
    return r.stdout if r.returncode == 0 else ""


def added_lines(diff: str):
    """解析 unified=0 的差異，產生 (檔名, 行號, 內容)。"""
    path, lineno = None, 0
    for raw in diff.splitlines():
        if raw.startswith("+++ "):
            path = raw[6:] if raw.startswith("+++ b/") else None
        elif raw.startswith("@@"):
            m = re.search(r"\+(\d+)", raw)
            lineno = int(m.group(1)) if m else 0
        elif raw.startswith("+") and not raw.startswith("+++"):
            if path:
                yield path, lineno, raw[1:]
            lineno += 1


def load_members():
    """回傳 (學號集合, 姓名清單)。檔案不存在就回空的。"""
    p = REPO / "docs" / "presentation" / "private" / "members.md"
    if not p.exists():
        return set(), []
    ids, names = set(), []
    name_col = None
    for line in p.read_text(encoding="utf-8", errors="replace").splitlines():
        if not line.startswith("|"):
            continue
        cells = [c.strip() for c in line.strip().strip("|").split("|")]
        if any("姓名" in c for c in cells):
            name_col = next(i for i, c in enumerate(cells) if "姓名" in c)
            continue
        found = [i for i, c in enumerate(cells) if STUDENT_ID.fullmatch(c)]
        for i in found:
            ids.add(cells[i])
            # 姓名欄：標題指定的欄位；沒有標題就取學號左邊一欄
            j = name_col if name_col is not None else i - 1
            if 0 <= j < len(cells) and cells[j] and not re.fullmatch(r"[-: ]*", cells[j]):
                names.append(cells[j])
    return ids, list(dict.fromkeys(names))


def main() -> int:
    sources = [("暫存區", git("diff", "--cached", "--unified=0", "--no-color")),
               ("尚未推送", git("diff", "origin/main..HEAD", "--unified=0", "--no-color"))]
    ids, names = load_members()
    hits = 0
    reminders = set()
    seen = set()
    for label, diff in sources:
        for path, no, text in added_lines(diff):
            if (path, no, text) in seen:
                continue
            seen.add((path, no, text))
            for name, rx in PATTERNS:
                for m in rx.finditer(text):
                    hits += 1
                    print(f"[{label}] {path}:{no}  {name}  {mask(m.group(0))}")
            for sid in ids:
                if sid in text:
                    hits += 1
                    print(f"[{label}] {path}:{no}  組員學號  {mask(sid)}")
            for i, n in enumerate(names, 1):
                if n in text:
                    reminders.add((path, no, i))
    for path, no, i in sorted(reminders):
        print(f"提醒：{path}:{no} 含〔組員 {i}〕的姓名（簡報網頁本來就有，確認不是不該公開的地方）")
    if not any(d for _, d in sources):
        print("沒有可掃的差異（暫存區是空的，或 origin/main 不存在）。")
    print("結果：" + ("有命中，不可推送。" if hits else "乾淨。") + f"（命中 {hits} 筆）")
    return 1 if hits else 0


if __name__ == "__main__":
    sys.exit(main())
