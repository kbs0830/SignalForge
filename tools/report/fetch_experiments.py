"""重產 data.json 裡由實驗結果算出來的區塊：experiments、leftphase、longrun、recover。

來源（都是 repo 內有紀錄、已審過的）：
  1. 對照實驗：正式站 GET /api/experiments（只讀），取實驗編號 45–64（2026-12-16 加入左轉專用時相、新到達率後在正式站重跑的 20 組）。
     離線或網路不通時改用 --file 讀 docs/experiments/interchange-multiseed-2026-12-16-left-phase.json（同一批資料的原始備份）。
  2. 彙整一律用 tools/experiments/summarize.py 的 summarize()，與 PLAN §9.12 的數字同一個算法。
  3. 左轉車等待、left 被跳過比例、一小時對照、過載恢復：解析 docs/experiments/ 下檔名含 left-phase 的三個文字檔。
  4. 舊→新對照用 docs/experiments/interchange-multiseed-2026-12-16.json（加入左轉專用時相之前的 12-16 版）。

用法：python3 fetch_experiments.py [網址] [--ids 45-64] [--file 路徑]
網址預設 https://traffic.kbs0830.com；只送 GET。"""
import argparse
import json
import re
import sys
import urllib.request
from datetime import datetime

from common import DATA, ROOT

sys.path.insert(0, str(ROOT / "tools" / "experiments"))
import summarize as S  # noqa: E402

EXP_DIR = ROOT / "docs" / "experiments"
NEW_FILE = EXP_DIR / "interchange-multiseed-2026-12-16-left-phase.json"
OLD_FILE = EXP_DIR / "interchange-multiseed-2026-12-16.json"
TABLES = EXP_DIR / "left-phase-tables-2026-12-16.txt"
LONGRUN = EXP_DIR / "overload-longrun-2026-12-16-left-phase.txt"
RECOVER = EXP_DIR / "overload-recover-2026-12-16-left-phase.txt"

SC = {"PeakAsymmetric": "peak_asymmetric", "OffPeakBalanced": "off_peak_balanced"}
LAY = {"Before": "before", "After": "after"}
MODE = {"固定": "fixed", "智慧": "smart"}


def fetch_runs(base, lo, hi):
    req = urllib.request.Request(base.rstrip("/") + "/api/experiments", headers={"User-Agent": "curl/8"})
    body = json.load(urllib.request.urlopen(req, timeout=30))
    rows = [e for e in body["experiments"] if lo <= e["id"] <= hi and e.get("model") == "interchange" and e["duration_s"] == 600]
    if sorted(e["id"] for e in rows) != list(range(lo, hi + 1)):
        raise SystemExit(f"正式站沒有完整的編號 {lo}–{hi}（取到 {sorted(e['id'] for e in rows)}）")
    return rows


def pct(s):
    return float(s.strip().rstrip("%"))


def parse_tables():
    out = {"600": {}, "3600": {}}
    for line in TABLES.read_text(encoding="utf-8").splitlines():
        m = re.match(r"TABLE(600|3600) (\w+) (\w+) (固定|智慧) \| (.*)", line)
        if not m:
            continue
        dur, sc, lay, mode, rest = m.groups()
        c = [x.strip() for x in rest.split("|")]
        lw = re.match(r"([\d.]+)（([\d.]+)）", c[6])
        out[dur].setdefault(SC[sc], {}).setdefault(LAY[lay], {})[MODE[mode]] = {
            "avg_wait": float(c[0]), "p90": float(c[1]), "max_queue": float(c[2]), "end_queue": float(c[3]),
            "passed": float(c[4]), "weaving": float(c[5]), "left_wait": float(lw.group(1)), "left_n": float(lw.group(2)),
            "left_skipped_pct": pct(c[7]), "left_occupy_pct": pct(c[8]),
        }
    return out


def parse_longrun():
    out = {}
    for line in LONGRUN.read_text(encoding="utf-8").splitlines():
        m = re.match(r"(\w+) (\w+)\s+(\d+)s \| 平均等待\s+([\d.]+)/\s*([\d.]+) \| p90\s+([\d.]+)/\s*([\d.]+) \| 結束佇列\s+([\d.]+)/\s*([\d.]+) \| 未駛離\s+([\d.]+)/\s*([\d.]+)", line)
        if not m or m.group(1) not in SC:
            continue
        g = m.groups()
        out.setdefault(SC[g[0]], {}).setdefault(LAY[g[1]], {})[g[2]] = {
            "avg_wait": [float(g[3]), float(g[4])], "p90": [float(g[5]), float(g[6])],
            "end_queue": [float(g[7]), float(g[8])], "unfinished": [float(g[9]), float(g[10])],
        }
    return out


