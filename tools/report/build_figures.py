"""依 data.json 重畫報告用的圖，輸出到 docs/presentation/private/figures/。新風格色票。"""
import matplotlib
matplotlib.use("Agg")
import matplotlib.pyplot as plt
from matplotlib.patches import FancyBboxPatch, FancyArrowPatch

from common import FIG, d, exp, exp_range, raw

C_GREEN, C_YELLOW, C_BLUE, C_GREY, C_INK, C_BG = "#0A6B4A", "#F4B400", "#114B9B", "#8A8F94", "#24272B", "#E9EBE8"
plt.rcParams.update({
    "font.family": ["Microsoft JhengHei", "DejaVu Sans"],
    "axes.unicode_minus": False,
    "font.size": 11,
    "axes.edgecolor": C_INK, "axes.labelcolor": C_INK, "text.color": C_INK,
    "xtick.color": C_INK, "ytick.color": C_INK,
    "axes.spines.top": False, "axes.spines.right": False,
    "figure.facecolor": "white", "axes.facecolor": "white",
})
FIG.mkdir(parents=True, exist_ok=True)


def save(fig, name):
    fig.savefig(FIG / name, dpi=200, bbox_inches="tight", facecolor="white")
    plt.close(fig)


def box(ax, x, y, w, h, text, fc, ec=None, tc="white", fs=10.5, bold=False):
    ax.add_patch(FancyBboxPatch((x, y), w, h, boxstyle="round,pad=0.02,rounding_size=0.08", fc=fc, ec=ec or fc, lw=1.4))
    ax.text(x + w / 2, y + h / 2, text, ha="center", va="center", color=tc, fontsize=fs, fontweight="bold" if bold else "normal", linespacing=1.5)


def arrow(ax, p, q, label=None, color=C_INK, dy=0.12):
    ax.add_patch(FancyArrowPatch(p, q, arrowstyle="-|>", mutation_scale=16, lw=1.8, color=color))
    if label:
        ax.text((p[0] + q[0]) / 2, (p[1] + q[1]) / 2 + dy, label, ha="center", va="bottom", fontsize=9.5, color=color)


def fig_arch():
    fig, ax = plt.subplots(figsize=(10.5, 4.6))
    ax.set_xlim(0, 10.5); ax.set_ylim(0, 4.6); ax.axis("off")
    # 三層標題
    for x, w, t, c in [(0.1, 2.5, "感知層", C_GREEN), (3.2, 4.1, "網路層（主軸）", C_YELLOW), (7.9, 2.5, "應用層", C_BLUE)]:
        ax.add_patch(FancyBboxPatch((x, 4.05), w, 0.42, boxstyle="round,pad=0.01,rounding_size=0.06", fc=c, ec=c))
        ax.text(x + w / 2, 4.26, t, ha="center", va="center", color="white" if c != C_YELLOW else C_INK, fontsize=12, fontweight="bold")
    box(ax, 0.1, 1.55, 2.5, 1.9, "Raspberry Pi 3B\nRust 車流模擬器\n（與 FR24 雷達共存）", "white", C_GREEN, C_INK)
    box(ax, 3.2, 2.75, 1.8, 0.95, "① CoAP\nDTLS 1.3 加 CBOR\nUDP 5684", "white", C_YELLOW, C_INK, 9.5)
    box(ax, 5.5, 2.75, 1.8, 0.95, "③ Cloudflare Tunnel\nQUIC 與 HTTP/3", "white", C_YELLOW, C_INK, 9.5)
    box(ax, 3.2, 0.75, 4.1, 1.55, "邊緣控制器（桌機，Rust）\n號誌狀態機、兩路口協調配時\n實驗引擎、SQLite、DuckDB", "white", C_INK, C_INK, 9.8)
    box(ax, 5.5, 0.15, 1.8, 0.45, "② HTTP 控制與 SSE 推播", "white", C_YELLOW, C_INK, 8.8)
    box(ax, 7.9, 1.55, 2.5, 1.9, "瀏覽器（Leptos WASM）\nCanvas 路口動畫\n倒數、排隊、控制、圖表", "white", C_BLUE, C_INK)
    arrow(ax, (2.6, 2.5), (3.2, 3.1), color=C_INK)
    arrow(ax, (4.1, 2.75), (4.1, 2.3), color=C_INK)
    arrow(ax, (6.4, 2.3), (6.4, 2.75), color=C_INK)
    arrow(ax, (7.3, 3.1), (7.9, 2.7), color=C_INK)
    ax.text(0.1, 0.95, "資料流：Pi 每秒上報排隊，控制器在同一筆回應\n帶回燈號與指令，結果經 Tunnel 以 SSE 推到\n瀏覽器。連線永遠由 Pi 主動發起。", fontsize=9.5, va="center", color=C_INK)
    save(fig, "fig_arch.png")


