"""Python 直譯器本身的記憶體：用 Windows 的 K32GetProcessMemoryInfo 讀峰值工作集（只用標準庫 ctypes）。
用法：mem_baseline.py pass | json | net（net = import json, socket, asyncio，並建一個 UDP socket）"""
import sys, ctypes

mode = sys.argv[1]
if mode == "json":
    import json
elif mode == "net":
    import json, socket, asyncio
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)


class PMC(ctypes.Structure):
    _fields_ = [("cb", ctypes.c_uint32), ("pf", ctypes.c_uint32)] + [
        (n, ctypes.c_size_t) for n in ("peak_ws", "ws", "a", "b", "c", "d", "e", "f")
    ]

k = ctypes.windll.kernel32
k.GetCurrentProcess.restype = ctypes.c_void_p
k.K32GetProcessMemoryInfo.argtypes = [ctypes.c_void_p, ctypes.POINTER(PMC), ctypes.c_uint32]
p = PMC(); p.cb = ctypes.sizeof(PMC)
k.K32GetProcessMemoryInfo(k.GetCurrentProcess(), ctypes.byref(p), p.cb)
print(p.peak_ws, p.ws)
