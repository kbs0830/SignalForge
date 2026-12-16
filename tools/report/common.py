"""報告三個產出共用：路徑、讀資料、讀封面資料。
腳本不寫姓名、學號、位址；封面資料執行時從 docs/presentation/private/members.md 讀。"""
import json
import re
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
PRIV = ROOT / "docs" / "presentation" / "private"
FIG = PRIV / "figures"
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


def exp(scenario, layout, mode, field):
    """對照實驗 5 種子平均。mode: fixed / smart"""
    return raw()["experiments"]["cells"][scenario][layout][mode][field]


def exp_meta():
    return raw()["experiments"]["meta"]


def fmt(x, nd=1):
    return f"{x:.{nd}f}"


def read_members():
    """回傳 [(號碼, 分工, 姓名, 學號)]。檔案不存在就丟錯，不使用預設值。"""
    p = PRIV / "members.md"
    rows = []
    for line in p.read_text(encoding="utf-8").splitlines():
        cells = [c.strip() for c in line.strip().strip("|").split("|")]
        if len(cells) == 4 and re.fullmatch(r"\d+", cells[0]):
            rows.append(tuple(cells))
    if not rows:
        raise RuntimeError("members.md 讀不到組員資料")
    return rows
