# -*- coding: utf-8 -*-
"""把我們的模型（ours.json）與 SUMO（sumo_all.json）的結果合併成比較表（markdown）。"""
import json
import statistics
import sys

ours = json.load(open(sys.argv[1], encoding="utf-8"))
sumo = json.load(open(sys.argv[2], encoding="utf-8"))


def ms(xs):
    return statistics.fmean(xs), (statistics.stdev(xs) if len(xs) > 1 else 0.0)


rows = {}
for sc in ours["scenarios"]:
    runs = sc["result"]["runs"]
    rows[sc["id"]] = {
        "ours": {
            "delay": ms([r["mean_delay_s"] for r in runs]),
            "p95": ms([r["p95_delay_s"] for r in runs]),
            "thr": ms([r["throughput_vph"] for r in runs]),
            "q": ms([r["max_queue_veh"] for r in runs]),
            "stops": ms([r["mean_stops"] for r in runs]),
            "n": ms([r["spawned"] for r in runs]),
        }
    }
for model in ("idm", "krauss", "idm_tc"):
    for sid in rows:
        rs = [r for r in sumo if r["sc"] == sid and r["model"] == model]
        rows[sid][model] = {
            "delay": ms([r["t600"]["mean_delay"] for r in rs]),
            "p95": ms([r["t600"]["p95_delay"] for r in rs]),
            "thr": ms([r["t600"]["throughput"] for r in rs]),
            "q": ms([r["t600"]["max_queue"] for r in rs]),
            "stops": ms([r["t600"]["mean_stops"] for r in rs]),
            "n": ms([r["t600"]["n"] for r in rs]),
            "warm_delay": ms([r["warm"]["mean_delay"] for r in rs]),
            "warm_thr": ms([r["warm"]["throughput"] for r in rs]),
            "warm_q": ms([r["warm"]["max_queue"] for r in rs]),
            "coll": sum(r["collisions"] for r in rs),
            "wait": sum(r["still_waiting_insert"] for r in rs),
        }
json.dump(rows, open(sys.argv[3], "w", encoding="utf-8"), indent=1, ensure_ascii=False)


def cell(m, k, d=1):
    a, s = m[k]
    return ("%." + str(d) + "f ± %." + str(d) + "f") % (a, s)


order = [s["id"] for s in ours["scenarios"]]
for title, k, d in (("平均延滯 (s)", "delay", 1), ("p95 延滯 (s)", "p95", 1), ("通過量 (veh/h)", "thr", 0), ("最大排隊 (veh)", "q", 1), ("平均停車次數", "stops", 2), ("產生車數", "n", 0)):
    print("\n###", title)
    print("| 情境 | 我們 | SUMO-IDM | SUMO-Krauss | IDM/我們 | Krauss/我們 | IDM+tc4.1（敏感度） |")
    print("|---|---|---|---|---|---|---|")
    for sid in order:
        r = rows[sid]
        o, i, kk = r["ours"][k][0], r["idm"][k][0], r["krauss"][k][0]
        print("| %s | %s | %s | %s | %s | %s | %s |" % (sid, cell(r["ours"], k, d), cell(r["idm"], k, d), cell(r["krauss"], k, d),
              ("%+.0f%%" % ((i / o - 1) * 100)) if o else "-", ("%+.0f%%" % ((kk / o - 1) * 100)) if o else "-", cell(r["idm_tc"], k, d)))
print("\n### 暖機版（SUMO only，出發於 300–900 s 的車在 900 s 評估）")
print("| 情境 | IDM 延滯 | IDM 通過量 | IDM 最大排隊 | Krauss 延滯 | Krauss 通過量 | Krauss 最大排隊 |")
print("|---|---|---|---|---|---|---|")
for sid in order:
    r = rows[sid]
    print("| %s | %s | %s | %s | %s | %s | %s |" % (sid, cell(r["idm"], "warm_delay"), cell(r["idm"], "warm_thr", 0), cell(r["idm"], "warm_q"),
          cell(r["krauss"], "warm_delay"), cell(r["krauss"], "warm_thr", 0), cell(r["krauss"], "warm_q")))
print("\n### SUMO 碰撞與未插入")
for sid in order:
    r = rows[sid]
    print(sid, "IDM coll", r["idm"]["coll"], "wait", r["idm"]["wait"], "| Krauss coll", r["krauss"]["coll"], "wait", r["krauss"]["wait"], "| tc coll", r["idm_tc"]["coll"], "wait", r["idm_tc"]["wait"])


# ---- 排序一致性 ----
def ranks(xs):
    order = sorted(range(len(xs)), key=lambda i: xs[i])
    r = [0.0] * len(xs)
    i = 0
    while i < len(order):
        j = i
        while j + 1 < len(order) and xs[order[j + 1]] == xs[order[i]]:
            j += 1
        for k in range(i, j + 1):
            r[order[k]] = (i + j) / 2.0 + 1
        i = j + 1
    return r


def spearman(a, b):
    ra, rb = ranks(a), ranks(b)
    ma, mb = statistics.fmean(ra), statistics.fmean(rb)
    num = sum((x - ma) * (y - mb) for x, y in zip(ra, rb))
    den = (sum((x - ma) ** 2 for x in ra) * sum((y - mb) ** 2 for y in rb)) ** 0.5
    return num / den if den else float("nan")


uniq = [s for s in order if s not in ("offset_left_cross", "jp_right_turn_lane")]
print("\n### 排序一致性（%d 個不同路網，依平均延滯）" % len(uniq))
for k, name in (("delay", "平均延滯"), ("thr", "通過量"), ("q", "最大排隊")):
    o = [rows[s]["ours"][k][0] for s in uniq]
    for m in ("idm", "krauss", "idm_tc"):
        v = [rows[s][m][k][0] for s in uniq]
        print("- %s：我們 vs %s Spearman ρ = %.2f" % (name, m, spearman(o, v)))
print("\n延滯排名（1=最低）：")
for m in ("ours", "idm", "krauss"):
    v = [rows[s][m]["delay"][0] for s in uniq]
    rk = ranks(v)
    print("- %s：%s" % (m, "；".join("%s=%d" % (s, int(r)) for s, r in zip(uniq, rk))))
print("\n### 成對比較（延滯差是否大於兩者 sd 之和）")
pairs = [("cross_shared", "cross_permissive"), ("cross_protected", "cross_permissive"), ("cross", "cross_permissive"), ("cross_protected", "cross"),
         ("simple_cross", "cross_permissive"), ("offset_left_cross", "cross_permissive")]
for a, b in pairs:
    line = []
    for m in ("ours", "idm", "krauss"):
        da, sa = rows[a][m]["delay"]
        db, sb = rows[b][m]["delay"]
        diff = da - db
        sig = abs(diff) > (sa + sb)
        line.append("%s %+.1f s (%s)" % (m, diff, "顯著" if sig else "不顯著"))
    print("- %s − %s：%s" % (a, b, "；".join(line)))
