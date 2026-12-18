"""產生期末簡報 pptx（16:9）。數字從 data.json 讀，截圖版位從 shots.py 讀。簡報不放學號。
字級下限：內文 18 pt、重點數字 44 pt、圖表座標與標籤 14 pt 以上（頁碼除外）。
版面：標題區 y 0.5–1.6 吋，內容區 y 1.75–6.95 吋。"""
from pptx import Presentation
from pptx.chart.data import CategoryChartData
from pptx.dml.color import RGBColor
from pptx.enum.chart import XL_CHART_TYPE, XL_LEGEND_POSITION, XL_LABEL_POSITION
from pptx.enum.shapes import MSO_SHAPE, MSO_CONNECTOR
from pptx.enum.text import MSO_ANCHOR, PP_ALIGN
from pptx.util import Emu, Inches, Pt
from pptx.oxml.ns import qn
from lxml import etree

from common import FIG, ROOT, d, exp, exp_meta, exp_route, raw, read_members
from shots import SHOTS

INK, GREEN, YEL, BLUE = "24272B", "0A6B4A", "F4B400", "114B9B"
GREY, MID, WHITE = "E9EBE8", "6B7076", "FFFFFF"
LIGHT = "F6F7F5"
HEAD, NUM = "Microsoft JhengHei", "Bahnschrift"
TOP = 1.75  # 內容區上緣
BOT = 6.95  # 內容區下緣


def rgb(h):
    return RGBColor.from_string(h)


class Deck:
    def __init__(self):
        self.p = Presentation()
        self.p.slide_width, self.p.slide_height = Inches(13.333), Inches(7.5)
        self.blank = self.p.slide_layouts[6]
        self.n = 0
        self.ph = []

    def speaker(self, title, tag):
        """每頁講者預設（編號以 members.md 為準：1 統籌與基礎設施與實驗、2 感知層與通訊與模擬模型、3 運算層與後台、4 與 5 前端與呈現）。"""
        if tag in ("感知層", "網路層", "路口實驗室"):
            return "組員 2"
        if tag in ("號誌控制", "後台"):
            return "組員 3"
        if tag == "備用":
            return "組員 3" if "智慧配時" in (title or "") else "組員 2"
        if tag in ("應用層", "展示"):
            self.alt = getattr(self, "alt", 0) + 1  # 儀表板畫面、示範影片：組員 4 與 5 輪流
            return "組員 4" if self.alt % 2 else "組員 5"
        return "組員 1"  # 開場、問題、架構、基礎設施、實驗與結論、延伸、問答

    def slide(self, title=None, tag=None, notes="", tsize=32):
        s = self.p.slides.add_slide(self.blank)
        notes = f"講者預設：{self.speaker(title, tag)}。" + notes
        self.n += 1
        if title:
            self.text(s, 0.6, 0.5, 12.1, 1.1, title, tsize, True, INK, anchor="m")
        if tag:
            self.rect(s, 0.6, 0.1, 1.9, 0.42, GREEN)
            self.text(s, 0.6, 0.1, 1.9, 0.42, tag, 18, True, WHITE, align="c", anchor="m")
        self.text(s, 12.2, 7.1, 0.8, 0.3, str(self.n), 14, False, MID, align="r")
        s.notes_slide.notes_text_frame.text = notes
        return s

    def text(self, s, x, y, w, h, t, size=20, bold=False, color=INK, font=HEAD, align="l", anchor="t", lines=None, space=6):
        tb = s.shapes.add_textbox(Inches(x), Inches(y), Inches(w), Inches(h))
        tf = tb.text_frame
        tf.word_wrap = True
        tf.margin_left = tf.margin_right = Inches(0.05)
        tf.margin_top = tf.margin_bottom = Inches(0.03)
        tf.vertical_anchor = {"t": MSO_ANCHOR.TOP, "m": MSO_ANCHOR.MIDDLE, "b": MSO_ANCHOR.BOTTOM}[anchor]
        items = lines if lines is not None else [t]
        for i, it in enumerate(items):
            para = tf.paragraphs[0] if i == 0 else tf.add_paragraph()
            para.alignment = {"l": PP_ALIGN.LEFT, "c": PP_ALIGN.CENTER, "r": PP_ALIGN.RIGHT}[align]
            para.space_after = Pt(space)
            r = para.add_run()
            r.text = it
            r.font.size, r.font.bold, r.font.name = Pt(size), bold, font
            r.font.color.rgb = rgb(color)
            rPr = r._r.get_or_add_rPr()
            ea = etree.SubElement(rPr, qn("a:ea")); ea.set("typeface", font)
        return tb

    def rect(self, s, x, y, w, h, fill=None, line=None, shape=MSO_SHAPE.RECTANGLE, lw=1.5):
        sh = s.shapes.add_shape(shape, Inches(x), Inches(y), Inches(w), Inches(h))
        sh.shadow.inherit = False
        if fill:
            sh.fill.solid(); sh.fill.fore_color.rgb = rgb(fill)
        else:
            sh.fill.background()
        if line:
            sh.line.color.rgb = rgb(line); sh.line.width = Pt(lw)
        else:
            sh.line.fill.background()
        return sh

    def box(self, s, x, y, w, h, t, size=20, fill=GREY, color=INK, line=None, bold=False, lines=None, align="c"):
        sh = self.rect(s, x, y, w, h, fill, line)
        tf = sh.text_frame
        tf.word_wrap = True
        tf.vertical_anchor = MSO_ANCHOR.MIDDLE
        tf.margin_left = tf.margin_right = Inches(0.12)
        items = lines if lines is not None else [t]
        for i, it in enumerate(items):
            para = tf.paragraphs[0] if i == 0 else tf.add_paragraph()
            para.alignment = {"l": PP_ALIGN.LEFT, "c": PP_ALIGN.CENTER}[align]
            r = para.add_run(); r.text = it
            r.font.size, r.font.bold, r.font.name = Pt(size), bold, HEAD
            r.font.color.rgb = rgb(color)
            ea = etree.SubElement(r._r.get_or_add_rPr(), qn("a:ea")); ea.set("typeface", HEAD)
        return sh

    def panel(self, s, x, y, w, h, lines, size=22, fill=GREY, space=10, bar=None):
        """底色面板加多行文字（左邊可加一條色帶）。"""
        self.rect(s, x, y, w, h, fill)
        if bar:
            self.rect(s, x, y, 0.12, h, bar)
        self.text(s, x + 0.3, y, w - 0.5, h, "", size, False, INK, anchor="m", lines=lines, space=space)

    def arrow(self, s, x1, y1, x2, y2, color=INK, w=3):
        c = s.shapes.add_connector(MSO_CONNECTOR.STRAIGHT, Inches(x1), Inches(y1), Inches(x2), Inches(y2))
        c.line.color.rgb = rgb(color); c.line.width = Pt(w)
        ln = c.line._get_or_add_ln()
        tail = etree.SubElement(ln, qn("a:tailEnd")); tail.set("type", "triangle")
        return c

    def big(self, s, x, y, w, num, label, color=GREEN, nsize=60, lsize=22, lh=0.9):
        nh = nsize / 72 * 1.3
        self.text(s, x, y, w, nh, num, nsize, True, color, NUM, "l", "b")
        self.text(s, x, y + nh, w, lh, label, lsize, False, INK)
        return y + nh + lh

    def shot(self, s, key, x, y, w, h):
        f = FIG / f"shot_{key}.png"
        if f.exists():
            self.picture(s, f, x, y, h=h, frame=True)
            return
        self.ph.append(key)
        name, url, view = SHOTS[key][:3]
        sh = self.rect(s, x, y, w, h, LIGHT, MID, lw=1.5)
        sh.line.dash_style = 4
        self.text(s, x + 0.2, y + 0.2, w - 0.4, h - 0.4, "", 18, False, MID, anchor="m", align="c", lines=[f"畫面截圖：{name}", f"網址：{url}", f"視角：{view}"])

    def picture(self, s, path, x, y, w=None, h=None, frame=False):
        pic = s.shapes.add_picture(str(path), Inches(x), Inches(y), Inches(w) if w else None, Inches(h) if h else None)
        if frame:
            pic.line.color.rgb = rgb(MID); pic.line.width = Pt(1)
        return pic

    def bar_chart(self, s, x, y, w, h, cats, series, colors, fmt='0.0', legend=True, maxv=None, title=None, horizontal=False, fs=18):
        cd = CategoryChartData(); cd.categories = cats
        for n, v in series:
            cd.add_series(n, v)
        kind = XL_CHART_TYPE.BAR_CLUSTERED if horizontal else XL_CHART_TYPE.COLUMN_CLUSTERED
        gf = s.shapes.add_chart(kind, Inches(x), Inches(y), Inches(w), Inches(h), cd)
        ch = gf.chart
        ch.font.size = Pt(fs); ch.font.name = HEAD
        ch.has_legend = legend
        if legend:
            ch.legend.position = XL_LEGEND_POSITION.TOP; ch.legend.include_in_layout = False; ch.legend.font.size = Pt(fs)
        ch.has_title = bool(title)
        if title:
            ch.chart_title.text_frame.text = title
            ch.chart_title.text_frame.paragraphs[0].runs[0].font.size = Pt(fs)
            ch.chart_title.text_frame.paragraphs[0].runs[0].font.bold = True
        va = ch.value_axis
        va.tick_labels.font.size = Pt(fs)
        if horizontal:
            # 長類別名稱用橫條：值軸隱藏，靠資料標籤讀數
            ch.category_axis.reverse_order = True
            va.visible = False
            va.has_major_gridlines = False
        else:
            va.has_major_gridlines = True
            va.major_gridlines.format.line.color.rgb = rgb(GREY)
            va.format.line.fill.background()
        if maxv:
            va.maximum_scale = maxv
        va.minimum_scale = 0
        ch.category_axis.tick_labels.font.size = Pt(fs)
        pl = ch.plots[0]
        pl.gap_width = 50; pl.overlap = -5
        pl.has_data_labels = True
        pl.data_labels.number_format = fmt; pl.data_labels.number_format_is_linked = False
        pl.data_labels.font.size = Pt(fs)
        pl.data_labels.font.bold = True
        pl.data_labels.position = XL_LABEL_POSITION.OUTSIDE_END
        for i, ser in enumerate(pl.series):
            ser.format.fill.solid(); ser.format.fill.fore_color.rgb = rgb(colors[i])
        return ch