def hbar(ax, labels, vals, colors, fmtf="{:,.1f}", xmax=None, pad=0.02):
    y = range(len(labels))
    ax.barh(list(y), vals, color=colors, height=0.55)
    ax.set_yticks(list(y)); ax.set_yticklabels(labels); ax.invert_yaxis()
    m = xmax or max(vals) * 1.25
    ax.set_xlim(0, m)
    for i, v in enumerate(vals):
        ax.text(v + m * pad, i, fmtf.format(v), va="center", fontsize=10)


def fig_bench():
    fig, axs = plt.subplots(1, 3, figsize=(10.5, 2.6))
    items = [("同演算法耗時（毫秒）", d("bench.rust_ms"), d("bench.py_ms"), "{:,.0f}"),
             ("峰值記憶體（MB）", d("bench.rust_peak_mb"), d("bench.py_peak_mb"), "{:,.1f}"),
             ("行程啟動（毫秒）", d("bench.rust_start_ms"), d("bench.py_start_ms"), "{:,.1f}")]
    for ax, (t, r, p, f) in zip(axs, items):
        hbar(ax, ["Rust", "Python"], [r, p], [C_GREEN, C_GREY], f, pad=0.03)
        ax.set_title(t, fontsize=11)
    fig.tight_layout(w_pad=2.0)
    save(fig, "fig_bench.png")


def fig_payload():
    fig, ax = plt.subplots(figsize=(7.2, 3.6))
    groups = ["一般（尖峰、第 300 秒）", "飽和（26 條車道全排滿）"]
    cb = [d("payload.cbor_b"), d("payload.sat_cbor_b")]
    js = [d("payload.json_b"), d("payload.sat_json_b")]
    x = [0, 1]
    w = 0.34
    b1 = ax.bar([i - w / 2 for i in x], cb, w, color=C_GREEN, label="CBOR")
    b2 = ax.bar([i + w / 2 for i in x], js, w, color=C_GREY, label="JSON")
    for b in list(b1) + list(b2):
        ax.text(b.get_x() + b.get_width() / 2, b.get_height() + 25, f"{int(b.get_height()):,}", ha="center", fontsize=10)
    ax.axhline(d("payload.limit_b"), color=C_YELLOW, lw=2, ls="--")
    ax.text(-0.55, d("payload.limit_b") + 40, f"單一訊息上限 {d('payload.limit_b'):,} B", ha="left", fontsize=9.5)
    ax.set_xticks(x); ax.set_xticklabels(groups); ax.set_ylabel("位元組"); ax.set_ylim(0, 2100); ax.set_xlim(-0.6, 1.6)
    ax.legend(frameon=False, loc="upper left")
    save(fig, "fig_payload.png")


def fig_export():
    fig, ax = plt.subplots(figsize=(7.2, 3.4))
    cats = ["逐台車輛表\n（2,216 列）", "每秒時序表\n（1,200 列）"]
    csv = [d("export.veh_csv"), d("export.tick_csv")]
    pq = [d("export.veh_parquet"), d("export.tick_parquet")]
    w = 0.34
    b1 = ax.bar([-w / 2, 1 - w / 2], csv, w, color=C_GREY, label="CSV")
    b2 = ax.bar([w / 2, 1 + w / 2], pq, w, color=C_BLUE, label="Parquet")
    for b in list(b1) + list(b2):
        ax.text(b.get_x() + b.get_width() / 2, b.get_height() + 1500, f"{int(b.get_height()):,}", ha="center", fontsize=10)
    ax.set_xticks([0, 1]); ax.set_xticklabels(cats); ax.set_ylabel("位元組"); ax.set_ylim(0, 125000)
    ax.legend(frameon=False)
    save(fig, "fig_export.png")


