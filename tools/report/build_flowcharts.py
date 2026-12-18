"""簡報素材包用的流程圖（matplotlib），輸出 docs/presentation/private/figures/fig_flow_*.png。
橫式 13.33 x 7.5 吋（16:9），dpi 200。風格與 build_figures.py 的 fig_arch 一致：直角方塊、細線、
灰底瀝青色字，綠＝感知層、黃＝網路層、藍＝應用層。
每張圖的每個步驟、秒數與門檻，都在該圖函式上方的註解寫明程式碼或文件依據（檔案:行號）。
程式碼與文件不一致時以程式碼為準。用法：python3 tools/report/build_flowcharts.py"""
import matplotlib
matplotlib.use("Agg")
import matplotlib.pyplot as plt
from matplotlib.patches import Rectangle

from common import ASPHALT, BLUE, CONCRETE, FIG, GREEN, GREY, YELLOW

INK, BG, G, Y, B, GR = (f"#{c}" for c in (ASPHALT, CONCRETE, GREEN, YELLOW, BLUE, GREY))
WHITE = "#FFFFFF"
W_IN, H_IN = 13.33, 7.5
plt.rcParams.update({
    "font.family": ["Microsoft JhengHei", "DejaVu Sans"],
    "axes.unicode_minus": False,
    "text.color": INK,
})
FIG.mkdir(parents=True, exist_ok=True)

_checks = []  # (文字物件, 方塊範圍)，存檔前檢查文字有沒有超出方塊


def canvas():
    fig = plt.figure(figsize=(W_IN, H_IN))
    ax = fig.add_axes([0, 0, 1, 1])
    ax.set_xlim(0, W_IN)
    ax.set_ylim(0, H_IN)
    ax.axis("off")
    _checks.clear()
    return fig, ax


def box(ax, x, y, w, h, text, fc=BG, ec=INK, tc=INK, fs=14, bold=False, lw=1.2, align="center", check=True, ls=1.45):
    """(x, y) 是左下角。align=left 時文字靠左（留 0.12 吋邊）。"""
    ax.add_patch(Rectangle((x, y), w, h, fc=fc, ec=ec, lw=lw))
    if align == "left":
        t = ax.text(x + 0.12, y + h / 2, text, ha="left", va="center", color=tc, fontsize=fs,
                    fontweight="bold" if bold else "normal", linespacing=ls)
    else:
        t = ax.text(x + w / 2, y + h / 2, text, ha="center", va="center", color=tc, fontsize=fs,
                    fontweight="bold" if bold else "normal", linespacing=ls)
    if check:
        _checks.append((t, (x, y, w, h)))
    return t


def header(ax, x, y, w, text, color, h=0.45, fs=14):
    tc = INK if color == Y else WHITE
    box(ax, x, y, w, h, text, fc=color, ec=color, tc=tc, fs=fs, bold=True)


def title(ax, text, sub=None):
    ax.text(0.35, H_IN - 0.4, text, fontsize=20, fontweight="bold", va="center", ha="left")
    if sub:
        ax.text(0.35, H_IN - 0.85, sub, fontsize=13, va="center", ha="left", color="#5C6670")


def arrow(ax, pts, color=INK, lw=1.6, label=None, label_xy=None, fs=12.5, ha="center"):
    """折線箭頭：最後一段帶箭頭。pts 是 [(x, y), ...]。"""
    xs, ys = zip(*pts)
    if len(pts) > 2:
        ax.plot(xs[:-1], ys[:-1], color=color, lw=lw, solid_capstyle="butt", zorder=2)
    ax.annotate("", xy=pts[-1], xytext=pts[-2], arrowprops=dict(arrowstyle="-|>", color=color, lw=lw, mutation_scale=16, shrinkA=0, shrinkB=0), zorder=3)
    if label:
        lx, ly = label_xy
        t = ax.text(lx, ly, label, fontsize=fs, ha=ha, va="center", color=color, linespacing=1.4,
                    bbox=dict(fc="white", ec="none", pad=1.5))
        return t


