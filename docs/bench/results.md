# 量測結果（2026-12-15）

環境：桌機 i7-12700、Windows 11 x64（正式站與其他服務同時在跑，數字有雜訊）；Python 3.14.0（標準庫）；rustc 1.100.1 (20ddd0171 2026-11-25)（release、LTO）。
這是「同演算法的簡化版微基準」，不是整個系統：單一路口、4 來向×2 車道、固定配時 68 秒週期、xorshift64* ＋ Knuth Poisson。

## 1. Rust vs Python（600 秒模擬 × 2000 次，整組重複 5 次取中位數）
- 兩邊輸出是否完全一致（到達、通過、等待總和、最大排隊、未駛離，連同前 3 次的逐次結果）：**True**
- Rust 中位數 44.0 ms（每模擬秒 0.037 µs）；Python 中位數 7949 ms（每模擬秒 6.62 µs）；**Rust 快 181 倍**
- 各次原始值（秒）：Rust [0.043993, 0.053602, 0.044206, 0.039672, 0.036088]；Python [8.589536, 8.552074, 7.948866, 6.823506, 6.357682]
- 峰值工作集：Rust 3.8 MB；Python 14.7 MB
- 行程啟動（牆鐘中位數，21 次）：Rust 10.9 ms；`python3 -c pass` 48.1 ms；import json,socket,asyncio 293.3 ms

## 2. Python 直譯器基本記憶體（峰值工作集，5 次中位數）
- `pass`：13.9 MB；import json：15.3 MB；import json, socket, asyncio ＋ UDP socket：24.6 MB

## 3. 序列化（專案真實的 QueueReport：尖峰、改善後、第 300 秒）
- CBOR 188 B，JSON 981 B，JSON 是 CBOR 的 5.2 倍
- 每秒次數：Rust CBOR 編碼 2,074,452／解碼 835,299；Rust serde_json 編碼 773,145／解碼 293,688；Python json 編碼 68,093／解碼 62,811
- Rust CBOR 對 Python json：編碼 30 倍、解碼 13 倍；同為 JSON 時 Rust 對 Python：編碼 11.4 倍、解碼 4.7 倍
- Python 標準庫沒有 CBOR，所以沒有 Python CBOR 的數字。
