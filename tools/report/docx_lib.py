"""python-docx 小工具：字型、標題、表格、圖、版位、目錄欄位、頁碼。"""
from docx import Document
from docx.enum.section import WD_SECTION
from docx.enum.table import WD_TABLE_ALIGNMENT
from docx.enum.text import WD_ALIGN_PARAGRAPH, WD_BREAK, WD_TAB_ALIGNMENT, WD_TAB_LEADER
from docx.oxml import OxmlElement
from docx.oxml.ns import qn
from docx.shared import Cm, Pt, RGBColor

from common import FIG

CJK = "微軟正黑體"  # 標楷體在這台的 LibreOffice 無法渲染，PDF 會被換字型；要改標楷體只改這一行
LAT = "Times New Roman"


def set_rfonts(rpr_parent, cjk=CJK, lat=LAT):
    rpr = rpr_parent.get_or_add_rPr() if hasattr(rpr_parent, "get_or_add_rPr") else rpr_parent
    rf = rpr.find(qn("w:rFonts"))
    if rf is None:
        rf = OxmlElement("w:rFonts")
        rpr.insert(0, rf)
    for a in ("w:ascii", "w:hAnsi", "w:cs"):
        rf.set(qn(a), lat)
    rf.set(qn("w:eastAsia"), cjk)


def style_font(style, size, bold=False, cjk=CJK):
    style.font.size = Pt(size)
    style.font.bold = bold
    style.font.color.rgb = RGBColor(0, 0, 0)
    set_rfonts(style.element, cjk)


def run_font(run, size=None, bold=None):
    set_rfonts(run._r)
    if size:
        run.font.size = Pt(size)
    if bold is not None:
        run.font.bold = bold


def setup(doc):
    s = doc.sections[0]
    s.page_width, s.page_height = Cm(21), Cm(29.7)
    s.left_margin = s.right_margin = Cm(2.5)
    s.top_margin = Cm(2.4)
    s.bottom_margin = Cm(2.2)
    st = doc.styles
    style_font(st["Normal"], 11)
    pf = st["Normal"].paragraph_format
    pf.line_spacing = 1.1
    pf.space_after = Pt(3)
    for name, size, before, after in [("Heading 1", 17, 18, 8), ("Heading 2", 14, 12, 5), ("Heading 3", 12.5, 8, 3)]:
        h = st[name]
        style_font(h, size, True)
        h.paragraph_format.space_before = Pt(before)
        h.paragraph_format.space_after = Pt(after)
        h.paragraph_format.keep_with_next = True
        h.paragraph_format.line_spacing = 1.2
    cap = st["Caption"]
    style_font(cap, 10.5, False)
    cap.font.italic = False
    cap.paragraph_format.alignment = WD_ALIGN_PARAGRAPH.CENTER
    cap.paragraph_format.space_before = Pt(3)
    cap.paragraph_format.space_after = Pt(10)
    cap.paragraph_format.line_spacing = 1.2


def para(doc, text, indent=True, align=None, size=None, bold=False, keep=False, space_after=None):
    p = doc.add_paragraph()
    if indent:
        p.paragraph_format.first_line_indent = Cm(0.85)
    if align:
        p.alignment = align
    if keep:
        p.paragraph_format.keep_with_next = True
    if space_after is not None:
        p.paragraph_format.space_after = Pt(space_after)
    add_text(p, text, size, bold)
    return p


def add_text(p, text, size=None, bold=False):
    """支援 **粗體** 片段（很少用）。"""
    parts = text.split("**")
    for i, t in enumerate(parts):
        if not t:
            continue
        r = p.add_run(t)
        run_font(r, size, bold or (i % 2 == 1))


def heading(doc, text, level):
    p = doc.add_heading(level=level)
    r = p.add_run(text)
    run_font(r)
    r.font.color.rgb = RGBColor(0, 0, 0)
    return p


def shade(cell, hexcolor):
    tcPr = cell._tc.get_or_add_tcPr()
    sh = OxmlElement("w:shd")
    sh.set(qn("w:val"), "clear")
    sh.set(qn("w:color"), "auto")
    sh.set(qn("w:fill"), hexcolor)
    tcPr.append(sh)