def save(fig, name):
    fig.canvas.draw()
    r = fig.canvas.get_renderer()
    inv = fig.axes[0].transData.inverted()
    bad = 0
    for t, (x, y, w, h) in _checks:
        bb = t.get_window_extent(r)
        (x0, y0), (x1, y1) = inv.transform((bb.x0, bb.y0)), inv.transform((bb.x1, bb.y1))
        if x0 < x + 0.04 or x1 > x + w - 0.04 or y0 < y + 0.03 or y1 > y + h - 0.03:
            bad += 1
            print(f"  [溢出] {name}: {t.get_text()[:24]!r} 文字({x0:.2f},{y0:.2f},{x1:.2f},{y1:.2f}) 方塊({x:.2f},{y:.2f},{x + w:.2f},{y + h:.2f})")
    fig.savefig(FIG / name, dpi=200, facecolor="white")
    plt.close(fig)
    print(f"{name}: 溢出 {bad} 處")


# ---------------------------------------------------------------------------
# A. 一筆資料從樹莓派走到瀏覽器
# 依據：
# - 每秒一次、整座交流道兩個路口加連接段：crates/simulator/src/lib.rs:4-5；crates/shared/src/node.rs:76（tick）
# - 上報走 sensors/queue、期限 900 毫秒：crates/link/src/coap/mod.rs:37；crates/simulator/src/lib.rs:44
# - DTLS 1.3、不降級：crates/link/src/dtls.rs:5（Dtls::new_13）；CBOR：crates/simulator/src/lib.rs:315（cbor::to_vec）
# - UDP 5684：crates/controller/src/config.rs:53、60（預設綁定埠）
# - 控制器收到後算觀測（各時相需求）並讓狀態機每秒走一步：crates/controller/src/coap.rs:136-168；
#   crates/controller/src/engine.rs:572-579、672-677；crates/controller/src/coord.rs:99
# - 回應帶燈號、下行指令、倍速：crates/shared/src/wire.rs:367-387（ReportAck）
# - SSE：事件 state／event／health、每 15 秒心跳：crates/controller/src/http.rs:50、122、205-221
# - Cloudflare Tunnel（桌機主動連出、QUIC、HTTP/3、不開對外埠）：docs/PLAN.md 階段 6、README.md 系統特色第 4 項
# - 瀏覽器 Leptos WASM、Canvas：docs/TECH-VERSIONS.md 前端表
# - 連線永遠由 Pi 發起：crates/simulator/src/lib.rs:3
def flow_a():
    fig, ax = canvas()
    title(ax, "一筆資料怎麼從樹莓派走到瀏覽器", "每秒一次；連線永遠由樹莓派主動發起")
    bw, gap, x0, y0, bh = 1.88, 0.28, 0.3, 2.9, 2.5
    stages = [
        (G, "感知層", "樹莓派", "每秒 1 次\n模擬兩個路口\n各車道排隊"),
        (Y, "網路層 ①", "CoAP 上報", "路徑 sensors/queue\nDTLS 1.3 加密\nCBOR 編碼\nUDP 5684"),
        (B, "應用層", "控制器（桌機）", "解碼上報\n算各時相需求\n狀態機每秒\n走一步"),
        (Y, "網路層 ②", "SSE 推播", "GET /api/stream\nstate、event、\nhealth 三種事件\n每 15 秒心跳"),
        (Y, "網路層 ③", "Cloudflare\nTunnel", "桌機主動連出去\nQUIC、HTTP/3\n桌機不開對外埠"),
        (B, "應用層", "瀏覽器", "Leptos WASM\nCanvas 路口動畫\n倒數、排隊、圖表"),
    ]
    xs = []
    for i, (col, layer, name, body) in enumerate(stages):
        x = x0 + i * (bw + gap)
        xs.append(x)
        header(ax, x, y0 + bh + 0.1, bw, layer, col, fs=13)
        ax.add_patch(Rectangle((x, y0), bw, bh, fc=BG, ec=INK, lw=1.2))
        t1 = ax.text(x + bw / 2, y0 + bh - 0.42, name, ha="center", va="center", fontsize=14.5, fontweight="bold", linespacing=1.25)
        n_lines = name.count("\n") + 1
        t2 = ax.text(x + bw / 2, y0 + (bh - 0.42 - 0.3 * n_lines) / 2 + 0.05, body, ha="center", va="center", fontsize=12.5, linespacing=1.55)
        _checks.extend([(t1, (x, y0, bw, bh)), (t2, (x, y0, bw, bh))])
        ax.text(x + 0.2, y0 + bh + 0.88, str(i + 1), fontsize=15, fontweight="bold", ha="center", va="center", color=INK)
        if i:
            arrow(ax, [(xs[i - 1] + bw, y0 + bh / 2 + 0.3), (x, y0 + bh / 2 + 0.3)])
    # 回程：控制器回應走同一條 CoAP 連線，回到樹莓派
    yb = y0 - 0.55
    arrow(ax, [(xs[2] + bw / 2, y0), (xs[2] + bw / 2, yb), (xs[0] + bw / 2, yb), (xs[0] + bw / 2, y0)], color=G, lw=2.0)
    ax.text((xs[0] + xs[2] + bw) / 2, yb - 0.42, "同一筆 CoAP 回應帶回：目前燈號、下行指令、倍速", ha="center", va="center", fontsize=13.5, color=G, fontweight="bold")
    box(ax, 0.3, 0.45, 12.73, 0.95,
        "下行指令放在上報的回應裡，沒有另開通道，燈號最多晚一秒到樹莓派（模擬一秒一個節拍）。\n樹莓派在 NAT 後面也能通，因為連線永遠由它主動發起。",
        fc="white", ec=GR, fs=13.5, lw=0.8)
    save(fig, "fig_flow_a_data_path.png")


