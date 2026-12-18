"""簡報素材包 Word 檔：組員做投影片用。圖可直接複製貼上，旁邊附一句說明、可照抄的數字與出處。
輸出 docs/presentation/private/SignalForge_簡報素材包.docx（private/ 被 gitignore，只留本機）。
數字全部取自 data.json（用 common.py 的函式）或文件，每個數字附出處。先跑 build_flowcharts.py 產生流程圖。
用法：python3 tools/report/build_kit.py [輸出檔路徑]
不放姓名與學號。參考資料清單不手抄：執行時從 build_report.py 的原始碼讀出（不 import、不修改它）。"""
import ast
import re
import sys
from pathlib import Path

from docx import Document
from docx.enum.text import WD_ALIGN_PARAGRAPH
from docx.shared import Cm, Pt

import docx_lib as L
from common import FIG, HERE, PRIV, d, exp, exp_meta, exp_prev, exp_route, raw

OUT_DEFAULT = PRIV / "SignalForge_簡報素材包.docx"
W_WIDE = 16.0  # 圖寬（公分）：盡量放大，組員在 Word 裡就看得清楚


def pk(lay, mode, f="avg_wait", c="cells"):
    return exp("peak_asymmetric", lay, mode, f, c)


def op(lay, mode, f="avg_wait", c="cells"):
    return exp("off_peak_balanced", lay, mode, f, c)


def pct(a, b):
    """a 比 b 少幾 %。"""
    return (1 - a / b) * 100


