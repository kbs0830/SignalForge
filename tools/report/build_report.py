"""產生期末報告 docx。數字全部從 data.json 讀，截圖版位從 shots.py 讀。"""
import sys

from docx import Document
from docx.enum.section import WD_SECTION
from docx.enum.text import WD_ALIGN_PARAGRAPH
from docx.oxml import OxmlElement
from docx.oxml.ns import qn
from docx.shared import Cm, Pt

import docx_lib as L
from common import FIG, ROOT, d, exp, exp_meta, exp_prev, exp_range, exp_route, exp_routes, raw, read_members
from issues_table import ISSUES
from shots import SHOTS


def build(out, pages=None, public=False):
    """public=True：封面組員表與分工表拿掉學號欄（姓名與負責項目保留），其餘相同。"""
    pages = pages or {}
    doc = Document()
    L.setup(doc)
    headings = []
    fig_n = [0]
    tab_n = [0]
    placeholders = []

    def H1(t):
        headings.append((1, t))
        L.heading(doc, t, 1)

    def H2(t):
        headings.append((2, t))
        L.heading(doc, t, 2)

    def H3(t):
        L.heading(doc, t, 3)

    def P(t, **k):
        return L.para(doc, t, **k)

    def FIGURE(name, text, w=12.5):
        fig_n[0] += 1
        L.picture(doc, FIG / name, w)
        L.caption(doc, "圖", fig_n[0], text)

    def SHOT(key, w=14.5, h=6.0):
        fig_n[0] += 1
        if L.fig_or_shot(doc, key, SHOTS, fig_n[0], SHOTS[key][3].replace("圖 ", ""), w, h):
            placeholders.append(key)

    def TABLE(text, header, rows, widths, align=None, size=10.5, keep=None):
        tab_n[0] += 1
        L.table_caption(doc, tab_n[0], text)
        L.table(doc, header, rows, widths, size, align, keep)
        sp = doc.add_paragraph()
        sp.paragraph_format.space_after = Pt(2)
        sp.paragraph_format.line_spacing = 0.6

    members = [(a, b.replace('；', '、'), c, e) for a, b, c, e in read_members()]
    # ---------- 封面 ----------
    for _ in range(3):
        doc.add_paragraph()
    p = doc.add_paragraph(); L.add_text(p, d("meta.course"), 15); p.paragraph_format.space_after = Pt(2)
    p = doc.add_paragraph(); L.add_text(p, "期末專題報告", 15); p.paragraph_format.space_after = Pt(26)
    p = doc.add_paragraph(); L.add_text(p, "SignalForge 訊號鍛造場", 30, True); p.paragraph_format.space_after = Pt(6)
    p = doc.add_paragraph(); L.add_text(p, "邊緣運算智慧號誌系統：以高雄中正路交流道為場景", 16); p.paragraph_format.space_after = Pt(46)
    for k, v in [("學校系所", f"{d('meta.school')} {d('meta.dept')}"), ("日期", d("meta.doc_date")), ("展示網址", d("meta.url"))]:
        p = doc.add_paragraph(); p.paragraph_format.space_after = Pt(3)
        L.add_text(p, f"{k}　{v}", 12.5)
    doc.add_paragraph()
    if public:
        L.table(doc, ["號碼", "姓名", "負責項目"], [[m[0], m[2], m[1]] for m in members], [1.5, 2.8, 11.1], 11, ["c", "l", "l"])
    else:
        L.table(doc, ["號碼", "姓名", "學號", "負責項目"], [[m[0], m[2], m[3], m[1]] for m in members], [1.5, 2.4, 3.2, 8.2], 11, ["c", "l", "l", "l"])
    # 新節：正文
    sec = doc.add_section(WD_SECTION.NEW_PAGE)
    sec.header.is_linked_to_previous = False
    sec.footer.is_linked_to_previous = False
    hp = sec.header.paragraphs[0]
    hp.alignment = WD_ALIGN_PARAGRAPH.RIGHT
    L.add_text(hp, "SignalForge 訊號鍛造場　期末報告", 9.5)
    fp = sec.footer.paragraphs[0]
    fp.alignment = WD_ALIGN_PARAGRAPH.CENTER
    L.add_page_field(fp, 10)
    pg = OxmlElement("w:pgNumType"); pg.set(qn("w:start"), "1"); sec._sectPr.append(pg)

    # ---------- 目錄 ----------
    p = doc.add_paragraph(); p.alignment = WD_ALIGN_PARAGRAPH.CENTER
    L.add_text(p, "目　錄", 17, True); p.paragraph_format.space_after = Pt(10)
    toc_anchor = doc.add_paragraph()

    # ---------- 1 摘要 ----------
    H1("1　摘要")
    tl = exp_meta()["tally"]
    pk = lambda lay, m, f="avg_wait": exp("peak_asymmetric", lay, m, f)
    rec = raw()["recover"]["rows"]
    LP = raw()["leftphase"]["tables"]
    lp_longer = sum(1 for dur in ("600", "3600") for sc in LP[dur] for lay in LP[dur][sc]
                    if LP[dur][sc][lay]["smart"]["left_wait"] > LP[dur][sc][lay]["fixed"]["left_wait"])
    P(f"我們做的是一套以高雄中正路交流道為場景的智慧號誌系統。從感知層到網頁畫面，全部用 Rust 寫。Raspberry Pi 3B 模擬整座交流道的車流，用 CoAP over DTLS 1.3 加 CBOR 每秒上報各車道排隊，桌機上的邊緣控制器依排隊長度決定綠燈秒數，再用 SSE 把結果推到公開網址 {d('meta.url')} 的儀表板。")
    P(f"網路層是這次的主軸，量到的數字如下。同一筆排隊上報，CBOR 是 {d('payload.cbor_b')} 位元組，JSON 要 {d('payload.json_b')} 位元組。在 Pi 網卡上擷取 {d('net.capture_s')} 秒、{d('net.datagrams')} 個 datagram，明文的應用資料是 {d('net.plain_app')} 筆。Pi 上的服務停掉後 {d('net.offline_s')} 秒被判定離線，重啟後 {d('net.recover_s')} 秒恢復在線。")
    red = lambda sc, lay: 1 - exp(sc, lay, "smart", "avg_wait") / exp(sc, lay, "fixed", "avg_wait")
    pr = [red("peak_asymmetric", "before"), red("peak_asymmetric", "after"), red("off_peak_balanced", "before"), red("off_peak_balanced", "after")]
    amb = [exp(sc, lay, "smart", "amb_avg") for sc in ("peak_asymmetric", "off_peak_balanced") for lay in ("before", "after")]
    amb_lo, amb_hi = min(amb), max(amb)
    P(f"對照實驗用 2 個情境、2 種路口配置、5 個事先固定的亂數種子（共 20 組），每次模擬 600 秒。號誌是以車流動線為單位放行的：現況 3 個時相、改善後 4 個時相，兩者都有左轉專用時相，改善後的左轉時相另外讓兩條右轉動線用箭頭燈一起走。結果有兩半。")
    P(f"第一，標誌標線（改善後的車道配置）：交織衝突在 {tl['weave_total']} 組改善後的模擬全部歸零，現況尖峰是 {pk('before','fixed','weaving'):.1f} 次、離峰 {exp('off_peak_balanced','before','fixed','weaving'):.1f} 次。西側下匝道右轉中正一路的等待，尖峰固定配時從 {exp_route('peak_asymmetric','before','fixed','w_off_ramp_right'):.1f} 秒降到 {exp_route('peak_asymmetric','after','fixed','w_off_ramp_right'):.1f} 秒。這是標線與分流做到的，智慧配時做不到：現況配置下智慧配時的交織衝突是 {pk('before','smart','weaving'):.1f} 次，和固定配時的 {pk('before','fixed','weaving'):.1f} 次差不多。")
    P(f"第二，燈號控制：智慧配時的平均等待在 {tl['smart_total']} 次比較裡有 {tl['smart_shorter']} 次比固定配時短，五種子平均少 {min(pr)*100:.0f}% 到 {max(pr)*100:.0f}%。救護車平均通過 {amb_lo:.1f} 到 {amb_hi:.1f} 秒，固定配時是 {exp('peak_asymmetric','before','fixed','amb_avg'):.0f}（現況）或 {exp('peak_asymmetric','after','fixed','amb_avg'):.0f}（改善後）秒。車流暴增 200% 十分鐘再回到 100%，智慧配時 {sum(1 for lay in rec for r in rec[lay] if r['smart']['calm_s'] is not None)} 次全部回到平常水位，固定配時 {sum(1 for lay in rec for r in rec[lay])} 次只有 {sum(1 for lay in rec for r in rec[lay] if r['fixed']['calm_s'] is not None)} 次。")
    P(f"代價我們照實寫。改善後的整體平均等待在 {tl['after_pairs']} 組比較裡有 {tl['after_longer']} 組比現況長，例如尖峰固定配時從 {pk('before','fixed'):.1f} 秒變成 {pk('after','fixed'):.1f} 秒。智慧配時沒有減少現況的交織衝突。左轉車自己的等待在智慧配時下，8 格裡有 {lp_longer} 格比固定配時長。")
    lane = d("lab.lane")
    P(f"路口實驗室是另一個通用的微觀模型，用來比較標誌標線與燈號控制。左轉專用道讓平均延滯從 {lane[0][2]} 秒降到 {lane[1][2]} 秒，保護式左轉的延滯約是許可式的兩倍。這個模型的參數大多是模型假設，有些差異只反映假設，不能當成設計有效的證據，文中分開標示。")

    # ---------- 2 動機 ----------
    H1("2　動機與問題")
    P("高雄的中正路交流道，中山高速公路在上面以高架通過，中正一路從底下穿過。高雄市政府交通局公開了一張改善構想圖，我們的場景就是照這張圖和它的文字說明做的。")
    P("問題出在西側路口。北來向有兩股車流，一股是平面側車道，一股是下匝道。交通局的調查說明，下匝道下來的車約有 60% 要右轉進中正一路，平面側車道的車往南約有 75% 要左偏，直行上國道。兩股車流在路口前很短的距離內互相交織。構想圖提出的改善有彩色標線、實體分隔島、加長右轉匯入段、斜坡道的行人觸動號誌，還有把號誌拆成分流時相。")
    P("我們沒有到現場量車，所以 60% 與 75% 是照公開資料寫進模擬的假設值。路口的車道數與每條車道的用途，是我們從構想圖上判讀的，圖的解析度只夠看出大概，這部分在文中標為判斷值。")
    P("另外，現場的中正路有左轉專用時相，而我們一開始的號誌只分來向，左轉車與對向直行車在同一個綠燈放行，畫面上左轉車直接穿過對向車流，這個缺陷記在問題紀錄 #35。現在的模型把放行單位改成動線（來向加去向），加入左轉專用時相。要先講清楚：我們沒有取得交通局的時制計畫，時相的順序與左轉綠燈 15 秒都是模型假設。改善後的左轉時相讓下匝道右轉與平面側車道右轉用箭頭燈一起放行，這是我們自己的設計，不是交通局方案的內容，也不是現場現況。")
    P("我們想回答三個問題。第一，標誌標線的改善（分隔島、分流時相、右轉箭頭）能不能把交織消掉，代價是什麼。第二，燈號控制的影響：依排隊長度動態調整的智慧配時，比固定配時好多少，在什麼情況下沒有優勢。第三，整套東西能不能當成一個真正的 IoT 系統來做，有實體的感知設備、有加密的裝置通訊、有公開的即時網頁，整個過程不會只停在電腦裡的模擬。第三點和課程要求的網路層主軸直接相關，所以報告的重心放在通訊那一段。前兩點合起來，就是這份報告要讓讀者帶走的結論：標誌標線與燈號控制，各自決定了路口的哪一件事。")

    # ---------- 3 架構 ----------
    H1("3　系統架構")
    H2("3.1　三層與資料流")
    P("資料流是這樣走的。Pi 每秒用 CoAP 把各車道的排隊數送到桌機，傳輸層是 DTLS 1.3，內容用 CBOR 編碼。桌機上的控制器收到後做配時決策，並在同一筆回應裡把目前燈號、要切換的情境和重置指令帶回給 Pi，Pi 依燈號放行車輛。控制器同時把狀態推給瀏覽器，用的是 SSE。瀏覽器經由 Cloudflare Tunnel 連到公開網址，桌機沒有對外開任何埠。")
    P("下行指令放在 CoAP 回應裡，沒有另外開一條通道。好處是連線永遠由 Pi 主動發起，Pi 在 NAT 後面也能通。代價是燈號最多晚一秒到 Pi，我們的模擬是一秒一個 tick，這個延遲可以接受。")
    P("課程把物聯網分成感知層、網路層、應用層，並要求以網路層為主軸。我們的系統對應如下。")
    TABLE("課程三層與本系統的對應", ["層", "本系統的內容", "所在位置", "主要技術"], [
        ["感知層", "車流模擬器：兩個路口各車道排隊、連接段、行人按鈕、救護車事件、Pi 自身溫度與負載", "Raspberry Pi 3B（aarch64）", "Rust、Tokio"],
        ["網路層", "① Pi 到桌機　② 桌機到瀏覽器　③ 對外入口", "UDP 5684、HTTP、Cloudflare", "CoAP、DTLS 1.3、CBOR、SSE、QUIC、HTTP/3"],
        ["應用層", "號誌狀態機、兩路口協調配時、實驗引擎、儀表板", "桌機與瀏覽器", "Axum、SQLite、DuckDB、Leptos WASM"],
    ], [2.0, 6.4, 3.6, 3.7])
    FIGURE("fig_arch.png", "系統架構與三段通訊")
    SHOT("dash_desktop", 14.0, 7.0)
    SHOT("dash_mobile", 4.2, 10.0)
    H2("3.2　為什麼不用 WebSocket 與 MQTT")
    P("專題規格直接禁用這兩個。不過就設計來看，這個限制也說得通。網頁端只需要伺服器單向推播給瀏覽器，SSE 就夠了，它是普通的 HTTP，瀏覽器內建斷線重連，也能走 HTTP/3。按按鈕這類控制動作用一般的 POST。裝置端要的是輕量、走 UDP、一問一答的模型，CoAP 正是為這種裝置設計的標準，定義在 RFC 7252。MQTT 還要多架一個 broker，在 Pi 這樣記憶體緊的裝置上不划算。")
    P("這裡要講清楚，我們沒有量 WebSocket 或 MQTT 的延遲，所以報告不寫它們和 SSE、CoAP 差多少。")
    H2("3.3　Pi 與雷達共存")
    P(f"那台 Pi 本來就在家裡跑 FR24 的飛機雷達，所以我們的程式一定要輕，也不能影響雷達。simulator 是從 Windows 桌機直接交叉編譯成 aarch64 的 musl 靜態執行檔，大小 {d('pi.arch_otel_mb')} MB（最早的版本是 {d('pi.arch_mb')} MB，後來加了 OpenTelemetry 與 Pi 數值回報）。2026-12-16 換版後實測，連線中實體記憶體約 {d('bench.pi_rss_mb')} MB，CPU 約單核的 {d('bench.pi_cpu_pct')}%（1 倍速、30 秒平均）。systemd 設定了 Nice=10、CPUQuota=30%、LimitAS=128M。Pi 的核心沒有開 memory cgroup，MemoryMax 寫了不會生效，要開得改開機參數並重開機，會動到雷達，所以改用 LimitAS。部署前後 fr24feed 都是 connected。")
    pi = ROOT / "docs" / "presentation" / "img" / "pi-case.jpg"
    if pi.exists():  # pi-case.jpg 已去掉 EXIF、可公開；不公開的是 private/pi-antenna.jpg（報告沒有用）
        fig_n[0] += 1
        L.picture(doc, pi, 6.0)
        L.caption(doc, "圖", fig_n[0], "感知層使用的 Raspberry Pi 3B（黑色外殼，旁邊是雷達用的 RTL-SDR）")

    # ---------- 4 技術選型 ----------
    H1("4　技術選型與實測")
    P("每項技術我們都問兩件事，為什麼選它，以及量到什麼。下表先總覽，後面分節說明。所有數字的量法與日期寫在各節，量不到的我們不寫。")
    TABLE("技術選型與實測數字", ["技術", "為什麼選", "實測數字"], [
        ["Rust", "Pi、桌機、瀏覽器共用同一份型別與模擬核心", f"同演算法比 Python 快 {d('bench.speedup')} 倍，峰值記憶體 {d('bench.rust_peak_mb')} 對 {d('bench.py_peak_mb')} MB"],
        ["CoAP over DTLS 1.3 加 CBOR", "UDP、請求回應、全程加密、無降級路徑", f"CBOR {d('payload.cbor_b')} B 對 JSON {d('payload.json_b')} B，擷取明文 {d('net.plain_app')} 筆"],
        ["SSE", "伺服器單向推播，瀏覽器自動重連", f"同機延遲 {d('net.sse_local_ms')} ms，經外部網址約 {d('net.sse_ext_ms')} ms"],
        ["Cloudflare Tunnel", "桌機不必開埠，HTTP/3 由邊緣處理", f"對外開放埠 0，{d('net.quic_conns')} 條 QUIC 連線"],
        ["DuckDB 與 Parquet", "實驗分析與可重算的匯出", f"Parquet 比 CSV 小 {d('export.veh_csv')/d('export.veh_parquet'):.1f} 倍（逐台車輛表）"],
        ["OpenTelemetry 與 Jaeger", "廠商中立，跨裝置串成同一條 trace", "每筆上報多 26 B 的 traceparent"],
    ], [3.6, 6.0, 6.1])
    H2("4.1　Rust")
    P(f"選 Rust 有兩個原因。第一是三邊共用型別。shared 這個 crate 的資料型別與模擬核心，在 Pi、桌機和瀏覽器的 WASM 裡是同一份，後端改了欄位，前端不改就編不過。第二是號誌狀態是 enum 加 match，漏處理任何一種狀態都不能編譯。狀態機由單一 Tokio task 擁有，外部指令走 channel，所以不需要鎖。專案設定 unsafe_code 為 forbid，自己寫的程式沒有 unsafe。測試共 {d('tests.total')} 個（不含儀表板）全部通過，其中一個是隨機亂按 20 萬秒，檢查不會出現互相衝突的綠燈。")
    P(f"我們另外寫了一個簡化的微基準，把到達、排隊、放行這段迴圈用 Rust 和 Python 各寫一份，同樣的亂數演算法，輸出逐項相同。模擬 600 秒重複 2000 次，Rust 中位數 {d('bench.rust_ms')} ms，Python 是 {d('bench.py_ms'):,} ms，差 {d('bench.speedup')} 倍。這是單一路口的簡化版，不是整套系統，量測時桌機上還有別的服務在跑，數字有雜訊。")
    FIGURE("fig_bench.png", "同演算法的 Rust 與 Python 對照（桌機，2026-12-15）", 12.5)
    P(f"Pi 上的 simulator 連線中只用約 {d('bench.pi_rss_mb')} MB 實體記憶體，Python 直譯器光是空轉就要 {d('bench.py_pass_mb')} MB（在桌機量的）。這兩個數字是不同機器、不同量法，只能比量級，我們沒有量過 Python 版 simulator 在 Pi 上的實際用量。")
    H2("4.2　裝置段：CoAP、DTLS 1.3 與 CBOR")
    P("Pi 對桌機有三個 CoAP 資源。/sensors/queue 每秒一次，上報各車道排隊。/sensors/event 在事件發生時送，像救護車和行人按鈕。/sensors/health 每 10 秒一次，回報健康狀態。每秒的排隊上報帶遞增的序號，晚到的封包會被丟掉，避免排隊數字倒退。事件與健康回報用 RFC 7252 的退避重傳，排隊上報不重傳，因為過時的數字重傳沒有意義。")
    P("加密的部分，規格要求 DTLS 1.3 而且不能降級。我們用純 Rust 的 dimpl 0.9.0，只呼叫它的 DTLS 1.3 建構子，關掉全部 1.2 的加密套件，握手完成後再檢查一次協商的版本。選之前我們先確認它真的支援 1.3，不是只支援 1.2。dimpl 的 PSK 只支援 1.2，所以 1.3 不能用預先共享金鑰，我們改用 ECDSA P-256 自簽憑證，雙方互相驗證，並各自把對方憑證的 SHA-256 指紋釘死，指紋錯了握手就失敗。測試裡 DTLS 1.2 的 client 連不上，每個 datagram 重送兩次也只會交付一次。")
    P("應用層訊息有版本欄位 PROTO_VER。2026-12-16 把下行的放行資訊從「來向遮罩」改成「動線集合」，這是不相容的改版，PROTO_VER 從 2 變成 3。版本不合的封包一律丟棄、回 4.00、計數，不嘗試解碼，也沒有保留舊格式的路徑，和 DTLS 不降級是同一個原則。換版時先換 controller，舊版 Pi 的上報被回 4.00，再換 Pi，新版握手成功後恢復上線。")
    P(f"CBOR 對 JSON 的大小用專案真實的 QueueReport 量。一般情況（尖峰、改善後、第 300 秒）CBOR {d('payload.cbor_b')} B，JSON {d('payload.json_b')} B，JSON 是 CBOR 的 {d('payload.ratio')} 倍。最壞情況（26 條車道全部排 300 台以上）CBOR {d('payload.sat_cbor_b')} B，JSON {d('payload.sat_json_b')} B，超過我們定的單一訊息上限 {d('payload.limit_b'):,} B。早期單隊伍模型在 Pi 實機上量過，CBOR {d('payload.old_cbor')} B 對 JSON {d('payload.old_json')} B，約省八成。")
    FIGURE("fig_payload.png", "同一筆上報的 CBOR 與 JSON 大小", 11.5)
    P(f"光說有加密不夠，要有證據。Pi 上沒有 tcpdump，我們用 Python 的 raw socket 自己寫了擷取程式。在 Pi 的網卡上擷取 {d('net.capture_s')} 秒，共 {d('net.datagrams')} 個 datagram，裡面包含一次完整的重新握手。明文的只有握手的 ClientHello（兩個，第二個帶 cookie）、HelloRetryRequest 和 ServerHello，supported_versions 提供與選定的都只有 0xFEFC，也就是 DTLS 1.3。握手後全部是密文，明文的應用資料是 {d('net.plain_app')} 筆，把 sensors、queue、event、health 這些字串拿去搜，出現 0 次。")
    TABLE("Pi 實機的連線測試", ["項目", "結果"], [
        ["Pi 到桌機的版本", "DTLS 1.3"],
        ["區網 CoAP 往返", f"約 {d('net.rtt_ms')} ms"],
        ["停掉 Pi 服務後，controller 判定感知離線", f"{d('net.offline_s')} 秒"],
        ["重啟後握手完成", f"{d('net.handshake_s')} 秒"],
        ["重啟後恢復在線", f"{d('net.recover_s')} 秒"],
    ], [9.0, 5.5], ["l", "c"])
    P("離線判定是雙向的，雙方各自連續 5 秒沒收到對方就判定離線。離線時號誌不會停，智慧模式改用固定秒數繼續輪轉，恢復後再回到動態配時。要老實說，我們還沒有真的把 Pi 的網路線拔掉測，目前是用停服務和在 controller 端丟掉進來的封包來模擬。")
    H2("4.3　網頁段與對外入口：SSE、HTTP/3、Cloudflare Tunnel")
    P(f"瀏覽器連 /api/stream，這是 SSE，有 state、event、health 三種具名事件，每 15 秒送一次心跳，避免中間的代理把閒置連線切掉，回應標頭設了 no-transform 防止被緩衝。控制動作用 HTTP POST。推播延遲的量法是先用 /api/health 估出瀏覽器與桌機的時鐘差，因為手機和桌機的時鐘不會剛好一樣，直接相減會得到假數字。同機延遲是 {d('net.sse_local_ms')} ms，經外部網址量到約 {d('net.sse_ext_ms')} ms。後者偏高是因為那次連到的 Cloudflare 邊緣節點在海外，由路由決定，程式改不了。兩個數字要分開講。")
    P(f"對外用 Cloudflare Tunnel。cloudflared 從桌機主動往外建立 QUIC 連線，所以桌機不用開任何對外的埠。我們另外開了一個獨立的 Tunnel，沒有動同一台桌機上另一個網站的設定。實測有 {d('net.quic_conns')} 條 QUIC 連線（台北與高雄機房各兩條）。瀏覽器端用真的 Chrome 開公開網址、重新整理 5 次，讀 Performance API 的 nextHopProtocol 與 CDP 的回應協定，結果如下表圖：第一次載入時首頁、樣式與前端檔案走 h2，API 與 SSE 已經是 h3，之後重新整理的 4 次全部是 h3。第一次走 h2，我們推測是瀏覽器還不知道這個網站支援 h3，但沒有另外驗證。SSE 經 Tunnel 沒有被緩衝，4 秒內收到 4 筆 state。")
    SHOT("devtools_h3", 14.5, 4.5)
    H2("4.4　資料：SQLite、DuckDB 與 Parquet")
    P(f"即時紀錄與實驗結果寫進 SQLite（WAL 模式），分析與匯出交給 DuckDB，匯出 Parquet 和 CSV。同一次實驗的逐台車輛表有 2,216 列，CSV {d('export.veh_csv'):,} B，Parquet {d('export.veh_parquet'):,} B，小 {d('export.veh_csv')/d('export.veh_parquet'):.1f} 倍。每秒時序表 1,200 列，{d('export.tick_csv'):,} B 對 {d('export.tick_parquet'):,} B，小 {d('export.tick_csv')/d('export.tick_parquet'):.1f} 倍。Parquet 的筆數與 SQLite 對得上，用 DuckDB 命令列讀 Parquet 算出來的平均等待與 API 回傳的相同，所以別人可以拿匯出檔重算我們的結果。")
    FIGURE("fig_export.png", "同一次實驗的匯出檔大小", 11.5)
    P(f"一次 600 秒、固定與智慧各一次的實驗，批次模擬中位數 {d('export.sim_ms')} ms，寫入 SQLite {d('export.sqlite_ms')} ms，DuckDB 分析與匯出 {d('export.duckdb_ms')} ms。這是 debug 版在機器上有別的編譯同時跑時量的，數字偏保守。")
    H2("4.5　可觀測性：OpenTelemetry 與 Jaeger")
    P("我們用 OpenTelemetry 把 Pi 到桌機再到推播串成同一條 trace。Pi 把 W3C traceparent 以 26 位元組放進 CBOR 欄位，controller 解碼後接在它底下。一共有 sensor.report、coap.on_queue、engine.report、engine.decision、sse.push 五種 span，以及 tick 耗時、SSE 訂閱數、排隊長度、CoAP 重傳次數四項 metrics。Jaeger 只聽本機，資料存在記憶體，展示用。只有設了標準環境變數 OTEL_EXPORTER_OTLP_ENDPOINT 才會匯出。")
    P("目前有測試證明 trace 經 CBOR 能接成同一條。12-16 我們在桌機上各開一個感知層模擬器與控制器，兩個行程之間照樣走 CoAP over DTLS 1.3，都把 span 匯出到本機的 Jaeger。下圖是其中一條 trace：模擬器的 sensor.report 在最上層，控制器的 coap.on_queue 接在它底下，再接 engine.report，兩個服務、三個 span 在同一條 trace 裡。這張圖的模擬器跑在桌機上。樹莓派上那一個沒有開匯出，因為 Jaeger 只聽桌機本機，樹莓派連不到。樹莓派到桌機的實機 trace 還沒有，這裡不下實機的結論。")
    SHOT("jaeger_trace", 14.5, 3.6)

    # ---------- 5 智慧號誌 ----------
    H1("5　智慧號誌控制")
    P("號誌這一塊是整座交流道，有西側路口 W 與東側路口 E，兩者之間是中正一路在高速公路底下的連接段，約 60 到 70 公尺，行駛時間 8 秒。每個路口各有一台狀態機。")
    H2("5.1　時相表：以動線為單位放行")
    P("2026-12-16 之前，時相的放行單位是來向，左轉與對向直行的衝突沒有被模擬。現在放行單位是動線，也就是來向加去向。每個時相是一組互相不衝突的動線，衝突的判斷是我們自己用簡化幾何訂的（交叉或匯入同一個出口算衝突），沒有現場量測。測試保證任何時刻放行的動線兩兩不衝突，另有 1 萬秒的隨機操作也檢查同一件事。唯一刻意保留衝突的是現況的平面側車道與下匝道時相，因為那就是我們要呈現的交織問題。")
    ph = raw()["phases"]
    rows = []
    for lay, ln in [("before", "現況"), ("after", "改善後")]:
        for key, label, mv, g in ph[lay]:
            rows.append([ln, f"{label}（{key}）", mv, f"{g}"])
    TABLE("兩種配置的時相表（每個路口各一份，W、E 鏡像）", ["配置", "時相", "放行的動線", "固定配時綠燈（秒）"], rows, [1.8, 4.0, 7.2, 2.7], ["l", "l", "l", "c"], 10)
    ar = raw()["arrival"]["cycle"]
    P(f"固定配時是對照組。每個時相黃燈 3 秒、全紅 1 秒，輪流走。一般時相綠燈 {ar['fixed_green']} 秒，左轉專用時相綠燈 {ar['left_green']} 秒（這個秒數是模型假設）。現況 3 個時相，週期 {ar['before_new']} 秒。改善後 4 個時相，週期 {ar['after_new']} 秒。加入左轉專用時相之前分別是 {ar['before_old']} 與 {ar['after_old']} 秒。東側路口比西側晚 10 秒，約等於連接段的行駛時間。固定模式不提供救護車優先，這是為了讓救護車通過時間成為兩個模式的差異指標。")
    FIGURE("fig_phases.png", "固定配時的時相與週期（現況 3 個時相、改善後 4 個時相）", 12.5)
    P("這一節有三個要講清楚的假設。第一，時相的順序與左轉綠燈 15 秒是模型假設，我們沒有取得交通局的時制計畫。第二，右轉箭頭與左轉時相重疊是本專題的設計：下匝道右轉與平面側車道右轉只待在路口的一個角落，跟左轉、跟外部主線既不交叉、也不匯入同一個出口，所以能搭左轉時相的便車。它不是交通局方案的內容，也不是現場現況。第三，下匝道右轉與平面側車道右轉各有自己的右轉車道，改善後匯入段加長，我們把它們視為匯入，不算衝突，由右轉匯入間隔處理。")
    SHOT("map_west_left", 14.0, 7.5)
    SHOT("map_west_through", 14.0, 7.5)
    H2("5.2　智慧配時的規則")
    P("智慧配時依排隊決定綠燈秒數。時相的需求只看該時相主要動線所在的車道，取其中排最長的那一條，因為綠燈要放光的是最長的那條。混合車道整條算。左轉專用時相的需求就是左轉車道的排隊，搭便車的右轉不算需求。綠燈秒數是 10 加上需求乘 2，限制在最短 10 秒與上限 60 秒之間。綠燈秒數在時相開始時算一次，時相中不因排隊變化而延長，避免綠燈被無限拉長。需求是 0 的時相直接跳過，所以沒有左轉車排隊時，整個左轉專用時相會被省掉，這一點後面會看到它的代價。算出來的綠燈秒數因此只是上限：滿最短綠燈 10 秒之後，本時相的車走完而別的時相有車或行人在等，綠燈會提早結束。儀表板的倒數在智慧配時下寫「最多 N 秒」，提早換燈時資訊牌標示「提早換燈」，時相列只塗實際走過的比例。這是 12-16 傍晚才補的畫面修正，控制邏輯與實驗數字沒有動（問題紀錄 #42）。")
    P("還有三條規則和兩個路口有關。第一是回堵感知：連接段占用達到容量時，要開進連接段的車道不計需求，免得把車放進塞滿的路段。第二是連接段優先：被連接段供車的來向排隊達到連接段容量的 60%，下一個綠燈優先給它。這個來向的直行在中正一路直行時相、左轉在左轉專用時相，所以規則是給該來向關鍵車道較長的那個時相，平手給直行，理由是左轉車道排滿會占用連接段的儲車位，不能被餓死。第三是公平保護：被跳過的時相下一輪一定補上，不會被餓死。另外，別的時相需求超過 15 輛、本時相需求已經在 15 輛以下時可以提前切換，但必須先滿足最短綠燈 10 秒。")
    H2("5.3　救護車、行人與離線")
    P("救護車優先時，目前綠燈先轉黃燈 3 秒，全紅 1 秒，再給救護車的方向綠燈，最長 15 秒，收到通過訊號就提早結束，結束後補償被中斷的方向。往東的救護車要經過兩個路口，所以智慧模式逐路口請求優先，西側通過後，延遲一段時間再對東側請求，讓它到達時剛好是綠燈。")
    P("行人時相在改善前是一個全紅的專用時相，15 秒。改善後在西側路口，按下按鈕會讓兩條右轉動線停 12 秒，其他動線照常。感知層離線時，智慧模式退回固定秒數輪轉，這是失效安全，不是技術降級。")
    H2("5.4　案例：智慧配時過載後退不回來")
    P("這是 2026-12-16 稍早修掉的缺陷，我們把它當成一個完整的案例寫下來。它發生在加入左轉專用時相之前（當時現況 2 個時相、改善後 3 個時相，週期 68 與 102 秒），本節的數字都是那一版的紀錄，不能和後面第 6 章的數字混用。加入左轉專用時相之後，過載恢復又重新量過，結果在 6.5 節。")
    H3("現象")
    P(f"正式站連續跑了約 {d('ctl.stuck_hours')} 小時，在改善後、尖峰、智慧配時、流量 100% 的設定下，西側到達 {d('ctl.stuck_arrival'):.2f} 輛每秒，通過只有 1.235 輛每秒，佇列只增不減，下匝道排到 1,261 輛，平均等待 {d('ctl.stuck_wait_s')} 秒。東西向綠燈倒數從 60 開始，但東西向的佇列只有十幾輛。")
    H3("查法與原因")
    P("我們先用批次模擬把同一套狀態機和協調邏輯接成閉迴路。流量 100% 的穩態，連跑 6.5 小時也不會發散，平均等待約 24 到 33 秒，所以不是情境參數的問題。接著先給 200% 流量 10 分鐘，再回到 100%，結果智慧配時 70 分鐘都退不回來，三個時相的綠燈平均都只有 10 到 12 秒。")
    P(f"原因有兩個。第一，規則是「別的時相佇列超過 15 就提前切換」。三個時相都很擠的時候，每個時相都只拿到最短綠燈 10 秒，一輪約 {d('ctl.cycle_stuck_s')} 秒，下匝道一輪最多放 15 輛，約 {d('ctl.stuck_discharge')} 輛每秒，剛好等於它的到達量，所以佇列永遠退不掉，這是一個穩定的壞狀態。第二，連接段優先的時相會被強制給滿 60 秒綠燈，而且不能提早結束，西行佇列達 16 輛就觸發，就算東西向的佇列很短也一直佔著。至於積壓一開始怎麼來的，正式站沒有那段時間的紀錄，只能推測，流量倍率調高、感知層離線或 controller 重啟都有可能。")
    H3("處理與結果")
    P("修法有兩點。提前切換多加一個條件，本時相的需求已經不擠（15 輛以下）才切，兩邊都擠就各自把照需求算好的綠燈走完。連接段優先只決定順序與免被提前切換，綠燈秒數照公式算，清空了照樣提早結束。")
    P(f"過載 200% 跑 10 分鐘之後，改善後配置的智慧配時，修正前 2 小時內沒退回，結束時還排 {d('ctl.overload_old_queue_end')} 輛，修正後約 {d('ctl.overload_new_smart_after_min')} 分鐘退回平常水準。現況配置從 {d('ctl.overload_old_smart_before_min')} 分鐘縮到 {d('ctl.overload_new_smart_before_min')} 分鐘。100% 穩態的結果幾乎不變，平均等待差不到 1 秒。")
    H3("為什麼 600 秒的實驗看不到")
    P("實驗從空路口開始，流量固定 100%，根本不會進到壞狀態。我們補了 3600 秒與過載後恢復的測試。規格寫的「對向排隊超過 15 提前切換」，原意是讓不擠的綠燈讓給很擠的，兩邊都擠的時候不適用，這是規格沒寫死、我們事後補上的規則。")
    P(f"還有一個限制要講。那一版的解析估計是，流量倍率到約 {d('ctl.sat_ratio_pct')}% 以上，需求本身就超過最佳控制的容量（關鍵流量比總和改善前 {d('ctl.Y_before')}、改善後 {d('ctl.Y_after')}，最長綠週期可用的上限 {d('ctl.Y_limit')}）。這套解析式沒有用新模型重算，新模型的流量倍率實測在 6.5 節。")
    P("這個案例有一個小插曲。一開始我們以為是參數設計讓 v/c 大於 1，算出來不是，那一版 100% 時改善後最大 v/c 是 0.98。如果沒有先在 100% 穩態重跑一次，很容易把控制缺陷誤當成情境問題，去調流量。")

    # ---------- 6 實驗 ----------
    H1("6　實驗設計與結果")
    H2("6.1　設計")
    P("對照實驗把整座交流道一起跑。同一顆亂數種子，同樣的車流與同樣的救護車時刻表，只換配時邏輯或路口配置，所以差異只會來自控制端。到達用 Poisson，亂數用 ChaCha8，到達與隨機事件用不同的亂數串流，號誌怎麼切都不會改變車怎麼來，這一點有測試。")
    P("每個進入點、每條車道的到達率是我們依目標 v/c 先定好的假設值，不是現場調查，也沒有為了讓智慧模式好看去調。加入左轉專用時相之後，固定週期變長，到達率要依同一個定法重新推導，所以下表同時列出舊值與新值。")
    arr = raw()["arrival"]
    TABLE("到達率（輛每秒每車道），舊值與新值", ["進入點", "尖峰 舊→新", "離峰 舊→新"],
          [[r[0], f"{r[1]:g} → {r[2]:g}", f"{r[3]:g} → {r[4]:g}"] for r in arr["rows"]] +
          [["突發壅塞（西側下匝道）", f"{arr['surge'][0]:g} → {arr['surge'][1]:g}", "—"]], [6.0, 4.5, 4.5], ["l", "c", "c"])
    vc = arr["vc"]
    P(f"為什麼要重新推導：到達率本來就是依 v/c 目標反推的，定法是固定配時每個時相綠燈 30 秒、一條車道一個週期放行 floor(30÷間隔) 輛，再讓關鍵車道的 v/c 落在目標（尖峰現況 1.0 到 1.15、離峰現況約 0.5）。加了左轉專用時相後固定週期從 {arr['cycle']['before_old']} 秒變 {arr['cycle']['before_new']} 秒，如果維持舊到達率，尖峰現況的 v/c 會從 1.09 變成 {vc['after_left_phase_old_rates']['peak_before']:.2f}，等於把情境從略為過飽和改成長期塞死，那不是原本要比較的情境。所以每車道到達率統一乘 {arr['k']}（由週期比決定，不是試出來的），再寫成明確數字，執行時不乘係數。新到達率下，尖峰現況關鍵車道的 v/c 是 {vc['new_rates']['peak_before']:.4f}、離峰現況 {vc['new_rates']['off_before']:.4f}、尖峰改善後 {vc['new_rates']['peak_after']:.4f}。改善後的 v/c 比加入之前的 {vc['before_left_phase']['peak_after']:.3f} 低，因為週期只多 19 秒、到達率卻縮了 22%。這個決定留在問題紀錄 #34：第一輪我們曾經維持舊到達率、只放寬回歸測試的門檻，後來認定那是換了情境，才改成重新推導。")
    m = exp_meta()
    P(f"情境有尖峰不對稱與離峰均衡兩種，路口配置有現況與改善後兩種，每組 5 個事先固定的連續種子（{m['seeds'][0]} 至 {m['seeds'][-1]}），每次模擬 600 秒，救護車每 120 秒一台，兩條路線輪流。行人按鈕不放進實驗，因為行人處理本身就是現況與改善後的差異來源。指標有平均等待、p90、最大等待、未駛離車數、交織衝突次數、連接段滿載秒數與救護車通過時間。平均等待是每台車在各停止線排隊秒數的總和，只算已駛離的一般車輛。實驗結束時還在排隊的車不算進平均，另外列成未駛離。這會讓排隊持續成長的一方平均等待被低估，對智慧配時與改善方案都是不利的方向，不是替它們修飾。")
    P(f"以下結果是 {m['fetched']} 從正式站讀出的實驗編號 {m['ids'][0]} 至 {m['ids'][-1]}（共 {len(m['ids'])} 組，與 repo 內 docs/experiments 的原始備份逐格核對過，相同），彙整用 tools/experiments/summarize.py，與專案進度紀錄 §9.12 同一個算法。每格是 5 個種子的平均。")
    H2("6.2　結果")

    def rows_for(sc):
        r = []
        for lay, ln in [("before", "現況"), ("after", "改善後")]:
            for mode, mn in [("fixed", "固定"), ("smart", "智慧")]:
                def g(f):
                    return exp(sc, lay, mode, f)
                lo, hi = exp_range(sc, lay, mode, "avg_wait")
                r.append([f"{ln}　{mn}", f"{g('avg_wait'):.1f}（{lo:.1f}–{hi:.1f}）", f"{g('p90'):.1f}", f"{g('unfinished'):.1f}", f"{g('weaving'):.1f}", f"{g('amb_avg'):.1f}", f"{g('queue_w'):.1f}"])
        return r

    hdr = ["配置與模式", "平均等待（秒，最小–最大）", "p90（秒）", "未駛離（台）", "交織衝突（次）", "救護車平均（秒）", "西側最大排隊（台）"]
    wd = [2.6, 3.6, 1.7, 1.8, 1.9, 2.0, 2.1]
    TABLE("尖峰不對稱的結果（5 種子平均）", hdr, rows_for("peak_asymmetric"), wd, ["l"] + ["c"] * 6, 9.5)
    TABLE("離峰均衡的結果（5 種子平均）", hdr, rows_for("off_peak_balanced"), wd, ["l"] + ["c"] * 6, 9.5)
    FIGURE("fig_wait.png", "平均等待，長條上的線是 5 個種子的最小到最大", 12.5)
    FIGURE("fig_conflict_amb.png", "交織衝突次數與救護車平均通過秒數", 12.5)
    prow = []
    for sc, sn in [("peak_asymmetric", "尖峰"), ("off_peak_balanced", "離峰")]:
        for lay, ln in [("before", "現況"), ("after", "改善後")]:
            prow.append([f"{sn}・{ln}"] + [f"{exp_prev(sc, lay, md):.1f} → {exp(sc, lay, md, 'avg_wait'):.1f}" for md in ("fixed", "smart")])
    TABLE("平均等待：加入左轉專用時相之前 → 之後（秒）", ["情境・配置", "固定配時", "智慧配時"], prow, [4.5, 5.0, 5.0], ["l", "c", "c"])
    P("上表的舊值是加入左轉專用時相與新到達率之前的 12-16 版（docs/experiments/interchange-multiseed-2026-12-16.json）。兩版的模型與到達率都不同，所以新舊數字不能混在一張圖或同一個結論裡，只能拿來看變化。")
    H2("6.3　各路線的等待")
    P("同一批實驗，把平均等待拆到 12 條路線（5 種子平均，固定／智慧）。「東側平面側車道右轉中正一路」在離峰有一個種子沒有車，該格只平均其餘 4 個種子。")
    cls = exp_routes()
    rrows = []
    for k, lab in cls:
        row = [lab]
        for sc in ("peak_asymmetric", "off_peak_balanced"):
            for lay in ("before", "after"):
                a, b = exp_route(sc, lay, "fixed", k), exp_route(sc, lay, "smart", k)
                row.append("—" if a is None else f"{a:.1f}／{b:.1f}")
        rrows.append(row)
    TABLE("各路線平均等待（秒，固定／智慧）", ["路線", "尖峰 現況", "尖峰 改善後", "離峰 現況", "離峰 改善後"], rrows, [5.3, 2.5, 2.6, 2.5, 2.7], ["l", "c", "c", "c", "c"], 9.5)
    H2("6.4　左轉車自己的等待")
    P("左轉專用時相讓左轉車不必和對向直行搶空檔，但智慧配時在左轉車道沒有排隊時會把整個左轉時相跳過，左轉車一出現就要等下一輪。下表是被連接段供車來向的左轉車在停止線的平均等待，以及智慧配時下左轉專用時相被跳過的比例（同一批 5 個種子，來源是專案文件 docs/experiments/left-phase-tables-2026-12-16.txt，固定／智慧）。")
    lrows = []
    for sc, sn in [("peak_asymmetric", "尖峰"), ("off_peak_balanced", "離峰")]:
        for lay, ln in [("before", "現況"), ("after", "改善後")]:
            r = [f"{sn}・{ln}"]
            for dur in ("600", "3600"):
                c = LP[dur][sc][lay]
                r += [f"{c['fixed']['left_wait']:.1f}／{c['smart']['left_wait']:.1f}", f"{c['smart']['left_skipped_pct']:.1f}%"]
            lrows.append(r)
    TABLE("左轉車的平均等待與左轉專用時相被跳過的比例", ["情境・配置", "600 秒 左轉等待（秒）", "600 秒 被跳過", "3600 秒 左轉等待（秒）", "3600 秒 被跳過"], lrows, [3.4, 3.4, 2.6, 3.6, 2.6], ["l", "c", "c", "c", "c"], 9.5)
    P(f"8 格裡智慧配時的左轉等待有 {lp_longer} 格比固定配時長，最明顯的是尖峰改善後 600 秒（{LP['600']['peak_asymmetric']['after']['smart']['left_wait']:.1f} 對 {LP['600']['peak_asymmetric']['after']['fixed']['left_wait']:.1f} 秒）。只有離峰現況的兩格較短。我們推測是左轉時相在沒需求時整個被跳過（跳過比例約 {min(LP[x][s][l]['smart']['left_skipped_pct'] for x in LP for s in LP[x] for l in LP[x][s]):.0f}% 到 {max(LP[x][s][l]['smart']['left_skipped_pct'] for x in LP for s in LP[x] for l in LP[x][s]):.0f}%），這是推測，沒有另做實驗隔離。這是智慧配時的代價，我們沒有為了縮小它去調參數。")
    H2("6.5　長時間與過載")
    P("600 秒的實驗從空路口開始，看不到累積。我們另外跑了一小時，同一批種子與設定（固定／智慧，結束佇列是結束時兩路口總排隊）。")
    lg = raw()["longrun"]["cells"]
    grows = []
    for sc, sn in [("peak_asymmetric", "尖峰"), ("off_peak_balanced", "離峰")]:
        for lay, ln in [("before", "現況"), ("after", "改善後")]:
            for dur in ("600", "3600"):
                c = lg[sc][lay][dur]
                grows.append([f"{sn}・{ln}", dur, f"{c['avg_wait'][0]:.1f}／{c['avg_wait'][1]:.1f}", f"{c['p90'][0]:.1f}／{c['p90'][1]:.1f}", f"{c['end_queue'][0]:.1f}／{c['end_queue'][1]:.1f}", f"{c['unfinished'][0]:.1f}／{c['unfinished'][1]:.1f}"])
    TABLE("一小時對照實驗", ["情境・配置", "時長（秒）", "平均等待（秒）", "p90（秒）", "結束佇列（台）", "未駛離（台）"], grows, [3.2, 2.0, 2.9, 2.6, 2.7, 2.6], ["l", "c", "c", "c", "c", "c"], 9.5)
    P("「未駛離」與「結束佇列」是兩個不同的指標，不能互換：結束佇列是結束時兩路口總排隊，未駛離包含還在連接段與路口裡的車。")
    P("過載恢復的做法是把車流調到 200% 跑 10 分鐘，再回到 100%，再跑 7200 秒，看兩路口合計排隊多久回到 100 台以下（連續 60 秒不超過 100 台才算回到平常）。5 個種子，尖峰、不放救護車。")
    rrow = []
    for lay, ln in [("before", "現況"), ("after", "改善後")]:
        for mode, mn in [("smart", "智慧"), ("fixed", "固定")]:
            rs = rec[lay]
            calm = [r[mode]["calm_s"] for r in rs if r[mode]["calm_s"] is not None]
            half = [r[mode]["half_s"] for r in rs if r[mode]["half_s"] is not None]
            rrow.append([f"{ln}・{mn}", f"{len(calm)}／{len(rs)}", f"{min(calm)}–{max(calm)}" if calm else "沒有", f"{min(half)}–{max(half)}（{len(half)}／{len(rs)}）", f"{min(r[mode]['end'] for r in rs)}–{max(r[mode]['end'] for r in rs)}"])
    TABLE("過載 200% 十分鐘後的恢復", ["配置・模式", "回到平常的種子數", "回到平常的秒數", "降到峰值一半的秒數", "2 小時後排隊（台）"], rrow, [3.2, 2.9, 3.2, 3.6, 3.0], ["l", "c", "c", "c", "c"], 9.5)
    FIGURE("fig_overload.png", "過載 200% 十分鐘後，每個種子回到平常水位所需的時間", 11.5)
    n_s = sum(1 for lay in rec for r in rec[lay] if r["smart"]["calm_s"] is not None)
    n_f = sum(1 for lay in rec for r in rec[lay] if r["fixed"]["calm_s"] is not None)
    n_all = sum(len(rec[lay]) for lay in rec)
    P(f"智慧配時 {n_s}／{n_all} 次都回到平常，固定配時只有 {n_f}／{n_all} 次，所以固定配時有 {n_all - n_f} 次回不來。現況固定配時 5 次都沒有回來。改善後固定配時有 4 次回來，要 1.4 到 2 小時。改善後固定配時的種子 20261223 在 2 小時結束時是 83 台，但之前沒有連續 60 秒維持在 100 台以下，所以記為沒有，這個定義我們照實用。")
    ls = raw()["load_sweep"]
    idx = [ls["pcts"].index(x) for x in (100, 110, 125, 150)]
    lrow = []
    for mode, mn in [("smart", "智慧"), ("fixed", "固定")]:
        for lay, ln in [("before", "現況"), ("after", "改善後")]:
            lrow.append([f"{ln}・{mn}"] + [f"{ls[mode][lay][i][0]}" for i in idx])
    TABLE("車流倍率與一小時後的兩路口總排隊（台，5 種子平均）", ["配置・模式", "100%", "110%", "125%", "150%"], lrow, [4.2, 2.6, 2.6, 2.6, 2.6], ["l", "c", "c", "c", "c"])
    P("流量倍率的實測是閉迴路、尖峰、不放救護車與行人、跑 3600 秒。智慧配時撐得住到 125%，150% 起排隊持續成長。固定配時從 110% 起就持續成長。臨界點在 125% 與 150% 之間，我們沒有再細掃。")
    H2("6.6　怎麼解讀")
    amb_all = lambda md: [exp(sc, lay, md, "amb_avg") for sc in ("peak_asymmetric", "off_peak_balanced") for lay in ("before", "after")]
    P(f"第一，智慧配時對固定配時。{tl['smart_total']} 次比較（2 情境、2 配置、5 種子）裡有 {tl['smart_shorter']} 次智慧的平均等待較短，五種子平均少 {min(pr)*100:.0f}% 到 {max(pr)*100:.0f}%（尖峰現況 {pk('before','fixed'):.1f} 降到 {pk('before','smart'):.1f} 秒、尖峰改善後 {pk('after','fixed'):.1f} 降到 {pk('after','smart'):.1f} 秒、離峰現況 {exp('off_peak_balanced','before','fixed','avg_wait'):.1f} 降到 {exp('off_peak_balanced','before','smart','avg_wait'):.1f} 秒、離峰改善後 {exp('off_peak_balanced','after','fixed','avg_wait'):.1f} 降到 {exp('off_peak_balanced','after','smart','avg_wait'):.1f} 秒）。救護車平均通過 {min(amb_all('smart')):.1f} 到 {max(amb_all('smart')):.1f} 秒，固定配時依規格不給優先，現況是 {exp('peak_asymmetric','before','fixed','amb_avg'):.0f} 秒、改善後 {exp('peak_asymmetric','after','fixed','amb_avg'):.0f} 秒。")
    P(f"智慧配時沒有優勢的地方：它沒有減少現況的交織衝突（尖峰 {pk('before','smart','weaving'):.1f} 對固定的 {pk('before','fixed','weaving'):.1f} 次、離峰 {exp('off_peak_balanced','before','smart','weaving'):.1f} 對 {exp('off_peak_balanced','before','fixed','weaving'):.1f} 次），因為交織是車道與路口配置造成的，不是秒數。尖峰改善後的西側下匝道直行平面道路，智慧與固定一樣（{exp_route('peak_asymmetric','after','smart','w_off_ramp_straight'):.1f} 對 {exp_route('peak_asymmetric','after','fixed','w_off_ramp_straight'):.1f} 秒）。尖峰改善後的西側下匝道右轉，智慧（{exp_route('peak_asymmetric','after','smart','w_off_ramp_right'):.1f}）比固定（{exp_route('peak_asymmetric','after','fixed','w_off_ramp_right'):.1f}）略長。尖峰現況的中正一路東行（西側進入），智慧（{exp_route('peak_asymmetric','before','smart','w_eb'):.1f}）比固定（{exp_route('peak_asymmetric','before','fixed','w_eb'):.1f}）慢。")
    P(f"第二，標誌標線（改善後對現況）。{tl['weave_total']} 次改善後的模擬，交織衝突全部是 0，現況尖峰固定配時平均是 {pk('before','fixed','weaving'):.1f} 次。右轉箭頭與分流讓下匝道右轉的等待明顯下降：西側下匝道右轉中正一路，尖峰固定／智慧是 {exp_route('peak_asymmetric','before','fixed','w_off_ramp_right'):.1f}／{exp_route('peak_asymmetric','before','smart','w_off_ramp_right'):.1f} 秒降到 {exp_route('peak_asymmetric','after','fixed','w_off_ramp_right'):.1f}／{exp_route('peak_asymmetric','after','smart','w_off_ramp_right'):.1f} 秒。東側下匝道右轉是 {exp_route('peak_asymmetric','before','fixed','e_off_ramp_right'):.1f}／{exp_route('peak_asymmetric','before','smart','e_off_ramp_right'):.1f} 秒降到 {exp_route('peak_asymmetric','after','fixed','e_off_ramp_right'):.1f}／{exp_route('peak_asymmetric','after','smart','e_off_ramp_right'):.1f} 秒。西側平面側車道直行上國道在尖峰也縮短（{exp_route('peak_asymmetric','before','fixed','w_frontage_on_ramp'):.1f}／{exp_route('peak_asymmetric','before','smart','w_frontage_on_ramp'):.1f} 降到 {exp_route('peak_asymmetric','after','fixed','w_frontage_on_ramp'):.1f}／{exp_route('peak_asymmetric','after','smart','w_frontage_on_ramp'):.1f} 秒）。要注意，下匝道右轉的改善同時包含右轉箭頭、分流時相、右轉匯入間隔從 3 秒改回 2 秒三個改動，我們沒有逐項隔離，所以不能說哪一項貢獻多少。")
    P(f"第三，代價。改善後的整體平均等待在 {tl['after_pairs']} 組比較裡有 {tl['after_longer']} 組比現況長（尖峰固定 {pk('before','fixed'):.1f} → {pk('after','fixed'):.1f} 秒、智慧 {pk('before','smart'):.1f} → {pk('after','smart'):.1f} 秒，離峰固定 {exp('off_peak_balanced','before','fixed','avg_wait'):.1f} → {exp('off_peak_balanced','after','fixed','avg_wait'):.1f} 秒、智慧 {exp('off_peak_balanced','before','smart','avg_wait'):.1f} → {exp('off_peak_balanced','after','smart','avg_wait'):.1f} 秒），p90、最大等待與未駛離也都較大。受影響最大的是中正一路主線與直行、平面道路的路線，例如中正一路西行（東側進入）尖峰固定 {exp_route('peak_asymmetric','before','fixed','e_wb'):.1f} → {exp_route('peak_asymmetric','after','fixed','e_wb'):.1f} 秒、離峰固定 {exp_route('off_peak_balanced','before','fixed','e_wb'):.1f} → {exp_route('off_peak_balanced','after','fixed','e_wb'):.1f} 秒。我們推測原因是多了一個時相、固定週期從 {arr['cycle']['before_new']} 變 {arr['cycle']['after_new']} 秒，車輛多在等自己的時相輪到。這只是推論，沒有另外做實驗去驗證。改善後尖峰的連接段滿載秒數也增加（固定 {exp('peak_asymmetric','before','fixed','link_full'):.1f} → {exp('peak_asymmetric','after','fixed','link_full'):.1f}、智慧 {exp('peak_asymmetric','before','smart','link_full'):.1f} → {exp('peak_asymmetric','after','smart','link_full'):.1f} 秒，兩向合計），表示改善後主線的回堵更常出現。所以報告不寫「改善後整體等待更短」，只寫標線與分流消除了交織衝突、縮短了下匝道右轉的等待，代價是其他方向等得更久。")
    P(f"同時採用標線與智慧配時，和現況固定配時比，平均等待比較短（尖峰 {pk('after','smart'):.1f} 對 {pk('before','fixed'):.1f} 秒、離峰 {exp('off_peak_balanced','after','smart','avg_wait'):.1f} 對 {exp('off_peak_balanced','before','fixed','avg_wait'):.1f} 秒）而且交織歸零，但比只換智慧配時的現況（{pk('before','smart'):.1f}、{exp('off_peak_balanced','before','smart','avg_wait'):.1f} 秒）長。所以等待時間主要由燈號控制決定，交織衝突主要由標線與分流決定，兩件事不能互相取代。")
    P(f"第四，一小時之後。固定配時排隊持續累積只出現在尖峰現況（平均等待 {lg['peak_asymmetric']['before']['600']['avg_wait'][0]:.1f} → {lg['peak_asymmetric']['before']['3600']['avg_wait'][0]:.1f} 秒、結束佇列 {lg['peak_asymmetric']['before']['600']['end_queue'][0]:.1f} → {lg['peak_asymmetric']['before']['3600']['end_queue'][0]:.1f} 台）。尖峰改善後的固定配時結束佇列反而從 {lg['peak_asymmetric']['after']['600']['end_queue'][0]:.1f} 降到 {lg['peak_asymmetric']['after']['3600']['end_queue'][0]:.1f} 台，沒有發散，但仍比智慧配時（{lg['peak_asymmetric']['after']['3600']['end_queue'][1]:.1f} 台、{lg['peak_asymmetric']['after']['3600']['avg_wait'][1]:.1f} 秒）差。智慧配時在四個情境都穩定。離峰兩種模式都穩定。")
    H2("6.7　限制")
    P("車流是模擬的，到達率和轉向比例是我們依公開資料與目標 v/c 設的假設值，不是現場量測。到達率因為週期變長，已依同一個定法乘 68/87 重新推導，仍然是假設值。時相順序與左轉專用綠燈 15 秒是模型假設，我們沒有取得交通局的時制計畫。右轉箭頭與左轉時相重疊是本專題的設計。種子只有 5 個，沒有做顯著性檢定，各格只列最小到最大。固定配時的綠燈秒數只取 30 秒一組（左轉 15 秒），沒有掃描不同秒數，所以智慧配時對固定配時的優勢大小，取決於這組固定秒數選得好不好。流量到約 125% 以上，智慧配時也撐不住，固定配時從 110% 就撐不住，這種情況下的比較沒有意義。實驗是決定性的，同種子同設定重跑結果相同。正式站重跑的 20 組與換版前在測試控制器預跑的逐筆相同。")
    SHOT("dash_exp", 14.5, 3.6)

    # ---------- 7 路口實驗室 ----------
    H1("7　路口實驗室")
    H2("7.1　這是什麼")
    P("路口實驗室是和交流道模型分開的通用微觀模型，用來回答兩個比較一般的問題：標誌標線對路口有多重要，燈號控制又造成什麼影響。它的程式在 shared crate 的 lab 模組，瀏覽器和 Pi 用同一份。車輛用 IDM 跟車模型，有起步反應、黃燈兩難區判斷、許可式左轉的空檔接受、停車再開和圓環讓行。路口有 17 個模板，包含十字路口、T 字路口、停車再開、圓環、偏心式左轉，也有日本與荷蘭的設計。")
    P("安全指標用的是替代指標。衝突是兩輛車的中心同時進入同一衝突點 3.25 m 內的事件數，危險空檔是接受小於 3 秒空檔的次數。這些都不是事故數，也不能換算成事故率。每組比較用 5 個連續種子，每次跑 600 秒取平均。")
    SHOT("lab_overview", 14.5, 3.6)
    H2("7.2　參數與出處")
    P("每個參數我們都標了出處。只列實際讀到的，沒讀到的就標模型假設，不補編頁碼。")
    TABLE("主要參數與出處", ["參數", "值", "出處與狀態"], [
        ["黃燈", "速限 50 km/h 以下為 3 秒", "設置規則第 231 條，讀到原文（原本是 ITE 公式算的 3.5 秒，已改）[24]"],
        ["全紅", "1 至 4 秒，依清空距離算", "同第 231 條，長度 L 得採 6 m，上限 4 秒是模型假設 [24]"],
        ["車道寬", "3.25 m", "市區道路設計規範標準寬，只讀到修正頁摘錄 [23]（原 3.5 m）"],
        ["車長", "4.5 m", "容量手冊提到約 4.5 m，是佐證不是量測 [25]"],
        ["IDM 加速度與時距", "1.8 m/s²、1.1 s", "校正值，為了讓佇列飽和車間距落在 1.9 至 2.1 秒"],
        ["許可左轉臨界空檔", "4.1 s", "HCM 的值，只有二手來源 [2]。容量手冊建議 3.75 s，沒有改 [25]"],
        ["次道臨界空檔（左、直、右）", "7.1、6.5、6.2 s", "美國值，二手來源 [2]。容量手冊的臺灣小型車值是 4.7、4.0、2.5 s，差很多，沒有改 [25]"],
        ["圓環進口臨界空檔", "4.9 s", "未查證，只有路易斯安那現場值 4.76 s 可對照 [10]"],
        ["左轉被擋視線時看漏的機率", "0.35", "模型假設，沒有出處"],
        ["自行車與右轉車的看漏機率", "0.2", "模型假設，沒有出處"],
    ], [4.0, 3.3, 8.4], ["l", "c", "l"], 10)
    P("沒有找到原文、因此沒有引用的有《交通工程手冊》、日本《道路構造令》原文、警察庁信号機設置指針全文、CROW 荷蘭設計手冊和 HCM 圓環原表。《臺灣公路容量手冊》我們只讀到第 2、13、14、15、18 章。讀這本手冊時還發現它直接否定固定飽和流率的概念，臺灣直行停等車的疏解率在綠燈 20 秒後還在上升，所以我們沒有拿手冊的數字取代模型的飽和流量。")
    H2("7.3　與 SUMO 的對照")
    P("為了知道這個模型靠不靠譜，我們用 Eclipse SUMO 1.29.0 把 9 個路口用相同的幾何、車道、轉向、時相與流量重建，比較延滯、通過量與最大排隊。兩邊的時相計畫是同一份，所以號誌路口的一致只能說明車輛層級的行為相近，不能證明配時方法，更不能證明模型正確。")

    def sm(k, i):
        return d(k)[i]

    TABLE("平均延滯：實驗室模型與 SUMO（IDM）", ["情境", "本模型（秒）", "SUMO-IDM（秒）", "判斷"], [
        ["許可式左轉", sm("sumo.permissive", 0), sm("sumo.permissive", 1), "接近"],
        ["保護式左轉", sm("sumo.protected", 0), sm("sumo.protected", 1), "接近"],
        ["保護加許可", sm("sumo.prot_perm", 0), sm("sumo.prot_perm", 1), "接近"],
        ["無左轉專用道", sm("sumo.shared_lane", 0), sm("sumo.shared_lane", 1), "接近"],
        ["接近飽和的單車道路口", sm("sumo.simple_cross", 0), sm("sumo.simple_cross", 1), "差很多"],
        ["單車道圓環", sm("sumo.roundabout_1", 0), sm("sumo.roundabout_1", 1), "差很多"],
    ], [5.2, 3.2, 3.6, 3.0], ["l", "c", "c", "c"])
    P(f"一致的地方是保護式延滯約為許可式的兩倍，我們是 {sm('sumo.prot_ratio',0)} 倍，SUMO-IDM 是 {sm('sumo.prot_ratio',1)} 倍。有左轉專用道比共用車道延滯低，高流量時兩邊都成立。不一致的地方是接近飽和的單車道路口與單車道圓環，我們都比 SUMO 悲觀很多，原因的分析多數是推測，沒有逐項隔離驗證。路口排序的一致性，高流量時 Spearman ρ 是 {sm('sumo.rho_high',0)}，輕載是 {sm('sumo.rho_low',0)}。SUMO 沒有偏心式左轉的機制，所以偏心式的安全結論完全沒有被驗證。")
    H2("7.4　結論一：標誌標線的重要")
    lane, sign = d("lab.lane"), d("lab.sign")
    FIGURE("fig_lab_a.png", "標誌與標線的比較（衝突是 600 秒內的平均次數）", 12.5)
    P(f"左轉專用道讓延滯從 {lane[0][2]} 秒降到 {lane[1][2]} 秒，p95 從 {lane[0][4]} 秒降到 {lane[1][4]} 秒，這是這組裡最清楚的結果。衝突反而是專用道較多（{lane[1][5]} 對 {lane[0][5]}），原因是共用車道的左轉車被擋在直行車後面，通過衝突區的左轉少，不代表共用車道比較安全。次數很小，沒有做檢定。")
    P(f"標誌的作用，是用延滯換掉交會衝突。無管制路口的延滯最低，只有 {sign[0][2]} 秒，衝突卻有 {sign[0][5]} 次。換成停車再開或圓環，衝突降到 0 到 0.2 次，延滯變成 {sign[4][2]} 到 {sign[1][2]} 秒。無管制路口的車輛在模型裡不會閃避，所以那個衝突數是暴露量，不是事故預測。兩向停車與讓路標誌的結果對次要道路的臨界空檔很敏感，換成容量手冊的臺灣值，兩向停車的延滯會從 {sign[2][2]} 秒降到 40.7 秒，所以這兩組的絕對數字不能當成臺灣的預測。")
    P(f"偏心式左轉的衝突是 {lane[2][5]}，專用道是 {lane[1][5]}。這個差距是模型假設造成的：偏心式被設定為不被對向左轉車擋視線，而且臨界空檔少 0.3 秒，兩個數值都沒有出處，所以這是若假設成立則如此，不是偏心式較安全的獨立證據。荷蘭的保護型路口也是同樣道理，右轉死角實驗中護島路口與一般路口的汽車與自行車衝突是 {d('lab.bike_blind_conflicts')[0]} 對 {d('lab.bike_blind_conflicts')[1]}，這完全來自一般路口有 20% 機率沒看到自行車的假設。")
    H2("7.5　結論二：燈號控制的影響")
    tm, lf, cy, cl = d("lab.timing"), d("lab.left"), d("lab.cycle"), d("lab.clear")
    FIGURE("fig_lab_b.png", "燈號控制的比較（流量 2000 veh/h，衝突為 600 秒內平均次數）", 12.5)
    P(f"沒有號誌時衝突有 {tm[0][5]} 次，固定配時只剩 {tm[1][5]} 次，大約少一個數量級，代價是延滯從 {tm[0][2]} 秒增加到 {tm[1][2]} 秒。左轉時相的影響最大。保護式左轉的衝突與危險空檔都是 0，但延滯是許可式的 {lf[1][2]/lf[0][2]:.1f} 倍（{lf[1][2]} 對 {lf[0][2]} 秒），週期也從 40 秒拉到 58 秒。保護加許可（{lf[2][2]} 秒）與保護式（{lf[1][2]} 秒）幾乎一樣，差距遠小於標準差，沒有顯示出兼顧效率的優勢。")
    P(f"週期越長延滯越大，60、90、120 秒分別是 {cy[0][1]}、{cy[1][1]}、{cy[2][1]} 秒，Webster 算出的 40 秒最低（{cy[3][1]} 秒）。智慧配時的感應式在這組對稱、中等流量下是 {tm[2][2]} 秒，比固定配時的 {tm[1][2]} 秒高，沒有優勢，它的好處要在不對稱需求下才會出現，這組沒有跑不對稱流量。這個結果和交流道實驗的結論不矛盾，因為交流道的尖峰車流本來就是不對稱的。")
    P(f"黃燈與全紅也有影響。黃燈 2 秒加全紅 0 秒出現 {cl[0][2]} 次闖紅燈，延滯最低（{cl[0][1]} 秒），其他三組都是 0 次闖紅燈，黃燈加全紅越長延滯越高（4 秒加 2 秒是 {cl[3][1]} 秒）。")
    H2("7.6　哪些差異只是模型假設")
    P("這一節是要提醒讀者，上面有些差異不能拿來當證據。")
    for t in [
        "日本與台灣的同型路口結果完全相同，因為日本是靠左行駛的鏡像，參數沿用台灣的一套。表中沒有顯示任何日本設計或台灣設計本身的差異。",
        "偏心式左轉的衝突較少、荷蘭護島的自行車衝突為 0，都直接來自看漏機率與臨界空檔折減這幾個沒有出處的假設值。",
        "兩段式左轉讓危險空檔從 24.2 降到 14.4，是機制的必然結果，因為左轉機車不再參與許可式的空檔接受，不是安全證據。總衝突兩者都是 1.2。",
        "機車與自行車在模型裡走次車道並行，不被汽車擋住，所以機車的好處是模型直接給的，沒有鑽車縫與換道。",
        "圓環的危險空檔數十到上百次，主要反映門檻設定，不要拿去和號誌路口比。行人專用時相讓延滯從 13.8 秒增加到 29.7 秒，但模型只算車輛的時間成本，行人的好處沒有被量到。",
        "所有模型假設的參數都沒有做敏感度分析，比較也只有 5 個種子。",
    ]:
        p = doc.add_paragraph(style="List Bullet")
        L.add_text(p, t, 11)
        p.paragraph_format.line_spacing = 1.25
    SHOT("lab_compare", 14.5, 3.6)

    # ---------- 8 困難 ----------
    H1("8　困難與解決")
    P(f"開發過程中遇到的問題，我們一直記在 docs/ISSUES-LOG.md，共 {d('issues.total')} 筆，這一節挑 14 個最有代表性的，其餘列在附錄。每個用現象、原因、處理、學到什麼來寫。5.4 節的過載案例也是其中之一，這裡不重複。")
    cases = [
        ("8.1　開發環境與正式站", [
            ("開發建置覆蓋了正式站首頁",
             "交流道改版的工作在本機建置儀表板，輸出到的資料夾剛好是正式 controller 對外提供的資料夾，公開網頁一度顯示重寫中的半成品。",
             "開發建置和正式站共用同一個輸出資料夾。",
             "用 git 取出上一版重建、換回，並從外部比對 wasm 檔名確認還原。之後 controller 改讀專用的資料夾，換版時先建到暫存資料夾再搬。",
             "開發與正式環境的產物路徑一開始就要分開。"),
            ("多個工作同時編譯把 C 槽寫滿",
             "C 槽曾經 100%，同一台桌機上另一個網站的雷達資料約 1 分鐘寫不進去。把中間檔搬到 D 槽後反而更慢，一輪完整測試 25 分 58 秒。",
             "每個 git worktree 各自從頭編一份完整快取，主工作區 debug 約 44 GB，每個工作約 20 GB。D 槽是傳統硬碟，大量小檔讀寫成為瓶頸（檢查時忙碌度 193%，CPU 只用 39%）。",
             "刪掉已合併 worktree 的快取，中間檔改放 SATA SSD 的 G 槽，加裝 sccache 並改用 rust-lld。release 版 controller 從頭編 452 秒，加了 sccache 後再次建置 137 秒。",
             "先量瓶頸再優化，派多個編譯工作前先看磁碟空間。"),
        ]),
        ("8.2　通訊與安全", [
            ("DTLS 偽造來源洪水測試時好時壞",
             "本機在機器滿載時失敗，GitHub Actions 的 Linux runner（2 核心）每次都失敗，單獨重跑有時通過。",
             "測試要在 5 秒內灌滿 128 個未驗證握手，但未驗證握手的存活時間也是 5 秒。debug 版的純 Rust 密碼運算太慢，來不及灌滿就開始過期。我們先排除了封包遺失，UdpInErrors 與 UdpRcvbufErrors 都是 0。",
             "release 模式 12 次全過，CI 對依賴套件開最佳化後通過，nextest 只對這一支測試允許重跑並標成 FLAKY，不會默默吞掉。",
             "測試不該依賴機器速度，待做的是讓存活時間可以設定。"),
            ("Pi 重連太快，連線細節變空白",
             "controller 重開約 2 秒後 Pi 就重連成功、上報正常，但儀表板的 sensor.transport 一直是空的。",
             "CoapServer 一綁定 socket 就接受握手，但 controller 要先初始化資料庫，之後才訂閱連線事件。tokio::broadcast 的新接收端只收得到訂閱之後的事件，空檔內完成的握手事件被丟掉。",
             "bind 時先預訂一個接收端，第一次訂閱時交出它。我們寫了重現測試，修改前失敗，修改後通過。",
             "先訂閱再開始服務，要在同一個地方保證，不能依賴呼叫端的順序。"),
            ("後台登入成功卻一律 404",
             "用學校帳號通過 Cloudflare Access 後，/admin 回 404。",
             "controller 抓 Cloudflare 公鑰集時 panic，log 寫 provider is Rustls but feature is not enabled。ureq 3 預設用 rustls，我們只開了 native-tls 又沒有明確指定，驗不了 JWT，依設計回 404。",
             "建立 HTTP 客戶端時明確指定 NativeTls，並加回歸測試。12-16 發現登入後還是進不去：根憑證沒有跟著指定，用的是內附清單，Windows 上憑證驗不過。改用作業系統的根憑證，另加一個真的連出去的測試（附錄 #44）。",
             "關掉預設功能時，要確認執行期的預設值也跟著改。單元測試用假的公鑰集抓不到，必須在正式環境實際登入一次。第一次的回歸測試只測到不會 panic，沒測到憑證驗得過，所以同一個地方壞了兩次。"),
            ("GitHub repo 其實是公開的",
             "CI 用 gh api 查到 repo 的 private 是 false，但我們先前以為是私有，已經提交了組員學號和一張看得到住家窗外的照片。",
             "一開始沒有確認 repo 的可見性。",
             "使用者決定維持公開。我們改寫 git 歷史（46 個提交逐一檢查），刪掉照片、學號換掉，force push。學號表和照片改放本機被 gitignore 的資料夾。",
             "每次提交前做隱私掃描。舊提交的網址在 GitHub 清理前，知道完整編號的人可能還打得開，這個限制要講。"),
        ]),
        ("8.3　模型與實驗", [
            ("單一種子的結果太漂亮",
             "平面側車道上國道的等待從 81.85 秒降到 32.85 秒，看起來改善很大。",
             "那是單一種子 20261222 的離群值。",
             "改用事先固定的 5 個連續種子重跑，只寫多種子平均，結論照實寫。",
             "實驗一律多種子，種子事先固定，不挑。"),
            ("綠燈起步時車輛疊在一起",
             "使用者回報綠燈一亮，排隊的車在動畫裡重疊成一團。",
             "動畫只依後端每秒的放行數，讓車輛以固定速度瞬間出發，沒有跟車概念。",
             "前端改用 IDM 跟車模型，隊首有反應時間，後車等前車動了才起步，每幀強制同車道間距，加 7 個測試檢查車身旋轉矩形不重疊。測試中還抓到彎道上弧長夠但直線距離不夠的問題，改成以直線距離檢查。",
             "除了時間間距與最小間距有出處，其餘加速度等是動畫用假設值，要標清楚。"),
            ("SUMO 對照的號誌連線編號對錯",
             "號誌路口延滯異常高，55 秒，應該約 14 秒。",
             "netconvert 會重排連線編號，號誌狀態字串對到錯的連線。",
             "改成先建一次路網、讀回實際編號再寫號誌，檢查兩次一致，先前結果全部作廢重跑。",
             "對照工具的輸出要先驗證，再拿來比較。"),
            ("路口被壓扁而衝突歸零",
             "荷蘭情境把汽車停止線後退 5 公尺時，延滯從 31 秒掉到 17 秒，衝突歸零，看起來很好。",
             "實作把進口終點往路口中心移，單車道路口半徑只有 8 公尺，整個路口被壓到幾乎不存在。",
             "改成幾何不動、只讓汽車提早停，並把全紅清空距離加上後退的距離。接著又修了合法越線被算成闖紅燈的問題。",
             "結果好得不合理時，先懷疑模型，不要先高興。"),
        ]),
        ("8.4　動線級時相這一輪", [
            ("加了左轉專用時相後，同樣的到達率變成過飽和",
             "固定週期從 68 秒變 87 秒，尖峰現況關鍵車道的 v/c 從 1.09 變成 1.40，過載後的恢復要 5 到 6.5 小時，舊模型只要 25 到 47 分鐘。",
             "到達率本來就是依 v/c 目標反推的假設值，週期變了就該用同一個定法重新推導。第一輪我們卻把它當成新模型的結果，只放寬了回歸測試的門檻。",
             "第二輪每車道到達率統一乘 68/87，寫成明確數字，v/c 回到 1.0934 與 0.4922，過載恢復回到 14 到 28 分鐘，測試門檻改回有鑑別力的值。舊到達率下的結果保留，標明是舊的，不與新結果混用。",
             "模型結構一變，假設值的定法要重新檢查，不能靠放寬測試過關。"),
            ("桌機編譯吃滿 CPU，正式站的 Pi 反覆重連",
             "放編譯輸出的固態硬碟從系統消失後，我們在系統碟從零重編正式版，約 10 分鐘全核心滿載。同一時段 Pi 上的模擬器記了 1,583 筆上報逾時、重新握手 47 次，展示用的畫面一頓一頓。",
             "控制器在 900 毫秒內回不了應答。這個現象上午就看過一次，當時只是懷疑，這次時間完全對上，編譯一結束警告幾乎消失。是我們自己在同一台機器上編譯造成的，不是模擬邏輯的問題。",
             "之後所有編譯一律用低優先權執行，讓正式站的控制器先拿到 CPU，報告當天桌機不編譯。硬碟消失的原因還沒查明，需要實際檢查線材與供電。",
             "開發與正式服務放在同一台機器時，編譯要有資源隔離。"),
            ("來向遮罩不能拿來畫燈",
             "後端改成動線級時相後，狀態裡的放行資訊仍是「來向遮罩」，只要該來向有任一動線放行就算。改善後的左轉時相同時放行三個來向的動線，地圖若照舊用它畫燈，三個來向會全綠，直行車也會往前蹭。",
             "相容用的舊欄位語意變了，名字卻沒變，最容易被照舊用法接上去。",
             "地圖改由每個燈頭的燈色決定畫面，起步看隊首車的動線是否在放行集合裡。換版順序排成 controller、Pi、前端，並先在測試埠確認舊前端接新後端不會出錯，避免中間有一段畫面全綠。",
             "舊欄位語意一變，就要在介面說明寫清楚不能再拿它做什麼。"),
            ("智慧配時的綠燈倒數還沒數完就變黃燈",
             "用 4 倍速看正式站，每個綠燈都在倒數還剩 5 到 10 秒時直接變黃燈，逐秒記錄 45 秒，10 次綠燈結束全部如此。固定配時沒有這個現象。",
             "控制邏輯沒有錯。智慧配時的綠燈秒數在時相開始時算一次，那是上限，滿最短綠燈 10 秒後本時相清空就提早結束。畫面卻把上限當成準確的倒數。",
             "只改前端，不動控制器，免得實驗數字跟著變。智慧配時的倒數改寫「最多 N 秒」，提早換燈時資訊牌標示，時相列只塗走過的比例。提早換燈的判斷是前後兩筆狀態的 tick 差小於剩餘秒數，第一版用差 1 判斷，倍速或掉筆時會誤判，所以改掉。",
             "畫面顯示的如果是上限或估計值，就要寫明。會動的畫面要在實際使用的倍速下，對著狀態改變的那一刻看，不能只抽幾張靜態圖。"),
            ("重開機後控制器沒有自動啟動，對外網站 502",
             "為了找回硬碟重開機兩次，開機後對外網址回 502，Jaeger 與 Tunnel 的排程都在跑，只有控制器沒有起來。手動啟動後恢復，對外中斷約 7 分半。",
             "三個排程共用同一個 run.log，Controller 與 Jaeger 都是開機觸發，同一瞬間各寫一行。排程用的 Windows PowerShell 5.1 寫檔遇到別的行程正在寫會丟例外，腳本又設了遇錯即停，輸的那一支整個結束，沒有留下任何錯誤訊息。我們用 PowerShell 5.1 重現：三支行程各寫 1000 行，舊寫法 3000 行只寫進 41 行。",
             "寫記錄改成寫不進去就等一下重試，最後仍失敗也不讓腳本停下來，並加上錯誤時留一行原因。新寫法同樣的測試 3000 行全部寫入。",
             "開機自動啟動要用真的重開機驗證，這次修正還沒有重開機驗證過。附帶的動作失敗時，不可以連主要工作一起中斷。"),
        ]),
    ]
    for h2t, cs in cases:
        H2(h2t)
        for title, a, b, c, e in cs:
            H3(title)
            for lab, tx in [("現象", a), ("原因", b), ("處理", c), ("學到", e)]:
                P(f"{lab}：{tx}", indent=False, space_after=2)

    # ---------- 9 安全 ----------
    H1("9　安全與部署")
    P("展示用的網址是公開的，所以防護要做在 controller 本身，不依賴 Cloudflare 的方案。")
    TABLE("安全措施與驗證", ["項目", "做法", "驗證"], [
        ["DTLS 金鑰", "由工具產生到 secrets 資料夾，不進 repo、不經對話，用環境變數注入。憑證加雙向指紋釘選", "指紋錯一邊握手就失敗（測試）"],
        ["DTLS 伺服器阻斷", "未通過 cookie 的握手上限 128、每個來源 8 個、存活 5 秒。通過的上限 64、每個來源 4 個，滿了踢最舊的", "300 個偽造來源灌握手時合法握手仍成功"],
        ["控制端點", "每 IP 限流（每分鐘 60、瞬間 10），救護車、情境、車流設定各有 20 秒全站冷卻，限流只對來自 cloudflared 的連線採信真實 IP", f"外部同時送 20 個請求，{d('net.limit_ok')} 個 200、{d('net.limit_429')} 個 429"],
        ["批次實驗端點", "POST /api/experiments/run 需要管理 token，沒設定就關閉", "不帶 token 回 401"],
        ["後台", "Cloudflare Access 加 controller 再驗一次 JWT，驗不過一律回 404。非 GET 要帶專用標頭並擋跨站請求，防 CSRF", "有測試。正式環境實際登入兩次都被拒（附錄 #12、#44），第二次修正後 12-17 實際登入成功"],
        ["公開資訊", "公開的 health 不顯示感知層的區網位址與憑證指紋", "有測試"],
        ["Pi 共存", "systemd 限制 Nice、CPU、位址空間，部署前列服務清單、確認 UDP 5684 沒被占用", "部署前後 fr24feed 都是 connected"],
        ["Tunnel", "另開獨立 Tunnel，不動既有設定，桌機不開對外埠", "對外開放埠 0，既有網站照常回 200"],
    ], [2.6, 8.0, 5.1], ["l", "l", "l"], 10)
    P("已知的風險也要寫出來。後台目前讓所有高科大的 Google 帳號都可以操作，包含鎖定與重置，是使用者決定的，方便組員報告時操作。自動安全審查建議只讀，我們維持可操作。另外，Cloudflare 會擋 Python 預設的 User-Agent，用 Python 寫外部監測腳本時要換掉，這不影響一般瀏覽器。")
    P("controller 與 simulator 的常駐用 Windows 工作排程，當掉 5 秒後自動重開。換版時要記得重啟排程本身，不能只換執行檔，這是我們踩過的一個坑，列在附錄。另外，12-16 重開機後控制器沒有自己起來，原因是三個排程同時寫同一個記錄檔互撞（問題紀錄 #43），腳本已改成寫不進去就重試，但還沒有用真的重開機驗證。")
    SHOT("admin", 14.5, 3.6)

    # ---------- 10 結論 ----------
    H1("10　結論與後續")
    P("這份報告想讓讀者帶走的結論是：標誌標線很重要，燈號控制也很重要，而且兩者各管一件事，不能互相取代。我們同時把代價寫出來。")
    H2("10.1　標誌標線：決定交織衝突")
    P(f"改善後的車道配置（分隔島、分流時相、右轉箭頭、加長的匯入段）讓交織衝突在 {tl['weave_total']} 次模擬裡全部歸零，現況是尖峰 {pk('before','fixed','weaving'):.1f} 次、離峰 {exp('off_peak_balanced','before','fixed','weaving'):.1f} 次（固定配時）。西側下匝道右轉中正一路的等待，尖峰固定配時從 {exp_route('peak_asymmetric','before','fixed','w_off_ramp_right'):.1f} 秒降到 {exp_route('peak_asymmetric','after','fixed','w_off_ramp_right'):.1f} 秒。這是標線與分流做到的，換成智慧配時做不到：現況配置下智慧配時的交織衝突是 {pk('before','smart','weaving'):.1f} 次，和固定配時的 {pk('before','fixed','weaving'):.1f} 次沒有差別。路口實驗室的結果同一個方向：左轉專用道讓延滯從 {lane[0][2]} 秒降到 {lane[1][2]} 秒，標誌是用延滯換掉交會衝突。")
    H2("10.2　燈號控制：決定等待與過載後的恢復")
    P(f"智慧配時的平均等待在 {tl['smart_total']} 次比較裡有 {tl['smart_shorter']} 次比固定配時短，五種子平均少 {min(pr)*100:.0f}% 到 {max(pr)*100:.0f}%，救護車平均通過 {min(amb_all('smart')):.1f} 到 {max(amb_all('smart')):.1f} 秒。過載 200% 十分鐘後，智慧配時 {n_s}／{n_all} 次回到平常，固定配時只有 {n_f}／{n_all} 次。路口實驗室則顯示，保護式左轉的延滯大約是許可式的 {d('lab.left')[1][2]/d('lab.left')[0][2]:.1f} 倍，換來衝突歸零，週期越長延滯越大。")
    H2("10.3　代價")
    P(f"改善後的整體平均等待在 {tl['after_pairs']} 組比較裡有 {tl['after_longer']} 組比現況長（尖峰固定 {pk('before','fixed'):.1f} → {pk('after','fixed'):.1f} 秒），我們推測是多了一個時相、週期變長，沒有驗證。智慧配時沒有減少現況的交織衝突。左轉車自己的等待在智慧配時下，8 格裡有 {lp_longer} 格比固定配時長，推測是沒有左轉需求時整個左轉時相被跳過。同時採用標線與智慧配時，比現況固定配時短（尖峰 {pk('after','smart'):.1f} 對 {pk('before','fixed'):.1f} 秒），但比只換智慧配時的現況（{pk('before','smart'):.1f} 秒）長。")
    H2("10.4　系統與限制")
    P("在系統面，我們把高雄中正路交流道做成一個從感知層到瀏覽器全部用 Rust 的 IoT 系統。網路層上，Pi 到桌機走 CoAP over DTLS 1.3 加 CBOR，沒有降級路徑，封包擷取證實沒有明文。網頁段用 SSE，對外用 Cloudflare Tunnel，桌機沒開埠。")
    P("限制我們也列在這裡。車流是模擬的，到達率與轉向比例是假設值（到達率是由 v/c 目標反推的，因週期變長依同一定法乘 68/87）。時相順序與左轉專用綠燈 15 秒是模型假設，我們沒有取得交通局的時制計畫。右轉箭頭與左轉時相重疊是本專題的設計，不是現場現況。實驗只有 5 個種子，沒有檢定。實驗室模型的許多參數是模型假設，部分結果只反映假設。Pi 實際拔網路線的測試還沒有做，手機行動網路的實測也還沒做。換版後的畫面幀率與推播延遲只在簡報第 10 頁的截圖當下記錄過一次，還沒有重做完整的量測。報告 4.3 節的推播延遲數字是階段 6 的舊量測。")
    P("後續的延伸方向有五個。Pi 接真的攝影機，用 YOLO 做車輛偵測，上報的介面不用改。多路口綠波。用 AI 預測配時。夜間閃黃燈節能。V2X，讓救護車提前請求路權。")

    # ---------- 11 分工與參考 ----------
    H1("11　分工與參考資料")
    H2("11.1　分工")
    if public:
        TABLE("分工", ["號碼", "姓名", "負責項目"], [[m[0], m[2], m[1]] for m in members], [1.5, 2.8, 11.4], ["c", "l", "l"])
    else:
        TABLE("分工", ["號碼", "姓名", "學號", "負責項目"], [[m[0], m[2], m[3], m[1]] for m in members], [1.5, 2.4, 3.2, 8.6], ["c", "l", "l", "l"])
    H2("11.2　參考資料")
    P("路口實驗室的文獻編號沿用專案文件 docs/LAB-MODEL.md 的編號。標間接的是只讀到二手或摘要，標未讀全文的是只確認書目，沒有把它們當成原文引用。", indent=False)
    refs = [
        "[1] TRB, Highway Capacity Manual，基本飽和流量 1,900 pc/h/ln。間接來源：FHWA HPMS Field Manual 附錄 5。HCM 原表未取得。",
        "[2] HCM 非號誌路口臨界空檔。間接來源：PTV Visum 2024 說明頁，註明引 HCM 第 6 版。",
        "[3] Treiber, M., Hennecke, A., Helbing, D. (2000). Congested traffic states in empirical observations and microscopic simulations. Physical Review E 62, 1805-1824。書目確認，公式文字未逐段讀過。",
        "[4] Wikipedia, Intelligent driver model（輔助）。",
        "[5] Webster, F. V. (1958). Traffic Signal Settings. Road Research Technical Paper No. 39。原文未取得，公式出自二手來源。",
        "[6] FHWA (2008). Signal Timing Manual 第 5 章（摘要）。[7] 納許維爾公共工程局信號時制與時相標準。[8] FHWA, Yellow Change Intervals。皆為黃燈公式的來源，原書未取得。",
        "[9] 交通部，道路交通標誌標線號誌設置規則（民國 115 年 3 月 11 日修正版），第 65、170、174-2、191 條。",
        "[10] Louisiana Transportation Research Center (2021). TS 640，圓環現場資料。[11] SCDOT, Roundabout Criteria。[12] CDOT, Roadway Design Guide 2018 ch.19。後兩者為次級摘要。",
        "[13] Fortuijn, L. G. H. (2009). Turbo roundabouts: design principles and safety performance. Transportation Research Record 2096, 16-24。付費牆，未讀全文。",
        "[14] FHWA CMF Clearinghouse（渦輪式圓環）。[15] SWOV 渦輪式圓環摘要。[16] SWOV, Sustainable Safety。本模型沒有用 [15][16] 的數字。",
        "[17] 国土交通省，原付二段階右折自 1986 年 1 月 1 日起施行（公告）。[22] 原付二段階右折的一般解說文章，未讀到法條原文。",
        "[18] 設置規則第 65、174-2、191 條條文（2026-12 讀取 law.moj.gov.tw）。",
        "[19] Twaddle, H. & Grigoropoulos, G. (2016). 自行車加速度的微觀模擬建模，Transportation Research Record。[20] Parkin, J. & Rotheram, J. (2010). Design speeds and acceleration characteristics of bicycle traffic. Transport Policy 17(5), 335-341。兩者皆為間接來源（搜尋摘要）。",
        "[21] Wikipedia, Protected intersection，二級來源。CROW 原文未取得。",
        "[23] 內政部，市區道路及附屬工程設計規範，車道寬標準 3.25 m。只讀到 13 頁修正頁摘錄，不是全文。",
        "[24] 交通部，道路交通標誌標線號誌設置規則第 231 條（號誌燈號變換），讀到原文，版本日期未確認。",
        "[25] 交通部運輸研究所，2022 年臺灣公路容量手冊第 2、13、14、15、18 章，2026-12-16 讀到原文。章節、表號與頁碼見專案文件 docs/lab/references-addendum.md §3。",
        "[26] Eclipse SUMO 1.29.0，用於 7.3 節的對照驗證。細節見 docs/lab/sumo-validation.md。",
        "[27] RFC 7252, The Constrained Application Protocol (CoAP)。",
        "[28] 專案文件：docs/SPEC.md（規格 v6）、docs/PLAN.md（施工計畫與定案）、docs/TECH-VERSIONS.md（技術版本）、docs/ISSUES-LOG.md（開發問題紀錄）、docs/bench/（基準量測）。",
    ]
    for r in refs:
        p = doc.add_paragraph()
        p.paragraph_format.left_indent = Cm(0.9)
        p.paragraph_format.first_line_indent = Cm(-0.9)
        p.paragraph_format.line_spacing = 1.25
        p.paragraph_format.space_after = Pt(3)
        L.add_text(p, r, 10.5)

    # ---------- 附錄 ----------
    H1("附錄 A　開發問題完整清單")
    P("完整內容見 docs/ISSUES-LOG.md。這裡每筆用一行寫現象與處理。", indent=False)
    TABLE("開發問題清單", ["編號", "問題", "處理"], ISSUES, [1.2, 7.0, 7.5], ["c", "l", "l"], 9)

    # 目錄：建在文件尾再搬到 anchor 前
    toc_paras = L.toc(doc, headings, pages)
    for tp in toc_paras:
        toc_anchor._p.addprevious(tp._p)
    first_h1 = next(p for p in doc.paragraphs if p.style.name == 'Heading 1')
    first_h1.paragraph_format.page_break_before = True
    toc_anchor._p.getparent().remove(toc_anchor._p)
    doc.save(out)
    return headings, placeholders


if __name__ == "__main__":
    build(sys.argv[1] if len(sys.argv) > 1 else "out.docx")