# ---------------------------------------------------------------------------
# C. 智慧配時怎麼決定這一次綠燈要多久
# 依據（全部在 crates/controller/src/ 底下，預設值在 machine.rs 的 TimingConfig::default）：
# - 黃燈 3 秒：machine.rs:67；全紅 1 秒：machine.rs:68（all_red_s: 1，與黃燈相鄰）；最短綠燈 10 秒：machine.rs:69
# - 智慧最長綠燈 60 秒：machine.rs:70；公式 10 ＋ 需求 × 2：machine.rs:71-72、721-731（green_len，clamp 在 729）
# - 綠燈秒數在時相開始時算一次、中途不延長：machine.rs:719-720
# - 需求＝該時相主要動線所在車道裡排最長的一條；回堵時通往連接段的車道不算：coord.rs:104-125；machine.rs:61-66
# - 滿最短綠燈才可提前切換或提早結束：machine.rs:568-570（滿 10 秒才判斷）
# - 提前切換：別的時相需求 > 15 且本時相 ≤ 15 且本時相不是連接段優先：machine.rs:76、582-588
# - 提早結束：本時相需求 0 且（別的時相有需求或有行人在等）：machine.rs:589-594
# - 選下一個時相的順序（欠的、連接段優先、輪轉第一個有需求的）與需求 0 跳過：machine.rs:614-648
# - 匝道保護：下匝道任一車道排隊 ≥ 停等區容量 × 0.7（ramp_priority_ratio）時下匝道時相優先；順序 救護車 > 欠放行 > 匝道保護 > 連接段優先 > 輪替：crates/controller/src/machine.rs 檔頭說明
# - 連接段優先門檻 60%：machine.rs:78；coord.rs:129-131
# - 全部沒有需求就留在目前綠燈（不經黃燈）：machine.rs:544-558
# - 感知離線時（obs 為 None）不跳過、不提前切換，用固定秒數輪轉：machine.rs:538-542（離線時 smart_obs 為 None）、568；engine.rs:672-677
def flow_c():
    fig, ax = canvas()
    title(ax, "智慧配時怎麼決定這一次綠燈要多久", "以一個時相為單位：開始時算秒數，進行中每秒判斷要不要換，結束時選下一個")
    cw, gap, x0 = 4.0, 0.36, 0.3
    top = 5.5
    cols = [
        (G, "① 綠燈開始：決定秒數", [
            "取這個時相的需求\n= 主要動線所在車道裡\n排最長的那一條（台數）",
            "連接段已滿時\n通往連接段的車道不算",
            "綠燈秒數 = 10 + 需求 × 2",
            "限制在 10 到 60 秒之間\n開始後不再延長",
        ]),
        (B, "② 綠燈進行中：每秒判斷", [
            "未滿 10 秒？\n是：繼續綠燈（最短綠燈）",
            "滿 10 秒後，別的時相需求 > 15 台\n而本時相 ≤ 15 台（且不是連接段優先）\n→ 提前切換",
            "本時相需求 = 0，而別的時相有車\n（或有人按行人鈕）→ 提早結束",
            "都不成立 → 走完倒數",
        ]),
        (Y, "③ 綠燈結束：選下一個", [
            "優先順序\n1 上次被跳過、欠一次的時相\n2 匝道保護（下匝道排隊 ≥ 停等區 70%）\n3 連接段優先　4 輪轉第一個有需求的",
            "需求 = 0 的時相跳過\n全部都 0 → 留在目前綠燈",
            "黃燈 3 秒 → 全紅 1 秒",
            "進入下一個時相\n回到 ① 重新算秒數",
        ]),
    ]
    bh = 0.95
    vgap = 0.2
    for ci, (col, head, items) in enumerate(cols):
        x = x0 + ci * (cw + gap)
        header(ax, x, top + 0.15, cw, head, col, h=0.5, fs=14.5)
        ys = []
        for ri, txt in enumerate(items):
            y = top - (ri + 1) * bh - ri * vgap + 0.1
            ys.append(y)
            emph = ci == 1 and ri in (1, 2)
            fs = 12.5 if len(txt) > 40 or txt.count(chr(10)) >= 3 else 13.5
            box(ax, x, y, cw, bh, txt, fc="white" if not emph else "#FBF0C9", ec=INK, fs=fs, ls=1.25)
            if ri:
                arrow(ax, [(x + cw / 2, ys[ri - 1]), (x + cw / 2, y + bh)], lw=1.4)
        if ci < 2:
            arrow(ax, [(x + cw, top + 0.4), (x + cw + gap, top + 0.4)], lw=1.6)
    box(ax, 0.3, 0.12, 12.73, 0.8,
        "感知層離線（5 秒沒有上報）時：改用固定秒數輪轉，不跳過、不提前切換；連線恢復後回到動態配時。\n"
        "所以智慧配時算出的綠燈秒數只是上限，車走完會提早換燈。",
        fc="white", ec=GR, fs=13, lw=0.8)
    save(fig, "fig_flow_c_smart_green.png")


