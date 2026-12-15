# -*- coding: utf-8 -*-
"""產生車流、用 TraCI 跑 SUMO、算與實驗室模型同定義的指標。

指標定義（盡量與 crates/shared/src/lab/metrics.rs、micro.rs 一致）：
- 延滯 = 實際行駛時間 − 自由流時間。實際時間從「排定出發時刻」算起（含在入口外等待插入的時間）；
  自由流時間 = 已行駛距離 ÷ (13.89 m/s × 該車 speedFactor)，與模型 ff_total 同義（全程以進口限速為基準）。
  到模擬終點還沒走完的車（含還沒插入網路的）一律計入「到目前為止的延滯」，不丟掉。
- 通過量 = 時段內抵達終點的車數 ÷ 時長 × 3600。
- 最大排隊 = 任一進口邊上同時速度 < 1 m/s 的車數最大值（模型 sample_queues 同定義）。
- 停車次數 = 速度降到 < 0.3 m/s 算一次，之後要回到 > 1.5 m/s 才能再算（同模型）。
"""
import json
import math
import os
import random
import statistics
import sys

V_REF = 50.0 / 3.6
SEEDS = [20261222, 20261223, 20261224, 20261225, 20261226]
STEP = 0.1


def _sumo_paths():
    import sumo
    home = sumo.SUMO_HOME
    sys.path.append(os.path.join(home, "tools"))
    return home


def gen_routes(sc, seed, horizon, model, outfile):
    """依模型車流產生每台車（泊松到達、轉向機率、期望速度個體差），寫成 rou.xml。"""
    from sumo_net import out_probs
    node = sc["map"]["nodes"][0]
    arms = node["arms"]
    kind = node["control"]["type"]
    ring_order = None
    if kind == "roundabout":
        ring_order = sorted(range(len(arms)), key=lambda i: arms[i]["angle_deg"] % 360.0)
    vehs = []
    for f in sc["demand"]["flows"]:
        if f["veh_per_hour"] <= 0:
            continue
        rng = random.Random(seed * 1000 + f["arm"])
        rate = f["veh_per_hour"] / 3600.0
        probs = out_probs(node, f, f["arm"])
        outs = [o for o, _ in probs]
        ws = [p for _, p in probs]
        t = rng.expovariate(rate)
        while t < horizon:
            o = rng.choices(outs, weights=ws)[0]
            sf = min(max(rng.gauss(1.0, 0.07), 0.8), 1.2)
            vehs.append((t, f["arm"], o, sf))
            t += rng.expovariate(rate)
    vehs.sort()
    if model in ("idm", "idm_tc"):
        # idm_tc：敏感度測試，讓路時要求的時距 jmTimegapMinor 由 SUMO 預設 1.0 s 改成 4.1 s（HCM 主道左轉臨界空檔）
        extra = ' jmTimegapMinor="4.1"' if model == "idm_tc" else ""
        vt = ('<vType id="car" carFollowModel="IDM" length="4.5" minGap="2.0" accel="1.8" decel="2.0" '
              'emergencyDecel="8.0" tau="1.1" sigma="0" speedFactor="1"%s/>' % extra)
    else:
        vt = '<vType id="car" carFollowModel="Krauss" length="4.5"/>'
    lines = ['<?xml version="1.0" encoding="UTF-8"?>', "<routes>", "  " + vt]
    meta = {}
    for k, (t, a, o, sf) in enumerate(vehs):
        if ring_order:
            n = len(ring_order)
            nxt = {ring_order[i]: ring_order[(i + 1) % n] for i in range(n)}
            es = ["I%d" % a]
            cur = a
            while cur != o:
                es.append("R%d" % cur)
                cur = nxt[cur]
            es.append("O%d" % o)
        else:
            es = ["I%d" % a, "O%d" % o]
        vid = "v%d" % k
        lines.append('  <vehicle id="%s" type="car" depart="%.3f" departLane="free" departSpeed="max" speedFactor="%.4f">'
                     '<route edges="%s"/></vehicle>' % (vid, t, sf, " ".join(es)))
        meta[vid] = (t, a, o, sf)
    lines.append("</routes>")
    open(outfile, "w", encoding="utf-8").write("\n".join(lines))
    return meta


def pct(xs, p):
    if not xs:
        return 0.0
    xs = sorted(xs)
    return xs[min(len(xs) - 1, int(round((len(xs) - 1) * p)))]


