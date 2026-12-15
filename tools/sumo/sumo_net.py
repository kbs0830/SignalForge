# -*- coding: utf-8 -*-
"""由實驗室模型輸出的 JSON（sf-sumo-export）產生 SUMO plain XML（nod/edg/con/tll），再用 netconvert 建路網。

幾何對應（右側通行座標；日本靠左用 netconvert --lefthand，見 README）：
- 路口中心在 (0,0)；每個來向一個外端節點，距離 = 路口半徑 + 進口長度（與模型相同的 150 m 進口）。
- 進口邊 I<arm>（外端→中心）車道數 = 模型進口車道數；出口邊 O<arm>（中心→外端）車道數 = 模型出口車道數。
- 模型車道 0 是行車方向最左；SUMO 車道 0 是最右，所以 SUMO 車道 = n-1-模型車道。
- 動線（進口車道→出口來向）與出口車道的配對照 crates/shared/src/lab/net.rs 的 build_moves 重寫一次。
- 路口內動線速度照模型：直行 min(限速,13.9)、左轉 6、右轉 5 m/s（以 connection 的 speed 屬性設定）。
- 時相：每個時相 = 綠燈秒數（G/g）＋黃燈（y）＋全紅（r），數值取自模型 layout().phases。
"""
import math
import os
import subprocess
import sys
import json

LANE_W = 3.25  # 與 crates/shared/src/lab/params.rs 的 LANE_W 一致
SPEED_THROUGH_CAP = 13.9
SPEED_LEFT = 6.0
SPEED_RIGHT = 5.0
SPEED_RING = 7.0


def sumo_home():
    import sumo
    return sumo.SUMO_HOME


def netconvert_exe():
    return os.path.join(sumo_home(), "bin", "netconvert.exe")


def norm_deg(d):
    while d > 180:
        d -= 360
    while d <= -180:
        d += 360
    return d


def classify(a_in, a_out):
    tau = norm_deg(a_out - a_in - 180.0)
    if tau > 35:
        return "left"
    if tau < -35:
        return "right"
    return "through"


def node_radius(node):
    ctl = node["control"]
    if isinstance(ctl, dict) and ctl.get("type") == "roundabout":
        return ctl["radius_m"] + 1.0
    widest = max(len(a["in_lanes"]) + a["out_lanes"] for a in node["arms"])
    return min(max(widest * LANE_W / 2.0 + 2.0, 8.0), 40.0)


def moves_of(node):
    """回傳動線清單：dict(arm, lane, out, turn, out_lane)，與 net.rs 的 build_moves 一致。"""
    arms = node["arms"]
    mv = []
    for ai, arm in enumerate(arms):
        for l, lane in enumerate(arm["in_lanes"]):
            for o in lane["to"]:
                turn = classify(arm["angle_deg"], arms[o]["angle_deg"])
                serving = [i for i, ln in enumerate(arm["in_lanes"]) if o in ln["to"]]
                r = serving.index(l)
                n_out = max(arms[o]["out_lanes"], 1)
                if turn == "right":
                    out_lane = n_out - 1 - min(len(serving) - 1 - r, n_out - 1)
                else:
                    out_lane = min(r, n_out - 1)
                mv.append(dict(arm=ai, lane=l, out=o, turn=turn, out_lane=out_lane))
    return mv


def out_probs(node, flow, arm):
    """與 control.rs 的 out_probs 相同：各去向機率。"""
    a = node["arms"][arm]
    outs = sorted({o for ln in a["in_lanes"] for o in ln["to"]})
    if not outs:
        return []
    w = []
    if flow and flow.get("to"):
        w = [(o, p) for o, p in flow["to"] if o in outs and p > 0]
    else:
        if flow:
            share = {"left": flow["left"], "through": flow["through"], "right": flow["right"]}
        else:
            share = {"left": 0.15, "through": 0.70, "right": 0.15}
        for t in ("left", "through", "right"):
            s = [o for o in outs if classify(a["angle_deg"], node["arms"][o]["angle_deg"]) == t]
            if not s or share[t] <= 0:
                continue
            for o in s:
                w.append((o, share[t] / len(s)))
    tot = sum(p for _, p in w)
    if tot <= 0:
        return [(o, 1.0 / len(outs)) for o in outs]
    return [(o, p / tot) for o, p in w]