# ---------------------------------------------------------------------------
# D. 救護車來了之後的處理順序（智慧配時；固定配時不做優先）
# - 救護車事件來源：感知層送 sensors/event 的 AmbulanceApproaching：engine.rs:1128-1131；
#   或儀表板按鈕（冷卻 20 秒：config.rs:186；engine.rs:884-892）；路線往南（下匝道直行）或往東（中正一路）：coord.rs:79-86（ambulance_phase_w）
# - 固定配時不優先（回 NotPrioritized）：machine.rs:318-322、414-417；engine.rs:1099-1103
# - 西側路口依目前狀態：machine.rs:413-481
#     綠燈且是同一時相 → 延長，改為救護車狀態最長 15 秒：machine.rs:426-436；15 秒：machine.rs:82
#     綠燈但是別的時相 → 不等最短綠燈，立刻黃燈（黃 3 秒），記下被打斷的時相：machine.rs:437-445
#     黃燈或全紅 → 等轉換完成：machine.rs:446-449；全紅結束後直接給救護車綠燈：machine.rs:673-680
#     行人時相 → 縮短到至少走完 5 秒：machine.rs:450-462；pedestrian_min_s：machine.rs:80
# - 收到「已通過」訊號就提早結束：machine.rs:483-490、engine.rs:1133-1141
# - 結束後：正常週期本來就輪到同一時相就直接接綠燈，否則黃燈；被打斷的時相補償：machine.rs:706-718、721-743（end_ambulance、green_len 的補償）
# - 東行路線：通過西側進入連接段後，等 max(0, 行駛時間 − 4) 秒再對東側發請求；行駛時間預設 8 秒：
#   coord.rs:76、94-96；shared/src/sim.rs:113；engine.rs:1160-1168、1111-1121
# - 最後一站通過：事件結束並記全程等燈秒數：engine.rs:1146-1156
# - 180 秒沒收到通過訊號就清除事件：engine.rs:42、704-711
def flow_d():
    fig, ax = canvas()
    title(ax, "救護車來了之後的處理順序", "智慧配時才做優先；固定配時是對照組，不讓路")
    # 第一列
    y1, h1 = 5.55, 0.85
    box(ax, 0.3, y1, 3.5, h1, "① 救護車出現\n感知層回報，或儀表板按鈕\n（20 秒冷卻）", fc="white", fs=13)
    box(ax, 4.3, y1, 4.1, h1, "② 看模式", fc="white", fs=14, bold=True)
    box(ax, 8.9, y1, 4.13, h1, "固定配時：不優先\n救護車照常等綠燈", fc=BG, fs=13)
    arrow(ax, [(3.8, y1 + h1 / 2), (4.3, y1 + h1 / 2)])
    arrow(ax, [(8.4, y1 + h1 / 2), (8.9, y1 + h1 / 2)], label="固定", label_xy=(8.65, y1 + h1 / 2 + 0.34), fs=11.5)
    # 智慧：四種西側路口狀態
    ys, hs = 3.15, 1.5
    ax.text(0.3, ys + hs + 0.62, "智慧配時：看西側路口現在是什麼燈", fontsize=14, fontweight="bold", va="center")
    bw, g = 3.0, 0.243
    bus = ys + hs + 0.22
    ax.plot([0.3 + bw / 2, 0.3 + 3 * (bw + g) + bw / 2], [bus, bus], color=INK, lw=1.4)
    ax.plot([6.35, 6.35], [y1, bus], color=INK, lw=1.4)
    ax.text(6.55, (y1 + bus) / 2, "智慧", fontsize=11.5, va="center")
    for i in range(4):
        arrow(ax, [(0.3 + i * (bw + g) + bw / 2, bus), (0.3 + i * (bw + g) + bw / 2, ys + hs)], lw=1.4)
    cases = [
        "綠燈，且就是\n救護車要走的時相\n→ 直接延長\n最長 15 秒",
        "綠燈，但是別的時相\n→ 不等最短綠燈\n黃燈 3 秒、全紅 1 秒\n→ 救護車綠燈 ≤ 15 秒",
        "黃燈或全紅\n→ 等轉換完成\n→ 直接給救護車\n時相綠燈",
        "行人時相\n→ 縮短到至少走完 5 秒\n→ 全紅\n→ 救護車綠燈",
    ]
    for i, c in enumerate(cases):
        x = 0.3 + i * (bw + g)
        box(ax, x, ys, bw, hs, c, fc="white", fs=12.8, ls=1.4, ec=INK)
    # 第三列
    y3, h3 = 0.3, 2.2
    steps = [
        ("③ 收到「已通過」", "感知層回報救護車通過\n→ 提早結束救護車綠燈\n（沒收到就走滿 15 秒）"),
        ("④ 結束之後", "正常週期本來就輪到\n同一時相 → 直接接綠燈\n否則黃燈，之後補償\n被打斷的時相"),
        ("⑤ 往東的路線", "通過西側、進連接段\n（行駛 8 秒）後再等 4 秒\n→ 對東側路口發同樣請求\n（提前 4 秒轉綠）"),
        ("⑥ 最後一站通過", "事件結束\n記下全程等燈秒數\n（180 秒沒收到通過訊號\n就清除，避免橫幅卡住）"),
    ]
    for i, (head, body) in enumerate(steps):
        x = 0.3 + i * (bw + g)
        header(ax, x, y3 + h3 - 0.45, bw, head, B, h=0.45, fs=13.5)
        box(ax, x, y3, bw, h3 - 0.45, body, fc="white", fs=12.5, ls=1.4)
        if i:
            arrow(ax, [(x - g, y3 + (h3 - 0.45) / 2), (x, y3 + (h3 - 0.45) / 2)])
    # 從四個情況收斂到 ③
    ymid = (ys + y3 + h3) / 2
    for i in range(4):
        x = 0.3 + i * (bw + g) + bw / 2
        ax.plot([x, x], [ys, ymid], color=INK, lw=1.4)
    ax.plot([0.3 + bw / 2, 0.3 + 3 * (bw + g) + bw / 2], [ymid, ymid], color=INK, lw=1.4)
    arrow(ax, [(0.3 + bw / 2, ymid), (0.3 + bw / 2, y3 + h3)])
    save(fig, "fig_flow_d_ambulance.png")


