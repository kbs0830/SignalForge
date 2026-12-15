"""一次跑完所有量測，輸出 results.json 與 results.md。只用標準庫。
用法（在 bench 目錄）：python3 run_all.py   （要先 cargo build --release）"""
import json, os, platform, statistics as st, subprocess, sys, time

EXE = os.path.join("target", "release")
RUNS_N = 2000       # 每次量測模擬 600 秒 × 2000 次
REPEAT = 5          # 整組重複 5 次取中位數
START_REPEAT = 21   # 啟動時間重複 21 次取中位數


def sh(*a):
    return subprocess.run(a, capture_output=True, text=True, check=True).stdout.strip()


def med(xs):
    return st.median(xs)


res = {"date": time.strftime("%Y-%m-%d"), "python": platform.python_version(), "machine": platform.machine(),
       "rustc": sh("rustc.exe", "--version"), "cpu_note": "桌機 i7-12700、Windows 11 x64（正式站與其他服務同時在跑，數字有雜訊）"}

# 1. 同演算法：600 秒 × N 次
rs, ps = [], []
for _ in range(REPEAT):
    rs.append(json.loads(sh(os.path.join(EXE, "sim_bench.exe"), "--runs", str(RUNS_N))))
    ps.append(json.loads(sh("python3", "python/sim_bench.py", "--runs", str(RUNS_N))))
keys = ("arrived", "passed", "wait_sum", "max_q", "unfinished", "first3")
same = all(all(r[k] == p[k] for k in keys) for r, p in zip(rs, ps)) and all(all(rs[0][k] == r[k] for k in keys) for r in rs)
res["sim"] = {
    "runs_per_batch": RUNS_N, "sim_secs": 600, "repeats": REPEAT, "results_identical": same,
    "output": {k: rs[0][k] for k in keys},
    "rust_elapsed_s": [r["elapsed_s"] for r in rs], "python_elapsed_s": [p["elapsed_s"] for p in ps],
    "rust_median_s": med([r["elapsed_s"] for r in rs]), "python_median_s": med([p["elapsed_s"] for p in ps]),
    "rust_peak_ws_mb": med([r["peak_ws_bytes"] for r in rs]) / 2**20,
    "python_peak_ws_mb": med([p["peak_ws_bytes"] for p in ps]) / 2**20,
}
res["sim"]["speedup"] = res["sim"]["python_median_s"] / res["sim"]["rust_median_s"]
res["sim"]["rust_us_per_sim_second"] = res["sim"]["rust_median_s"] / (RUNS_N * 600) * 1e6
res["sim"]["python_us_per_sim_second"] = res["sim"]["python_median_s"] / (RUNS_N * 600) * 1e6


# 2. 啟動時間（整個行程牆鐘時間，含建立與結束）
def wall(cmd):
    xs = []
    for _ in range(START_REPEAT):
        t0 = time.perf_counter(); subprocess.run(cmd, capture_output=True, check=True); xs.append(time.perf_counter() - t0)
    return med(xs) * 1000


res["startup_ms"] = {
    "rust_exit_immediately": wall([os.path.join(EXE, "sim_bench.exe"), "--runs", "0"]),
    "python_pass": wall(["python3", "-c", "pass"]),
    "python_import_json_socket_asyncio": wall(["python3", "-c", "import json,socket,asyncio"]),
}

# 3. Python 直譯器基本記憶體（峰值工作集）
mem = {}
for m in ("pass", "json", "net"):
    mem[m] = med([int(sh("python3", "python/mem_baseline.py", m).split()[0]) for _ in range(5)]) / 2**20
res["python_baseline_peak_ws_mb"] = mem