def cell_borders(cell, **kw):
    tcPr = cell._tc.get_or_add_tcPr()
    b = OxmlElement("w:tcBorders")
    for edge in ("top", "left", "bottom", "right"):
        v = kw.get(edge)
        if v:
            e = OxmlElement(f"w:{edge}")
            e.set(qn("w:val"), v[0]); e.set(qn("w:sz"), str(v[1])); e.set(qn("w:color"), v[2]); e.set(qn("w:space"), "0")
            b.append(e)
    tcPr.append(b)


def table(doc, header, rows, widths_cm, size=10.5, align=None, keep=None):
    """align: 每欄 'l'/'c'/'r'。表頭灰底、跨頁重複、列不斷開。"""
    t = doc.add_table(rows=1, cols=len(header))
    t.style = "Table Grid"
    t.alignment = WD_TABLE_ALIGNMENT.CENTER
    t.autofit = False
    align = align or ["l"] * len(header)
    amap = {"l": WD_ALIGN_PARAGRAPH.LEFT, "c": WD_ALIGN_PARAGRAPH.CENTER, "r": WD_ALIGN_PARAGRAPH.RIGHT}

    def fill(cell, text, bold, al):
        cell.text = ""
        p = cell.paragraphs[0]
        p.alignment = amap[al]
        p.paragraph_format.first_line_indent = Cm(0)
        p.paragraph_format.line_spacing = 1.15
        p.paragraph_format.space_after = Pt(1)
        p.paragraph_format.space_before = Pt(1)
        parts = str(text).split("\n")
        for k, part in enumerate(parts):
            add_text(p, part, size, bold)
            if k < len(parts) - 1:
                p.add_run().add_break()

    for i, h in enumerate(header):
        fill(t.rows[0].cells[i], h, True, "c")
        shade(t.rows[0].cells[i], "E9EBE8")
    trPr = t.rows[0]._tr.get_or_add_trPr()
    th = OxmlElement("w:tblHeader"); th.set(qn("w:val"), "true"); trPr.append(th)
    for row in rows:
        cells = t.add_row().cells
        for i, v in enumerate(row):
            fill(cells[i], v, False, align[i])
    tblPr = t._tbl.tblPr
    lay = OxmlElement("w:tblLayout"); lay.set(qn("w:type"), "fixed"); tblPr.append(lay)
    for i, col in enumerate(t.columns):
        col.width = Cm(widths_cm[i])
    if keep is None:
        keep = len(rows) <= 9  # 短表不要被分頁切開：除最後一列外，每格段落都接著下一列
    if not keep:  # 長表可以跨頁，但表頭與第一列要在一起，不能表頭單獨留在頁底
        for r in t.rows[:2]:
            for c in r.cells:
                for p in c.paragraphs:
                    p.paragraph_format.keep_with_next = True
    if keep:
        for r in t.rows[:-1]:
            for c in r.cells:
                for p in c.paragraphs:
                    p.paragraph_format.keep_with_next = True
    for r in t.rows:
        trPr = r._tr.get_or_add_trPr()
        cs = OxmlElement("w:cantSplit"); cs.set(qn("w:val"), "true"); trPr.append(cs)
        for i, c in enumerate(r.cells):
            c.width = Cm(widths_cm[i])
    return t


def caption(doc, kind, n, text):
    p = doc.add_paragraph(style="Caption")
    r = p.add_run(f"{kind} {n}　{text}")
    run_font(r, 10.5)
    return p


def table_caption(doc, n, text):
    p = caption(doc, "表", n, text)
    p.paragraph_format.keep_with_next = True
    p.paragraph_format.space_before = Pt(8)
    p.paragraph_format.space_after = Pt(3)
    return p


def picture(doc, path, width_cm):
    p = doc.add_paragraph()
    p.alignment = WD_ALIGN_PARAGRAPH.CENTER
    p.paragraph_format.keep_with_next = True
    p.paragraph_format.first_line_indent = Cm(0)
    p.paragraph_format.line_spacing = 1.0
    p.add_run().add_picture(str(path), width=Cm(width_cm))
    return p