def sh(t):
    return t.split("（")[0]


def dd(k):
    return str(d(k)).replace(" 至 ", "–")


def build(out):
    D = Deck()
    members = [(a, b, c, e) for a, b, c, e in read_members()]
    tl = exp_meta()["tally"]
    tl36 = exp_meta()["tally3600"]
    mdl = raw()["model"]
    pk = lambda lay, m, f="avg_wait", c="cells": exp("peak_asymmetric", lay, m, f, c)
    om = lambda lay, m, f="avg_wait", c="cells": exp("off_peak_balanced", lay, m, f, c)
    n_cmp, n_short = tl["smart_total"] + tl36["smart_total"], tl["smart_shorter"] + tl36["smart_shorter"]

    # 1 標題：綠色路牌
    s = D.p.slides.add_slide(D.blank); D.n += 1
    D.rect(s, 0, 0, 13.333, 7.5, WHITE)
    D.rect(s, 0.7, 0.7, 11.93, 6.1, GREEN)
    D.rect(s, 0.9, 0.9, 11.53, 5.7, None, WHITE, lw=4)
    D.text(s, 1.4, 1.5, 10.6, 1.4, "SignalForge 訊號鍛造場", 60, True, WHITE, anchor="m")
    D.text(s, 1.4, 3.0, 10.6, 0.9, "邊緣運算智慧號誌系統：高雄中正路交流道", 32, False, WHITE)
    D.text(s, 1.4, 4.4, 10.6, 0.7, "Edge-Computing Smart Traffic Signals · Rust · CoAP over DTLS 1.3", 24, False, WHITE, NUM)
    D.text(s, 1.4, 5.3, 10.6, 0.7, "智聯網系統設計與應用實務 期末報告", 24, False, WHITE)
    s.notes_slide.notes_text_frame.text = "大家好，我們是第 X 組，報告的題目是訊號鍛造場。這是一套從感知層到網頁全部用 Rust 寫的智慧號誌系統，場景是高雄的中正路交流道。（組別與開場請自行補）"

    # 2 問題：用儀表板地圖特寫（西側路口）
    s = D.slide("交流道西側路口的下匝道停等區太短，排隊會回堵到國道", "問題",
                "高雄交通局公開了改善構想圖，我們照它做場景。下匝道約 60% 要右轉，平面側車道約 75% 要左偏上國道。現況的四個時相是分開放行的（組員的現場觀察），真正的問題是下匝道停等區太短、排隊回堵到國道。60 與 75 是公開資料的假設值，停等區 9 與 18 台也是假設值，我們沒有到現場量。")
    D.picture(s, FIG / "shot_map_west_left.png", 0.6, TOP, h=4.2, frame=True)
    D.big(s, 7.9, TOP, 4.8, "60%", "下匝道右轉進中正一路", GREEN, 72, 22, 0.6)
    D.big(s, 7.9, 3.95, 4.8, "75%", "平面側車道左偏上國道", BLUE, 72, 22, 0.6)
    D.box(s, 0.6, 6.1, 2.1, 0.85, "我們問三件事", 20, GREEN, WHITE, bold=True)
    for i, t in enumerate(["右轉專用道加箭頭能不能消掉回堵", "智慧配時比固定配時好多少", "能不能做成真正的 IoT 系統"]):
        D.box(s, 2.8 + i * 3.37, 6.1, 3.27, 0.85, t, 18, GREY)

    # 3 三層架構
    s = D.slide("三層架構與資料流以網路層為主軸", "架構",
                "課程分感知層、網路層、應用層。Pi 每秒用 CoAP over DTLS 1.3 送排隊數，內容是 CBOR。控制器決策後，燈號放在同一筆 CoAP 回應帶回 Pi。控制器用 SSE 推給瀏覽器，經 Cloudflare Tunnel 對外，桌機不開埠。")
    cw, gx = 3.7, 0.5
    xs = [0.6, 0.6 + cw + gx, 0.6 + 2 * (cw + gx)]
    for x, c, lab in zip(xs, [GREEN, YEL, BLUE], ["感知層", "網路層（主軸）", "應用層"]):
        D.box(s, x, TOP, cw, 0.7, lab, 24, c, WHITE if c != YEL else INK, bold=True)
    D.box(s, xs[0], 2.55, cw, 2.3, "", 24, GREY, lines=["Raspberry Pi 3B", "Rust 車流模擬器", "與 FR24 雷達共存"])
    D.box(s, xs[1], 2.55, cw, 1.1, "", 22, "FFF6D6", lines=["① CoAP · DTLS 1.3 · CBOR"])
    D.box(s, xs[1], 3.75, cw, 1.1, "", 22, "FFF6D6", lines=["② SSE　③ Tunnel · HTTP/3"])
    D.box(s, xs[2], 2.55, cw, 2.3, "", 24, GREY, lines=["Leptos WASM 儀表板", "即時畫面與控制"])
    D.arrow(s, xs[0] + cw, 3.7, xs[1], 3.7); D.arrow(s, xs[1] + cw, 3.7, xs[2], 3.7)
    D.box(s, 2.2, 5.3, 8.9, 1.1, "", 22, GREY, lines=["桌機：Rust 控制器（Axum · Tokio）", "號誌狀態機 · 兩路口協調 · SQLite · DuckDB"])
    D.arrow(s, 5.9, 4.85, 5.9, 5.3, MID, 3); D.arrow(s, 7.4, 5.3, 7.4, 4.85, MID, 3)
    D.text(s, 0.6, 6.5, 12.1, 0.5, "網頁只需單向推播用 SSE，裝置段用 CoAP（RFC 7252）", 22, True, MID)

    # 4 Pi
    s = D.slide("感知層是一台 Pi 3B，要輕到不影響家裡的飛機雷達", "感知層",
                "Pi 本來就在跑 FR24 雷達，所以程式要輕。交叉編譯成 aarch64 靜態執行檔，12-16 換版後實測：連線中約 3.0 MB 記憶體，CPU 是單核的 0.13%（1 倍速、30 秒平均）。systemd 限制 Nice 與 CPU，部署前後雷達都是 connected。")
    D.picture(s, ROOT / "docs" / "presentation" / "img" / "pi-case.jpg", 0.6, TOP, h=5.2)
    D.big(s, 4.9, 1.9, 3.4, f"{d('bench.pi_rss_mb')} MB", "連線中的實體記憶體", GREEN, 66, 22, 0.8)
    D.big(s, 8.4, 1.9, 4.4, f"{dd('bench.pi_cpu_pct')}%", "CPU 使用率（1×，30 秒平均）", GREEN, 66, 22, 0.8)
    D.panel(s, 4.9, 4.4, 7.85, 2.55, [f"執行檔 {d('pi.arch_otel_mb')} MB，aarch64 musl 靜態連結", "systemd 限制 Nice、CPU、位址空間", "部署前後 fr24feed 都是 connected"], 22, GREY, 12, GREEN)

    # 5 CoAP DTLS CBOR
    s = D.slide("裝置段用 CoAP over DTLS 1.3 加 CBOR，沒有降級路徑", "網路層",
                "DTLS 1.3 的 PSK 在我們用的函式庫只支援 1.2，所以改用 ECDSA 自簽憑證，雙方互相驗證並各自釘死對方指紋。CBOR 是 188 位元組，同一筆 JSON 是 981。")
    for i, (a, b) in enumerate([("Pi", "握手 ClientHello"), ("控制器", "cookie 驗證"), ("雙方", "憑證加指紋釘選")]):
        y = TOP + i * 1.05
        D.box(s, 0.6, y, 1.6, 0.85, a, 22, GREEN, WHITE, bold=True)
        D.box(s, 2.3, y, 4.5, 0.85, b, 22, GREY)
    D.arrow(s, 1.4, TOP + 0.87, 1.4, TOP + 1.03, INK, 2.5); D.arrow(s, 1.4, TOP + 1.92, 1.4, TOP + 2.08, INK, 2.5)
    D.panel(s, 0.6, 5.0, 6.2, 1.95, ["三個資源：queue、event、health", "排隊上報帶序號，晚到的丟掉", "不留明文或 JSON 路徑"], 22, GREY, 8, YEL)
    ch = D.bar_chart(s, 7.1, 1.65, 5.7, 5.3, ["CBOR", "JSON"], [("位元組", (d('payload.cbor_b'), d('payload.json_b')))], [GREEN], fmt='0', legend=False, title="同一筆上報的大小（位元組）")
    ch.plots[0].series[0].points[1].format.fill.solid(); ch.plots[0].series[0].points[1].format.fill.fore_color.rgb = rgb(MID)

    # 6 封包證據
    s = D.slide("Pi 網卡上的封包擷取證明握手之後沒有明文", "網路層",
                f"Pi 上沒有 tcpdump，我們用 raw socket 自己寫了擷取。{d('net.capture_s')} 秒共 {d('net.datagrams')} 個 datagram，明文應用資料 0 筆。服務停掉後 {d('net.offline_s')} 秒判定離線，重啟後 {d('net.recover_s')} 秒恢復。")
    D.big(s, 0.6, 1.85, 4.0, f"{d('net.plain_app')} 筆", f"明文應用資料（{d('net.capture_s')} 秒、{d('net.datagrams')} 個 datagram）", GREEN, 80, 22, 1.1)
    D.big(s, 4.8, 1.85, 3.9, f"{d('net.offline_s')} 秒", "服務停掉後判定離線", BLUE, 80, 22, 1.1)
    D.big(s, 8.9, 1.85, 3.9, f"{d('net.recover_s')} 秒", "重啟後恢復在線", BLUE, 80, 22, 1.1)
    D.panel(s, 0.6, 4.6, 12.15, 2.35, ["supported_versions 提供與選定的都只有 DTLS 1.3", "握手後全是密文，搜 sensors、queue、event 出現 0 次", "還沒做的：實際拔 Pi 網路線，目前用停服務與丟封包模擬"], 24, GREY, 12, GREEN)

    # 7 SSE Tunnel
    s = D.slide("網頁段用 SSE 推播，對外用 Cloudflare Tunnel 且桌機不開埠", "網路層",
                "瀏覽器只需要單向推播，SSE 是普通 HTTP，內建重連。對外用 Tunnel，cloudflared 從桌機主動往外建 QUIC，瀏覽器看到 h3。同機延遲與外部網址延遲要分開講，外部偏高是邊緣節點在海外。", tsize=29)
    D.big(s, 0.6, 1.85, 3.9, f"{dd('net.sse_local_ms')} ms", "同機推播延遲", GREEN, 80, 22, 1.1)
    D.big(s, 4.8, 1.85, 4.0, f"{d('net.sse_ext_ms')} ms", "經外部網址（邊緣節點在海外）", BLUE, 80, 22, 1.1)
    D.big(s, 9.2, 1.85, 3.5, "0", "桌機對外開放的埠", GREEN, 80, 22, 1.1)
    D.panel(s, 0.6, 4.6, 12.15, 2.35, [f"{d('net.quic_conns')} 條 QUIC 連線，瀏覽器看到的協定是 h3", "我們沒有量過 WebSocket 或 MQTT，所以不比較它們"], 24, GREY, 14, BLUE)

    # 8 技術選型
    s = D.slide("每項技術選型都有實測數字支持", "技術選型",
                f"同樣的演算法，Rust 比 Python 快 {d('bench.speedup')} 倍。CBOR 比 JSON 小 {d('payload.ratio')} 倍。Parquet 比 CSV 小約 {d('export.veh_csv')/d('export.veh_parquet'):.1f} 倍。這些是簡化微基準，桌機上還有別的服務，數字有雜訊。")
    for i, (num, lab, c) in enumerate([(f"{d('bench.speedup')}×", "Rust 比 Python 快", GREEN), (f"{d('payload.ratio')}×", "JSON 是 CBOR 的倍數", BLUE),
                                       (f"{d('export.veh_csv')/d('export.veh_parquet'):.1f}×", "Parquet 比 CSV 小", GREEN), ("0", "對外開放的埠", BLUE)]):
        D.big(s, 0.6 + i * 3.1, 1.85, 3.0, num, lab, c, 80, 20, 1.0)
    D.panel(s, 0.6, 4.6, 12.15, 2.35, ["Rust 600 秒模擬中位數 44 ms，Python 7,949 ms（簡化單一路口）", "Pi 與 Python 的記憶體是不同機器量的，只能比量級"], 24, GREY, 14, YEL)

    # 9 控制邏輯
    ar = raw()["arrival"]["cycle"]
    s = D.slide("智慧配時依各時相最長車道的排隊決定綠燈秒數", "號誌控制",
                "放行單位是動線，現況與改善後都是 4 個時相，現況是分開放行：平面側車道、下匝道、中正一路直行、左轉專用。時相順序來自組員的現場觀察，不是交通局的時制計畫，左轉專用綠燈 15 秒是模型假設；右轉箭頭與左轉時相重疊是本專題的設計，不是現場現況。固定配時每個時相 30 秒、左轉 15 秒，週期兩種配置都是 121 秒。智慧配時綠燈等於 10 加排隊乘 2，限制在 10 到上限之間，需求為 0 的時相跳過。新加匝道保護：下匝道排隊達停等區容量的 70% 就優先放行（優先順序：救護車、欠放行、匝道保護、連接段優先、輪替），門檻 0.7 是設計值。另有回堵感知、連接段優先與公平保護。救護車優先時先黃燈再全紅，再給綠燈。")
    D.box(s, 0.6, TOP, 6.0, 1.6, "", 24, GREEN, WHITE, lines=["綠燈秒數 = 10 + 關鍵車道排隊 × 2", "限制在 10 到上限 60 秒"], bold=True)
    D.panel(s, 0.6, 3.5, 6.0, 3.45, ["需求為 0 的時相直接跳過", "滿 10 秒後車走完就提早換燈", "連接段滿了就不放車進去", "下匝道排隊達停等區 70% 就優先放行"], 24, GREY, 12, GREEN)
    D.box(s, 6.9, TOP, 2.85, 1.6, "", 24, GREY, lines=["現況", f"4 時相 · {ar['before']} 秒"], bold=True)
    D.box(s, 9.9, TOP, 2.85, 1.6, "", 24, GREY, lines=["改善後", f"4 時相 · {ar['after']} 秒"], bold=True)
    D.panel(s, 6.9, 3.5, 5.85, 3.45, ["現況：平面側車道、下匝道、直行、左轉專用（分開放行）", "改善後：直行、左轉專用＋右轉箭頭、平面側車道、下匝道", "救護車：黃燈 3 秒、全紅 1 秒，再給綠燈", "時相順序來自現場觀察，綠燈秒數是模型假設"], 20, GREY, 8, BLUE)

    def flow(s, name, crop):
        """放一張流程圖（build_flowcharts.py 產生）。裁掉圖內自帶的標題列，避免和投影片標題重複；等比縮進內容區並置中。"""
        path = FIG / name
        if not path.exists():
            raise FileNotFoundError(f"缺 {name}：先跑 python3 tools/report/build_flowcharts.py")
        pic = D.picture(s, path, 0.6, TOP, w=1)
        pw, ph = pic.image.size
        ratio = ph * (1 - crop) / pw
        w = min(12.15, (7.5 - TOP - 0.25) / ratio)
        pic.crop_top = crop
        pic.width, pic.height = Inches(w), Inches(w * ratio)
        pic.left = Inches((13.333 - w) / 2)

    # 9b 救護車優先（流程圖）
    s = D.slide("救護車來了，先看西側路口現在是什麼燈再決定怎麼讓路", "號誌控制",
                "智慧配時才做優先，固定配時是對照組，不讓路。救護車從路線起點開進來，約 8 秒後到停止線，等待從抵達停止線起算。西側路口正好是救護車要走的時相，就直接延長，最長 15 秒。是別的時相，就不等最短綠燈，先黃燈 3 秒、全紅 1 秒，再給救護車綠燈。正在走行人時相，至少讓行人走完 5 秒。往東的路線進連接段後，提前 4 秒對東側路口發同樣的請求。180 秒沒收到通過訊號就清掉事件，避免橫幅卡住。", tsize=29)
    flow(s, "fig_flow_d_ambulance.png", 0.13)

    # 10 儀表板：大截圖
    s = D.slide("儀表板即時顯示兩個路口的狀態與排隊", "應用層", "儀表板是 Leptos 編成 WASM，畫面全部用 Canvas 畫，經 SSE 即時更新。畫面上的燈頭有圓形燈與左轉、右轉箭頭燈，資訊牌是時相列。截圖是 2026-12-16 換版後的正式站畫面。")
    D.shot(s, "dash_desktop", 1.1, TOP, 8.32, 5.2)
    D.shot(s, "dash_mobile", 9.75, TOP, 2.4, 5.2)

    # 11 影片（影片檔還沒有：先放儀表板畫面加預定演示步驟，之後換成影片）
    s = D.slide("示範影片展示一次完整的操作", "展示", "影片 12 月 21 日前寄給老師，這頁播放。")
    D.shot(s, "dash_desktop", 0.6, TOP, 8.16, 5.1)
    D.box(s, 9.0, TOP, 3.75, 0.8, "現場播放 1 分鐘示範影片", 20, GREEN, WHITE, bold=True)
    for i, t in enumerate([["看即時路口與排隊"], ["切換改善前、改善後", "看回堵與排隊"], ["切換智慧、固定配時", "看等待"], ["放救護車", "看優先通行"]]):
        y = 2.75 + i * 1.05
        D.box(s, 9.0, y, 0.7, 0.9, str(i + 1), 28, YEL, INK, bold=True)
        D.box(s, 9.8, y, 2.95, 0.9, "", 20, GREY, lines=t, align="l")

    # 11b 對照實驗怎麼跑（流程圖）
    s = D.slide("對照實驗用同一顆種子，固定配時與智慧配時各跑一次", "實驗",
                "一組實驗是 1 個情境、1 種配置、1 顆種子，固定配時與智慧配時各跑 600 秒或 3600 秒，用虛擬時鐘，不用真的等。每秒的狀態與每台車的到達、等待、離開都寫進 SQLite，再用 DuckDB 算指標，匯出 Parquet 與 CSV。實際跑了 2 個情境乘 2 種配置乘 5 顆事先固定的種子，600 秒與 3600 秒各 20 組，共 40 次。同一顆種子的車流相同，所以差異只會來自配時或路口配置。")
    flow(s, "fig_flow_f_experiment.png", 0.15)

    # 12 實驗結果
    s = D.slide("智慧配時在每種情境都比固定配時等得短，但不是全面更好", "實驗",
                f"2 情境、2 配置、5 個事先固定的種子，600 秒與 3600 秒各 20 組。智慧在 {n_cmp} 次比較裡有 {n_short} 次平均等待較短。圖是 600 秒；一小時尖峰現況固定 {pk('before','fixed',c='cells3600'):.1f}、智慧 {pk('before','smart',c='cells3600'):.1f} 秒。改善後的平均等待比現況短。智慧配時沒有優勢的地方：現況尖峰一小時的西側最大排隊變長、仍有回堵、西側平面側車道等待變長（推測是匝道保護讓綠燈給下匝道）、有一個種子平均等待比固定長；左轉車等待多數較長（舊車道配置量的，沒有重跑）。舊版「改善後整體等待較長」的結論，在現在的模型下方向相反，因為現況改成四時相分開放行。")
    cats = ["尖峰 現況", "尖峰 改善後", "離峰 現況", "離峰 改善後"]
    fx = [pk("before", "fixed"), pk("after", "fixed"), om("before", "fixed"), om("after", "fixed")]
    sm = [pk("before", "smart"), pk("after", "smart"), om("before", "smart"), om("after", "smart")]
    D.bar_chart(s, 0.5, 1.65, 8.3, 5.3, cats, [("固定配時", [round(v, 1) for v in fx]), ("智慧配時", [round(v, 1) for v in sm])], [MID, GREEN], title="平均等待（秒，5 種子平均）")
    amb_s = [exp(sc, lay, "smart", "amb_avg") for sc in ("peak_asymmetric", "off_peak_balanced") for lay in ("before", "after")]
    D.big(s, 9.1, TOP, 3.7, f"{n_short}／{n_cmp}", "智慧較短（兩種時長）", GREEN, 48, 20, 0.45)
    D.big(s, 9.1, 3.2, 3.7, f"{pk('before','fixed','ramp_total','cells3600')/3600*100:.0f}%", "現況尖峰固定配時一小時內回堵的時間", GREEN, 48, 20, 0.45)
    D.big(s, 9.1, 4.65, 3.7, f"{pk('before','smart','ramp_total','cells3600'):.1f} 秒", "智慧配時同期回堵（不是 0）", BLUE, 48, 20, 0.45)
    D.text(s, 9.1, 6.3, 3.7, 0.8, "", 16, lines=[f"救護車等待最多 {max(amb_s):.1f} 秒，固定是 {exp('peak_asymmetric','before','fixed','amb_avg'):.0f} 或 {exp('peak_asymmetric','after','fixed','amb_avg'):.0f} 秒"])

    # 12b 兩件事各管一件
    rec = raw()["recover"]["rows"]
    n_s = sum(1 for lay in rec for r in rec[lay] if r["smart"]["calm_s"] is not None)
    n_f = sum(1 for lay in rec for r in rec[lay] if r["fixed"]["calm_s"] is not None)
    n_all = sum(len(rec[lay]) for lay in rec)
    red = lambda sc, lay, c="cells": 1 - exp(sc, lay, "smart", "avg_wait", c) / exp(sc, lay, "fixed", "avg_wait", c)
    pr = [red(sc, lay, c) for c in ("cells", "cells3600") for sc in ("peak_asymmetric", "off_peak_balanced") for lay in ("before", "after")]
    cntc = lambda lay, m_: sum(1 for r in rec[lay] if r[m_]["calm_s"] is not None)
    s = D.slide("路口配置決定下匝道回堵，燈號控制決定等待與恢復", "結論",
                f"這是要讓大家帶走的結論。路口配置，也就是改善後的右轉專用道、右轉箭頭燈與加長的停等區：現況尖峰固定配時，下匝道排隊超過停等區的累計秒數，600 秒是 {pk('before','fixed','ramp_total'):.1f}、一小時是 {pk('before','fixed','ramp_total','cells3600'):,.1f} 秒，改善後 0。停等區 9 與 18 台是假設值，只影響這個指標，所以差距有一部分來自門檻，平均等待與最大排隊不受影響，方向一致（尖峰固定 {pk('before','fixed'):.1f} 降到 {pk('after','fixed'):.1f} 秒）。燈號控制：智慧配時 {n_cmp} 次比較裡 {n_short} 次平均等待較短，少 {min(pr)*100:.0f} 到 {max(pr)*100:.0f}%；匝道保護把現況尖峰的回堵壓到 {pk('before','smart','ramp_total'):.1f} 秒（一小時 {pk('before','smart','ramp_total','cells3600'):.1f} 秒，不是 0）；200% 車流過載十分鐘後（12-17 舊車道配置量的，沒有重跑），改善後配置智慧配時 {cntc('after','smart')}／5 回到平常、固定 {cntc('after','fixed')}／5，現況配置兩種都很難退回（智慧 {cntc('before','smart')}／5、固定 {cntc('before','fixed')}／5）。假設：時相順序來自現場觀察、左轉綠燈 15 秒、停等區 9／18 台、救護車接近 8 秒、匝道保護門檻 0.7 都是假設或設定值；車流是模擬、到達率是假設值。")
    D.box(s, 0.6, TOP, 5.95, 0.75, "路口配置", 28, GREEN, WHITE, bold=True)
    D.box(s, 6.8, TOP, 5.95, 0.75, "燈號控制", 28, BLUE, WHITE, bold=True)
    D.big(s, 0.6, 2.65, 5.95, f"{pk('before','fixed','ramp_total','cells3600'):,.0f} → 0 秒", "一小時匝道回堵（尖峰、固定），改善後 0", GREEN, 54, 18, 0.7)
    D.big(s, 0.6, 4.4, 5.95, f"{exp_route('peak_asymmetric','before','fixed','w_off_ramp_right'):.1f} → {exp_route('peak_asymmetric','after','fixed','w_off_ramp_right'):.1f} 秒", "西側下匝道右轉的等待（尖峰、固定配時）", GREEN, 54, 18, 0.7)
    D.big(s, 6.8, 2.65, 5.95, f"{n_short}／{n_cmp}", f"智慧配時的平均等待比固定短的次數（五種子平均少 {min(pr)*100:.0f} 到 {max(pr)*100:.0f}%，一個種子例外）", BLUE, 54, 18, 0.7)
    D.big(s, 6.8, 4.4, 5.95, f"{cntc('after','smart')}／5 對 {cntc('after','fixed')}／5", "200% 車流過載後回得來（改善後配置，舊配置量的）：智慧對固定", BLUE, 54, 18, 0.7)
    D.box(s, 0.6, 6.25, 12.15, 0.7, "回堵由路口配置消除（智慧配時能壓低）；等待與過載後的恢復，主要由燈號控制決定。", 22, YEL, INK, bold=True)

    # 12c 代價
    LP = raw()["leftphase"]["tables"]
    lp_cells = [(x, sc_, l_) for x in LP for sc_ in LP[x] for l_ in LP[x][sc_]]
    lp_longer = sum(1 for x, sc_, l_ in lp_cells if LP[x][sc_][l_]["smart"]["left_wait"] > LP[x][sc_][l_]["fixed"]["left_wait"])
    s = D.slide("代價，照實講：智慧配時的三個弱點", "結論",
                f"現況尖峰一小時的西側最大排隊，固定 {pk('before','fixed','queue_w','cells3600'):.1f}、智慧 {pk('before','smart','queue_w','cells3600'):.1f} 台；連接段滿載與東側排隊反而是智慧較短。西側平面側車道直行上國道一小時 {exp_route('peak_asymmetric','before','fixed','w_frontage_on_ramp',cells='cells3600'):.1f} 變 {exp_route('peak_asymmetric','before','smart','w_frontage_on_ramp',cells='cells3600'):.1f} 秒，推測是匝道保護把綠燈讓給下匝道，沒有隔離驗證。左轉車自己的等待在智慧配時下 {len(lp_cells)} 格有 {lp_longer} 格較長，推測是沒有左轉需求時整個左轉時相被跳過；現況配置過載後智慧配時沒有穩定地比固定好（這兩項是 12-17 舊車道配置量的，新配置沒有重跑）。同時採用改善後配置與智慧配時，比現況固定配時短很多（尖峰 {pk('after','smart'):.1f} 對 {pk('before','fixed'):.1f} 秒、離峰 {om('after','smart'):.1f} 對 {om('before','fixed'):.1f} 秒）。")
    D.big(s, 0.6, 1.85, 4.0, f"{pk('before','smart','queue_w','cells3600'):.0f}", f"一小時西側最大排隊（台），智慧（固定 {pk('before','fixed','queue_w','cells3600'):.0f}）", BLUE, 66, 20, 0.8)
    D.big(s, 4.8, 1.85, 3.9, f"{pk('before','smart','ramp_total','cells3600'):.1f}", f"現況尖峰智慧配時的一小時回堵秒數（固定 {pk('before','fixed','ramp_total','cells3600'):,.0f}）", BLUE, 66, 20, 0.8)
    D.big(s, 8.9, 1.85, 3.9, f"{lp_longer}／{len(lp_cells)}", "左轉車的等待，智慧比固定長的格數（舊配置量的）", BLUE, 66, 20, 0.8)
    D.panel(s, 0.6, 4.2, 12.15, 2.75, [f"尖峰：現況固定 {pk('before','fixed'):.1f}、智慧 {pk('before','smart'):.1f}；改善後固定 {pk('after','fixed'):.1f}、智慧 {pk('after','smart'):.1f} 秒",
                                       f"同時採改善後配置加智慧配時（{pk('after','smart'):.1f} 秒）比現況固定（{pk('before','fixed'):.1f} 秒）短很多",
                                       "假設：時相順序來自現場觀察，左轉 15 秒、停等區 9／18 台是假設，右轉箭頭是我們的設計，到達率是假設值"], 22, GREY, 10, BLUE)

    # 13 標誌標線
    lane, sign = d("lab.lane"), d("lab.sign")
    s = D.slide("左轉專用道讓延滯明顯下降，標誌是用延滯換衝突", "路口實驗室",
                "這是通用的微觀模型，用 IDM 跟車。左轉專用道降低延滯，這組最清楚。標誌是用延滯換掉衝突。偏心式左轉與荷蘭護島的好處來自沒有出處的假設值，不能當成設計有效的證據，我們分開標示。")
    D.bar_chart(s, 0.5, 1.65, 6.1, 5.3, [sh(r[0]) for r in lane], [("平均延滯（秒）", [r[2] for r in lane])], [BLUE], legend=False, title="左轉車道設計：平均延滯（秒）", horizontal=True)
    D.bar_chart(s, 6.8, 1.65, 6.1, 5.3, [sh(r[0]) for r in sign], [("衝突（次）", [r[5] for r in sign])], [YEL], legend=False, title="標誌類型：衝突（次，600 秒）", horizontal=True)

    # 14 燈號
    tm, lf = d("lab.timing"), d("lab.left")
    s = D.slide("保護式左轉的延滯約是許可式的兩倍，換來衝突歸零", "路口實驗室",
                "沒有號誌衝突最多，固定配時少約一個數量級。保護式左轉衝突與危險空檔為 0，但延滯約兩倍。感應式在對稱流量下沒有優勢，優勢要在不對稱需求。我們的 SUMO 對照在保護與許可的比值上一致，不過兩個單車道情境差很多。")
    D.bar_chart(s, 0.5, 1.65, 6.1, 5.3, [sh(r[0]) for r in tm], [("平均延滯（秒）", [r[2] for r in tm])], [BLUE], legend=False, title="控制方式：平均延滯（秒）")
    D.bar_chart(s, 6.8, 1.65, 6.1, 5.3, [sh(r[0]) for r in lf], [("平均延滯（秒）", [r[2] for r in lf])], [GREEN], legend=False, title="左轉時相：平均延滯（秒）")

    # 15 過載
    cnt = lambda lay, mode: sum(1 for r in rec[lay] if r[mode]["calm_s"] is not None)
    s = D.slide(f"過載後改善後配置智慧配時 {cnt("after","smart")}／5 回得來，固定配時 {cnt("after","fixed")}／5", "燈號控制",
                "車流調到 200% 跑 10 分鐘再回 100%，再跑兩小時，看兩路口合計排隊是否回到 100 台以下（連續 60 秒）。改善後配置智慧配時 5 次都回到（939 到 1880 秒），固定配時 4 次，要 5060 到 7038 秒。現況配置兩種配時都很難退回：智慧 1 次（6659 秒）、固定 0 次，現況尖峰 v/c 約 1.02 幾乎沒有餘裕。智慧配時在現況也沒有穩定地比固定好。這是新模型上重跑的結果。")
    cnt = lambda lay, mode: sum(1 for r in rec[lay] if r[mode]["calm_s"] is not None)
    D.bar_chart(s, 0.5, 1.65, 7.0, 5.3, ["現況配置", "改善後配置"],
                [("智慧配時", [cnt("before", "smart"), cnt("after", "smart")]), ("固定配時", [cnt("before", "fixed"), cnt("after", "fixed")])],
                [GREEN, MID], fmt='0', maxv=6, title="2 小時內回到平常水位的種子數（共 5 個）")
    sm_calm = [r["smart"]["calm_s"] for r in rec["after"]]
    fx_calm = [r["fixed"]["calm_s"] for lay in rec for r in rec[lay] if r["fixed"]["calm_s"] is not None]
    D.big(s, 7.9, TOP, 4.9, f"{min(sm_calm)}–{max(sm_calm)} 秒", "改善後配置：智慧配時回到平常所需時間", GREEN, 44, 20, 0.45)
    D.big(s, 7.9, 3.25, 4.9, f"{min(fx_calm)}–{max(fx_calm)} 秒", f"改善後配置：固定配時 {cnt('after','fixed')}／5 次回得來", BLUE, 44, 20, 0.45)
    D.panel(s, 7.9, 4.85, 4.9, 2.1, ["回到平常＝兩路口合計排隊連續 60 秒不超過 100 台", "5 個種子，尖峰、不放救護車", "現況配置：智慧 1／5、固定 0／5"], 20, GREY, 10, BLUE)

    # 16 困難
    s = D.slide("開發中最痛的三個問題都靠先量再改解掉", "困難", f"挑三個講。完整 {d('issues.total')} 筆在文件附錄。這一輪另外有：現況時相放錯（寫成同時放行），整份實驗結論方向相反，改模型、全部重跑；桌機編譯吃滿 CPU 造成 Pi 重連，之後編譯一律低優先權。")
    for x, w, t in [(0.6, 3.6, "現象"), (4.4, 4.1, "原因"), (8.7, 4.05, "處理")]:
        D.text(s, x, 1.6, w, 0.4, t, 18, True, MID)
    for i, (a, b, c) in enumerate([("開發建置蓋掉正式站首頁", "共用同一個輸出資料夾", "改成專用資料夾，先建暫存再搬"),
                                   ("DTLS 洪水測試好時壞", "debug 密碼運算太慢，握手先過期", "release 全過，CI 開最佳化，只對它允許重跑"),
                                   ("Pi 重連後連線細節空白", "握手事件在訂閱之前就發出", "bind 時先預訂接收端，寫了重現測試")]):
        y = 2.05 + i * 1.62
        D.box(s, 0.6, y, 3.6, 1.5, a, 20, GREY, bold=True)
        D.box(s, 4.4, y, 4.1, 1.5, b, 22, LIGHT, line=GREY)
        D.box(s, 8.7, y, 4.05, 1.5, c, 22, "E4F0EA")

    # 17 結論
    s = D.slide("結論：路口配置與燈號控制各管一件事，也各有代價", "結論",
                "總結。限制要說：車流是模擬、種子只有 5 個、時相順序來自現場觀察、左轉 15 秒與停等區 9／18 台是假設、右轉箭頭是我們的設計、實驗室參數多是假設、Pi 拔線與手機行動網路沒測。後續有 YOLO 偵測、綠波、AI 預測配時、夜間閃黃燈、V2X。")
    D.box(s, 0.6, TOP, 5.95, 0.75, "做到的", 28, GREEN, WHITE, bold=True)
    D.box(s, 6.8, TOP, 5.95, 0.75, "代價與限制", 28, BLUE, WHITE, bold=True)
    D.panel(s, 0.6, 2.6, 5.95, 4.35, ["CoAP over DTLS 1.3 加 CBOR，擷取證實無明文", "桌機不開埠，Tunnel 對外", f"改善後配置：匝道回堵 {pk('before','fixed','ramp_total','cells3600'):,.0f} → 0 秒（一小時）", f"智慧配時：{n_short}／{n_cmp} 次等待較短，改善後配置過載後 {cnt('after','smart')}／5 回得來"], 24, GREY, 18, GREEN)
    D.panel(s, 6.8, 2.6, 5.95, 4.35, ["智慧配時在現況尖峰的西側排隊與平面側車道較差", f"左轉車等待 {len(lp_cells)} 格裡 {lp_longer} 格較長", "車流是模擬，5 個種子，時相與到達率是假設", "延伸：YOLO、綠波、AI 預測、V2X"], 24, GREY, 18, BLUE)

    # 18 分工（每人的分工文字 120 至 250 字，字小一點、分號處換行）
    s = D.slide("五位組員的分工", "分工", "介紹組員與分工。")
    y = 1.5
    rows = []  # 分工文字相同的相鄰組員併成一列（共同負責），否則五列排不進一頁
    import re as _re
    nrm = lambda t: _re.sub(r"（與 \d 號共同）", "", t)
    for m in members:
        if rows and nrm(rows[-1][1]) == nrm(m[1]):
            rows[-1][1] = nrm(rows[-1][1])
            rows[-1][0] += "、" + m[0]; rows[-1][2] += "、" + m[2]
        else:
            rows.append([m[0], m[1], m[2]])
    hs = {1: 1.65, 2: 1.15, 3: 1.2}
    for k, (no, txt, nm) in enumerate(rows):
        h = hs.get(k + 1, 1.1)
        D.box(s, 0.6, y, 0.95, h, no, 20 if len(no) < 3 else 16, GREEN, WHITE, bold=True)
        D.box(s, 1.65, y, 1.9, h, nm, 16 if len(nm) < 4 else 14, GREY, bold=True)
        D.box(s, 3.65, y, 9.1, h, "", 11, LIGHT, line=GREY, lines=["・" + x for x in txt.split("；")], align="l")
        y += h + 0.06

    # 19 Q&A
    s = D.slide("Q&A　歡迎提問", "Q&A", "答題備查。我們沒量 WebSocket 或 MQTT。舊版「改善後整體等待較長」在新模型下方向相反，因為現況改成四時相分開放行。時相順序來自現場觀察，左轉 15 秒、停等區 9／18 台是假設，右轉箭頭是我們的設計。實驗室參數多為假設。公開網址 traffic.kbs0830.com。")
    D.text(s, 0.6, 2.4, 7.0, 0.7, "公開展示網址", 28, False, MID)
    D.text(s, 0.6, 3.2, 7.0, 1.0, d("meta.url"), 36, True, GREEN, NUM)
    D.text(s, 0.6, 4.5, 7.2, 1.2, "手機掃右邊的 QR code 就能開，現場可以自己按按看", 20, False, INK)
    # QR code 由 Word 內建的 DISPLAYBARCODE 欄位產生，內容另外解碼核對過
    D.picture(s, ROOT / "crates" / "dashboard" / "slides" / "img" / "qr-site.png", 8.0, TOP, h=5.2)

    # 備用頁（Q&A 之後，被問到再翻）
    s = D.slide("智慧配時每一秒都在判斷要不要換燈", "備用",
                "綠燈開始時算一次秒數：10 加需求乘 2，限制在 10 到 60 秒，開始後不再延長。綠燈進行中每秒判斷：滿 10 秒後，別的時相排超過 15 台而本時相不超過 15 台就提前切換；本時相沒車而別的時相有車就提早結束。結束時選下一個時相，需求為 0 的跳過。感知層離線時改用固定秒數輪轉。")
    flow(s, "fig_flow_c_smart_green.png", 0.15)
    s = D.slide("樹莓派斷線由兩邊各自計時判定，重連由樹莓派發起", "備用",
                f"樹莓派每秒送一筆上報，900 毫秒內沒回算失敗，連續 5 秒沒有成功回應就重新握手，失敗就等 1、2、4 秒再試，上限 5 秒。控制器超過 5 秒沒收到上報就判定感知離線，智慧配時改用固定秒數。實機量到的是停掉服務後 {d('net.offline_s')} 秒判定離線，重啟後 {d('net.recover_s')} 秒恢復。實際拔網路線還沒做。", tsize=29)
    flow(s, "fig_flow_e_offline.png", 0.125)

    D.p.save(out)
    return D.ph


if __name__ == "__main__":
    import sys
    build(sys.argv[1])
