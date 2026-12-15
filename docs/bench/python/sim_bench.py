"""同演算法微基準（Python 版，只用標準庫）。與 src/bin/sim_bench.rs 逐行對應。"""
import sys, time, ctypes
from collections import deque

L_NS = 0.7408182206817179  # exp(-0.30)
L_EW = 0.8869204367171575  # exp(-0.12)
HEADWAY = 2
CYCLE = 68
M64 = 0xFFFFFFFFFFFFFFFF


class Rng:
    __slots__ = ("s",)

    def __init__(self, seed):
        self.s = ((seed * 0x9E3779B97F4A7C15) & M64) | 1

    def next(self):
        x = self.s
        x ^= x >> 12
        x ^= (x << 25) & M64
        x ^= x >> 27
        self.s = x
        return (x * 0x2545F4914F6CDD1D) & M64

    def uniform(self):
        return (self.next() >> 11) * (1.0 / 9007199254740992.0)

    def poisson(self, l):
        k = 0
        p = 1.0
        while True:
            k += 1
            p *= self.uniform()
            if p <= l:
                return k - 1


def run_once(seed, secs):
    rng = Rng(seed)
    q = [[deque(), deque()] for _ in range(4)]
    since = [[0, 0] for _ in range(4)]
    arrived = passed = wait_sum = max_q = 0
    for t in range(secs):
        c = t % CYCLE
        if c < 30:
            green_axis = 0
        elif 34 <= c < 64:
            green_axis = 1
        else:
            green_axis = -1
        for a in range(4):
            l = L_NS if a < 2 else L_EW
            n = rng.poisson(l)
            for _ in range(n):
                lane = 0 if len(q[a][0]) <= len(q[a][1]) else 1
                q[a][lane].append(t)
                arrived += 1
        for a in range(4):
            is_green = green_axis == (a // 2)
            for lane in range(2):
                dq = q[a][lane]
                if is_green:
                    s = since[a][lane] + 1
                    if s > HEADWAY:
                        s = HEADWAY
                    since[a][lane] = s
                    if s >= HEADWAY and dq:
                        t0 = dq.popleft()
                        passed += 1
                        wait_sum += t - t0
                        since[a][lane] = 0
                else:
                    since[a][lane] = 0
                if len(dq) > max_q:
                    max_q = len(dq)
    unfinished = sum(len(d) for ar in q for d in ar)
    return arrived, passed, wait_sum, max_q, unfinished


class PMC(ctypes.Structure):
    _fields_ = [("cb", ctypes.c_uint32), ("page_fault_count", ctypes.c_uint32)] + [
        (n, ctypes.c_size_t)
        for n in ("peak_ws", "ws", "qpp", "qp", "qpnp", "qnp", "pagefile", "peak_pagefile")
    ]


def peak_ws_bytes():
    k = ctypes.windll.kernel32
    k.GetCurrentProcess.restype = ctypes.c_void_p
    k.K32GetProcessMemoryInfo.argtypes = [ctypes.c_void_p, ctypes.POINTER(PMC), ctypes.c_uint32]
    p = PMC()
    p.cb = ctypes.sizeof(PMC)
    k.K32GetProcessMemoryInfo(k.GetCurrentProcess(), ctypes.byref(p), p.cb)
    return p.peak_ws


def main():
    a = sys.argv
    def get(k, d):
        return int(a[a.index(k) + 1]) if k in a else d
    runs, secs, seed0 = get("--runs", 200), get("--secs", 600), get("--seed", 20261222)
    t0 = time.perf_counter()
    tot = [0, 0, 0, 0, 0]
    first = []
    for i in range(runs):
        o = run_once(seed0 + i, secs)
        if i < 3:
            first.append("[%d,%d,%d,%d,%d]" % o)
        tot[0] += o[0]; tot[1] += o[1]; tot[2] += o[2]
        tot[3] = max(tot[3], o[3]); tot[4] += o[4]
    el = time.perf_counter() - t0
    print('{"lang":"python","runs":%d,"secs":%d,"arrived":%d,"passed":%d,"wait_sum":%d,"max_q":%d,"unfinished":%d,"first3":[%s],"elapsed_s":%.6f,"peak_ws_bytes":%d}'
          % (runs, secs, tot[0], tot[1], tot[2], tot[3], tot[4], ",".join(first), el, peak_ws_bytes()))


main()