def parse_recover():
    def opt(s):
        m = re.match(r"Some\((\d+)\)", s)
        return int(m.group(1)) if m else None

    out = {}
    for line in RECOVER.read_text(encoding="utf-8").splitlines():
        m = re.match(r"RECOVER (\w+) 種子 (\d+) \| 智慧：峰值 (\d+) 結束 (\d+) 降到一半 (\S+) 秒 回到平常 (\S+) 秒 \| 固定：峰值 (\d+) 結束 (\d+) 降到一半 (\S+) 秒 回到平常 (\S+) 秒", line)
        if not m:
            continue
        g = m.groups()
        row = {"seed": int(g[1])}
        row["smart"] = {"peak": int(g[2]), "end": int(g[3]), "half_s": opt(g[4]), "calm_s": opt(g[5])}
        row["fixed"] = {"peak": int(g[6]), "end": int(g[7]), "half_s": opt(g[8]), "calm_s": opt(g[9])}
        out.setdefault(LAY[g[0]], []).append(row)
    return out


def main(argv=None):
    ap = argparse.ArgumentParser()
    ap.add_argument("base", nargs="?", default="https://traffic.kbs0830.com")
    ap.add_argument("--ids", default="45-64")
    ap.add_argument("--file", help="改讀原始結果檔（不連線）")
    a = ap.parse_args(argv)
    lo, hi = (int(x) for x in a.ids.split("-"))
    if a.file:
        runs = json.load(open(a.file, encoding="utf-8"))["runs"]
        source = f"檔案 {a.file}（同一批實驗編號 {lo}–{hi} 的原始備份）"
    else:
        runs = fetch_runs(a.base, lo, hi)
        source = f"GET /api/experiments（只讀），實驗編號 {lo}–{hi}"
    sm = S.summarize(runs)
    old = S.summarize(S.load(OLD_FILE))
    # 與 repo 內的原始備份核對：同一批資料，彙整結果應該完全相同
    chk = S.summarize(S.load(NEW_FILE))
    same = all(abs(sm[k][f]["mean"] - chk[k][f]["mean"]) < 1e-9 for k in sm if not k.startswith("_") for f in ("avg_wait", "p90", "weaving", "unfinished"))
    weave_zero = sum(1 for r in runs if r["layout"] == "after" for m in ("fixed", "smart") if r[m]["weaving_conflicts"] == 0)
    weave_n = sum(1 for r in runs if r["layout"] == "after" for m in ("fixed", "smart"))
    meta = {
        "fetched": datetime.now().strftime("%Y-%m-%d"), "source": source,
        "ids": sorted(r["id"] for r in runs), "seeds": sorted(sm["peak_asymmetric/before/fixed"]["seeds"]),
        "matches_repo_backup": same,
        "rule": "5 個種子平均（彙整用 tools/experiments/summarize.py），600 秒，救護車每 120 秒",
        "tally": {"smart_shorter": sm["_smart_shorter"]["yes"], "smart_total": sm["_smart_shorter"]["total"],
                  "after_longer": sm["_after_longer"]["yes"], "after_pairs": sm["_after_longer"]["total"],
                  "weave_zero": weave_zero, "weave_total": weave_n},
    }
    cells = {k: v for k, v in sm.items() if not k.startswith("_")}
    prev = {k: {"avg_wait": v["avg_wait"]["mean"]} for k, v in old.items() if not k.startswith("_")}
    data = json.loads(DATA.read_text(encoding="utf-8"))
    data["experiments"] = {"meta": meta, "cells": cells, "prev": prev,
                           "prev_source": "docs/experiments/interchange-multiseed-2026-12-16.json（加入左轉專用時相與新到達率之前的 12-16 版）"}
    data["leftphase"] = {"source": "docs/experiments/left-phase-tables-2026-12-16.txt（PLAN §9.12，commit 795d8af，debug 測試版，與正式站結果同一批種子）", "tables": parse_tables()}
    data["longrun"] = {"source": "docs/experiments/overload-longrun-2026-12-16-left-phase.txt（PLAN §9.12）；每格 [固定, 智慧]", "cells": parse_longrun()}
    data["recover"] = {"source": "docs/experiments/overload-recover-2026-12-16-left-phase.txt（PLAN §9.12）；calm_s＝兩路口合計排隊連續 60 秒不超過 100 台，null＝2 小時內沒達到", "rows": parse_recover()}
    DATA.write_text(json.dumps(data, ensure_ascii=False, indent=1), encoding="utf-8")
    print("來源", source, "；與 repo 備份相同：", same)
    print("tally", meta["tally"])
    print("ids", meta["ids"][0], "-", meta["ids"][-1], "種子", meta["seeds"])


if __name__ == "__main__":
    main()
