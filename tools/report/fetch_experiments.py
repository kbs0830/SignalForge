"""從 controller 的 GET /api/experiments（只讀）取最新對照實驗，寫進 data.json 的 experiments 區塊。
同一組（情境、配置、種子、時長）只取 id 最大的一筆，再對種子平均。
用法：python3 fetch_experiments.py [網址，預設本機 8787]"""
import json
import sys
import urllib.request
from collections import defaultdict
from datetime import datetime

from common import DATA

BASE = sys.argv[1] if len(sys.argv) > 1 else "http://localhost:8787"


def mean(xs):
    xs = [x for x in xs if x is not None]
    return sum(xs) / len(xs) if xs else None


def main():
    req = urllib.request.Request(BASE + "/api/experiments", headers={"User-Agent": "curl/8"})
    body = json.load(urllib.request.urlopen(req, timeout=20))
    rows = [e for e in body["experiments"] if e.get("model") == "interchange"]
    latest = {}
    for e in rows:
        k = (e["scenario"], e["layout"], e["seed"], e["duration_s"])
        if k not in latest or e["id"] > latest[k]["id"]:
            latest[k] = e
    groups = defaultdict(list)
    for (sc, lay, seed, dur), e in latest.items():
        groups[(sc, lay, dur)].append(e)

    cells = {}
    meta = {"fetched": datetime.now().strftime("%Y-%m-%d %H:%M"), "source": "GET /api/experiments（只讀）",
            "rule": "同一組（情境、配置、種子、時長）取 id 最大一筆，再對種子平均", "groups": {}}
    for (sc, lay, dur), es in groups.items():
        es.sort(key=lambda e: e["seed"])
        meta["groups"][f"{sc}/{lay}/{dur}"] = {"seeds": [e["seed"] for e in es], "ids": [e["id"] for e in es]}
        for mode in ("fixed", "smart"):
            ms = [e[mode] for e in es]
            wf = lambda cls: mean([next((r["avg_wait_s"] for r in m["avg_wait_by_route"] if r["class"] == cls), None) for m in ms])
            cell = {
                "avg_wait": mean([m["avg_wait_s"] for m in ms]),
                "avg_wait_min": min(m["avg_wait_s"] for m in ms),
                "avg_wait_max": max(m["avg_wait_s"] for m in ms),
                "p90": mean([m["p90_wait_s"] for m in ms]),
                "max_wait": mean([m["max_wait_s"] for m in ms]),
                "unfinished": mean([m["unfinished"] for m in ms]),
                "passed": mean([m["passed"] for m in ms]),
                "arrived": mean([m["arrived"] for m in ms]),
                "weaving": mean([m["weaving_conflicts"] for m in ms]),
                "weaving_min": min(m["weaving_conflicts"] for m in ms),
                "weaving_max": max(m["weaving_conflicts"] for m in ms),
                "amb_avg": mean([m["ambulance_avg_s"] for m in ms]),
                "w_max_queue": mean([m["max_queue_by_junction"]["w"] for m in ms]),
                "link_full": mean([m["link_full_s"]["eastbound"] + m["link_full_s"]["westbound"] for m in ms]),
                "route_frontage_on_ramp": wf("w_frontage_on_ramp"),
                "route_off_ramp_right": wf("w_off_ramp_right"),
                "route_w_eb": wf("w_eb"),
            }
            cells.setdefault(sc, {}).setdefault(lay, {})[mode] = cell
    # 逐組比較：智慧是否都比固定短
    smart_better = 0
    total = 0
    for (sc, lay, dur), es in groups.items():
        for e in es:
            total += 1
            smart_better += e["smart"]["avg_wait_s"] < e["fixed"]["avg_wait_s"]
    after_longer = 0
    pairs = 0
    for (sc, lay, dur), es in groups.items():
        if lay != "after":
            continue
        for e in es:
            b = latest.get((sc, "before", e["seed"], dur))
            if not b:
                continue
            for mode in ("fixed", "smart"):
                pairs += 1
                after_longer += e[mode]["avg_wait_s"] > b[mode]["avg_wait_s"]
    weave_zero = sum(1 for (sc, lay, dur), es in groups.items() if lay == "after" for e in es for m in ("fixed", "smart") if e[m]["weaving_conflicts"] == 0)
    weave_n = sum(1 for (sc, lay, dur), es in groups.items() if lay == "after" for e in es for m in ("fixed", "smart"))
    meta["tally"] = {"smart_shorter": smart_better, "smart_total": total, "after_longer": after_longer, "after_pairs": pairs,
                     "weave_zero": weave_zero, "weave_total": weave_n}

    data = json.loads(DATA.read_text(encoding="utf-8"))
    data["experiments"] = {"meta": meta, "cells": cells}
    DATA.write_text(json.dumps(data, ensure_ascii=False, indent=1), encoding="utf-8")
    print("tally", meta["tally"])
    for g, v in meta["groups"].items():
        print(g, v["seeds"][0], "-", v["seeds"][-1], "ids", v["ids"])


if __name__ == "__main__":
    main()
