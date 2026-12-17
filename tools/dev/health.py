"""從標準輸入讀 /api/health 的 JSON，只印安全的摘要。

用法：
    curl -s http://127.0.0.1:18787/api/health | python3 tools/dev/health.py

為什麼要過濾：health 裡有感知端的位址（peer 開頭的欄位）與憑證指紋，
印進工作紀錄或對話都不妥（問題紀錄 #30）。這支腳本把 peer 開頭的欄位整個丟掉，
只留運行秒數、倍速、感知層是否在線、DTLS 版本、握手次數、往返時間。
"""
import json
import sys


def strip(o):
    """遞迴移除 peer 開頭的欄位（位址、指紋）。"""
    if isinstance(o, dict):
        return {k: strip(v) for k, v in o.items() if not k.startswith("peer")}
    if isinstance(o, list):
        return [strip(x) for x in o]
    return o


def main():
    h = strip(json.load(sys.stdin))
    c = h.get("controller", {})
    s = h.get("sensor", {})
    t = s.get("transport") or {}
    print(
        "controller", {k: c.get(k) for k in ("uptime_s", "speed")},
        "sensor", {
            "online": s.get("online"),
            "dtls": t.get("dtls_version"),
            "handshakes": t.get("handshakes"),
            "rtt_us": t.get("rtt_us"),
        },
    )


if __name__ == "__main__":
    main()