def fig_wait():
    """平均等待：上排 600 秒、下排 3600 秒；左右是尖峰與離峰。長條上的線是 5 個種子的最小到最大。"""
    fig, axs = plt.subplots(2, 2, figsize=(10.5, 6.0), sharey="row")
    for r, (cells, dur) in enumerate([("cells", "600 秒"), ("cells3600", "3600 秒")]):
        for ax, sc, title in zip(axs[r], ["peak_asymmetric", "off_peak_balanced"], ["尖峰不對稱", "離峰均衡"]):
            k = 0
            for lay, ln in [("before", "改善前"), ("after", "改善後")]:
                for j, (mode, col, mn) in enumerate([("fixed", C_GREY, "固定"), ("smart", C_GREEN, "智慧")]):
                    c = exp(sc, lay, mode, "avg_wait", cells)
                    lo, hi = exp_range(sc, lay, mode, "avg_wait", cells)
                    xx = k + (j - 0.5) * 0.36
                    ax.bar(xx, c, 0.34, color=col, label=mn if k == 0 else None)
                    ax.errorbar(xx, c, yerr=[[c - lo], [hi - c]], color=C_INK, capsize=3, lw=1)
                    ax.text(xx, hi + 1.2, f"{c:.1f}", ha="center", fontsize=9.5)
                k += 1
            ax.set_xticks([0, 1]); ax.set_xticklabels(["改善前", "改善後"]); ax.set_title(f"{title}（{dur}）", fontsize=11.5)
        axs[r][0].set_ylabel("平均等待（秒）")
    axs[0][0].legend(frameon=False, loc="upper right")
    axs[0][0].set_ylim(0, 72); axs[1][0].set_ylim(0, 85)
    fig.tight_layout()
    save(fig, "fig_wait.png")


def fig_ramp_amb():
    """左、中：下匝道排隊超過停等區容量的累計秒數（兩路口合計）；右：救護車平均通過秒數（600 秒）。"""
    fig, axs = plt.subplots(1, 3, figsize=(10.8, 3.7), gridspec_kw={"width_ratios": [1, 1, 1]})
    cats = [("peak_asymmetric", "before"), ("peak_asymmetric", "after"), ("off_peak_balanced", "before"), ("off_peak_balanced", "after")]
    names = ["尖峰\n改善前", "尖峰\n改善後", "離峰\n改善前", "離峰\n改善後"]
    for ax, cells, dur, top in [(axs[0], "cells", "600 秒", 150), (axs[1], "cells3600", "3600 秒", 3200)]:
        for j, (mode, col, mn) in enumerate([("fixed", C_GREY, "固定"), ("smart", C_GREEN, "智慧")]):
            vals = [exp(s, l, mode, "ramp_total", cells) for s, l in cats]
            xs = [i + (j - 0.5) * 0.36 for i in range(4)]
            ax.bar(xs, vals, 0.34, color=col, label=mn)
            for x, v in zip(xs, vals):
                ax.text(x, v + top * 0.015, f"{v:,.1f}", ha="center", fontsize=8.8)
        ax.set_xticks(range(4)); ax.set_xticklabels(names, fontsize=9.5); ax.set_ylim(0, top)
        ax.set_title(f"匝道回堵秒數（{dur}）", fontsize=11.5)
    axs[0].set_ylabel("下匝道排隊超過停等區的累計秒數"); axs[0].legend(frameon=False, loc="upper right")
    ax = axs[2]
    for j, (mode, col, mn) in enumerate([("fixed", C_GREY, "固定"), ("smart", C_GREEN, "智慧")]):
        vals = [exp(s, l, mode, "amb_avg") for s, l in cats]
        xs = [i + (j - 0.5) * 0.36 for i in range(4)]
        ax.bar(xs, vals, 0.34, color=col, label=mn)
        for x, v in zip(xs, vals):
            ax.text(x, v + 0.8, f"{v:.1f}", ha="center", fontsize=9)
    ax.set_xticks(range(4)); ax.set_xticklabels(names, fontsize=9.5); ax.set_ylabel("救護車平均通過（秒）")
    ax.set_title("救護車平均通過（600 秒）", fontsize=11.5); ax.set_ylim(0, 56)
    fig.tight_layout(w_pad=2.0)
    save(fig, "fig_ramp_amb.png")