def build(out):
    doc = Document()
    L.setup(doc)
    sec = doc.sections[0]
    sec.top_margin = sec.bottom_margin = Cm(1.9)
    sec.left_margin = sec.right_margin = Cm(2.0)
    L.add_text(sec.header.paragraphs[0], "SignalForge 簡報素材包", 9.5)
    sec.header.paragraphs[0].alignment = WD_ALIGN_PARAGRAPH.RIGHT
    fp = sec.footer.paragraphs[0]
    fp.alignment = WD_ALIGN_PARAGRAPH.CENTER
    L.add_page_field(fp, 10)
    fig_n = [0]
    tab_n = [0]

    def H1(t):
        L.heading(doc, t, 1)

    def H2(t):
        L.heading(doc, t, 2)

    def P(t, **k):
        k.setdefault("indent", False)
        k.setdefault("size", 10.5)
        q = L.para(doc, t, **k)
        q.paragraph_format.line_spacing = 1.15
        return q

    def BUL(t, size=11):
        p = doc.add_paragraph(style="List Bullet")
        L.add_text(p, t, size)
        p.paragraph_format.line_spacing = 1.2
        return p

    def TABLE(text, header, rows, widths, align=None, size=9.5, keep=False):
        tab_n[0] += 1
        L.table_caption(doc, tab_n[0], text)
        L.table(doc, header, rows, widths, size, align, keep)
        sp = doc.add_paragraph()
        sp.paragraph_format.space_after = Pt(2)
        sp.paragraph_format.line_spacing = 0.6
        return tab_n[0]

    def block(title, img, cap, say, nums=None, src=None, note=None, w=W_WIDE):
        """標題、圖、圖說、說明文字，同一頁不分開。回傳圖號。"""
        H2(title)
        fig_n[0] += 1
        n = title.split("　")[0]
        L.picture(doc, FIG / img, min(w, 16.0))
        c = L.caption(doc, "圖", n, cap)
        c.paragraph_format.keep_with_next = True
        items = [("這張圖在講什麼", say)]
        if nums:
            items.append(("可以照抄的數字", nums))
        if src:
            items.append(("出處", src))
        if note:
            items.append(("要注意", note))
        for i, (lab, tx) in enumerate(items):
            if isinstance(tx, (list, tuple)):
                tx = "；".join(tx)
            p = P(f"**{lab}：**{tx}", space_after=3, keep=False)
        return n

    tl = exp_meta()["tally"]
    tl36 = exp_meta()["tally3600"]
    mdl = raw()["model"]
    ar = raw()["arrival"]["cycle"]
    pr = [pct(exp(sc, lay, "smart", "avg_wait", c), exp(sc, lay, "fixed", "avg_wait", c)) for c in ("cells", "cells3600") for sc in ("peak_asymmetric", "off_peak_balanced") for lay in ("before", "after")]
    n_cmp = tl["smart_total"] + tl36["smart_total"]
    n_short = tl["smart_shorter"] + tl36["smart_shorter"]
    amb_s = [exp(sc, lay, "smart", "amb_avg") for sc in ("peak_asymmetric", "off_peak_balanced") for lay in ("before", "after")]
    rec = raw()["recover"]["rows"]
    n_s = sum(1 for lay in rec for r in rec[lay] if r["smart"]["calm_s"] is not None)
    n_f = sum(1 for lay in rec for r in rec[lay] if r["fixed"]["calm_s"] is not None)
    n_all = sum(len(rec[lay]) for lay in rec)
    LP = raw()["leftphase"]["tables"]
    lp_cells = [(x, sc_, l_) for x in LP for sc_ in LP[x] for l_ in LP[x][sc_]]
    lp_longer = sum(1 for x, sc_, l_ in lp_cells if LP[x][sc_][l_]["smart"]["left_wait"] > LP[x][sc_][l_]["fixed"]["left_wait"])
    lane, sign, tm, lf, cy = d("lab.lane"), d("lab.sign"), d("lab.timing"), d("lab.left"), d("lab.cycle")
    exp_src = "tools/report/data.json 的 experiments（5 個種子平均）；docs/experiments/interchange-multiseed-2026-12-18-new-layout.json（2026-12-18 新車道配置，正式站編號 145 至 184）"

    # ================= 0 =================
    H1("0　這份檔案怎麼用")
    BUL("每張圖都可以直接複製貼到投影片（圖是 PNG，背景白色）。圖的底下依序是：這張圖在講什麼（一句話）、可以照抄的數字、出處、要注意的限制。")
    BUL("數字都是實際跑出來的，出處寫在每一段。沒有量過的東西，文件裡就寫「沒有量」，請不要在投影片上補數字。")
    BUL("原則：對我們不利的結果也要講。智慧配時在現況尖峰的連接段、西側平面側車道與左轉車上沒有優勢，放在第 4 節。")
    BUL("內容順序：1 架構圖、2 流程圖、3 特色與為什麼用這個工具、4 改前改後對照、5 實驗結果比較圖、6 畫面截圖、7 結論可以怎麼講、8 參考資料。左邊的導覽窗格可以直接跳。")
    P("場景是高雄中正路交流道。從感知層到網頁畫面全部用 Rust 寫。Raspberry Pi 模擬整座交流道的車流，用 CoAP over DTLS 1.3 加 CBOR 每秒上報各車道排隊；桌機上的控制器決定綠燈秒數，再用 SSE 推到公開網頁。", space_after=4)

    # ================= 1 =================
    H1("1　架構圖")
    block("1.1　系統架構與三段通訊", "fig_arch.png", "系統架構：三層、三段通訊（① 裝置段　② 網頁段　③ 對外入口）",
          "資料從感知層（樹莓派）經網路層到應用層（桌機控制器與瀏覽器）；連線永遠由樹莓派主動發起，控制器在同一筆 CoAP 回應裡把燈號與指令帶回去。",
          ["Pi 每秒上報一次排隊", "下行指令放在 CoAP 回應裡，燈號最多晚一秒到 Pi（模擬一秒一個節拍）"],
          "docs/SPEC.md 第 0 頁、README.md 架構一節；tools/report/build_report.py 3.1 節",
          "這張圖左下角的說明文字有一行壓到方塊邊線（舊圖的小瑕疵），貼到投影片時可以把那段文字裁掉，由你自己講。")
    P("**三層各一句話（可直接抄）**", space_after=2, keep=True)
    BUL("**感知層：樹莓派。** Raspberry Pi 3B（aarch64、Debian 12）跑 Rust 車流模擬器，模擬兩個路口與連接段，每秒把各車道排隊送出。它和家裡原本就在跑的 FR24 飛機雷達共存，所以程式很輕：連線中實體記憶體約 %s MB、CPU 約單核的 %s%%（1 倍速、30 秒平均）。" % (d("bench.pi_rss_mb"), d("bench.pi_cpu_pct")))
    BUL("**網路層（本專題主軸）：** ① 樹莓派到桌機：CoAP over DTLS 1.3 加 CBOR，UDP 5684。② 控制器到瀏覽器：HTTP 控制加 SSE 推播。③ 對外入口：Cloudflare Tunnel，QUIC 與 HTTP/3，桌機不開對外埠。")
    BUL("**應用層：桌機控制器與瀏覽器。** 控制器（Rust）有號誌狀態機、兩路口協調配時、實驗引擎、SQLite 與 DuckDB。瀏覽器是 Leptos 編成的 WASM 儀表板：Canvas 路口動畫、倒數、排隊、控制按鈕、圖表。")
    P("出處：pi 數字來自 tools/report/data.json 的 bench.pi_rss_mb、bench.pi_cpu_pct（2026-12-16 在 Pi 上實測）；其餘見 README.md「對應課程的物聯網三層」。", size=10, space_after=4)

    # ================= 2 =================
    H1("2　流程圖")
    P("這一節有六張橫式圖（約 16:9），貼到投影片上字也讀得到。每個秒數與門檻都對過程式碼；程式碼檔案與行號寫在 tools/report/build_flowcharts.py 每張圖的函式上方。", space_after=4)
    block("2.1　一筆資料怎麼從樹莓派走到瀏覽器", "fig_flow_a_data_path.png", "流程圖 A：一筆排隊上報從樹莓派走到瀏覽器",
          "樹莓派每秒用 CoAP 加密上報排隊，控制器算完後在同一筆回應帶回燈號，再用 SSE 經 Cloudflare Tunnel 推到瀏覽器。",
          ["每秒 1 次", "CoAP 路徑 sensors/queue、DTLS 1.3、CBOR、UDP 5684", "SSE 有 state、event、health 三種事件，每 15 秒一次心跳", "桌機不開對外埠"],
          "crates/simulator/src/lib.rs、crates/controller/src/http.rs、README.md 系統特色第 3 至 5 項（行號見 build_flowcharts.py）")
    block("2.2　號誌怎麼輪：現況與改善後都是 4 個時相", "fig_phases.png", "固定配時的時相與週期（兩種配置都是 4 個時相，週期 121 秒）",
          "號誌是以車流動線為單位放行：現況是平面側車道、下匝道、中正一路直行、左轉專用四個時相分開放行（組員的現場觀察），改善後也是四個時相，左轉時相多兩個右轉箭頭；每個時相的綠燈後面都接黃燈與全紅。",
          [f"每個時相黃燈 3 秒、全紅 1 秒", f"一般時相綠燈 {ar['fixed_green']} 秒，左轉專用時相 {ar['left_green']} 秒", f"固定週期：現況 {ar['before']} 秒、改善後 {ar['after']} 秒（都是 4 個時相）"],
          "tools/report/data.json 的 phases、arrival.cycle；docs/PLAN.md 定案 #58、§9.2",
          "時相順序與左轉專用綠燈 15 秒是模型假設，我們沒有拿到交通局的時制計畫。右轉箭頭與左轉時相重疊是我們自己的設計，不是現場現況；現況的時相順序來自組員的現場觀察。圖上改善後第二段的文字「左轉專用＋右轉箭頭」比方塊寬一點（舊圖的小瑕疵）。",
          w=14.5)
    block("2.3　智慧配時怎麼決定這一次綠燈要多久", "fig_flow_c_smart_green.png", "流程圖 C：智慧配時的綠燈秒數、中途判斷與下一個時相",
          "綠燈開始時依排隊算秒數（10 加需求乘 2，限制在 10 到 60 秒），進行中每秒判斷要不要提早換，結束時優先補被跳過的、連接段優先的，其餘照輪轉。",
          ["綠燈秒數 = 10 + 需求 × 2，限制在 10 到 60 秒（例：需求 5 台是 20 秒，需求 30 台算出 70 秒、封頂 60 秒）", "最短綠燈 10 秒", "別的時相需求超過 15 台、本時相已在 15 台以下才提前切換", "連接段優先門檻：被供車來向的排隊達連接段容量的 60%", "匝道保護：下匝道任一車道排隊達停等區容量的 70% 時，下匝道時相優先（現況停等區 9 台、改善後 18 台，是假設值）", "需求為 0 的時相直接跳過", "黃燈 3 秒、全紅 1 秒"],
          "crates/controller/src/machine.rs（TimingConfig 預設值、green_len、green_tick、choose_next）；crates/controller/src/coord.rs（需求與連接段優先）；docs/PLAN.md §9.3",
          "算出來的綠燈秒數只是上限，車走完會提早換燈，所以畫面的倒數寫「最多 N 秒」。後台可調的有固定綠燈秒數、智慧最長綠燈與東側相位差，其餘門檻是預設值。")
    block("2.4　救護車來了之後的處理順序", "fig_flow_d_ambulance.png", "流程圖 D：智慧配時的救護車優先（固定配時不做）",
          "智慧配時依西側路口目前的燈決定怎麼讓路，救護車通過就提早結束，往東的路線通過西側後提前對東側路口發同樣的請求。",
          ["救護車綠燈最長 15 秒", "被打斷的時相：黃燈 3 秒、全紅 1 秒", "行人時相最少走完 5 秒", "往東路線：連接段行駛 8 秒，扣掉提前量 4 秒，所以通過西側後等 4 秒再請求東側", "按鈕冷卻 20 秒", "180 秒沒收到通過訊號就清除事件"],
          "crates/controller/src/machine.rs（request_ambulance）、crates/controller/src/engine.rs（start_ambulance、on_sensor_event）、crates/controller/src/coord.rs（AMBULANCE_LEAD_S）、crates/shared/src/sim.rs（link_travel_s 預設 8）",
          f"實驗裡智慧配時下，救護車從停止線起算的等待最多 {max(amb_s):.1f} 秒（固定配時尖峰 {pk('before','fixed','amb_avg'):.0f} 與 {pk('after','fixed','amb_avg'):.0f} 秒，600 秒）。固定配時依規格本來就不給優先（它是對照組），所以這個差距是「有沒有做優先」，不是演算法變聰明。")
    block("2.5　樹莓派斷線怎麼判定、怎麼自動重連", "fig_flow_e_offline.png", "流程圖 E：兩邊各自 5 秒判定斷線，樹莓派主動重連",
          "樹莓派 5 秒沒收到回應就停止放行車輛並重新握手，控制器 5 秒沒收到上報就判定感知離線並改用固定秒數，恢復後自動回到動態配時。",
          ["兩邊都是 5 秒", "上報期限 900 毫秒", "重新握手的重試間隔 1、2、4 秒，上限 5 秒", f"實機實測：停掉服務後 {d('net.offline_s')} 秒判定離線、重啟後握手 {d('net.handshake_s')} 秒、{d('net.recover_s')} 秒恢復在線"],
          "crates/simulator/src/lib.rs、crates/shared/src/node.rs、crates/controller/src/engine.rs；tools/report/data.json 的 net.offline_s、net.handshake_s、net.recover_s（docs/PLAN.md 階段 2）",
          "我們還沒有真的把樹莓派的網路線拔掉測，目前是用停服務和在控制器端丟封包來模擬。請不要在投影片上說「拔線測試通過」。")
    block("2.6　對照實驗怎麼跑", "fig_flow_f_experiment.png", "流程圖 F：一組對照實驗的流程",
          "同一顆種子、同樣的車流與救護車時刻表，固定配時與智慧配時各跑一次，存進資料庫、用 DuckDB 算指標，匯出 Parquet 與 CSV。",
          ["每次模擬 600 秒，救護車每 120 秒一台", "2 情境 × 2 配置 × 5 顆種子 = 20 組（600 秒與 3600 秒各一輪）", f"種子事先固定：{exp_meta()['seeds'][0]} 至 {exp_meta()['seeds'][-1]}", "啟動實驗的端點必須帶管理 token，沒設定就關閉"],
          "crates/controller/src/experiment/mod.rs、batch.rs；docs/PLAN.md §9.12；tools/report/data.json 的 experiments.meta",
          "到達率與轉向比例是我們依 v/c 目標設的假設值，不是現場量測；種子只有 5 個，沒有做顯著性檢定。")

    # ================= 3 =================
    H1("3　特色與為什麼用這個工具")
    P("「為什麼選」只寫文件裡查得到的理由。查不到理由的格子，只寫文件裡有的事實，不替它發明優點。沒量過的就寫「沒量」。", space_after=4)
    rust_x = d("bench.speedup")
    rows3 = [
        ["Rust 全棧",
         "Rust（Edition 2024）、Tokio；樹莓派、桌機、瀏覽器同一種語言",
         "三邊共用同一份型別與模擬核心，後端改欄位前端不改就編不過；號誌狀態是 enum 加 match，漏處理一種狀態就編不過；狀態機由單一 task 擁有，不需要鎖",
         "文件裡沒有寫不選 Python 的理由，只有一個簡化微基準的對照",
         f"同演算法 {d('bench.rust_ms'):.0f} ms 對 Python {d('bench.py_ms'):,} ms（約 {rust_x} 倍）；峰值記憶體 {d('bench.rust_peak_mb')} 對 {d('bench.py_peak_mb')} MB。註：單一路口簡化版，不是整套系統"],
        ["邊緣運算三層分工",
         "樹莓派只做感知；配時與實驗放桌機；Cloudflare 只當展示入口",
         "樹莓派要與雷達共存，所以只做感知、負載要輕",
         "文件沒寫",
         f"樹莓派連線中約 {d('bench.pi_rss_mb')} MB 記憶體、單核約 {d('bench.pi_cpu_pct')}%；systemd 設 Nice=10、CPUQuota=30%、LimitAS=128M"],
        ["CoAP（不用 MQTT）",
         "CoAP（RFC 7252），UDP、一問一答；coap-lite 0.13.3 只用它的編解碼",
         "裝置段要輕量、走 UDP；CoAP 是為受限裝置設計的標準，切合課程的網路層主軸",
         "MQTT：沒有採用；MQTT 要多架一個 broker，在記憶體緊的樹莓派上不划算",
         f"區網 CoAP 往返約 {d('net.rtt_ms')} ms。沒有量過 MQTT 的延遲，不要寫它和 CoAP 差多少"],
        ["DTLS 1.3（不降級）",
         "dimpl 0.9.0，只呼叫 Dtls::new_13；ECDSA P-256 自簽憑證、雙向驗證、雙方各釘對方憑證的 SHA-256 指紋",
         "規格要求 DTLS 1.3 且不可降級；dimpl 是純 Rust、整個 crate 禁用 unsafe，內建重播防護；用 rust-crypto 功能，交叉編譯到樹莓派不需要 C 工具鏈",
         "DTLS 1.2 與 PSK：規格不准降級，而且 dimpl 的 PSK 只支援 1.2，所以 1.3 改用憑證",
         f"在樹莓派網卡擷取 {d('net.capture_s')} 秒、{d('net.datagrams')} 個 datagram，明文的應用資料 {d('net.plain_app')} 筆；DTLS 1.2 的 client 連不上"],
        ["CBOR（不用 JSON）",
         "minicbor 2.3.1，整數鍵編碼；訊息有版本欄位 PROTO_VER（目前 3），版本不合一律丟棄",
         "二進位、體積小；規格定單一訊息上限 1,100 位元組",
         "JSON：規格要求 CBOR、不留 JSON 路徑；飽和情況 JSON 會超過上限",
         f"同一筆排隊上報 CBOR {d('payload.cbor_b')} B 對 JSON {d('payload.json_b')} B（{d('payload.ratio')} 倍）；26 條車道全排滿 {d('payload.sat_cbor_b')} 對 {d('payload.sat_json_b'):,} B（超過上限）"],
        ["SSE（不用 WebSocket）",
         "Axum 內建的 SSE，三種事件，每 15 秒心跳",
         "網頁端只需要伺服器單向推播；SSE 是普通 HTTP，瀏覽器內建斷線重連，也能走 HTTP/3；按按鈕用一般 POST",
         "WebSocket：沒有採用。沒有量過 WebSocket 的延遲，不要寫差多少",
         f"推播延遲：同機 {d('net.sse_local_ms')} ms，經外部網址約 {d('net.sse_ext_ms')} ms（當次連到的邊緣節點在海外，兩個數字要分開講）"],
        ["WASM 前端",
         "Leptos 0.8.23、Trunk 0.22.2、Tailwind CSS 4.3.5；Canvas 直接用 web-sys 畫",
         "Rust 編成 WASM，與後端共用同一份型別與模擬核心；Leptos 是細粒度響應式、沒有虛擬 DOM；不經 JS 圖表庫",
         "Leptos 0.9.0-rc：預覽版，版本政策是只用穩定版",
         "WASM 檔案大小與幀率的舊數字是舊畫面量的，已標待更新，不要抄"],
        ["智慧配時",
         "依關鍵車道排隊長度算綠燈秒數，沒有需求的時相跳過，兩邊都擠不提前切換",
         "規格 6.2；放行單位是動線，同一時相內的動線不衝突",
         "固定配時：保留當對照組",
         f"20 次比較裡 {tl['smart_shorter']} 次平均等待比固定短，少 {min(pr):.0f}% 到 {max(pr):.0f}%（5 種子平均，2 情境 × 2 配置）"],
        ["對照實驗引擎、DuckDB、Parquet",
         "批次引擎與即時模式共用模擬核心與狀態機；SQLite（WAL）存紀錄；DuckDB 算指標；匯出 Parquet 與 CSV",
         "固定種子可重現；別人可拿匯出檔自己重算（Parquet 的筆數與 SQLite 對得上，用 DuckDB 重算的平均等待與 API 相同）",
         "文件沒寫不選其他資料庫的理由",
         f"逐台車輛表 CSV {d('export.veh_csv'):,} B 對 Parquet {d('export.veh_parquet'):,} B（小 {d('export.veh_csv')/d('export.veh_parquet'):.1f} 倍）；每秒時序表 {d('export.tick_csv'):,} 對 {d('export.tick_parquet'):,} B（小 {d('export.tick_csv')/d('export.tick_parquet'):.1f} 倍）"],
        ["Cloudflare Tunnel 與 HTTP/3",
         "cloudflared 從桌機主動往外建 QUIC 連線；另開獨立 Tunnel，不動桌機上另一個網站的設定",
         "桌機不用開任何對外的埠；HTTP/3 由 Cloudflare 邊緣處理",
         "文件沒寫不選其他方式的理由",
         f"對外開放埠 0；{d('net.quic_conns')} 條 QUIC 連線；用真的 Chrome 重新整理 5 次，第 2 至 5 次所有請求都是 h3（第 1 次載入時首頁與靜態檔是 h2）"],
        ["OpenTelemetry 與 Jaeger",
         "OpenTelemetry 0.33.1；把 W3C traceparent 以 26 位元組放進 CBOR，跨裝置接成同一條 trace；只有設了標準環境變數才啟用",
         "廠商中立的標準；只開 http-proto，不拉 gRPC 與 TLS 後端，樹莓派的 aarch64 musl 靜態連結才編得過",
         "文件沒寫不選其他可觀測性工具的理由",
         "Jaeger 圖：模擬器的 sensor.report 接控制器的 coap.on_queue 與 engine.report，2 個服務、3 個 span。限制：那次模擬器跑在桌機上，樹莓派實機的 trace 還沒有"],
        ["GitHub Actions",
         "fmt、clippy、test；simulator 交叉編譯成 aarch64-unknown-linux-musl；controller 的 Windows x64；儀表板 WASM；產物上傳",
         "樹莓派是 aarch64，用 musl 靜態連結的執行檔，不必在樹莓派上編譯",
         "文件沒寫",
         "最近四次 CI 都成功（PLAN.md 2026-12-17 的紀錄）"],
    ]
    TABLE("特色、用了什麼、為什麼選、沒選什麼", ["特色", "用了什麼", "為什麼選（文件查得到的理由）", "沒選什麼與原因", "有實測的數字"], rows3, [2.0, 3.3, 4.2, 2.9, 3.6], ["l"] * 5, 8.5)
    P("出處：tools/report/data.json 的 bench、payload、export、net 各鍵；docs/TECH-VERSIONS.md 的版本表與「特色」欄；docs/SPEC.md 第 0 頁與 5、6 節；README.md「系統特色」；tools/report/build_report.py 第 3、4 節；docs/PLAN.md 階段 5。", size=10, space_after=4)

    # ================= 4 =================
    H1("4　改前改後對照")
    P("只放有實測數字的對照。「改之前」和「改之後」在每一列的意思不一樣，欄位標題下面寫了。對我們不利的結果照實放，不要在簡報上刪掉。", space_after=4)

    def red_row(label, a, b):
        return f"少 {a - b:.1f} 秒（{pct(b, a):.0f}%）"

    t4 = []
    # A 固定→智慧
    for sc_name, fnc in (("尖峰", pk), ("離峰", op)):
        for lay_name, lay in (("現況", "before"), ("改善後", "after")):
            a, b = fnc(lay, "fixed"), fnc(lay, "smart")
            t4.append([f"平均等待：固定配時 → 智慧配時（{sc_name}、{lay_name}）", f"{a:.1f} 秒", f"{b:.1f} 秒", red_row("", a, b), "experiments；PLAN §9.12"])
    # B 回堵與配置
    t4.append(["匝道回堵秒數：現況 → 改善後（尖峰、固定配時，600 秒）", f"{pk('before','fixed','ramp_total'):.1f} 秒", f"{pk('after','fixed','ramp_total'):.1f} 秒", "改善後為 0（停等區門檻從 9 台加到 18 台，一部分差距來自門檻）", "experiments"])
    t4.append(["匝道回堵秒數：現況 → 改善後（尖峰、固定配時，3600 秒）", f"{pk('before','fixed','ramp_total','cells3600'):,.1f} 秒", f"{pk('after','fixed','ramp_total','cells3600'):.1f} 秒", f"現況約 {pk('before','fixed','ramp_total','cells3600')/3600*100:.0f}% 的時間在回堵", "experiments"])
    t4.append(["匝道回堵秒數：固定 → 智慧（現況尖峰，600 秒／3600 秒）", f"{pk('before','fixed','ramp_total'):.1f}／{pk('before','fixed','ramp_total','cells3600'):,.1f} 秒", f"{pk('before','smart','ramp_total'):.1f}／{pk('before','smart','ramp_total','cells3600'):.1f} 秒", "匝道保護大幅減少回堵，但一小時仍不是 0", "experiments"])
    t4.append(["平均等待：現況 → 改善後（尖峰、固定／智慧，600 秒）", f"{pk('before','fixed'):.1f}／{pk('before','smart'):.1f} 秒", f"{pk('after','fixed'):.1f}／{pk('after','smart'):.1f} 秒", "改善後較短（不受停等區門檻影響的指標）", "experiments"])
    t4.append(["平均等待：現況 → 改善後（尖峰、固定／智慧，3600 秒）", f"{pk('before','fixed',c='cells3600'):.1f}／{pk('before','smart',c='cells3600'):.1f} 秒", f"{pk('after','fixed',c='cells3600'):.1f}／{pk('after','smart',c='cells3600'):.1f} 秒", "改善後較短", "experiments"])
    t4.append(["西側下匝道右轉中正一路的等待：現況 → 改善後（尖峰，600 秒）", f"固定 {exp_route('peak_asymmetric','before','fixed','w_off_ramp_right'):.1f}／智慧 {exp_route('peak_asymmetric','before','smart','w_off_ramp_right'):.1f} 秒", f"固定 {exp_route('peak_asymmetric','after','fixed','w_off_ramp_right'):.1f}／智慧 {exp_route('peak_asymmetric','after','smart','w_off_ramp_right'):.1f} 秒", "右轉專用道、右轉箭頭、匯入間隔三個改動合在一起，沒有逐項隔離", "experiments"])
    # 不利
    t4.append(["連接段滿載秒數：固定 → 智慧（現況尖峰，600 秒／3600 秒）", f"{pk('before','fixed','link_full'):.1f}／{pk('before','fixed','link_full','cells3600'):.1f} 秒", f"{pk('before','smart','link_full'):.1f}／{pk('before','smart','link_full','cells3600'):.1f} 秒", "智慧配時的連接段不再塞滿；東側最大排隊也較短（一小時 %.1f → %.1f 台）" % (pk('before','fixed','queue_e','cells3600'), pk('before','smart','queue_e','cells3600')), "experiments"])
    t4.append(["【對我們不利】西側最大排隊：固定 → 智慧（現況尖峰，600 秒／3600 秒）", f"{pk('before','fixed','queue_w'):.1f}／{pk('before','fixed','queue_w','cells3600'):.1f} 台", f"{pk('before','smart','queue_w'):.1f}／{pk('before','smart','queue_w','cells3600'):.1f} 台", "一小時智慧配時較長（5 個種子裡 4 個變差）；600 秒兩者接近", "experiments"])
    t4.append(["【對我們不利】西側平面側車道直行上國道的等待：固定 → 智慧（現況尖峰，600 秒／3600 秒）", f"{exp_route('peak_asymmetric','before','fixed','w_frontage_on_ramp'):.1f}／{exp_route('peak_asymmetric','before','fixed','w_frontage_on_ramp',cells='cells3600'):.1f} 秒", f"{exp_route('peak_asymmetric','before','smart','w_frontage_on_ramp'):.1f}／{exp_route('peak_asymmetric','before','smart','w_frontage_on_ramp',cells='cells3600'):.1f} 秒", "推測是匝道保護把綠燈讓給下匝道（沒有另做實驗隔離）；平面側車道直行與右轉也變長", "experiments"])
    t4.append(["一小時的未駛離與結束佇列：固定 → 智慧（現況尖峰）", f"未駛離 {pk('before','fixed','unfinished','cells3600'):.1f}／結束佇列 {raw()['longrun']['cells']['peak_asymmetric']['before']['3600']['end_queue'][0]:.1f} 台", f"未駛離 {pk('before','smart','unfinished','cells3600'):.1f}／結束佇列 {raw()['longrun']['cells']['peak_asymmetric']['before']['3600']['end_queue'][1]:.1f} 台", "未駛離智慧較少，結束佇列只少一點（幾乎沒有改善）", "experiments；data.json 的 longrun（結束佇列取自實驗每秒紀錄）"])
    c600 = LP["600"]["peak_asymmetric"]["before"]
    t4.append([f"【對我們不利】左轉車自己的平均等待：固定 → 智慧（尖峰、現況、600 秒；{len(lp_cells)} 格裡 {lp_longer} 格智慧較長；12-17 舊車道配置量的，新配置沒有重跑）", f"{c600['fixed']['left_wait']:.1f} 秒", f"{c600['smart']['left_wait']:.1f} 秒", f"智慧反而多 {c600['smart']['left_wait']-c600['fixed']['left_wait']:.1f} 秒（推測是沒有左轉需求時整個左轉時相被跳過，跳過 {c600['smart']['left_skipped_pct']:.0f}%，沒有另做實驗隔離）", "docs/experiments/left-phase-tables-2026-12-17-ramp.txt"])
    # 救護車
    t4.append(["救護車平均通過：固定（不優先）→ 智慧（尖峰、現況／改善後）", f"{pk('before','fixed','amb_avg'):.1f}／{pk('after','fixed','amb_avg'):.1f} 秒", f"{pk('before','smart','amb_avg'):.1f}／{pk('after','smart','amb_avg'):.1f} 秒", "固定配時依規格不給優先，是設計差異", "experiments；PLAN §9.12"])
    # 過載
    rb, ra = rec["before"], rec["after"]
    cnt = lambda rs, m_: sum(1 for r in rs if r[m_]["calm_s"] is not None)
    t4.append(["200% 車流 10 分鐘後能不能回到平常水位（兩路口合計排隊 ≤ 100 台）：改善後（12-17 舊車道配置量的，新配置沒有重跑）", f"固定配時 {cnt(ra,'fixed')}／{len(ra)} 次回得來", f"智慧配時 {cnt(ra,'smart')}／{len(ra)} 次都回得來", f"智慧 {min(r['smart']['calm_s'] for r in ra)//60} 至 {max(r['smart']['calm_s'] for r in ra)//60} 分鐘；固定回得來的要 {min(r['fixed']['calm_s'] for r in ra if r['fixed']['calm_s'])//60} 至 {max(r['fixed']['calm_s'] for r in ra if r['fixed']['calm_s'])//60} 分鐘", "data.json 的 recover；docs/experiments/overload-recover-2026-12-17-ramp.txt"])
    t4.append(["【對我們不利】同上：現況（四時相、v/c 約 1.02，幾乎沒有餘裕）", f"固定配時 {cnt(rb,'fixed')}／{len(rb)} 次回得來", f"智慧配時 {cnt(rb,'smart')}／{len(rb)} 次回得來", "兩種配時都很難在 2 小時內退回平常；智慧配時並沒有穩定地比固定好", "data.json 的 recover"])
    # 資料大小
    t4.append(["同一筆上報大小：JSON → CBOR（一般）", f"{d('payload.json_b')} B", f"{d('payload.cbor_b')} B", f"少 {d('payload.json_b')-d('payload.cbor_b')} B（JSON 是 CBOR 的 {d('payload.ratio')} 倍）", "payload.*；docs/bench/results.md §3"])
    t4.append(["同一筆上報大小：JSON → CBOR（26 條車道全排滿）", f"{d('payload.sat_json_b'):,} B（超過上限 {d('payload.limit_b'):,} B）", f"{d('payload.sat_cbor_b')} B", f"少 {d('payload.sat_json_b')-d('payload.sat_cbor_b'):,} B", "PLAN §9.7"])
    t4.append(["實驗匯出檔：CSV → Parquet（逐台車輛表 2,216 列）", f"{d('export.veh_csv'):,} B", f"{d('export.veh_parquet'):,} B", f"小 {d('export.veh_csv')/d('export.veh_parquet'):.1f} 倍", "export.*；docs/bench/export-sizes.md"])
    t4.append(["Python → Rust（同演算法，600 秒模擬 × 2000 次中位數）", f"{d('bench.py_ms'):,} ms", f"{d('bench.rust_ms'):.0f} ms", f"約 {d('bench.speedup')} 倍快（簡化微基準）", "bench.*；docs/bench/results.md §1"])
    # 工程
    t4.append(["樹莓派 SoC 溫度：加散熱器前 → 後", f"{d('pi.temp_before')} °C", f"{d('pi.temp_after')} °C", f"降 {d('pi.temp_before')-d('pi.temp_after'):.1f} °C（12/15 量到 {d('pi.temp_1215')} °C）", "pi.temp_*；docs/presentation/outline.md 的 Pi 紀錄"])
    t4.append(["release 版 controller 編譯：從頭編 → 加 sccache 後再次建置（中間檔也從 D 槽改到 SSD）", "452 秒", "137 秒", "兩次條件不同（從頭編 對 有快取的再次建置），不是同條件對照", "docs/ISSUES-LOG.md #3"])
    # 路口實驗室
    t4.append(["路口實驗室：共用車道 → 左轉專用道（平均延滯）", f"{lane[0][2]} 秒", f"{lane[1][2]} 秒", f"少 {lane[0][2]-lane[1][2]:.1f} 秒（衝突 {lane[0][5]} → {lane[1][5]}，次數小、沒檢定）", "lab.lane；docs/LAB-MODEL.md §6"])
    t4.append(["路口實驗室：無號誌 → 固定配時（衝突次數）", f"{tm[0][5]} 次（延滯 {tm[0][2]} 秒）", f"{tm[1][5]} 次（延滯 {tm[1][2]} 秒）", f"衝突大約少一個數量級；代價是延滯多 {tm[1][2]-tm[0][2]:.1f} 秒", "lab.timing"])
    t4.append(["【對我們不利】路口實驗室：許可式 → 保護式左轉（平均延滯）", f"{lf[0][2]} 秒（衝突 {lf[0][5]}）", f"{lf[1][2]} 秒（衝突 {lf[1][5]}）", f"延滯是 {lf[1][2]/lf[0][2]:.1f} 倍，換來衝突歸零", "lab.left"])
    t4.append(["【對我們不利】路口實驗室：固定配時 → 感應式（平均延滯）", f"{tm[1][2]} 秒", f"{tm[2][2]} 秒", "感應式沒有優勢（這組是對稱、中等流量；它的好處要不對稱需求才出現，這組沒有跑）", "lab.timing"])
    tn = TABLE("改前改後對照（【對我們不利】的列也要講）", ["項目", "改之前", "改之後", "差多少", "出處"], t4, [4.6, 2.7, 2.7, 4.0, 2.4], ["l", "c", "c", "l", "l"], 8.5)
    P("出處欄的 experiments 是 tools/report/data.json 的 experiments 區塊（正式站實驗編號 145 至 184，2 情境 × 2 配置 × 5 顆種子 × 600 秒與 3600 秒，每格 5 種子平均）；PLAN 是 docs/PLAN.md。", size=10, space_after=4)
    P(f"**模型改版前後（不可和上面混用）：** 12-16 的版本，現況是三個時相、平面側車道與下匝道同時放行，尖峰現況固定／智慧的平均等待是 {exp_prev('peak_asymmetric','before','fixed'):.1f}／{exp_prev('peak_asymmetric','before','smart'):.1f} 秒，現在的模型是 {pk('before','fixed'):.1f}／{pk('before','smart'):.1f} 秒。現況改成四個時相分開放行後，舊版「改善後整體等待比現況長」的結論方向相反（現在 40 組配對全部是改善後較短）。兩版只能拿來看變化，不要放在同一張圖。", size=10, space_after=4)

    block("4.1　固定配時對智慧配時、現況對改善後：平均等待", "fig_wait.png", "平均等待（上排 600 秒、下排 3600 秒；長條上的線是 5 個種子的最小到最大）",
          "智慧配時（綠）在每一組都比固定配時（灰）短；改善後也比現況短。",
          [f"600 秒 尖峰現況 {pk('before','fixed'):.1f} → {pk('before','smart'):.1f}、改善後 {pk('after','fixed'):.1f} → {pk('after','smart'):.1f}；離峰現況 {op('before','fixed'):.1f} → {op('before','smart'):.1f}、改善後 {op('after','fixed'):.1f} → {op('after','smart'):.1f} 秒", f"3600 秒 尖峰現況 {pk('before','fixed',c='cells3600'):.1f} → {pk('before','smart',c='cells3600'):.1f}、改善後 {pk('after','fixed',c='cells3600'):.1f} → {pk('after','smart',c='cells3600'):.1f} 秒", f"{n_cmp} 次比較裡智慧較短 {n_short} 次，少 {min(pr):.0f}% 到 {max(pr):.0f}%"],
          exp_src,
          "5 顆種子、沒有檢定；固定配時的綠燈只取 30 秒一組（左轉 15 秒），沒有掃描別的秒數，所以智慧的優勢大小取決於這組固定秒數選得好不好。實驗結束時還在排隊的車不算進平均（另列未駛離），這會讓排隊持續成長的一方被低估，方向對智慧與改善方案都不利。", w=14.0)
    block("4.2　匝道回堵：現況對改善後、固定對智慧；救護車通過", "fig_ramp_amb.png", "匝道回堵秒數（左：600 秒、中：3600 秒）與救護車平均通過秒數（右）",
          "現況尖峰固定配時回堵很久（一小時約三分之二的時間），智慧配時的匝道保護把它壓到很低，但一小時仍不是 0；改善後兩種配時都是 0。右圖：智慧配時的救護車只要約 0 到 4 秒，固定配時（不給優先）要 40 秒上下。",
          [f"回堵：尖峰現況固定 {pk('before','fixed','ramp_total'):.1f}（600 秒）、{pk('before','fixed','ramp_total','cells3600'):,.1f}（3600 秒）秒；智慧 {pk('before','smart','ramp_total'):.1f}、{pk('before','smart','ramp_total','cells3600'):.1f} 秒；改善後 0", f"救護車平均通過（從抵達停止線算起）：智慧 {min(amb_s):.1f} 到 {max(amb_s):.1f} 秒；固定 現況 {pk('before','fixed','amb_avg'):.1f}、改善後 {pk('after','fixed','amb_avg'):.1f} 秒（600 秒）"],
          exp_src,
          "停等區 9 台（現況）與 18 台（改善後）是假設值，只影響回堵這個指標，不影響車怎麼走，所以回堵的差距有一部分來自門檻不同；回堵秒數是排隊壓力的指標，不是實際回堵的模擬。救護車的差距主要來自固定配時依規格不做優先。舊的交織衝突指標已停用（新模型恆為 0）。", w=14.0)
    block("4.3　過載之後退不退得回來", "fig_overload.png", "車流暴增到 200% 十分鐘後，每個種子回到平常水位所需的分鐘數",
          "每個點是一顆種子；改善後配置智慧配時（綠）每次都在約 16 到 31 分鐘內回到平常，固定配時（灰）要 84 到 117 分鐘或沒回來；現況配置兩種配時都幾乎退不回來（黃色三角形）。",
          [f"智慧配時 {n_s}／{n_all} 次回到平常，固定配時 {n_f}／{n_all} 次", "回到平常＝兩路口合計排隊連續 60 秒不超過 100 台", "黃色三角形＝2 小時內沒回到", "現況配置：智慧 1／5、固定 0／5，智慧並沒有穩定地比固定好"],
          "tools/report/data.json 的 recover；docs/experiments/overload-recover-2026-12-17-ramp.txt",
          "這是在新模型上重跑的結果（本機、決定性）。5 顆種子。現況配置的週期 121 秒、尖峰 v/c 約 1.02，幾乎沒有餘裕，這是模型改變的結果，不是調參。", w=12.0)
    block("4.4　JSON 對 CBOR：同一筆上報的大小", "fig_payload.png", "同一筆排隊上報的 CBOR 與 JSON 大小",
          "同一筆資料 CBOR 只有 JSON 的約五分之一；車道全排滿時 JSON 會超過我們定的單一訊息上限。",
          [f"一般情況 CBOR {d('payload.cbor_b')} B、JSON {d('payload.json_b')} B（{d('payload.ratio')} 倍）", f"飽和 CBOR {d('payload.sat_cbor_b')} B、JSON {d('payload.sat_json_b'):,} B", f"單一訊息上限 {d('payload.limit_b'):,} B"],
          "tools/report/data.json 的 payload；docs/bench/results.md §3；docs/PLAN.md §9.7",
          "這是在桌機本機用專案真實的資料型別量的，不是在樹莓派實機上量。早期單隊伍模型在樹莓派實機上量過，CBOR 約 73 至 79 B、JSON 約 375 至 381 B（約省八成），那是舊模型。", w=11.5)

    # ================= 5 =================
    H1("5　實驗結果比較圖")
    P("平均等待（圖 4.1）、匝道回堵與救護車（圖 4.2）、過載恢復（圖 4.3）、JSON 對 CBOR（圖 4.4）已經放在第 4 節，和它們的前後對照表在一起。這一節是其餘的實驗圖：Rust 對 Python、匯出檔大小，以及路口實驗室。", space_after=4)
    block("5.1　Rust 對 Python", "fig_bench.png", "同演算法的 Rust 與 Python 對照（桌機，2026-12-15）",
          "同一個簡化迴圈（到達、排隊、放行）用 Rust 和 Python 各寫一份，Rust 快很多、記憶體和啟動都小。",
          [f"耗時 {d('bench.rust_ms'):.0f} 對 {d('bench.py_ms'):,} ms（約 {d('bench.speedup')} 倍）", f"峰值記憶體 {d('bench.rust_peak_mb')} 對 {d('bench.py_peak_mb')} MB", f"行程啟動 {d('bench.rust_start_ms')} 對 {d('bench.py_start_ms')} ms"],
          "tools/report/data.json 的 bench；docs/bench/results.md §1",
          "單一路口的簡化版，不是整套系統；模擬 600 秒重複 2000 次取中位數，量測時桌機上還有別的服務在跑，數字有雜訊。我們沒有量過 Python 版 simulator 在樹莓派上的實際用量。", w=14.5)
    block("5.2　CSV 對 Parquet：匯出檔大小", "fig_export.png", "同一次實驗的匯出檔大小",
          "同一份實驗資料，Parquet 比 CSV 小約 4 到 5 倍。",
          [f"逐台車輛表（2,216 列）：CSV {d('export.veh_csv'):,} B、Parquet {d('export.veh_parquet'):,} B（小 {d('export.veh_csv')/d('export.veh_parquet'):.1f} 倍）", f"每秒時序表（1,200 列）：{d('export.tick_csv'):,} B 對 {d('export.tick_parquet'):,} B（小 {d('export.tick_csv')/d('export.tick_parquet'):.1f} 倍）", f"一次 600 秒、固定與智慧各一次的實驗：批次模擬 {d('export.sim_ms')} ms、寫入 SQLite {d('export.sqlite_ms')} ms、DuckDB 分析與匯出 {d('export.duckdb_ms')} ms"],
          "tools/report/data.json 的 export；docs/bench/export-sizes.md",
          "耗時是 debug 版、桌機上有別的編譯同時在跑時量的，偏保守；大小與列數是單一次實驗。", w=12.0)
    block("5.3　路口實驗室（上）：標誌與標線", "fig_lab_a.png", "路口實驗室：車道標線（左）與標誌與路口形式（右）",
          "左：畫出左轉專用道，平均延滯從 22.1 降到 15.6 秒。右：標誌是用延滯換掉交會衝突，無管制路口延滯最低但衝突最多。",
          [f"左轉專用道：延滯 {lane[0][2]} → {lane[1][2]} 秒；衝突 {lane[0][5]} → {lane[1][5]}（共用車道與專用道的衝突差在小次數的雜訊內，不代表共用車道比較安全）", f"無管制：延滯 {sign[0][2]} 秒、衝突 {sign[0][5]} 次；全向停車再開：{sign[3][2]} 秒、{sign[3][5]} 次；單車道圓環：{sign[4][2]} 秒、{sign[4][5]} 次"],
          "tools/report/data.json 的 lab.lane、lab.sign；docs/LAB-MODEL.md §6（每組 5 個種子、每次 600 秒；車道標線流量 2000 veh/h，標誌與路口形式 1200 veh/h）",
          f"衝突是替代指標（兩車中心同時進入衝突點 3.25 m 內），不是事故數。兩向讓路與兩向停車的結果對次要道路臨界空檔很敏感（兩向讓路標準差 {sign[1][3]} 秒），絕對數字不能當臺灣的預測。偏心式左轉衝突較少，來自沒有出處的模型假設（不被對向左轉車擋視線、臨界空檔少 0.3 秒），不是偏心式比較安全的證據。", w=14.5)
    block("5.4　路口實驗室（下）：燈號控制", "fig_lab_b.png", "路口實驗室：號誌有無與配時（左）、左轉時相（中）、週期長度（右）",
          "裝上固定配時號誌，衝突從 48.6 次降到 2.2 次，代價是延滯變長；保護式左轉衝突歸零，但延滯是許可式的兩倍；週期越長延滯越大。",
          [f"無號誌 → 固定配時：衝突 {tm[0][5]} → {tm[1][5]}，延滯 {tm[0][2]} → {tm[1][2]} 秒", f"許可式 {lf[0][2]} 秒、保護式 {lf[1][2]} 秒（{lf[1][2]/lf[0][2]:.1f} 倍）、保護加許可 {lf[2][2]} 秒", f"週期 60／90／120 秒：{cy[0][1]}／{cy[1][1]}／{cy[2][1]} 秒；Webster 算出的 40 秒最低 {cy[3][1]} 秒", f"感應式 {tm[2][2]} 秒，比固定配時的 {tm[1][2]} 秒高（對稱、中等流量下沒有優勢）"],
          "tools/report/data.json 的 lab.timing、lab.left、lab.cycle；docs/LAB-MODEL.md §6",
          "流量 2000 veh/h，每組 5 個種子。模型的許多參數是模型假設，沒有做敏感度分析；保護加許可與保護式差距小於標準差，不能說誰比較好。", w=14.5)

    # ================= 6 =================
    H1("6　畫面截圖")
    P("截圖都是公開網站或本機後台的真實畫面。畫面上的數字是截圖當下的即時值，不是實驗結果，簡報上講結果請用前面各節的數字。", space_after=4)

    def shot(title, img, cap, say, src, w, note=None):
        H2(title)
        fig_n[0] += 1
        L.picture(doc, FIG / img, 6.0 if w < 5 else 16.0)  # 手機截圖 6 公分，其餘放到接近版心寬
        c = L.caption(doc, "圖", title.split("　")[0], cap)
        c.paragraph_format.keep_with_next = True
        P(f"**這張圖在講什麼：**{say}", space_after=2, keep=True)
        P(f"**出處：**{src}" + (f"　**要注意：**{note}" if note else ""), space_after=4)

    shot("6.1　儀表板總覽（桌機）", "shot_dash_desktop.png", "儀表板首頁（桌機尺寸）",
         "即時路口地圖、右邊的控制面板（智慧或固定、倍速、車流、改善前後、救護車、行人；要登入後才能操作，訪客只能看）、最近事件，下方是西側排隊、東側排隊、平均等待、連接段與匝道回堵的數字帶。",
         "公開網站首頁，桌機 1440×900", 10.5)
    shot("6.2　儀表板（手機尺寸）", "shot_dash_mobile.png", "儀表板首頁（手機尺寸 375×812）",
         "同一個頁面在手機尺寸下，地圖在上、控制面板往下排。", "公開網站首頁，手機尺寸", 3.6)
    shot("6.3　路口實驗室：同一組車流並排比較", "shot_lab_overview.png", "路口實驗室的模擬畫面（現況對分流時相）",
         "左 A、右 B 兩個路口用同一個種子、同一組車流、同步的模擬時間跑，下面是已通過、平均延滯、目前排隊與衝突。",
         "公開網站「路口實驗室」，桌機一屏", 10.5, "畫面上的數字是截圖當下的即時值。")
    shot("6.4　路口實驗室：比較與結論", "shot_lab_compare.png", "路口實驗室的比較表與結論",
         "兩個結論分欄：標誌標線的重要（左轉專用道讓平均等待從 22.1 降到 15.6 秒）、燈號控制的影響（裝固定配時號誌後衝突從 48.6 降到 2.2 次）。",
         "公開網站「路口實驗室」往下捲；數字與第 5 節的 lab.lane、lab.timing 相同", 10.5)
    shot("6.5　後台頁面", "shot_admin.png", "後台頁面（本機開啟）",
         "桌機與樹莓派的即時數值（溫度、記憶體、DTLS 握手、CoAP 往返與封包大小）、controller 連線狀態、管理操作。",
         "桌機本機 /admin，只讀截圖", 10.5, "公開網站的後台要用 Google 帳號登入；截圖是在本機開的。")
    shot("6.6　Jaeger 的跨行程 trace", "shot_jaeger_trace.png", "Jaeger 的 trace：sensor.report 接 coap.on_queue 與 engine.report",
         "一筆上報從模擬器經 CoAP 到控制器的處理，串成同一條 trace：2 個服務、3 個 span。",
         "本機 Jaeger", W_WIDE, "那次模擬器跑在桌機上（兩個行程之間仍走 CoAP over DTLS 1.3），樹莓派實機的 trace 還沒有，不要講成「從樹莓派到桌機的實機 trace」。")
    shot("6.7　瀏覽器實際用的協定", "shot_devtools_h3.png", "瀏覽器實測的請求協定（表格圖，不是開發者工具截圖）",
         "用真的 Chrome 重新整理 5 次，重新整理後所有請求都是 HTTP/3；第一次載入時首頁與靜態檔是 h2，API 與 SSE 已是 h3。",
         "Performance API 的 nextHopProtocol 與 CDP 的回應協定；tools/report/h3 量測（h3-meta.json）", W_WIDE, "第一次走 h2，我們推測是瀏覽器還不知道網站支援 h3，沒有另外驗證。")
    # 兩張地圖特寫並排
    H2("6.8　地圖特寫：左轉時相與直行時相")
    t = doc.add_table(rows=1, cols=2)
    t.alignment = 1
    for i, img in enumerate(("shot_map_west_left.png", "shot_map_west_through.png")):
        cell = t.rows[0].cells[i]
        cell.width = Cm(7.9)
        p = cell.paragraphs[0]
        p.alignment = WD_ALIGN_PARAGRAPH.CENTER
        p.paragraph_format.keep_with_next = True
        p.add_run().add_picture(str(FIG / img), width=Cm(7.7))
    fig_n[0] += 1
    c = L.caption(doc, "圖", "6.8", "西側路口特寫：左，改善後的左轉專用加右轉箭頭時相；右，中正一路直行時相")
    c.paragraph_format.keep_with_next = True
    P("**這兩張圖在講什麼：**左圖是改善後的左轉時相，左轉燈亮，下匝道與平面側車道的右轉用箭頭燈一起走；右圖是直行時相，直行的車起步。資訊牌上有時相列與倒數。", space_after=2, keep=True)
    P("**出處：**公開網站首頁，點「西側路口」。**要注意：**右轉箭頭與左轉時相重疊是我們自己的設計，不是現場現況；現況的時相順序來自組員的現場觀察。", space_after=4)

    # ================= 7 =================
    H1("7　結論可以怎麼講")
    P("結論方向是「路口配置與燈號控制各管哪一件事」。以下四句可以直接放投影片，括號裡是支持它的數字與圖。", space_after=4)
    concl = [
        f"路口配置決定下匝道回堵：現況尖峰固定配時，下匝道排隊超過停等區的累計秒數一小時內是 {pk('before','fixed','ramp_total','cells3600'):,.1f} 秒（約 {pk('before','fixed','ramp_total','cells3600')/3600*100:.0f}% 的時間），改善後（右轉專用道、右轉箭頭燈、加長停等區）是 0，平均等待也從 {pk('before','fixed'):.1f} 降到 {pk('after','fixed'):.1f} 秒（600 秒）。停等區 9／18 台是假設值，回堵差距有一部分來自門檻不同。（第 4 節表、圖 4.1、圖 4.2；路口實驗室：左轉專用道讓延滯從 {lane[0][2]} 降到 {lane[1][2]} 秒，圖 5.3）",
        f"路口配置也讓下匝道右轉的車等得更短：西側下匝道右轉中正一路，尖峰固定配時從 {exp_route('peak_asymmetric','before','fixed','w_off_ramp_right'):.1f} 秒降到 {exp_route('peak_asymmetric','after','fixed','w_off_ramp_right'):.1f} 秒。（第 4 節表）",
        f"燈號控制決定等待與恢復：智慧配時的平均等待在 {n_cmp} 次比較裡有 {n_short} 次比固定配時短，少 {min(pr):.0f}% 到 {max(pr):.0f}%；匝道保護讓現況尖峰的回堵從 {pk('before','fixed','ramp_total'):.1f} 降到 {pk('before','smart','ramp_total'):.1f} 秒（600 秒）；過載 200% 後，改善後配置智慧配時 {cnt(ra,'smart')}／{len(ra)} 次回到平常，固定配時 {cnt(ra,'fixed')}／{len(ra)} 次。（圖 4.1、4.2、4.3）",
        f"智慧配時不是全面更好，這要照實講：現況尖峰一小時的西側最大排隊變長（{pk('before','fixed','queue_w','cells3600'):.0f} → {pk('before','smart','queue_w','cells3600'):.0f} 台），一小時仍有 {pk('before','smart','ramp_total','cells3600'):.0f} 秒回堵，西側平面側車道的等待變長，有一個種子（一小時尖峰現況）智慧的平均等待比固定長；左轉車的等待在 {len(lp_cells)} 格裡有 {lp_longer} 格比固定長、現況配置過載後智慧配時沒有穩定地比固定好（這兩項是 12-17 舊車道配置量的，新配置沒有重跑）。兩者各管一件事：配置決定回堵，燈號控制決定等待。同時用改善後配置與智慧配時，等待最短（尖峰 {pk('after','smart'):.1f} 對現況固定 {pk('before','fixed'):.1f} 秒）。",
        f"路口實驗室也是同一個方向：裝固定配時號誌讓衝突從 {tm[0][5]} 次降到 {tm[1][5]} 次，代價是延滯從 {tm[0][2]} 增加到 {tm[1][2]} 秒；保護式左轉衝突歸零，延滯是許可式的 {lf[1][2]/lf[0][2]:.1f} 倍。（圖 5.3、圖 5.4）這個模型的許多參數是模型假設，只能說「模型裡是這樣」，不能當成設計有效的證據。",
    ]
    for i, t_ in enumerate(concl, 1):
        p = P(f"{i}.　{t_}", space_after=4)
        p.paragraph_format.left_indent = Cm(0.7)
        p.paragraph_format.first_line_indent = Cm(-0.7)
    P("**講的時候要補的限制（一句帶過即可）：**車流是模擬的，到達率與轉向比例是依公開資料與 v/c 目標設的假設值；現況的時相順序來自組員的現場觀察、不是交通局的時制計畫，左轉專用綠燈 15 秒、停等區 9／18 台、救護車接近 8 秒、匝道保護門檻 0.7 都是假設或設定值；實驗只有 5 顆種子、沒有檢定；車流倍率掃描在新模型下未重測。出處：tools/report/build_report.py 6.7、6.8 節。", size=10.5, space_after=4)

    # ================= 8 =================
    H1("8　參考資料")
    src = (HERE / "build_report.py").read_text(encoding="utf-8")
    m = re.search(r"    refs = \[\n(.*?)\n    \]\n", src, re.S)
    refs = ast.literal_eval("[" + m.group(1) + "]")
    mi = re.search(r'H2\("11.2.*?\n    P\("(.*?)", indent=False\)', src, re.S)
    P(mi.group(1), size=10.5, space_after=4)
    for r in refs:
        p = doc.add_paragraph()
        p.paragraph_format.left_indent = Cm(0.9)
        p.paragraph_format.first_line_indent = Cm(-0.9)
        p.paragraph_format.line_spacing = 1.1
        p.paragraph_format.space_after = Pt(2)
        L.add_text(p, r, 9.5)

    doc.save(out)
    return fig_n[0], tab_n[0]


if __name__ == "__main__":
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else OUT_DEFAULT
    out.parent.mkdir(parents=True, exist_ok=True)
    nf, nt = build(str(out))
    print("saved", out, "figures", nf, "tables", nt)