def placeholder(doc, text_lines, height_cm=6.0, width_cm=14.5):
    t = doc.add_table(rows=1, cols=1)
    t.alignment = WD_TABLE_ALIGNMENT.CENTER
    t.autofit = False
    c = t.rows[0].cells[0]
    c.width = Cm(width_cm)
    dash = ("dashed", 8, "8A8F94")
    cell_borders(c, top=dash, left=dash, bottom=dash, right=dash)
    shade(c, "F4F5F3")
    tr = t.rows[0]._tr.get_or_add_trPr()
    h = OxmlElement("w:trHeight"); h.set(qn("w:val"), str(int(height_cm * 567))); h.set(qn("w:hRule"), "atLeast"); tr.append(h)
    cs = OxmlElement("w:cantSplit"); cs.set(qn("w:val"), "true"); tr.append(cs)
    tcPr = c._tc.get_or_add_tcPr()
    va = OxmlElement("w:vAlign"); va.set(qn("w:val"), "center"); tcPr.append(va)
    c.text = ""
    for i, line in enumerate(text_lines):
        p = c.paragraphs[0] if i == 0 else c.add_paragraph()
        p.alignment = WD_ALIGN_PARAGRAPH.CENTER
        p.paragraph_format.first_line_indent = Cm(0)
        p.paragraph_format.keep_with_next = True
        add_text(p, line, 10.5, i == 0)
    return t


def fig_or_shot(doc, key, shots, kind_n, caption_text, width_cm=14.5, height_cm=6.0):
    """有 figures/shot_<key>.png 就放圖，否則放版位。回傳 True 表示是版位。"""
    f = FIG / f"shot_{key}.png"
    name, url, view = shots[key][:3]
    if f.exists():
        picture(doc, f, width_cm)
        ph = False
    else:
        placeholder(doc, [f"畫面截圖：{name}", f"網址：{url}", f"視角：{view}"], height_cm, width_cm)
        ph = True
    caption(doc, "圖", kind_n, caption_text)
    return ph


def field_run(p, instr):
    def mk(t):
        r = OxmlElement("w:r")
        f = OxmlElement("w:fldChar"); f.set(qn("w:fldCharType"), t); r.append(f)
        return r
    p._p.append(mk("begin"))
    r = OxmlElement("w:r"); it = OxmlElement("w:instrText"); it.set(qn("xml:space"), "preserve"); it.text = instr; r.append(it); p._p.append(r)
    p._p.append(mk("separate"))
    return mk("end")


def add_page_field(p, size=10):
    end = field_run(p, " PAGE ")
    r = OxmlElement("w:r"); t = OxmlElement("w:t"); t.text = "1"; r.append(t); p._p.append(r)
    p._p.append(end)
    for r in p.runs:
        run_font(r, size)


def toc(doc, entries, pages):
    """entries: [(level, text)]，pages: dict text->頁碼。回傳欄位，Word 可按 F9 更新。"""
    first = True
    out = []
    n = len(entries)
    right = Cm(21 - 2.5 * 2)
    for i, (lvl, text) in enumerate(entries):
        p = doc.add_paragraph()
        out.append(p)
        pf = p.paragraph_format
        pf.first_line_indent = Cm(0)
        pf.left_indent = Cm(0 if lvl == 1 else 0.8)
        pf.line_spacing = Pt(13.5)
        pf.space_after = Pt(0)
        pf.space_before = Pt(3 if lvl == 1 and i else 0)
        pf.tab_stops.add_tab_stop(right, WD_TAB_ALIGNMENT.RIGHT, WD_TAB_LEADER.DOTS)
        if first:
            end_first = field_run(p, ' TOC \\o "1-2" \\h \\z \\u ')
            first = False
        r = p.add_run(f"{text}\t{pages.get(text, 0)}")
        run_font(r, 10 if lvl == 1 else 9.5, lvl == 1)
        if i == n - 1:
            p._p.append(end_first)
    return out


def page_break(doc):
    doc.add_paragraph().add_run().add_break(WD_BREAK.PAGE)