def run_one(args):
    """跑一個（情境、跟車模型、種子）；回傳 dict。"""
    sc_id, net, sc, model, seed, workdir = args
    home = _sumo_paths()
    import traci
    import traci.constants as tc
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    tag = "%s_%s_%d" % (sc_id, model, seed)
    rou = os.path.join(workdir, tag + ".rou.xml")
    meta = gen_routes(sc, seed, 950.0, model, rou)
    exe = os.path.join(home, "bin", "sumo.exe")
    cmd = [exe, "-n", net, "-r", rou, "--step-length", str(STEP), "--seed", str(seed), "--no-step-log", "true",
           "--no-warnings", "true", "--time-to-teleport", "-1", "--collision.action", "warn", "--end", "900",
           "--duration-log.disable", "true"]
    label = tag
    traci.start(cmd, label=label)
    conn = traci.getConnection(label)
    arms_n = len(sc["map"]["nodes"][0]["arms"])
    last = {}        # vid -> (dist, speed, road)
    state = {}       # vid -> [moving, stops]
    done = {}        # vid -> (arrive_t, dist, stops)
    departed = set()
    qmax_t = []      # 每步最大排隊
    collisions = 0
    snaps = {}

    def stats(T, t_lo, t_hi_sched):
        delays, stops = [], []
        for vid, (ts, a, o, sf) in meta.items():
            if ts > t_hi_sched or ts < t_lo:
                continue
            if vid in done:
                at, dist, st = done[vid]
                d = (at - ts) - dist / (V_REF * sf)
                stops.append(st)
            elif vid in last:
                dist = last[vid][0]
                d = (T - ts) - dist / (V_REF * sf)
                stops.append(state[vid][1])
            else:
                d = T - ts  # 還沒插入網路
                stops.append(0)
            delays.append(max(d, 0.0))
        fin = [v for v, (at, _, _) in done.items() if at <= T and at >= t_lo]
        i0 = int(round(t_lo / STEP))
        i1 = int(round(T / STEP))
        return dict(
            n=len(delays),
            mean_delay=statistics.fmean(delays) if delays else 0.0,
            p95_delay=pct(delays, 0.95),
            mean_stops=statistics.fmean(stops) if stops else 0.0,
            throughput=len(fin) * 3600.0 / (T - t_lo),
            max_queue=max(qmax_t[i0:i1]) if qmax_t[i0:i1] else 0,
        )

    nsteps = int(round(900.0 / STEP))
    for i in range(nsteps):
        conn.simulationStep()
        t = round((i + 1) * STEP, 6)
        for vid in conn.simulation.getDepartedIDList():
            departed.add(vid)
            conn.vehicle.subscribe(vid, [tc.VAR_DISTANCE, tc.VAR_SPEED, tc.VAR_ROAD_ID])
            state[vid] = [True, 0]
        for vid in conn.simulation.getArrivedIDList():
            dist = last.get(vid, (0.0,))[0]
            done[vid] = (t, dist, state[vid][1])
            last.pop(vid, None)
        res = conn.vehicle.getAllSubscriptionResults()
        q = [0] * arms_n
        for vid, r in res.items():
            dist, sp, road = r[tc.VAR_DISTANCE], r[tc.VAR_SPEED], r[tc.VAR_ROAD_ID]
            last[vid] = (dist, sp, road)
            st = state[vid]
            if st[0] and sp < 0.3:
                st[0] = False
                st[1] += 1
            elif (not st[0]) and sp > 1.5:
                st[0] = True
            if road.startswith("I") and sp < 1.0:
                q[int(road[1:])] += 1
        qmax_t.append(max(q))
        collisions += conn.simulation.getCollidingVehiclesNumber()
        if i + 1 == int(round(600.0 / STEP)):
            snaps["t600"] = stats(600.0, 0.0, 600.0)
    snaps["warm"] = stats(900.0, 300.0, 900.0)
    # 在 300 秒之前出發但在窗內才抵達的車不計入延滯；通過量用窗內所有抵達
    snaps["collisions"] = collisions
    snaps["still_waiting_insert"] = sum(1 for v, (ts, *_r) in meta.items() if ts <= 900.0 and v not in departed)
    conn.close()
    return dict(sc=sc_id, model=model, seed=seed, **snaps)


def main():
    from concurrent.futures import ProcessPoolExecutor
    data = json.load(open(sys.argv[1], encoding="utf-8"))
    netdir = sys.argv[2]
    workdir = sys.argv[3]
    out = sys.argv[4]
    only = sys.argv[5].split(",") if len(sys.argv) > 5 else None
    os.makedirs(workdir, exist_ok=True)
    jobs = []
    for sc in data["scenarios"]:
        if only and sc["id"] not in only:
            continue
        net = os.path.join(netdir, sc["id"] + ".net.xml")
        for model in ("idm", "krauss", "idm_tc"):
            for seed in SEEDS:
                jobs.append((sc["id"], net, sc, model, seed, workdir))
    res = []
    with ProcessPoolExecutor(max_workers=4) as ex:
        for r in ex.map(run_one, jobs):
            res.append(r)
            print(r["sc"], r["model"], r["seed"], "delay %.1f thr %.0f q %d coll %d wait %d" % (
                r["t600"]["mean_delay"], r["t600"]["throughput"], r["t600"]["max_queue"], r["collisions"], r["still_waiting_insert"]), flush=True)
    json.dump(res, open(out, "w", encoding="utf-8"), indent=1)


if __name__ == "__main__":
    main()
