#!/usr/bin/env python3
"""從多種子對照實驗的 JSON 算出文件用的彙整數字（只用標準庫）。

用法：
    python3 tools/experiments/summarize.py [json 路徑]            # 人看的表
    python3 tools/experiments/summarize.py [json 路徑] --json     # 機器讀的 JSON
    python3 tools/experiments/summarize.py 新.json --compare 舊.json   # 逐格列出舊 → 新

預設讀 docs/experiments/interchange-multiseed-2026-12-16-left-phase.json（加入左轉專用時相後的重跑）。
每格是 5 個種子的平均，括號內是最小–最大。配置 before／after＝改善前／改善後。
"""
import json
import sys
from collections import defaultdict
from pathlib import Path

DEFAULT = Path(__file__).resolve().parents[2] / "docs/experiments/interchange-multiseed-2026-12-16-left-phase.json"
SCEN = ["peak_asymmetric", "off_peak_balanced"]
LAYOUT = ["before", "after"]
MODE = ["fixed", "smart"]


def mean(xs):
    return sum(xs) / len(xs)


def load(path):
    return json.load(open(path, encoding="utf-8"))["runs"]


def stat(vals):
    return {"mean": mean(vals), "min": min(vals), "max": max(vals), "n": len(vals)}


def summarize(runs):
    out = {}
    for sc in SCEN:
        for lay in LAYOUT:
            rs = [r for r in runs if r["scenario"] == sc and r["layout"] == lay]
            for mode in MODE:
                ms = [r[mode] for r in rs]
                cell = {
                    "avg_wait": stat([m["avg_wait_s"] for m in ms]),
                    "p90": stat([m["p90_wait_s"] for m in ms]),
                    "max_wait": stat([m["max_wait_s"] for m in ms]),
                    "unfinished": stat([m["unfinished"] for m in ms]),
                    "weaving": stat([m["weaving_conflicts"] for m in ms]),
                    "amb_avg": stat([m["ambulance_avg_s"] for m in ms]),
                    "amb_max": stat([m["ambulance_max_s"] for m in ms]),
                    "queue_w": stat([m["max_queue_by_junction"]["w"] for m in ms]),
                    "queue_e": stat([m["max_queue_by_junction"]["e"] for m in ms]),
                    "link_full": stat([sum(m["link_full_s"].values()) for m in ms]),
                    "seeds": [r["seed"] for r in rs],
                }
                # 各路線平均等待：5 種子平均（以車數加權前先取各種子的平均，與舊表一致）
                by = defaultdict(list)
                label = {}
                for m in ms:
                    for x in m["avg_wait_by_route"]:
                        label[x["class"]] = x["label"]
                        # 某個種子在這條路線沒有車（n＝0）時平均等待是 null：不計入，n_seeds 照實變少
                        if x["avg_wait_s"] is not None:
                            by[x["class"]].append(x["avg_wait_s"])
                        else:
                            by.setdefault(x["class"], [])
                cell["routes"] = {
                    k: {"label": label[k], "mean": mean(v) if v else None, "n_seeds": len(v)} for k, v in by.items()
                }
                out[f"{sc}/{lay}/{mode}"] = cell
    # 每種子逐組比較（智慧是否都比固定短）
    cmp_ = []
    for sc in SCEN:
        for lay in LAYOUT:
            for r in [r for r in runs if r["scenario"] == sc and r["layout"] == lay]:
                cmp_.append({"scenario": sc, "layout": lay, "seed": r["seed"],
                             "smart_shorter": r["smart"]["avg_wait_s"] < r["fixed"]["avg_wait_s"]})
    out["_smart_shorter"] = {"yes": sum(c["smart_shorter"] for c in cmp_), "total": len(cmp_)}
    # after 與 before 的整體平均等待（同模式同種子）
    ab = []
    for sc in SCEN:
        for mode in MODE:
            for s in sorted({r["seed"] for r in runs}):
                b = next(r for r in runs if (r["scenario"], r["layout"], r["seed"]) == (sc, "before", s))[mode]["avg_wait_s"]
                a = next(r for r in runs if (r["scenario"], r["layout"], r["seed"]) == (sc, "after", s))[mode]["avg_wait_s"]
                ab.append(a > b)
    out["_after_longer"] = {"yes": sum(ab), "total": len(ab)}
    return out


def f(s, d=1, rng=True):
    t = f"{s['mean']:.{d}f}"
    if rng:
        t += f"［{s['min']:.{d}f}–{s['max']:.{d}f}］"
    return t


def table(sm):
    names = {"peak_asymmetric": "尖峰不對稱", "off_peak_balanced": "離峰均衡"}
    for sc in SCEN:
        print(f"\n== {names[sc]} ==  順序：before 固定｜before 智慧｜after 固定｜after 智慧")
        cells = [sm[f"{sc}/{l}/{m}"] for l in LAYOUT for m in MODE]
        rows = [
            ("平均等待(s)", "avg_wait", 1, True), ("p90(s)", "p90", 1, False), ("最大等待(s)", "max_wait", 1, False),
            ("未駛離(台)", "unfinished", 1, False), ("交織衝突(次)", "weaving", 1, True),
            ("救護車平均(s)", "amb_avg", 1, False), ("救護車最大(s)", "amb_max", 1, False),
            ("西路口最大排隊", "queue_w", 1, False), ("東路口最大排隊", "queue_e", 1, False),
            ("連接段滿載秒(合計)", "link_full", 1, True),
        ]
        for lab, key, d, rng in rows:
            print(f"{lab:<16} " + "｜".join(f(c[key], d, rng) for c in cells))
        print("各路線平均等待（秒；before 固定／智慧 → after 固定／智慧；after 沒有的路線以 - 表示）")
        classes = list(cells[0]["routes"].keys())
        for k in classes:
            v = []
            for c in cells:
                m = c["routes"].get(k, {}).get("mean")
                v.append(f"{m:.1f}" if m is not None else "-")
            print(f"  {cells[0]['routes'][k]['label']:<22} {v[0]}／{v[1]} → {v[2]}／{v[3]}")
    print(f"\n智慧平均等待比固定短的組數：{sm['_smart_shorter']['yes']}／{sm['_smart_shorter']['total']}")
    print(f"after 平均等待比 before 長的組數（同情境、模式、種子）：{sm['_after_longer']['yes']}／{sm['_after_longer']['total']}")


def compare(new, old):
    print("逐格比較（平均等待與 p90 與最大等待）：舊 → 新")
    for k in new:
        if k.startswith("_"):
            continue
        for key in ("avg_wait", "p90", "max_wait", "weaving", "amb_avg", "unfinished"):
            a, b = old[k][key], new[k][key]
            mark = "" if abs(a["mean"] - b["mean"]) < 0.05 else "  <== 變了"
            print(f"{k:<38}{key:<10} {a['mean']:.1f} → {b['mean']:.1f}{mark}")


def main():
    args = [a for a in sys.argv[1:]]
    cmp_path = None
    if "--compare" in args:
        i = args.index("--compare")
        cmp_path = args[i + 1]
        del args[i:i + 2]
    as_json = "--json" in args
    args = [a for a in args if a != "--json"]
    path = Path(args[0]) if args else DEFAULT
    sm = summarize(load(path))
    if cmp_path:
        compare(sm, summarize(load(cmp_path)))
    elif as_json:
        print(json.dumps(sm, ensure_ascii=False, indent=1))
    else:
        table(sm)


if __name__ == "__main__":
    main()