def fmt(x):
    return ("%.3f" % x).rstrip("0").rstrip(".")


def phase_states(node, mv, phases, idx):
    """依模型時相產生 SUMO 號誌狀態字串序列 [(duration, state), ...]。"""
    out = []
    n = len(mv)
    for ph in phases:
        label = ph["label"]
        arms = set(ph["arms"])
        in_ph = [m["arm"] in arms for m in mv]
        if label.endswith("直行＋許可左轉"):
            kind = "all"
        elif label.endswith("（保護）") or (label.endswith("左轉") and not label.endswith("許可左轉")):
            kind = "left_only"
        elif label.endswith("直行右轉"):
            kind = "no_left"
        else:
            kind = "all"
        g = []
        for m, ok in zip(mv, in_ph):
            if not ok:
                g.append("r")
            elif kind == "left_only":
                g.append("G" if m["turn"] == "left" else "r")
            elif kind == "no_left":
                g.append("r" if m["turn"] == "left" else "G")
            else:  # all：左轉為許可式（讓對向直行）
                g.append("g" if m["turn"] == "left" else "G")
        arr = ["r"] * n
        for j, c in enumerate(g):
            arr[idx[j]] = c
        green = "".join(arr)
        yellow = "".join("y" if c in "Gg" else "r" for c in green)
        red = "r" * n
        if ph["green_s"] > 0:
            out.append((ph["green_s"], green))
        if ph["yellow_s"] > 0:
            out.append((ph["yellow_s"], yellow))
        if ph["all_red_s"] > 0:
            out.append((ph["all_red_s"], red))
    return out


