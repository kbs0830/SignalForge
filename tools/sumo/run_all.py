# -*- coding: utf-8 -*-
"""一次跑完：我們的模型輸出 → 建 SUMO 路網 → 跑 SUMO（IDM／Krauss／IDM+tc4.1）→ 產生比較表。

用法：python3 tools/sumo/run_all.py <工作目錄> [流量倍率，預設 1.0]
工作目錄放所有中間檔與輸出（不要放進 repo）。需要先 `python3 -m pip install --user eclipse-sumo`，
以及 cargo（Git Bash：export PATH="$HOME/.cargo/bin:$PATH"）。
"""
import os
import subprocess
import sys

here = os.path.dirname(os.path.abspath(__file__))
work = os.path.abspath(sys.argv[1])
scale = sys.argv[2] if len(sys.argv) > 2 else "1.0"
tag = "x" + scale
os.makedirs(work, exist_ok=True)
ours = os.path.join(work, "ours_%s.json" % tag)
net = os.path.join(work, "net_%s" % tag)
runs = os.path.join(work, "sumo_runs_%s.json" % tag)
table = os.path.join(work, "summary_%s.json" % tag)
report = os.path.join(work, "report_%s.md" % tag)


def sh(cmd, **kw):
    print(">>", " ".join(cmd), flush=True)
    subprocess.run(cmd, check=True, **kw)


sh(["cargo", "run", "--release", "--manifest-path", os.path.join(here, "ours", "Cargo.toml"), "--", ours, "600", scale])
sh([sys.executable, os.path.join(here, "sumo_net.py"), ours, net])
sh([sys.executable, os.path.join(here, "sumo_run.py"), ours, net, os.path.join(work, "work_" + tag), runs])
with open(report, "w", encoding="utf-8") as f:
    subprocess.run([sys.executable, os.path.join(here, "sumo_report.py"), ours, runs, table], check=True, stdout=f)
print("完成：", report)