# ---------------------------------------------------------------------------
# E. 樹莓派斷線怎麼判定、怎麼自動重連
# - 樹莓派每秒上報，900 毫秒沒回算失敗：simulator/src/lib.rs:44、315-323
# - 連線層錯誤（連線已關、被 RST）立刻丟掉連線；其餘（逾時、被拒）撐到連續 5 秒沒成功才丟：
#   simulator/src/lib.rs:46、358-367、248-258
# - 重新握手的重試間隔 1 → 2 → 4 秒、上限 5 秒：simulator/src/lib.rs:51-52、239-246
# - 握手成功：間隔重設、補送一筆健康回報：simulator/src/lib.rs:212-236
# - 斷線期間倍速退回 1×，連上後以第一筆回應為準：simulator/src/lib.rs:255-257
# - 樹莓派節點 5 秒沒收到回應就全部不放行，車照樣到達：shared/src/node.rs:14、62-66、78-86
# - 控制器超過 5 秒沒收到上報就判定感知離線，事件文字寫在 engine.rs:654：engine.rs:40、648-657、1262-1266
# - 離線時智慧配時改用固定秒數（obs 為 None）：engine.rs:672-677；machine.rs:512-514
# - 實測數字：停服務後 5.8 秒判定離線、重啟後握手 0.7 秒、1.8 秒恢復在線：docs/PLAN.md 階段 2；data.json net.offline_s／handshake_s／recover_s
# - 沒做的測試：實際拔網路線：README.md 目前狀態「尚未」清單
def flow_e():
    fig, ax = canvas()
    title(ax, "樹莓派斷線怎麼判定、怎麼自動重連", "兩邊各自計時，都是 5 秒；重連由樹莓派主動發起")
    lw_, x0 = 6.2, 0.3
    xr = x0 + lw_ + 0.33
    header(ax, x0, 6.0, lw_, "樹莓派（感知層）", G, h=0.5, fs=14.5)
    header(ax, xr, 6.0, lw_, "控制器（桌機）", B, h=0.5, fs=14.5)
    bh, vg, top = 0.78, 0.24, 5.85
    left = [
        "每秒送一筆上報，900 毫秒內沒回算失敗",
        "連線層錯誤（連線已關、被重置）→ 立刻丟掉連線\n其他失敗 → 連續 5 秒沒有成功回應才丟掉",
        "重新 DTLS 1.3 握手\n失敗就等 1 → 2 → 4 秒再試，上限 5 秒",
        "握手成功：重設間隔、補送健康回報\n之後以控制器的回應為準",
    ]
    right = [
        "超過 5 秒沒收到上報\n→ 判定感知離線，事件欄寫一行",
        "智慧配時改用固定秒數輪轉\n不跳過、不提前切換",
        "樹莓派重新握手、上報恢復\n→ 寫「感知層已連線」",
        "回到動態配時",
    ]
    for col, items, x in ((0, left, x0), (1, right, xr)):
        for i, t in enumerate(items):
            y = top - (i + 1) * bh - i * vg
            box(ax, x, y, lw_, bh, t, fc="white", fs=13, ls=1.35)
            if i:
                arrow(ax, [(x + lw_ / 2, y + bh + vg), (x + lw_ / 2, y + bh)], lw=1.4)
    # 樹莓派節點本身：5 秒沒回應就不放行
    yb = 0.78
    box(ax, x0, yb, lw_, 0.95, "斷線期間模擬照常走，車照樣到達\n但 5 秒沒收到回應後，全部路口不放行\n倍速退回 1×；連上後才恢復放行", fc="#FBF0C9", fs=12.8, ls=1.4)
    box(ax, xr, yb, lw_, 0.95, "實測（樹莓派實機）\n停掉服務後 5.8 秒判定離線\n重啟後握手 0.7 秒，1.8 秒恢復在線", fc=BG, ec=INK, fs=12.8, ls=1.4)
    ax.text(W_IN / 2, 0.4, "尚未做：實際拔掉樹莓派的網路線（目前是停服務與在控制器端丟掉封包來模擬）", ha="center", va="center", fontsize=12.5, color="#5C6670")
    save(fig, "fig_flow_e_offline.png")