def write_plain(sc, outdir, adj=None, linkmap=None):
    """寫 nod/edg/con/tll，回傳 (file prefix, info dict)。"""
    m = sc["map"]
    assert len(m["nodes"]) == 1, "只支援單一路口"
    node = m["nodes"][0]
    arms = node["arms"]
    ctl = node["control"]
    kind = ctl["type"]
    R = node_radius(node)
    nodes, edges, cons = [], [], []
    tll = None
    # 靠左行駛：模型在靠右座標系運算、輸出才左右鏡像。這裡把 y 座標翻轉，再用 netconvert --lefthand。
    ys = -1.0 if m.get("drive_left") else 1.0
    info = {"approach_edges": [], "arm_dist": []}
    vmax = {}
    for ai, a in enumerate(arms):
        ang = math.radians(a["angle_deg"])
        d = R + a["length_m"] + (adj[ai] if adj else 0.0)
        info["arm_dist"].append(d)
        v = a["speed_kmh"] / 3.6
        vmax[ai] = v
    if kind == "roundabout":
        Rout = ctl["radius_m"]
        L = ctl["ring_lanes"]
        r_in = Rout - L * LANE_W
        order = sorted(range(len(arms)), key=lambda i: arms[i]["angle_deg"] % 360.0)
        for ai, a in enumerate(arms):
            ang = math.radians(a["angle_deg"])
            d = info["arm_dist"][ai]
            nodes.append('<node id="A%d" x="%s" y="%s"/>' % (ai, fmt(d * math.cos(ang)), fmt(ys * d * math.sin(ang))))
            nodes.append('<node id="N%d" x="%s" y="%s" type="priority"/>' % (ai, fmt(r_in * math.cos(ang)), fmt(ys * r_in * math.sin(ang))))
            v = vmax[ai]
            edges.append('<edge id="I%d" from="A%d" to="N%d" numLanes="%d" speed="%s" width="%s" priority="1"/>' % (ai, ai, ai, len(a["in_lanes"]), fmt(v), fmt(LANE_W)))
            edges.append('<edge id="O%d" from="N%d" to="A%d" numLanes="%d" speed="%s" width="%s" priority="1"/>' % (ai, ai, ai, a["out_lanes"], fmt(v), fmt(LANE_W)))
        n = len(order)
        for k in range(n):
            a0, a1 = order[k], order[(k + 1) % n]
            p0 = arms[a0]["angle_deg"] % 360.0
            p1 = arms[a1]["angle_deg"] % 360.0
            span = (p1 - p0) % 360.0
            if span < 1e-6:
                span = 360.0
            steps = max(2, int(math.ceil(span / 5.0)))
            pts = []
            for i in range(1, steps):
                ph = math.radians(p0 + span * i / steps)
                pts.append("%s,%s" % (fmt(r_in * math.cos(ph)), fmt(ys * r_in * math.sin(ph))))
            edges.append('<edge id="R%d" from="N%d" to="N%d" numLanes="%d" speed="%s" width="%s" priority="3" shape="%s,%s %s %s,%s"/>' % (
                a0, a0, a1, L, fmt(SPEED_RING), fmt(LANE_W),
                fmt(r_in * math.cos(math.radians(p0))), fmt(ys * r_in * math.sin(math.radians(p0))),
                " ".join(pts),
                fmt(r_in * math.cos(math.radians(p1))), fmt(ys * r_in * math.sin(math.radians(p1)))))
        # 連接：進口車道 → 環道（同編號車道）；環道 → 下一段環道；環道 → 出口
        nxt = {order[k]: order[(k + 1) % n] for k in range(n)}
        prv = {v: k for k, v in nxt.items()}
        for ai, a in enumerate(arms):
            nin = len(a["in_lanes"])
            for l in range(nin):
                sl = min(l, L - 1)
                cons.append((ai, "I%d" % ai, "R%d" % ai, nin - 1 - l, L - 1 - sl, SPEED_RING))
            pa = prv[ai]  # 抵達 N<ai> 的環道段 R<pa>
            for l in range(L):
                cons.append((ai, "R%d" % pa, "R%d" % ai, l, l, SPEED_RING))
                no = a["out_lanes"]
                cons.append((ai, "R%d" % pa, "O%d" % ai, l, min(l, no - 1), SPEED_RING))
        con_lines = ['<connection from="%s" to="%s" fromLane="%d" toLane="%d" speed="%s"/>' % (f, t, fl, tl_, fmt(sp)) for (_, f, t, fl, tl_, sp) in cons]
        info["ring_edges"] = ["R%d" % a for a in order]
    else:
        ntype = {"signal": "traffic_light", "all_way_stop": "allway_stop", "two_way_stop": "priority_stop",
                 "two_way_yield": "priority", "uncontrolled": "unregulated"}[kind]
        nodes.append('<node id="C" x="0" y="0" type="%s"%s/>' % (ntype, ' tl="C"' if kind == "signal" else ""))
        for ai, a in enumerate(arms):
            ang = math.radians(a["angle_deg"])
            d = info["arm_dist"][ai]
            nodes.append('<node id="A%d" x="%s" y="%s"/>' % (ai, fmt(d * math.cos(ang)), fmt(ys * d * math.sin(ang))))
            v = vmax[ai]
            pr = 1 if a["minor"] else 2
            edges.append('<edge id="I%d" from="A%d" to="C" numLanes="%d" speed="%s" width="%s" priority="%d"/>' % (ai, ai, len(a["in_lanes"]), fmt(v), fmt(LANE_W), pr))
            edges.append('<edge id="O%d" from="C" to="A%d" numLanes="%d" speed="%s" width="%s" priority="%d"/>' % (ai, ai, a["out_lanes"], fmt(v), fmt(LANE_W), pr))
        mv = moves_of(node)
        con_lines = []
        for k, mo in enumerate(mv):
            a = arms[mo["arm"]]
            nin = len(a["in_lanes"])
            nout = arms[mo["out"]]["out_lanes"]
            v = vmax[mo["arm"]]
            sp = {"through": min(v, SPEED_THROUGH_CAP), "left": min(v, SPEED_LEFT), "right": min(v, SPEED_RIGHT)}[mo["turn"]]
            tlattr = ' tl="C"' if kind == "signal" else ""
            con_lines.append('<connection from="I%d" to="O%d" fromLane="%d" toLane="%d" speed="%s"%s/>' % (
                mo["arm"], mo["out"], nin - 1 - mo["lane"], nout - 1 - mo["out_lane"], fmt(sp), tlattr))
        if kind == "signal" and linkmap is not None:
            # netconvert 會自己重排 linkIndex（plain 的 linkIndex 屬性不保證沿用），所以先建一次取得實際編號
            idx = []
            for mo in mv:
                a = arms[mo["arm"]]
                key = ("I%d" % mo["arm"], len(a["in_lanes"]) - 1 - mo["lane"], "O%d" % mo["out"],
                       arms[mo["out"]]["out_lanes"] - 1 - mo["out_lane"])
                idx.append(linkmap[key])
            seq = phase_states(node, mv, sc["phases"][0], idx)
            tll = ['<tlLogic id="C" type="static" programID="0" offset="0">']
            for dur, st in seq:
                tll.append('  <phase duration="%s" state="%s"/>' % (fmt(dur), st))
            tll.append("</tlLogic>")
            info["cycle_s"] = sum(d for d, _ in seq)
    info["approach_edges"] = ["I%d" % i for i, a in enumerate(arms) if a["in_lanes"]]
    pre = os.path.join(outdir, sc["id"])
    hdr = '<?xml version="1.0" encoding="UTF-8"?>\n'
    open(pre + ".nod.xml", "w", encoding="utf-8").write(hdr + "<nodes>\n  " + "\n  ".join(nodes) + "\n</nodes>\n")
    open(pre + ".edg.xml", "w", encoding="utf-8").write(hdr + "<edges>\n  " + "\n  ".join(edges) + "\n</edges>\n")
    open(pre + ".con.xml", "w", encoding="utf-8").write(hdr + "<connections>\n  " + "\n  ".join(con_lines) + "\n</connections>\n")
    files = [pre + ".nod.xml", pre + ".edg.xml", pre + ".con.xml"]
    tllf = None
    if tll:
        tllf = pre + ".tll.xml"
        open(tllf, "w", encoding="utf-8").write(hdr + "<tlLogics>\n" + "\n".join(tll) + "\n</tlLogics>\n")
    return pre, files, tllf, info


