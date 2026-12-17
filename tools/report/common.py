"""報告三個產出共用：路徑、讀資料、讀封面資料。
腳本不寫姓名、學號、位址；封面資料執行時從 docs/presentation/private/members.md 讀。"""
import json
import re
import subprocess
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent


def _find_priv():
    """private 資料夾不進版控。在 git worktree 裡本地沒有，就找主工作目錄的（git common dir 的上一層）。"""
    local = ROOT / "docs" / "presentation" / "private"
    if (local / "members.md").exists() or local.exists():
        return local
    try:
        r = subprocess.run(["git", "rev-parse", "--git-common-dir"], cwd=ROOT, capture_output=True, text=True, timeout=20)
        if r.returncode == 0:
            main = (ROOT / r.stdout.strip()).resolve().parent
            cand = main / "docs" / "presentation" / "private"
            if cand.exists():
                return cand
    except Exception:
        pass
    return local


PRIV = _find_priv()
PUBLIC = PRIV / "public"  # 公開版輸出（不含學號、不含給組員的章節）
FIG = PRIV / "figures"  # 截圖與產生的圖；build_all.py --fig-dir 可改
DATA = HERE / "data.json"

# 新風格色票
CONCRETE = "E9EBE8"
ASPHALT = "24272B"
GREEN = "0A6B4A"
YELLOW = "F4B400"
BLUE = "114B9B"
GREY = "8A8F94"
WHITE = "FFFFFF"


def load_raw():
    return json.loads(DATA.read_text(encoding="utf-8"))


_raw = None


def d(key, default=None):
    """取值。experiments 區塊結構較深，用 exp() 取。"""
    global _raw
    if _raw is None:
        _raw = load_raw()
    if key not in _raw:
        raise KeyError(f"data.json 沒有 {key}")
    v = _raw[key]
    return v[0] if isinstance(v, list) else v


def raw():
    global _raw
    if _raw is None:
        _raw = load_raw()
    return _raw


def exp(scenario, layout, mode, field, cells="cells"):
    """對照實驗 5 種子平均。mode: fixed / smart；cells: "cells"（600 秒）或 "cells3600"（3600 秒）。
    field：avg_wait、p90、max_wait、unfinished、passed、weaving、amb_avg、amb_max、queue_w、queue_e、link_full、
    ramp_w、ramp_e、ramp_total（匝道回堵秒數，西側、東側、合計）、max_ramp_w。"""
    return raw()["experiments"][cells][f"{scenario}/{layout}/{mode}"][field]["mean"]


def exp_range(scenario, layout, mode, field, cells="cells"):
    """回傳 (最小, 最大)，5 個種子之間。"""
    c = raw()["experiments"][cells][f"{scenario}/{layout}/{mode}"][field]
    return c["min"], c["max"]


def exp_route(scenario, layout, mode, cls, cells="cells"):
    """各路線平均等待（5 種子平均）。沒有的路線回傳 None。"""
    r = raw()["experiments"][cells][f"{scenario}/{layout}/{mode}"]["routes"].get(cls)
    return None if r is None else r["mean"]


def exp_routes(scenario="peak_asymmetric"):
    """路線代碼與中文名稱，順序同彙整表。"""
    r = raw()["experiments"]["cells"][f"{scenario}/before/fixed"]["routes"]
    return [(k, v["label"]) for k, v in r.items()]


def exp_prev(scenario, layout, mode):
    """12-16 左轉專用時相版（現況三個時相、停等區不影響指標）的平均等待，600 秒。"""
    return raw()["experiments"]["prev"][f"{scenario}/{layout}/{mode}"]["avg_wait"]


def exp_meta():
    return raw()["experiments"]["meta"]


def fmt(x, nd=1):
    return f"{x:.{nd}f}"


def read_members():
    """回傳 [(號碼, 分工, 姓名, 學號)]。檔案不存在就丟錯，不使用預設值。"""
    p = PRIV / "members.md"
    if not p.exists():
        raise RuntimeError("找不到 docs/presentation/private/members.md（不進版控；worktree 要從主工作目錄讀）")
    rows = []
    for line in p.read_text(encoding="utf-8").splitlines():
        cells = [c.strip() for c in line.strip().strip("|").split("|")]
        if len(cells) == 4 and re.fullmatch(r"\d+", cells[0]):
            rows.append(tuple(cells))
    if not rows:
        raise RuntimeError("members.md 讀不到組員資料")
    return rows