def fig_overload():
    """過載 200% 跑 10 分鐘再回 100%：每個種子回到平常水位（兩路口合計排隊 100 台以下）要多久。
    資料來自 data.json 的 recover（docs/experiments/overload-recover-2026-12-17-ramp.txt）。2 小時內沒回到的標在頂端。"""
    rows = raw()["recover"]["rows"]
    groups = [("現況\n智慧", "before", "smart", C_GREEN), ("現況\n固定", "before", "fixed", C_GREY),
              ("改善後\n智慧", "after", "smart", C_GREEN), ("改善後\n固定", "after", "fixed", C_GREY)]
    fig, ax = plt.subplots(figsize=(7.4, 3.8))
    top = 125
    for i, (name, lay, mode, col) in enumerate(groups):
        vals = [r[mode]["calm_s"] for r in rows[lay]]
        got = [v / 60 for v in vals if v is not None]
        miss = sum(v is None for v in vals)
        ax.scatter([i + (j - len(got) / 2) * 0.07 for j in range(len(got))], got, s=46, color=col, zorder=3)
        if miss:
            ax.scatter([i + (j - miss / 2) * 0.07 for j in range(miss)], [top] * miss, s=60, marker="^", color=C_YELLOW, edgecolor=C_INK, zorder=3)
        ax.text(i, top + 6, f"回到 {len(got)}／{len(vals)}", ha="center", fontsize=9.5)
    ax.axhline(120, color=C_INK, lw=0.8, ls=":")
    ax.text(3.45, 121.5, "2 小時", fontsize=8.5, ha="right")
    ax.set_xticks(range(4)); ax.set_xticklabels([g[0] for g in groups])
    ax.set_ylabel("回到平常水位所需分鐘"); ax.set_ylim(0, 140); ax.set_xlim(-0.5, 3.5)
    ax.text(-0.45, 133, "三角形＝2 小時內沒有回到", fontsize=9, va="center")
    save(fig, "fig_overload.png")


def fig_phases():
    """固定配時的時相與週期：現況與改善後都是 4 個。每個時相綠燈加黃燈 3 秒加全紅 1 秒。"""
    ph = raw()["phases"]
    fig, ax = plt.subplots(figsize=(10.5, 2.5))
    cols = {"main": C_BLUE, "left": C_YELLOW, "frontage": C_GREY, "off_ramp": "#5C6670"}
    for row, (lay, name) in enumerate([("before", "現況"), ("after", "改善後")]):
        x = 0
        for key, label, _, g in ph[lay]:
            w = g + 4
            ax.barh(row, w, left=x, color=cols[key], edgecolor="white", height=0.62)
            ax.text(x + w / 2, row, f"{label}\n{g} 秒", ha="center", va="center", fontsize=9.2, color=C_INK if key == "left" else "white")
            x += w
        ax.text(x + 2, row, f"週期 {x} 秒", va="center", fontsize=10.5)
    ax.set_yticks([0, 1]); ax.set_yticklabels(["現況", "改善後"]); ax.invert_yaxis()
    ax.set_xlim(0, 150); ax.set_xlabel("秒（每段長度＝綠燈＋黃燈 3 秒＋全紅 1 秒）")
    save(fig, "fig_phases.png")


def delay_bars(ax, rows, colors, title, xmax=None):
    labels = [r[0].replace("（", "\n（") if len(r[0]) > 9 else r[0] for r in rows]
    vals = [r[2] for r in rows]
    y = list(range(len(rows)))
    ax.barh(y, vals, color=colors, height=0.55)
    ax.set_yticks(y); ax.set_yticklabels(labels, fontsize=9.5); ax.invert_yaxis()
    m = xmax or max(vals) * 1.55
    ax.set_xlim(0, m)
    for i, r in enumerate(rows):
        ax.text(r[2] + m * 0.02, i, f"{r[2]:.1f} 秒　衝突 {r[5]:g}", va="center", fontsize=9.5)
    ax.set_title(title, fontsize=11)
    ax.set_xlabel("平均延滯（秒）")


def fig_lab_a():
    fig, axs = plt.subplots(1, 2, figsize=(10.5, 3.6), gridspec_kw={"width_ratios": [1, 1.15]})
    delay_bars(axs[0], d("lab.lane"), [C_GREY, C_GREEN, C_BLUE], "車道標線：左轉怎麼分（2000 veh/h）", 40)
    delay_bars(axs[1], d("lab.sign"), [C_YELLOW, C_GREY, C_GREY, C_GREY, C_BLUE], "標誌與路口形式（1200 veh/h）", 130)
    fig.tight_layout(w_pad=2)
    save(fig, "fig_lab_a.png")