# 4. 序列化
ser = json.loads(sh(os.path.join(EXE, "ser_bench.exe")))
ser.update(json.loads(sh("python3", "python/ser_bench.py")))
ser["rust_json_vs_py_json_encode"] = ser["rust_json_encode_per_s"] / ser["py_json_encode_per_s"]
ser["rust_json_vs_py_json_decode"] = ser["rust_json_decode_per_s"] / ser["py_json_decode_per_s"]
ser["rust_cbor_vs_py_json_encode"] = ser["rust_cbor_encode_per_s"] / ser["py_json_encode_per_s"]
ser["rust_cbor_vs_py_json_decode"] = ser["rust_cbor_decode_per_s"] / ser["py_json_decode_per_s"]
ser["size_ratio"] = ser["json_bytes"] / ser["cbor_bytes"]
res["serialization"] = ser

json.dump(res, open("results.json", "w", encoding="utf-8"), ensure_ascii=False, indent=2)
s = res["sim"]
md = f"""# 量測結果（{res['date']}）

環境：{res['cpu_note']}；Python {res['python']}（標準庫）；{res['rustc']}（release、LTO）。
這是「同演算法的簡化版微基準」，不是整個系統：單一路口、4 來向×2 車道、固定配時 68 秒週期、xorshift64* ＋ Knuth Poisson。

## 1. Rust vs Python（600 秒模擬 × {s['runs_per_batch']} 次，整組重複 {s['repeats']} 次取中位數）
- 兩邊輸出是否完全一致（到達、通過、等待總和、最大排隊、未駛離，連同前 3 次的逐次結果）：**{s['results_identical']}**
- Rust 中位數 {s['rust_median_s']*1000:.1f} ms（每模擬秒 {s['rust_us_per_sim_second']:.3f} µs）；Python 中位數 {s['python_median_s']*1000:.0f} ms（每模擬秒 {s['python_us_per_sim_second']:.2f} µs）；**Rust 快 {s['speedup']:.0f} 倍**
- 各次原始值（秒）：Rust {s['rust_elapsed_s']}；Python {s['python_elapsed_s']}
- 峰值工作集：Rust {s['rust_peak_ws_mb']:.1f} MB；Python {s['python_peak_ws_mb']:.1f} MB
- 行程啟動（牆鐘中位數，{START_REPEAT} 次）：Rust {res['startup_ms']['rust_exit_immediately']:.1f} ms；`python3 -c pass` {res['startup_ms']['python_pass']:.1f} ms；import json,socket,asyncio {res['startup_ms']['python_import_json_socket_asyncio']:.1f} ms

## 2. Python 直譯器基本記憶體（峰值工作集，5 次中位數）
- `pass`：{mem['pass']:.1f} MB；import json：{mem['json']:.1f} MB；import json, socket, asyncio ＋ UDP socket：{mem['net']:.1f} MB

## 3. 序列化（專案真實的 QueueReport：尖峰、改善後、第 300 秒）
- CBOR {ser['cbor_bytes']} B，JSON {ser['json_bytes']} B，JSON 是 CBOR 的 {ser['size_ratio']:.1f} 倍
- 每秒次數：Rust CBOR 編碼 {ser['rust_cbor_encode_per_s']:,}／解碼 {ser['rust_cbor_decode_per_s']:,}；Rust serde_json 編碼 {ser['rust_json_encode_per_s']:,}／解碼 {ser['rust_json_decode_per_s']:,}；Python json 編碼 {ser['py_json_encode_per_s']:,}／解碼 {ser['py_json_decode_per_s']:,}
- Rust CBOR 對 Python json：編碼 {ser['rust_cbor_vs_py_json_encode']:.0f} 倍、解碼 {ser['rust_cbor_vs_py_json_decode']:.0f} 倍；同為 JSON 時 Rust 對 Python：編碼 {ser['rust_json_vs_py_json_encode']:.1f} 倍、解碼 {ser['rust_json_vs_py_json_decode']:.1f} 倍
- Python 標準庫沒有 CBOR，所以沒有 Python CBOR 的數字。
"""
open("results.md", "w", encoding="utf-8").write(md)
print(md)
