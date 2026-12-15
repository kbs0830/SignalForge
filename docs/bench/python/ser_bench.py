"""Python 標準庫 json 對同一筆 QueueReport（Rust 版匯出的 out/report.json）的編解碼速度。
Python 標準庫沒有 CBOR，所以只量 json。"""
import json, sys, time

path = sys.argv[1] if len(sys.argv) > 1 else "out/report.json"
raw = open(path, "rb").read()
obj = json.loads(raw)
SEP = (",", ":")  # 與 serde_json 一樣不加空白，位元組數才可比
assert len(json.dumps(obj, separators=SEP).encode()) == len(raw), "Python 輸出大小與 serde_json 不同"


def bench(f, iters):
    for _ in range(200):
        f()
    t0 = time.perf_counter()
    for _ in range(iters):
        f()
    return iters / (time.perf_counter() - t0)


enc = bench(lambda: json.dumps(obj, separators=SEP).encode(), 20000)
dec = bench(lambda: json.loads(raw), 20000)
print(json.dumps({"json_bytes": len(raw), "py_json_encode_per_s": round(enc), "py_json_decode_per_s": round(dec)}))