def fig_lab_b():
    fig, axs = plt.subplots(1, 3, figsize=(10.5, 3.4), gridspec_kw={"width_ratios": [1.1, 1.1, 1]})
    delay_bars(axs[0], d("lab.timing"), [C_YELLOW, C_GREEN, C_GREY], "號誌有無與配時", 36)
    delay_bars(axs[1], d("lab.left"), [C_GREEN, C_GREY, C_BLUE], "左轉時相", 55)
    ax = axs[2]
    rows = d("lab.cycle")
    ax.bar(range(len(rows)), [r[1] for r in rows], color=[C_GREY, C_GREY, C_GREY, C_GREEN], width=0.6)
    for i, r in enumerate(rows):
        ax.text(i, r[1] + 0.4, f"{r[1]:.1f}", ha="center", fontsize=9.5)
    ax.set_xticks(range(len(rows))); ax.set_xticklabels(["60", "90", "120", "Webster\n40"]); ax.set_xlabel("週期（秒）")
    ax.set_ylabel("平均延滯（秒）"); ax.set_ylim(0, 30); ax.set_title("週期長度", fontsize=11)
    fig.tight_layout(w_pad=1.6)
    save(fig, "fig_lab_b.png")


def fig_h3():
    """瀏覽器實際用的協定表。資料來自 capture_shots.js --only devtools_h3 寫的 h3-meta.json
    （Performance API 的 nextHopProtocol 與 CDP 的回應協定）。不是開發者工具截圖。沒有該檔就不畫。"""
    import json
    f = FIG / "h3-meta.json"
    if not f.exists():
        return
    j = json.loads(f.read_text(encoding="utf-8"))
    rounds = j["rounds"]
    labels = [("/", "首頁文件"), ("/input-*.css", "樣式表 css"), ("/signalforge-dashboard-*.js", "前端 js"),
              ("/signalforge-dashboard-*_bg.wasm", "前端 wasm"), ("/api/geometry", "GET /api/geometry"),
              ("/api/state", "GET /api/state"), ("/api/experiments", "GET /api/experiments"), ("/api/health", "GET /api/health（每次載入 3 筆）")]

    def protos(path, rs):
        out = []
        for r in rs:
            out += [r["nav"]] if path == "/" else [x["proto"] for x in r["res"] if x["path"] == path]
        return "、".join(sorted(set(out))) if out else "沒有紀錄"

    rows = [[lab, protos(path, rounds[:1]), protos(path, rounds[1:])] for path, lab in labels]
    sse = j["cdp_by_path"].get("SSE /api/stream", {})
    # SSE 連線不結束，Performance API 不列，協定改取 CDP 的回應事件（5 次載入各一條，全部同一種）
    rows.append(["GET /api/stream（SSE）", "、".join(sorted(sse)), "、".join(sorted(sse))])
    fig, ax = plt.subplots(figsize=(9.6, 0.37 * (len(rows) + 0.6)))
    ax.axis("off")
    tb = ax.table(cellText=rows, colLabels=["請求", "第 1 次載入", "重新整理（第 2 至 5 次）"], loc="upper center",
                  cellLoc="center", colWidths=[0.46, 0.24, 0.30])
    tb.auto_set_font_size(False); tb.set_fontsize(10.5); tb.scale(1, 1.55)
    for (r, c), cell in tb.get_celld().items():
        cell.set_edgecolor(C_GREY); cell.set_linewidth(0.8)
        if r == 0:
            cell.set_facecolor(C_BG); cell.set_text_props(fontweight="bold")
        elif c == 0:
            cell._loc = "left"; cell.PAD = 0.03
        elif cell.get_text().get_text().startswith("h3"):
            cell.set_text_props(color=C_GREEN, fontweight="bold")
    ax.set_title("%s，%s，Performance API 的 nextHopProtocol" % (j["base_host"], j["browser"].split("（")[0]), fontsize=10, color=C_GREY, pad=4)
    save(fig, "shot_devtools_h3.png")


if __name__ == "__main__":
    for f in (fig_phases, fig_arch, fig_bench, fig_payload, fig_export, fig_wait, fig_ramp_amb, fig_overload, fig_lab_a, fig_lab_b, fig_h3):
        f()
    print("figures ->", FIG)