# ---------------------------------------------------------------------------
# F. 對照實驗怎麼跑
# - 流程四步（批次模擬、寫 SQLite、DuckDB 分析與匯出、摘要寫回）：crates/controller/src/experiment/mod.rs:3-8、160-262
# - 同一顆種子、固定與智慧各跑一次、虛擬時鐘不 sleep：experiment/mod.rs:1、experiment/batch.rs:1-5
# - 同一批車與同一批救護車（固定時刻表）：experiment/batch.rs:22-27；救護車每 120 秒一台：batch.rs:10-12
# - 每個模式產出每秒時序表與逐台車輛表：experiment/batch.rs:29-33
# - SQLite 單一 transaction（WAL）：experiment/mod.rs:5、docs/TECH-VERSIONS.md sqlx 一列
# - DuckDB 用 SQL 算指標並匯出 Parquet 與 CSV：experiment/mod.rs:7、analysis.rs
# - 同一時間只跑一個實驗；POST /api/experiments/run 要管理 token：experiment/mod.rs:11；http.rs:7、90；CLAUDE.md「不可違反」
# - 600 秒與 3600 秒、5 個事先固定的連續種子 20261222 至 20261226、2 情境 × 2 配置各 20 組：docs/experiments/interchange-multiseed-2026-12-17-ramp.json；data.json experiments.meta
# - 指標名稱：平均等待、p90、最大等待、未駛離、匝道回堵秒數、連接段滿載秒數、救護車停等時間：tools/report/build_report.py 6.1 節；PLAN §9.12 表
def flow_f():
    fig, ax = canvas()
    title(ax, "對照實驗怎麼跑", "同一顆種子，只換配時邏輯或路口配置，所以差異只會來自控制端")
    bw, bh, gap, x0, y0 = 2.9, 2.1, 0.37, 0.3, 3.45
    steps = [
        (G, "① 設定", "情境：尖峰／離峰\n配置：現況／改善後\n種子、600 或 3600 秒\n救護車每 120 秒一台"),
        (B, "② 批次模擬", "同一顆種子\n固定配時跑一次\n智慧配時跑一次\n虛擬時鐘，不等待"),
        (B, "③ 每個模式產出", "每秒時序表\n逐台車輛表\n（每台車的\n到達、等待、離開）"),
        (B, "④ 寫入 SQLite", "單一交易寫入\n（WAL 模式）\n失敗就整個清掉\n不留半成品"),
        (B, "⑤ DuckDB 分析", "用 SQL 算指標\n匯出 Parquet 與 CSV\n別人可拿檔案重算"),
    ]
    # 只有 5 個，間隔重算
    bw = 2.3
    gap = (W_IN - 0.6 - 5 * bw) / 4
    for i, (col, head, body) in enumerate(steps):
        x = x0 + i * (bw + gap)
        header(ax, x, y0 + bh, bw, head, col, h=0.5, fs=14)
        box(ax, x, y0, bw, bh, body, fc="white", fs=12.8, ls=1.5)
        if i:
            arrow(ax, [(x - gap, y0 + bh / 2), (x, y0 + bh / 2)])
    ax.text(0.3, 2.9, "最後：摘要寫回，實驗出現在列表，儀表板與報告用它畫對照圖", fontsize=13.5, va="center", fontweight="bold")
    box(ax, 0.3, 1.15, 6.2, 1.25,
        "一組 = 1 個情境 × 1 種配置 × 1 顆種子\n實際跑了 2 情境 × 2 配置 × 5 顆種子 = 20 組\n（600 秒與 3600 秒各一輪，共 40 次）\n種子是事先固定的連續五個：20261222 至 20261226",
        fc=BG, fs=13, ls=1.45)
    box(ax, 6.83, 1.15, 6.2, 1.25,
        "量的指標：平均等待、p90、最大等待、未駛離車數\n匝道回堵秒數、連接段滿載秒數、救護車停等時間\n每格是 5 顆種子的平均，附最小到最大",
        fc=BG, fs=13, ls=1.45)
    ax.text(W_IN / 2, 0.55, "同一時間只跑一個實驗；啟動實驗的端點必須帶管理 token，沒設定就關閉", ha="center", va="center", fontsize=12.5, color="#5C6670")
    save(fig, "fig_flow_f_experiment.png")


if __name__ == "__main__":
    for f in (flow_a, flow_c, flow_d, flow_e, flow_f):
        f()
    print("flowcharts ->", FIG)
