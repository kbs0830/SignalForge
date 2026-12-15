# 在 Pi 上用 AF_PACKET 擷取 UDP 5684 的封包，寫成 pcap（不需要安裝 tcpdump）。用法：sudo python3 sniff.py <輸出檔> <秒數>
import socket, struct, sys, time
s = socket.socket(socket.AF_PACKET, socket.SOCK_RAW, socket.ntohs(0x0003))
s.settimeout(0.5)
out = open(sys.argv[1], "wb")
out.write(struct.pack("<IHHiIII", 0xA1B2C3D4, 2, 4, 0, 0, 65535, 1))
end = time.time() + float(sys.argv[2]); n = 0
while time.time() < end:
    try:
        pkt, addr = s.recvfrom(65535)
    except socket.timeout:
        continue
    if addr[0] == "lo" or len(pkt) < 42 or pkt[12:14] != b"\x08\x00" or pkt[23] != 17:
        continue
    ihl = (pkt[14] & 0x0F) * 4
    sp, dp = struct.unpack("!HH", pkt[14 + ihl:18 + ihl])
    if 5684 not in (sp, dp):
        continue
    t = time.time()
    out.write(struct.pack("<IIII", int(t), int((t % 1) * 1e6), len(pkt), len(pkt)) + pkt); n += 1
out.close(); print("擷取到的封包數:", n)
