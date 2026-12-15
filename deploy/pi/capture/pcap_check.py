# 讀 pcap，逐個 UDP 5684 的 datagram 拆 DTLS 紀錄，統計類型並找明文。不印出任何位址。
import struct, sys, collections
d = open(sys.argv[1], "rb").read()
off = 24; dgrams = []
while off < len(d):
    ts, us, incl, orig = struct.unpack("<IIII", d[off:off+16]); off += 16
    pkt = d[off:off+incl]; off += incl
    ihl = (pkt[14] & 0x0F) * 4
    sp, dp = struct.unpack("!HH", pkt[14+ihl:18+ihl])
    dgrams.append((ts + us/1e6, "Pi→桌機" if dp == 5684 else "桌機→Pi", pkt[14+ihl+8:]))
print("datagram 數:", len(dgrams), "| 方向:", dict(collections.Counter(x[1] for x in dgrams)), "| 時間跨度 %.1f 秒" % (dgrams[-1][0]-dgrams[0][0]))
kinds = collections.Counter(); other = 0; versions = []
HS = {1: "ClientHello", 2: "ServerHello"}
def exts(b):
    i = 0
    while i + 4 <= len(b):
        t, l = struct.unpack("!HH", b[i:i+4]); yield t, b[i+4:i+4+l]; i += 4 + l
for ts, direction, p in dgrams:
    i = 0
    while i < len(p):
        b = p[i]
        if b & 0xE0 == 0x20:                       # DTLS 1.3 unified header（密文）
            kinds[direction + " 密文紀錄(unified header) epoch位元=" + str(b & 3)] += 1
            break                                   # 沒有長度欄時整個 datagram 剩餘都是這筆；不再往下拆
        if b in (20, 21, 22, 23, 26) and i + 13 <= len(p):  # DTLSPlaintext
            ep = struct.unpack("!H", p[i+3:i+5])[0]; ln = struct.unpack("!H", p[i+11:i+13])[0]
            body = p[i+13:i+13+ln]; name = {20: "CCS", 21: "Alert", 22: "Handshake", 23: "AppData", 26: "ACK"}[b]
            if b == 22 and ep == 0:
                mt = body[0]; m = body[12:]; name = HS.get(mt, "握手類型%d" % mt)
                if mt == 1:   # ClientHello: ver(2) random(32) sid cookie suites comp exts
                    j = 34; j += 1 + m[j]; j += 1 + m[j]; j += 2 + struct.unpack("!H", m[j:j+2])[0]; j += 1 + m[j]
                    for t, v in exts(m[j+2:]):
                        if t == 0x2B: versions.append(("ClientHello 提供", [v[k:k+2].hex() for k in range(1, 1+v[0], 2)]))
                        if t == 0x2C: name += "(帶cookie)"
                if mt == 2:   # ServerHello: ver(2) random(32) sid suite(2) comp(1) exts
                    hrr = m[2:34].hex() == "cf21ad74e59a6111be1d8c021e65b891c2a211167abb8c5e079e09e2c8a8339c"
                    name = "HelloRetryRequest" if hrr else "ServerHello"
                    j = 34; j += 1 + m[j]; j += 3
                    for t, v in exts(m[j+2:]):
                        if t == 0x2B: versions.append((name + " 選定", [v.hex()]))
            kinds["%s 明文紀錄 %s epoch=%d" % (direction, name, ep)] += 1
            i += 13 + ln; continue
        other += 1; kinds[direction + " 無法辨識 0x%02x" % b] += 1; break
for k, v in sorted(kinds.items()): print("  %-58s %d" % (k, v))
print("版本協商:", versions)
blob = b"".join(x[2] for x in dgrams)
print("明文字串出現次數:", {w.decode(): blob.count(w) for w in (b"sensors", b"queue", b"event", b"health", b"peak", b"north", b"0.1.0")})
print("無法辨識的紀錄:", other, "| 明文 AppData(type 23)紀錄:", sum(v for k, v in kinds.items() if "AppData" in k))
print("應用資料 datagram 大小（位元組）Pi→桌機:", sorted(set(len(x[2]) for x in dgrams if x[1]=="Pi→桌機" and x[2][0] & 0xE0 == 0x20 and x[2][0] & 3 == 3))[:8], "桌機→Pi:", sorted(set(len(x[2]) for x in dgrams if x[1]=="桌機→Pi" and x[2][0] & 0xE0 == 0x20 and x[2][0] & 3 == 3))[:8])