def edge_len(net_xml, eid):
    import xml.etree.ElementTree as ET
    for e in ET.parse(net_xml).getroot().iter("edge"):
        if e.get("id") == eid:
            return float(e.find("lane").get("length"))
    return None


def read_linkmap(net_xml):
    import xml.etree.ElementTree as ET
    m = {}
    for c in ET.parse(net_xml).getroot().iter("connection"):
        if c.get("linkIndex") is not None:
            m[(c.get("from"), int(c.get("fromLane")), c.get("to"), int(c.get("toLane")))] = int(c.get("linkIndex"))
    return m


def build_net(sc, outdir):
    """多段式：先建一次量出 netconvert 切掉路口的長度，再把外端節點外移，讓進口長度等於模型的 length_m。"""
    info = _build_net(sc, outdir, None)
    arms = sc["map"]["nodes"][0]["arms"]
    adj = []
    for ai, a in enumerate(arms):
        ln = edge_len(info["net"], "I%d" % ai)
        adj.append((a["length_m"] - ln) if ln else 0.0)
    info = _build_net(sc, outdir, adj)
    if sc["map"]["nodes"][0]["control"]["type"] == "signal":
        lm = read_linkmap(info["net"])
        info = _build_net(sc, outdir, adj, lm)
        lm2 = read_linkmap(info["net"])
        assert lm == lm2, "linkIndex 兩次建置不一致"
    info["approach_len"] = [edge_len(info["net"], "I%d" % ai) for ai in range(len(arms))]
    return info


def _build_net(sc, outdir, adj, linkmap=None):
    pre, files, tllf, info = write_plain(sc, outdir, adj, linkmap)
    cmd = [netconvert_exe(), "-n", files[0], "-e", files[1], "-x", files[2],
           "-o", pre + ".net.xml", "--no-turnarounds", "true",
           "--junctions.limit-turn-speed", "-1", "--no-warnings", "false"]
    if tllf:
        cmd += ["-i", tllf]
    if sc["map"].get("drive_left"):
        cmd += ["--lefthand", "true"]
    r = subprocess.run(cmd, capture_output=True, text=True, encoding="utf-8", errors="replace")
    open(pre + ".netconvert.log", "w", encoding="utf-8").write(r.stdout + "\n" + r.stderr)
    if r.returncode != 0:
        raise RuntimeError("netconvert 失敗 (%s):\n%s\n%s" % (sc["id"], r.stdout[-1500:], r.stderr[-1500:]))
    info["net"] = pre + ".net.xml"
    return info


if __name__ == "__main__":
    data = json.load(open(sys.argv[1], encoding="utf-8"))
    outdir = sys.argv[2]
    os.makedirs(outdir, exist_ok=True)
    for sc in data["scenarios"]:
        try:
            info = build_net(sc, outdir)
            print("OK  ", sc["id"], info.get("cycle_s", ""))
        except Exception as e:
            print("FAIL", sc["id"], e)
