"""重產 data.json 裡由實驗結果算出來的區塊：experiments、leftphase、longrun、recover。

來源（都是 repo 內有紀錄、已審過的）：
  1. 對照實驗：正式站 GET /api/experiments（只讀）。2026-12-17 新模型（現況四時相分開放行、下匝道停等區 9／18 台、匝道保護）
     在正式站重跑：600 秒編號 105–124、3600 秒編號 125–144（12-17 晚上重跑；中午那批是 65–104），各 20 組＝2 情境 × 2 配置 × 種子 20261222–20261226。
     離線或網路不通時改用 --file 讀 docs/experiments/interchange-multiseed-2026-12-17-ramp.json（同一批資料的原始備份，內有 runs_600、runs_3600）。
  2. 彙整在本檔的 summ()（欄位含匝道回堵秒數 ramp_overflow_s）；舊→新對照的舊版是 12-16 左轉專用時相版，
     用 tools/experiments/summarize.py 的 summarize() 彙整。
  3. 左轉車等待、left 被跳過比例、一小時對照、過載恢復：解析 docs/experiments/ 下檔名含 2026-12-17-ramp 的三個文字檔
     （在新模型上用 controller 內標 #[ignore] 或印表的測試重跑的輸出）。

用法：python3 fetch_experiments.py [網址] [--file 路徑]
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
NEW_FILE = EXP_DIR / "interchange-multiseed-2026-12-17-night.json"
OLD_FILE = EXP_DIR / "interchange-multiseed-2026-12-16-left-phase.json"  # 舊→新對照的舊版：12-16 左轉專用時相版
TABLES = EXP_DIR / "left-phase-tables-2026-12-17-ramp.txt"
LONGRUN = EXP_DIR / "overload-longrun-2026-12-17-ramp.txt"
RECOVER = EXP_DIR / "overload-recover-2026-12-17-ramp.txt"

SC = {"PeakAsymmetric": "peak_asymmetric", "OffPeakBalanced": "off_peak_balanced"}
LAY = {"Before": "before", "After": "after"}
MODE = {"固定": "fixed", "智慧": "smart"}
SCEN = ["peak_asymmetric", "off_peak_balanced"]
LAYS = ["before", "after"]
MODES = ["fixed", "smart"]


def fetch_all(base):
    req = urllib.request.Request(base.rstrip("/") + "/api/experiments", headers={"User-Agent": "curl/8"})
    body = json.load(urllib.request.urlopen(req, timeout=30))
    out = {}
    for key, dur, lo, hi in (("runs_600", 600, 105, 124), ("runs_3600", 3600, 125, 144)):
        rows = [e for e in body["experiments"] if lo <= e["id"] <= hi and e.get("model") == "interchange" and e["duration_s"] == dur]
        if sorted(e["id"] for e in rows) != list(range(lo, hi + 1)):
            raise SystemExit(f"正式站沒有完整的編號 {lo}–{hi}（取到 {sorted(e['id'] for e in rows)}）")
        out[key] = rows
    return out


def mean(xs):
    return sum(xs) / len(xs)


def stat(vals):
    return {"mean": mean(vals), "min": min(vals), "max": max(vals), "n": len(vals)}


def summ(runs):
    """每格（情境/配置/模式）5 個種子的平均與最小最大。"""
    out = {}
    for sc in SCEN:
        for lay in LAYS:
            rs = [r for r in runs if r["scenario"] == sc and r["layout"] == lay]
            for mode in MODES:
                ms = [r[mode] for r in rs]
                cell = {
                    "avg_wait": stat([m["avg_wait_s"] for m in ms]),
                    "p90": stat([m["p90_wait_s"] for m in ms]),
                    "max_wait": stat([m["max_wait_s"] for m in ms]),
                    "unfinished": stat([m["unfinished"] for m in ms]),
                    "passed": stat([m["passed"] for m in ms]),
                    "weaving": stat([m["weaving_conflicts"] for m in ms]),
                    "amb_avg": stat([m["ambulance_avg_s"] for m in ms]),
                    "amb_max": stat([m["ambulance_max_s"] for m in ms]),
                    "queue_w": stat([m["max_queue_by_junction"]["w"] for m in ms]),
                    "queue_e": stat([m["max_queue_by_junction"]["e"] for m in ms]),
                    "link_full": stat([sum(m["link_full_s"].values()) for m in ms]),
                    "ramp_w": stat([m["ramp_overflow_s"]["w"] for m in ms]),
                    "ramp_e": stat([m["ramp_overflow_s"]["e"] for m in ms]),
                    "ramp_total": stat([m["ramp_overflow_s"]["w"] + m["ramp_overflow_s"]["e"] for m in ms]),
                    "max_ramp_w": stat([m["max_ramp_overflow"]["w"] for m in ms]),
                    "seeds": [r["seed"] for r in rs],
                }
                by, label = {}, {}
                for m in ms:
                    for x in m["avg_wait_by_route"]:
                        label[x["class"]] = x["label"]
                        by.setdefault(x["class"], [])
                        if x["avg_wait_s"] is not None:  # 某個種子在這條路線沒有車時是 null：不計入
                            by[x["class"]].append(x["avg_wait_s"])
                cell["routes"] = {k: {"label": label[k], "mean": mean(v) if v else None, "n_seeds": len(v)} for k, v in by.items()}
                out[f"{sc}/{lay}/{mode}"] = cell
    return out


def tally(runs):
    """逐種子比較的計數：智慧平均等待比固定短的組數、改善後比現況長的組數、有回堵的組數。"""
    sh = sum(r["smart"]["avg_wait_s"] < r["fixed"]["avg_wait_s"] for r in runs)
    longer = tot = 0
    for sc in SCEN:
        for mode in MODES:
            for sd in sorted({r["seed"] for r in runs}):
                b = next(r for r in runs if (r["scenario"], r["layout"], r["seed"]) == (sc, "before", sd))[mode]["avg_wait_s"]
                a = next(r for r in runs if (r["scenario"], r["layout"], r["seed"]) == (sc, "after", sd))[mode]["avg_wait_s"]
                longer += a > b
                tot += 1
    ro = lambda r, m: r[m]["ramp_overflow_s"]["w"] + r[m]["ramp_overflow_s"]["e"]
    return {
        "smart_shorter": sh, "smart_total": len(runs), "after_longer": longer, "after_pairs": tot,
        "ramp_runs_fixed": sum(ro(r, "fixed") > 0 for r in runs), "ramp_runs_smart": sum(ro(r, "smart") > 0 for r in runs),
        "ramp_runs_after": sum(ro(r, "fixed") > 0 or ro(r, "smart") > 0 for r in runs if r["layout"] == "after"),
        "weave_nonzero": sum(r[m]["weaving_conflicts"] > 0 for r in runs for m in MODES),
        "amb_all_passed": all(r[m]["ambulances"] == r[m]["ambulances_passed"] for r in runs for m in MODES),
    }


def worse_cells(cells):
    """智慧配時比固定配時差的格子（值越大越差的指標）：每格 [指標, 情境, 配置, 固定, 智慧]。"""
    out = []
    for key, f in (("avg_wait", "平均等待"), ("p90", "p90"), ("max_wait", "最大等待"), ("unfinished", "未駛離"), ("queue_w", "西側最大排隊"),
                   ("queue_e", "東側最大排隊"), ("link_full", "連接段滿載秒"), ("ramp_total", "匝道回堵秒"), ("amb_avg", "救護車平均"), ("amb_max", "救護車最長")):
        for sc in SCEN:
            for lay in LAYS:
                a, b = cells[f"{sc}/{lay}/fixed"][key]["mean"], cells[f"{sc}/{lay}/smart"][key]["mean"]
                if b > a + 1e-9:
                    out.append([f, sc, lay, a, b])
    return out


def worse_routes(cells):
    out = []
    for sc in SCEN:
        for lay in LAYS:
            for k, v in cells[f"{sc}/{lay}/fixed"]["routes"].items():
                a, b = v["mean"], cells[f"{sc}/{lay}/smart"]["routes"][k]["mean"]
                if a is not None and b is not None and b > a + 1e-9:
                    out.append([v["label"], k, sc, lay, a, b])
    return out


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
    ap.add_argument("--file", help="改讀原始結果檔（不連線）")
    a = ap.parse_args(argv)
    backup = json.load(open(NEW_FILE, encoding="utf-8"))
    if a.file:
        got = json.load(open(a.file, encoding="utf-8"))
        source = f"檔案 {a.file}（同一批實驗編號 105–144 的原始備份）"
    else:
        got = fetch_all(a.base)
        source = "GET /api/experiments（只讀），實驗編號 105–124（600 秒）與 125–144（3600 秒；12-17 晚上救護車優先綠燈改為維持到開出路口後重跑）"
    r6, r36 = got["runs_600"], got["runs_3600"]
    c6, c36 = summ(r6), summ(r36)
    b6, b36 = summ(backup["runs_600"]), summ(backup["runs_3600"])
    fields = ("avg_wait", "p90", "ramp_total", "unfinished", "link_full", "amb_avg")
    same = all(abs(c[k][f]["mean"] - b[k][f]["mean"]) < 1e-9 for c, b in ((c6, b6), (c36, b36)) for k in c for f in fields)
    old = S.summarize(S.load(OLD_FILE))
    meta = {
        "fetched": datetime.now().strftime("%Y-%m-%d"), "source": source,
        "ids": sorted(r["id"] for r in r6), "ids3600": sorted(r["id"] for r in r36),
        "seeds": sorted(c6["peak_asymmetric/before/fixed"]["seeds"]),
        "matches_repo_backup": same,
        "rule": "5 個種子平均，600 秒與 3600 秒各 20 組，救護車每 120 秒",
        "tally": tally(r6), "tally3600": tally(r36),
    }
    prev = {k: {"avg_wait": v["avg_wait"]["mean"]} for k, v in old.items() if not k.startswith("_")}
    data = json.loads(DATA.read_text(encoding="utf-8"))
    data["experiments"] = {"meta": meta, "cells": c6, "cells3600": c36, "prev": prev,
                           "prev_source": "docs/experiments/interchange-multiseed-2026-12-16-left-phase.json（12-16 左轉專用時相版；現況是三個時相、車道停等區不影響指標）",
                           "worse600": worse_cells(c6), "worse3600": worse_cells(c36),
                           "worse_routes600": worse_routes(c6), "worse_routes3600": worse_routes(c36)}
    data["leftphase"] = {"source": "docs/experiments/left-phase-tables-2026-12-17-ramp.txt（新模型上重跑，controller 的 左轉專用時相對照表 測試輸出）", "tables": parse_tables()}
    data["longrun"] = {"source": "docs/experiments/overload-longrun-2026-12-17-ramp.txt（新模型上重跑，controller 的 長時間對照 測試輸出）；每格 [固定, 智慧]", "cells": parse_longrun()}
    data["recover"] = {"source": "docs/experiments/overload-recover-2026-12-17-ramp.txt（新模型上重跑，controller 的 過載後智慧配時退得回來 測試輸出）；calm_s＝兩路口合計排隊連續 60 秒不超過 100 台，null＝2 小時內沒達到", "rows": parse_recover()}
    DATA.write_text(json.dumps(data, ensure_ascii=False, indent=1), encoding="utf-8")
    print("來源", source, "；與 repo 備份相同：", same)
    print("tally600", meta["tally"]); print("tally3600", meta["tally3600"])
    print("ids", meta["ids"][0], "-", meta["ids"][-1], meta["ids3600"][0], "-", meta["ids3600"][-1], "種子", meta["seeds"])


if __name__ == "__main__":
    main()
