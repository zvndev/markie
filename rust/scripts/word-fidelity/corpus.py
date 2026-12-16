#!/usr/bin/env python3
"""Word fidelity corpus (ENG-9515): made-up Word files, one or more per
styling feature, for comparing Markie's Word page view with Word and
LibreOffice.

    python3 rust/scripts/word-fidelity/corpus.py [out-dir]

The default out-dir is rust/crates/markie-office/tests/fixtures/word-fidelity.
Every file is built from scratch here: python-docx 1.2.0 supplies the package
(its MIT template's parts), and the body, styles, numbering, notes, text boxes
and floating pictures are written as WordprocessingML by hand, in the element
order ECMA-376 requires, so Word opens every file without repairs. The text is
made up. The output is deterministic: run it twice and the bytes match.
"""
import io
import re
import sys
import zipfile
from pathlib import Path
from xml.sax.saxutils import escape

from docx import Document
from docx.opc.constants import RELATIONSHIP_TYPE as RT
from docx.opc.packuri import PackURI
from docx.opc.part import Part
from docx.shared import Emu
from lxml import etree
from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parents[3]
DEFAULT_OUT = ROOT / "rust/crates/markie-office/tests/fixtures/word-fidelity"

NS = {
    "w": "http://schemas.openxmlformats.org/wordprocessingml/2006/main",
    "r": "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
    "wp": "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing",
    "a": "http://schemas.openxmlformats.org/drawingml/2006/main",
    "pic": "http://schemas.openxmlformats.org/drawingml/2006/picture",
    "mc": "http://schemas.openxmlformats.org/markup-compatibility/2006",
    "wps": "http://schemas.microsoft.com/office/word/2010/wordprocessingShape",
    "v": "urn:schemas-microsoft-com:vml",
    "o": "urn:schemas-microsoft-com:office:office",
    "w10": "urn:schemas-microsoft-com:office:word",
    "w14": "http://schemas.microsoft.com/office/word/2010/wordml",
    "wp14": "http://schemas.microsoft.com/office/word/2010/wordprocessingDrawing",
}
DECL = " ".join(f'xmlns:{k}="{v}"' for k, v in NS.items())
W = NS["w"]

# ---------------------------------------------------------------- text ----

SENTENCES = [
    "The harbor committee met on a grey Tuesday to settle the plan for the spring market.",
    "Every stall keeper had sent a short note about space, power and the hours they could staff.",
    "Most of the notes asked for the same thing: a wider aisle near the fish counters and better light after dark.",
    "The treasurer read the figures twice, because the numbers had changed since the autumn meeting.",
    "A small grant from the county now covers the new awnings, but not the extra benches.",
    "Volunteers will paint the lane markings in the first week of April if the weather holds.",
    "Questions about parking went to the town office, which promised an answer before the next meeting.",
    "The committee agreed to publish the final layout on the notice board and in the newsletter.",
    "Nobody wanted to move the bakery again, so it keeps the corner spot by the north gate.",
    "Two new members joined this year and will look after the music stage on Saturdays.",
]


def prose(n, start=0):
    return " ".join(SENTENCES[(start + i) % len(SENTENCES)] for i in range(n))


def esc(text):
    return escape(text, {'"': "&quot;"})


# ------------------------------------------------------------- builders ----

PPR_ORDER = [
    "pStyle", "keepNext", "keepLines", "pageBreakBefore", "framePr", "widowControl", "numPr",
    "suppressLineNumbers", "pBdr", "shd", "tabs", "suppressAutoHyphens", "kinsoku", "wordWrap",
    "overflowPunct", "topLinePunct", "autoSpaceDE", "autoSpaceDN", "bidi", "adjustRightInd",
    "snapToGrid", "spacing", "ind", "contextualSpacing", "mirrorIndents", "suppressOverlap", "jc",
    "textDirection", "textAlignment", "textboxTightWrap", "outlineLvl", "divId", "cnfStyle", "rPr",
    "sectPr", "pPrChange",
]
RPR_ORDER = [
    "rStyle", "rFonts", "b", "bCs", "i", "iCs", "caps", "smallCaps", "strike", "dstrike", "outline",
    "shadow", "emboss", "imprint", "noProof", "snapToGrid", "vanish", "webHidden", "color", "spacing",
    "w", "kern", "position", "sz", "szCs", "highlight", "u", "effect", "bdr", "shd", "fitText",
    "vertAlign", "rtl", "cs", "em", "lang", "eastAsianLayout", "specVanish", "oMath",
]


def ordered(parts, order):
    """parts: list of xml snippets like '<w:jc w:val="center"/>'; sorted by schema order."""
    def key(snippet):
        name = re.match(r"<w:([A-Za-z]+)", snippet).group(1)
        return order.index(name)
    return "".join(sorted(parts, key=key))


def attrs(**kw):
    return "".join(f' w:{k}="{v}"' for k, v in kw.items() if v is not None)


def rpr(*parts):
    parts = [p for p in parts if p]
    return f"<w:rPr>{ordered(parts, RPR_ORDER)}</w:rPr>" if parts else ""


def ppr(*parts):
    parts = [p for p in parts if p]
    return f"<w:pPr>{ordered(parts, PPR_ORDER)}</w:pPr>" if parts else ""


def r(text, *props):
    """A run. '\t' becomes <w:tab/>, '\n' a line break."""
    pieces = []
    for i, chunk in enumerate(re.split(r"(\t|\n)", text)):
        if chunk == "\t":
            pieces.append("<w:tab/>")
        elif chunk == "\n":
            pieces.append("<w:br/>")
        elif chunk:
            pieces.append(f'<w:t xml:space="preserve">{esc(chunk)}</w:t>')
    return f"<w:r>{rpr(*props)}{''.join(pieces)}</w:r>"


def p(content="", *props, style=None):
    if isinstance(content, str) and not content.startswith("<"):
        content = r(content) if content else ""
    elif isinstance(content, (list, tuple)):
        content = "".join(content)
    parts = list(props)
    if style:
        parts.append(f'<w:pStyle w:val="{style}"/>')
    return f"<w:p>{ppr(*parts)}{content}</w:p>"


def spacing(before=None, after=None, line=None, rule=None, contextual=False):
    return f"<w:spacing{attrs(before=before, after=after, line=line, lineRule=rule)}/>"


def ind(left=None, right=None, first=None, hanging=None):
    return f"<w:ind{attrs(left=left, right=right, firstLine=first, hanging=hanging)}/>"


def jc(value):
    return f'<w:jc w:val="{value}"/>'


def border(side, val="single", sz=4, space=1, color="auto"):
    return f'<w:{side} w:val="{val}" w:sz="{sz}" w:space="{space}" w:color="{color}"/>'


def pbdr(*sides):
    return f"<w:pBdr>{''.join(sides)}</w:pBdr>"


def shd(fill, val="clear", color="auto"):
    return f'<w:shd w:val="{val}" w:color="{color}" w:fill="{fill}"/>'


def tabs(*stops):
    return "<w:tabs>" + "".join(f"<w:tab{attrs(val=v, leader=l, pos=pos)}/>" for v, pos, l in stops) + "</w:tabs>"


def numpr(num_id, level=0):
    return f'<w:numPr><w:ilvl w:val="{level}"/><w:numId w:val="{num_id}"/></w:numPr>'


def font(name):
    return f'<w:rFonts w:ascii="{name}" w:hAnsi="{name}" w:cs="{name}"/>'


def size(points):
    return f'<w:sz w:val="{int(points * 2)}"/><w:szCs w:val="{int(points * 2)}"/>'


B = "<w:b/>"
I = "<w:i/>"


def color(hex_):
    return f'<w:color w:val="{hex_}"/>'


def label(text):
    """A small grey caption naming what the next block shows."""
    return p(r(text, color("7F7F7F"), size(8)), spacing(before=120, after=60))


def field(instr, result, *props):
    return (
        f'<w:r>{rpr(*props)}<w:fldChar w:fldCharType="begin"/></w:r>'
        f'<w:r>{rpr(*props)}<w:instrText xml:space="preserve"> {esc(instr)} </w:instrText></w:r>'
        f'<w:r>{rpr(*props)}<w:fldChar w:fldCharType="separate"/></w:r>'
        f"{r(result, *props)}"
        f'<w:r>{rpr(*props)}<w:fldChar w:fldCharType="end"/></w:r>'
    )


def cell(content, width=None, shading=None, span=None, vmerge=None, valign=None, borders=None, margins=None):
    parts = []
    if width is not None:
        parts.append(f'<w:tcW w:w="{width}" w:type="dxa"/>')
    if span:
        parts.append(f'<w:gridSpan w:val="{span}"/>')
    if vmerge is not None:
        parts.append('<w:vMerge w:val="restart"/>' if vmerge == "restart" else "<w:vMerge/>")
    if borders:
        parts.append(f"<w:tcBorders>{borders}</w:tcBorders>")
    if shading:
        parts.append(shd(shading))
    if margins:
        parts.append(f"<w:tcMar>{margins}</w:tcMar>")
    if valign:
        parts.append(f'<w:vAlign w:val="{valign}"/>')
    if isinstance(content, str) and not content.startswith("<"):
        content = p(content)
    elif isinstance(content, (list, tuple)):
        content = "".join(content)
    return f"<w:tc><w:tcPr>{''.join(parts)}</w:tcPr>{content}</w:tc>"


def table(rows, grid, style=None, width=None, width_type="dxa", borders=None, look=None, cell_margins=None,
          align=None, indent=None, layout=None, header_rows=0, row_heights=None):
    props = []
    if style:
        props.append(f'<w:tblStyle w:val="{style}"/>')
    if width is not None:
        props.append(f'<w:tblW w:w="{width}" w:type="{width_type}"/>')
    else:
        props.append('<w:tblW w:w="0" w:type="auto"/>')
    if align:
        props.append(f'<w:jc w:val="{align}"/>')
    if indent is not None:
        props.append(f'<w:tblInd w:w="{indent}" w:type="dxa"/>')
    if borders:
        props.append(f"<w:tblBorders>{borders}</w:tblBorders>")
    if layout:
        props.append(f'<w:tblLayout w:type="{layout}"/>')
    if cell_margins:
        props.append(f"<w:tblCellMar>{cell_margins}</w:tblCellMar>")
    if look:
        props.append(look)
    grid_xml = "".join(f'<w:gridCol w:w="{g}"/>' for g in grid)
    body = []
    for n, row in enumerate(rows):
        trpr = []
        if n < header_rows:
            trpr.append("<w:tblHeader/>")
        if row_heights and n < len(row_heights) and row_heights[n]:
            trpr.append(f'<w:trHeight w:val="{row_heights[n]}"/>')
        trpr_xml = f"<w:trPr>{''.join(trpr)}</w:trPr>" if trpr else ""
        body.append(f"<w:tr>{trpr_xml}{''.join(row)}</w:tr>")
    return f"<w:tbl><w:tblPr>{''.join(props)}</w:tblPr><w:tblGrid>{grid_xml}</w:tblGrid>{''.join(body)}</w:tbl>"


def look(first_row=1, last_row=0, first_col=1, last_col=0, no_hband=0, no_vband=1):
    return (f'<w:tblLook w:val="04A0" w:firstRow="{first_row}" w:lastRow="{last_row}" w:firstColumn="{first_col}" '
            f'w:lastColumn="{last_col}" w:noHBand="{no_hband}" w:noVBand="{no_vband}"/>')


def all_borders(val="single", sz=4, color="auto", inside=True):
    sides = ["top", "left", "bottom", "right"] + (["insideH", "insideV"] if inside else [])
    return "".join(f'<w:{s} w:val="{val}" w:sz="{sz}" w:space="0" w:color="{color}"/>' for s in sides)


def margins(top=None, left=None, bottom=None, right=None):
    out = []
    for side, value in (("top", top), ("left", left), ("bottom", bottom), ("right", right)):
        if value is not None:
            out.append(f'<w:{side} w:w="{value}" w:type="dxa"/>')
    return "".join(out)


def sect(width=12240, height=15840, orient=None, top=1440, right=1440, bottom=1440, left=1440, header=720, footer=720,
         cols=None, kind=None, refs="", title_page=False, page_start=None, page_format=None, page_borders=None):
    parts = [refs]
    if kind:
        parts.append(f'<w:type w:val="{kind}"/>')
    parts.append(f'<w:pgSz w:w="{width}" w:h="{height}"{attrs(orient=orient)}/>')
    parts.append(f'<w:pgMar w:top="{top}" w:right="{right}" w:bottom="{bottom}" w:left="{left}" '
                 f'w:header="{header}" w:footer="{footer}" w:gutter="0"/>')
    if page_borders:
        parts.append(page_borders)
    if page_start is not None or page_format:
        parts.append(f'<w:pgNumType{attrs(fmt=page_format, start=page_start)}/>')
    parts.append(cols or '<w:cols w:space="720"/>')
    if title_page:
        parts.append("<w:titlePg/>")
    parts.append('<w:docGrid w:linePitch="360"/>')
    return f"<w:sectPr>{''.join(parts)}</w:sectPr>"


# ------------------------------------------------------------- pictures ----

def chart_png():
    img = Image.new("RGB", (600, 300), (255, 255, 255))
    d = ImageDraw.Draw(img)
    d.rectangle([0, 0, 599, 299], outline=(160, 160, 160))
    colors = [(68, 114, 196), (237, 125, 49), (112, 173, 71), (255, 192, 0), (91, 155, 213)]
    for i, h in enumerate([180, 120, 220, 90, 160]):
        x = 60 + i * 100
        d.rectangle([x, 260 - h, x + 60, 260], fill=colors[i])
    d.line([40, 260, 570, 260], fill=(80, 80, 80), width=2)
    d.line([40, 30, 40, 260], fill=(80, 80, 80), width=2)
    out = io.BytesIO()
    img.save(out, "PNG", optimize=True)
    return out.getvalue()


def photo_jpg():
    img = Image.new("RGB", (480, 320))
    d = ImageDraw.Draw(img)
    for y in range(320):
        d.line([0, y, 479, y], fill=(40 + y // 4, 90 + y // 5, 160 - y // 6))
    d.ellipse([300, 40, 380, 120], fill=(250, 220, 120))
    d.polygon([(0, 320), (160, 150), (300, 320)], fill=(50, 80, 60))
    d.polygon([(180, 320), (330, 190), (480, 320)], fill=(70, 100, 70))
    out = io.BytesIO()
    img.save(out, "JPEG", quality=80)
    return out.getvalue()


def logo_png():
    img = Image.new("RGB", (200, 200), (255, 255, 255))
    d = ImageDraw.Draw(img)
    d.ellipse([10, 10, 190, 190], fill=(21, 96, 130))
    d.rectangle([70, 60, 130, 140], fill=(255, 255, 255))
    out = io.BytesIO()
    img.save(out, "PNG", optimize=True)
    return out.getvalue()


EMU_PER_INCH = 914400
_drawing_id = [100]


def next_drawing_id():
    _drawing_id[0] += 1
    return _drawing_id[0]


def image_rid(doc, data):
    rid, _ = doc.part.get_or_add_image(io.BytesIO(data))
    return rid


def pic_graphic(rid, cx, cy, n, descr):
    return (
        f'<a:graphic><a:graphicData uri="{NS["pic"]}"><pic:pic><pic:nvPicPr><pic:cNvPr id="{n}" name="Picture {n}" descr="{esc(descr)}"/>'
        f'<pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="{rid}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>'
        f'<pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom>'
        f"</pic:spPr></pic:pic></a:graphicData></a:graphic>"
    )


def inline_picture(doc, data, width_in, height_in, descr="A made-up picture"):
    rid = image_rid(doc, data)
    cx, cy = int(width_in * EMU_PER_INCH), int(height_in * EMU_PER_INCH)
    n = next_drawing_id()
    return (
        f'<w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx}" cy="{cy}"/>'
        f'<wp:effectExtent l="0" t="0" r="0" b="0"/><wp:docPr id="{n}" name="Picture {n}" descr="{esc(descr)}"/>'
        f'<wp:cNvGraphicFramePr><a:graphicFrameLocks noChangeAspect="1"/></wp:cNvGraphicFramePr>'
        f"{pic_graphic(rid, cx, cy, n, descr)}</wp:inline></w:drawing></w:r>"
    )


def anchor_picture(doc, data, width_in, height_in, wrap="square", h_align=None, h_offset_in=None, v_offset_in=0.0,
                   behind=False, h_from="column", v_from="paragraph", descr="A made-up floating picture"):
    rid = image_rid(doc, data)
    cx, cy = int(width_in * EMU_PER_INCH), int(height_in * EMU_PER_INCH)
    n = next_drawing_id()
    pos_h = (f"<wp:align>{h_align}</wp:align>" if h_align else f"<wp:posOffset>{int((h_offset_in or 0) * EMU_PER_INCH)}</wp:posOffset>")
    wraps = {
        "square": '<wp:wrapSquare wrapText="bothSides"/>',
        "topbottom": "<wp:wrapTopAndBottom/>",
        "none": "<wp:wrapNone/>",
        "tight": '<wp:wrapTight wrapText="bothSides"><wp:wrapPolygon edited="0"><wp:start x="0" y="0"/><wp:lineTo x="0" y="21600"/><wp:lineTo x="21600" y="21600"/><wp:lineTo x="21600" y="0"/><wp:lineTo x="0" y="0"/></wp:wrapPolygon></wp:wrapTight>',
    }
    return (
        f'<w:r><w:drawing><wp:anchor distT="0" distB="0" distL="114300" distR="114300" simplePos="0" relativeHeight="{251658240 + n}" '
        f'behindDoc="{1 if behind else 0}" locked="0" layoutInCell="1" allowOverlap="1"><wp:simplePos x="0" y="0"/>'
        f'<wp:positionH relativeFrom="{h_from}">{pos_h}</wp:positionH>'
        f'<wp:positionV relativeFrom="{v_from}"><wp:posOffset>{int(v_offset_in * EMU_PER_INCH)}</wp:posOffset></wp:positionV>'
        f'<wp:extent cx="{cx}" cy="{cy}"/><wp:effectExtent l="0" t="0" r="0" b="0"/>{wraps[wrap]}'
        f'<wp:docPr id="{n}" name="Picture {n}" descr="{esc(descr)}"/>'
        f'<wp:cNvGraphicFramePr><a:graphicFrameLocks noChangeAspect="1"/></wp:cNvGraphicFramePr>'
        f"{pic_graphic(rid, cx, cy, n, descr)}</wp:anchor></w:drawing></w:r>"
    )


def text_box(paragraphs_xml, width_in, height_in, h_align="right", v_offset_in=0.0, fill="DEEAF6", line="5B9BD5"):
    cx, cy = int(width_in * EMU_PER_INCH), int(height_in * EMU_PER_INCH)
    n = next_drawing_id()
    pt_w, pt_h = width_in * 72, height_in * 72
    return (
        '<w:r><mc:AlternateContent><mc:Choice Requires="wps"><w:drawing>'
        f'<wp:anchor distT="45720" distB="45720" distL="114300" distR="114300" simplePos="0" relativeHeight="{251658240 + n}" '
        'behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1"><wp:simplePos x="0" y="0"/>'
        f'<wp:positionH relativeFrom="column"><wp:align>{h_align}</wp:align></wp:positionH>'
        f'<wp:positionV relativeFrom="paragraph"><wp:posOffset>{int(v_offset_in * EMU_PER_INCH)}</wp:posOffset></wp:positionV>'
        f'<wp:extent cx="{cx}" cy="{cy}"/><wp:effectExtent l="0" t="0" r="0" b="0"/><wp:wrapSquare wrapText="bothSides"/>'
        f'<wp:docPr id="{n}" name="Text Box {n}"/><wp:cNvGraphicFramePr/>'
        f'<a:graphic><a:graphicData uri="{NS["wps"]}"><wps:wsp><wps:cNvSpPr txBox="1"/>'
        f'<wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom>'
        f'<a:solidFill><a:srgbClr val="{fill}"/></a:solidFill><a:ln w="9525"><a:solidFill><a:srgbClr val="{line}"/></a:solidFill></a:ln></wps:spPr>'
        f"<wps:txbx><w:txbxContent>{paragraphs_xml}</w:txbxContent></wps:txbx>"
        '<wps:bodyPr rot="0" vert="horz" wrap="square" lIns="91440" tIns="45720" rIns="91440" bIns="45720" anchor="t" anchorCtr="0"><a:noAutofit/></wps:bodyPr>'
        "</wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></mc:Choice>"
        f'<mc:Fallback><w:pict><v:shapetype id="_x0000_t202" coordsize="21600,21600" o:spt="202" path="m,l,21600r21600,l21600,xe">'
        '<v:stroke joinstyle="miter"/><v:path gradientshapeok="t" o:connecttype="rect"/></v:shapetype>'
        f'<v:shape id="Text Box {n}" o:spid="_x0000_s{1024 + n}" type="#_x0000_t202" '
        f'style="position:absolute;margin-left:0;margin-top:{v_offset_in * 72:.1f}pt;width:{pt_w:.1f}pt;height:{pt_h:.1f}pt;z-index:{n};'
        f'mso-position-horizontal:{h_align};mso-position-horizontal-relative:text;mso-position-vertical-relative:text" '
        f'fillcolor="#{fill}" strokecolor="#{line}"><v:textbox><w:txbxContent>{paragraphs_xml}</w:txbxContent></v:textbox>'
        '<w10:wrap type="square"/></v:shape></w:pict></mc:Fallback></mc:AlternateContent></w:r>'
    )


# ------------------------------------------------------ shapes and boxes ----
# DrawingML shapes (wps), groups (wpg) and older VML drawings, written the way
# Word writes them, for the floating-object files (ENG-9523).

# Declared on each group, not in NS, so the older files' parts keep their bytes.
WPG = "http://schemas.microsoft.com/office/word/2010/wordprocessingGroup"


def emu(inches):
    return int(round(inches * EMU_PER_INCH))


def srgb(hex_, *mods):
    return f'<a:srgbClr val="{hex_}">{"".join(mods)}</a:srgbClr>'


def scheme(name, *mods):
    return f'<a:schemeClr val="{name}">{"".join(mods)}</a:schemeClr>'


def cmod(name, val):
    return f'<a:{name} val="{val}"/>'


def solid(color_xml):
    return f"<a:solidFill>{color_xml}</a:solidFill>"


def gradient(stops, angle):
    gs = "".join(f'<a:gs pos="{int(pos * 1000)}">{c}</a:gs>' for pos, c in stops)
    return f'<a:gradFill flip="none" rotWithShape="1"><a:gsLst>{gs}</a:gsLst><a:lin ang="{int(angle * 60000)}" scaled="1"/></a:gradFill>'


def outline(points=None, color_xml=None, dash=None):
    if color_xml is None:
        return "<a:ln><a:noFill/></a:ln>"
    width = f' w="{int(points * 12700)}"' if points else ""
    dash_xml = f'<a:prstDash val="{dash}"/>' if dash else ""
    return f"<a:ln{width}>{solid(color_xml)}{dash_xml}</a:ln>"


def preset(name, *guides):
    av = "".join(f'<a:gd name="{n}" fmla="val {v}"/>' for n, v in guides)
    return f'<a:prstGeom prst="{name}"><a:avLst>{av}</a:avLst></a:prstGeom>'


def custom(w, h, *steps):
    """steps: ("m", x, y), ("l", x, y), ("c", x1, y1, x2, y2, x, y), ("z",) in path units."""
    out = []
    for s in steps:
        if s[0] == "m":
            out.append(f'<a:moveTo><a:pt x="{s[1]}" y="{s[2]}"/></a:moveTo>')
        elif s[0] == "l":
            out.append(f'<a:lnTo><a:pt x="{s[1]}" y="{s[2]}"/></a:lnTo>')
        elif s[0] == "c":
            out.append("<a:cubicBezTo>" + "".join(f'<a:pt x="{s[i]}" y="{s[i + 1]}"/>' for i in (1, 3, 5)) + "</a:cubicBezTo>")
        else:
            out.append("<a:close/>")
    return ('<a:custGeom><a:avLst/><a:gdLst/><a:ahLst/><a:cxnLst/><a:rect l="l" t="t" r="r" b="b"/>'
            f'<a:pathLst><a:path w="{w}" h="{h}">{"".join(out)}</a:path></a:pathLst></a:custGeom>')


def body_pr(anchor="t", insets=(91440, 45720, 91440, 45720), fit=False):
    l, t, r_, b = insets
    fit_xml = "<a:spAutoFit/>" if fit else "<a:noAutofit/>"
    return (f'<wps:bodyPr rot="0" spcFirstLastPara="0" vertOverflow="overflow" horzOverflow="overflow" vert="horz" wrap="square" '
            f'lIns="{l}" tIns="{t}" rIns="{r_}" bIns="{b}" numCol="1" spcCol="0" rtlCol="0" anchor="{anchor}" anchorCtr="0">'
            f"<a:prstTxWarp prst=\"textNoShape\"><a:avLst/></a:prstTxWarp>{fit_xml}</wps:bodyPr>")


def wsp(cx, cy, geometry, fill="<a:noFill/>", line=None, text=None, anchor="t", insets=(91440, 45720, 91440, 45720),
        fit=False, off=(0, 0), rot=0, flip_h=False, style=None, in_group=None):
    """A wps:wsp shape; text is WordprocessingML paragraphs for a text box."""
    nv = f'<wps:cNvPr id="{in_group}" name="Shape {in_group}"/>' if in_group else ""
    nv += '<wps:cNvSpPr txBox="1"/>' if text is not None else "<wps:cNvSpPr/>"
    rot_xml = f' rot="{int(rot * 60000)}"' if rot else ""
    flip = ' flipH="1"' if flip_h else ""
    line_xml = outline() if line is None else line
    sp = (f'<wps:spPr><a:xfrm{rot_xml}{flip}><a:off x="{off[0]}" y="{off[1]}"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm>'
          f"{geometry}{fill}{line_xml}</wps:spPr>")
    txbx = f"<wps:txbx><w:txbxContent>{text}</w:txbxContent></wps:txbx>" if text is not None else ""
    return f"<wps:wsp>{nv}{sp}{style or ''}{txbx}{body_pr(anchor, insets, fit)}</wps:wsp>"


def shape_style(fill_idx, fill_color, line_idx, line_color):
    """A wps:style: the theme's fill and line by index, as Word's default shape has it."""
    return (f'<wps:style><a:lnRef idx="{line_idx}">{line_color}</a:lnRef><a:fillRef idx="{fill_idx}">{fill_color}</a:fillRef>'
            f'<a:effectRef idx="0">{scheme("accent1")}</a:effectRef><a:fontRef idx="minor">{scheme("lt1")}</a:fontRef></wps:style>')


def group(cx, cy, children, ch=None):
    chx, chy = ch or (cx, cy)
    return (f'<wpg:wgp xmlns:wpg="{WPG}"><wpg:cNvGrpSpPr/><wpg:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/>'
            f'<a:chOff x="0" y="0"/><a:chExt cx="{chx}" cy="{chy}"/></a:xfrm></wpg:grpSpPr>{"".join(children)}</wpg:wgp>')


def graphic(kind, inner):
    uri = NS["wps"] if kind == "wps" else WPG
    return f'<a:graphic><a:graphicData uri="{uri}">{inner}</a:graphicData></a:graphic>'


WRAPS = {
    "square": '<wp:wrapSquare wrapText="bothSides"/>',
    "topbottom": "<wp:wrapTopAndBottom/>",
    "none": "<wp:wrapNone/>",
}


def position(axis, place):
    """place: (relativeFrom, "align", value) or (relativeFrom, inches)."""
    tag = "positionH" if axis == "h" else "positionV"
    if place[1] == "align":
        return f'<wp:{tag} relativeFrom="{place[0]}"><wp:align>{place[2]}</wp:align></wp:{tag}>'
    return f'<wp:{tag} relativeFrom="{place[0]}"><wp:posOffset>{emu(place[1])}</wp:posOffset></wp:{tag}>'


def floating_shape(kind, inner, width_in, height_in, h, v, wrap="none", behind=False, name="Shape", size_rel=None):
    """An anchored wps shape or wpg group in a run, inside mc:AlternateContent as Word writes it."""
    cx, cy = emu(width_in), emu(height_in)
    n = next_drawing_id()
    rel = ""
    if size_rel:
        rel = (f'<wp14:sizeRelH relativeFrom="{size_rel[0]}"><wp14:pctWidth>{size_rel[1]}</wp14:pctWidth></wp14:sizeRelH>'
               f'<wp14:sizeRelV relativeFrom="{size_rel[2]}"><wp14:pctHeight>{size_rel[3]}</wp14:pctHeight></wp14:sizeRelV>')
    return (
        f'<w:r><mc:AlternateContent><mc:Choice Requires="{kind}"><w:drawing>'
        f'<wp:anchor distT="0" distB="0" distL="114300" distR="114300" simplePos="0" relativeHeight="{251658240 + n}" '
        f'behindDoc="{1 if behind else 0}" locked="0" layoutInCell="1" allowOverlap="1"><wp:simplePos x="0" y="0"/>'
        f"{position('h', h)}{position('v', v)}"
        f'<wp:extent cx="{cx}" cy="{cy}"/><wp:effectExtent l="0" t="0" r="0" b="0"/>{WRAPS[wrap]}'
        f'<wp:docPr id="{n}" name="{name} {n}"/><wp:cNvGraphicFramePr/>{graphic(kind, inner)}{rel}'
        "</wp:anchor></w:drawing></mc:Choice></mc:AlternateContent></w:r>"
    )


def inline_shape(kind, inner, width_in, height_in, name="Shape"):
    cx, cy = emu(width_in), emu(height_in)
    n = next_drawing_id()
    return (
        f'<w:r><mc:AlternateContent><mc:Choice Requires="{kind}"><w:drawing>'
        f'<wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx}" cy="{cy}"/><wp:effectExtent l="0" t="0" r="0" b="0"/>'
        f'<wp:docPr id="{n}" name="{name} {n}"/><wp:cNvGraphicFramePr/>{graphic(kind, inner)}'
        "</wp:inline></w:drawing></mc:Choice></mc:AlternateContent></w:r>"
    )


VML_TEXT_BOX_TYPE = ('<v:shapetype id="_x0000_t202" coordsize="21600,21600" o:spt="202" path="m,l,21600r21600,l21600,xe">'
                     '<v:stroke joinstyle="miter"/><v:path gradientshapeok="t" o:connecttype="rect"/></v:shapetype>')
VML_PICTURE_TYPE = ('<v:shapetype id="_x0000_t75" coordsize="21600,21600" o:spt="75" o:preferrelative="t" '
                    'path="m@4@5l@4@11@9@11@9@5xe" filled="f" stroked="f"><v:stroke joinstyle="miter"/><v:formulas>'
                    '<v:f eqn="if lineDrawn pixelLineWidth 0"/><v:f eqn="sum @0 1 0"/><v:f eqn="sum 0 0 @1"/><v:f eqn="prod @2 1 2"/>'
                    '<v:f eqn="prod @3 21600 pixelWidth"/><v:f eqn="prod @3 21600 pixelHeight"/><v:f eqn="sum @0 0 1"/>'
                    '<v:f eqn="prod @6 1 2"/><v:f eqn="prod @7 21600 pixelWidth"/><v:f eqn="sum @8 21600 0"/>'
                    '<v:f eqn="prod @7 21600 pixelHeight"/><v:f eqn="sum @10 21600 0"/></v:formulas>'
                    '<v:path o:extrusionok="f" gradientshapeok="t" o:connecttype="rect"/><o:lock v:ext="edit" aspectratio="t"/></v:shapetype>')


def vml_text_box(paragraphs_xml, width_pt, height_pt, style_extra, fill, line, weight="1pt"):
    """A text box as Word 2007 writes it: VML only, with no DrawingML copy."""
    n = next_drawing_id()
    return (
        f'<w:r><w:pict>{VML_TEXT_BOX_TYPE}<v:shape id="Text Box {n}" o:spid="_x0000_s{1024 + n}" type="#_x0000_t202" '
        f'style="position:absolute;width:{width_pt}pt;height:{height_pt}pt;z-index:{n};{style_extra}" '
        f'fillcolor="#{fill}" strokecolor="#{line}" strokeweight="{weight}"><v:textbox inset="7.2pt,3.6pt,7.2pt,3.6pt">'
        f"<w:txbxContent>{paragraphs_xml}</w:txbxContent></v:textbox><w10:wrap type=\"square\"/></v:shape></w:pict></w:r>"
    )


def vml_picture(doc, data, width_pt, height_pt, title):
    """A picture as older Word writes it, in VML."""
    rid = image_rid(doc, data)
    n = next_drawing_id()
    return (f'<w:r><w:pict>{VML_PICTURE_TYPE}<v:shape id="_x0000_i{1024 + n}" type="#_x0000_t75" '
            f'style="width:{width_pt}pt;height:{height_pt}pt"><v:imagedata r:id="{rid}" o:title="{esc(title)}"/></v:shape></w:pict></w:r>')


MADE_UP_CHART = "http://schemas.example.com/markie/made-up-chart"


def chart_with_fallback(doc, data, width_in, height_in, descr):
    """A chart in a chart type this file's readers may not know, with the
    picture of it the file carries for them in mc:Fallback, the way Word
    writes its newer charts. The choice names a made-up namespace, so every
    reader, Word too, takes the fallback picture."""
    rid = image_rid(doc, data)
    cx, cy = emu(width_in), emu(height_in)
    n = next_drawing_id()
    choice = (f'<w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx}" cy="{cy}"/>'
              f'<wp:effectExtent l="0" t="0" r="0" b="0"/><wp:docPr id="{n}" name="Chart {n}"/><wp:cNvGraphicFramePr/>'
              f'<a:graphic><a:graphicData uri="{MADE_UP_CHART}"><mkc:chart xmlns:mkc="{MADE_UP_CHART}" r:id="{rid}"/></a:graphicData></a:graphic>'
              "</wp:inline></w:drawing>")
    fallback = (f'<w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx}" cy="{cy}"/>'
                f'<wp:effectExtent l="0" t="0" r="0" b="0"/><wp:docPr id="{n}" name="Chart {n}" descr="{esc(descr)}"/>'
                f'<wp:cNvGraphicFramePr><a:graphicFrameLocks noChangeAspect="1"/></wp:cNvGraphicFramePr>'
                f"{pic_graphic(rid, cx, cy, n, descr)}</wp:inline></w:drawing>")
    return (f'<w:r><mc:AlternateContent xmlns:mkc="{MADE_UP_CHART}"><mc:Choice Requires="mkc">{choice}</mc:Choice>'
            f"<mc:Fallback>{fallback}</mc:Fallback></mc:AlternateContent></w:r>")


def sdt_cover(blocks_xml):
    """A cover page in a content control, as Word's Insert > Cover Page puts it."""
    return (f'<w:sdt><w:sdtPr><w:id w:val="-1500000001"/><w:docPartObj><w:docPartGallery w:val="Cover Pages"/>'
            f"<w:docPartUnique/></w:docPartObj></w:sdtPr><w:sdtContent>{blocks_xml}</w:sdtContent></w:sdt>")


# --------------------------------------------------------------- styles ----

THEME_2013 = {
    "major": "Calibri Light", "minor": "Calibri",
    "colors": {"dk1": "000000", "lt1": "FFFFFF", "dk2": "44546A", "lt2": "E7E6E6", "accent1": "4472C4", "accent2": "ED7D31",
               "accent3": "A5A5A5", "accent4": "FFC000", "accent5": "5B9BD5", "accent6": "70AD47", "hlink": "0563C1", "folHlink": "954F72"},
}
THEME_2023 = {
    "major": "Aptos Display", "minor": "Aptos",
    "colors": {"dk1": "000000", "lt1": "FFFFFF", "dk2": "0E2841", "lt2": "E8E8E8", "accent1": "156082", "accent2": "E97132",
               "accent3": "196B24", "accent4": "0F9ED5", "accent5": "A02B93", "accent6": "4EA72E", "hlink": "467886", "folHlink": "96607D"},
}


def theme_xml(theme, name):
    c = theme["colors"]

    def clr(slot):
        if slot == "dk1":
            return '<a:sysClr val="windowText" lastClr="000000"/>'
        if slot == "lt1":
            return '<a:sysClr val="window" lastClr="FFFFFF"/>'
        return f'<a:srgbClr val="{c[slot]}"/>'
    slots = ["dk1", "lt1", "dk2", "lt2", "accent1", "accent2", "accent3", "accent4", "accent5", "accent6", "hlink", "folHlink"]
    scheme = "".join(f"<a:{s}>{clr(s)}</a:{s}>" for s in slots)
    fill = ('<a:fillStyleLst><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:solidFill><a:schemeClr val="phClr"/></a:solidFill>'
            '<a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:fillStyleLst>')
    lines = ('<a:lnStyleLst><a:ln w="6350"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln><a:ln w="12700"><a:solidFill>'
             '<a:schemeClr val="phClr"/></a:solidFill></a:ln><a:ln w="19050"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln></a:lnStyleLst>')
    effects = ("<a:effectStyleLst><a:effectStyle><a:effectLst/></a:effectStyle><a:effectStyle><a:effectLst/></a:effectStyle>"
               "<a:effectStyle><a:effectLst/></a:effectStyle></a:effectStyleLst>")
    return (
        f'<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n<a:theme xmlns:a="{NS["a"]}" name="{name}"><a:themeElements>'
        f'<a:clrScheme name="{name}">{scheme}</a:clrScheme>'
        f'<a:fontScheme name="{name}"><a:majorFont><a:latin typeface="{theme["major"]}"/><a:ea typeface=""/><a:cs typeface=""/></a:majorFont>'
        f'<a:minorFont><a:latin typeface="{theme["minor"]}"/><a:ea typeface=""/><a:cs typeface=""/></a:minorFont></a:fontScheme>'
        f'<a:fmtScheme name="{name}">{fill}{lines}{effects}{fill.replace("fillStyleLst", "bgFillStyleLst")}</a:fmtScheme>'
        "</a:themeElements><a:objectDefaults/><a:extraClrSchemeLst/></a:theme>"
    )


def style(kind, sid, name, ppr_xml="", rpr_xml="", based=None, nxt=None, link=None, default=False, extra="", ui=None):
    head = f'<w:style w:type="{kind}"' + (' w:default="1"' if default else "") + f' w:styleId="{sid}"><w:name w:val="{name}"/>'
    if based:
        head += f'<w:basedOn w:val="{based}"/>'
    if nxt:
        head += f'<w:next w:val="{nxt}"/>'
    if link:
        head += f'<w:link w:val="{link}"/>'
    if ui is not None:
        head += f'<w:uiPriority w:val="{ui}"/>'
    return head + "<w:qFormat/>" + ppr_xml + rpr_xml + extra + "</w:style>"


MAJOR = '<w:rFonts w:asciiTheme="majorHAnsi" w:eastAsiaTheme="majorEastAsia" w:hAnsiTheme="majorHAnsi" w:cstheme="majorBidi"/>'


def styles_xml(variant):
    """Word's default style sets, written from their published values:
    2013 is Office 2013-2022 (Calibri Light and Calibri), 2023 is Office 2023+
    (Aptos Display and Aptos)."""
    if variant == "2013":
        defaults_r, defaults_p = size(11), spacing(after=160, line=259, rule="auto")
        h = [(16, "2F5496", 240, 0), (13, "2F5496", 40, 0), (12, "1F3763", 40, 0)]
        title = ppr(spacing(after=0, line=240, rule="auto"), "<w:contextualSpacing/>") + rpr(MAJOR, '<w:spacing w:val="-10"/>', '<w:kern w:val="28"/>', size(28))
        accent, text_tint = "4472C4", "404040"
    else:
        defaults_r, defaults_p = size(12) + '<w:kern w:val="2"/>', spacing(after=160, line=278, rule="auto")
        h = [(20, "0F4761", 360, 80), (16, "0F4761", 160, 80), (14, "0F4761", 160, 80)]
        title = ppr(spacing(after=80, line=240, rule="auto"), "<w:contextualSpacing/>") + rpr(MAJOR, '<w:spacing w:val="-10"/>', '<w:kern w:val="28"/>', size(28))
        accent, text_tint = "156082", "404040"
    defaults_r = ('<w:rFonts w:asciiTheme="minorHAnsi" w:eastAsiaTheme="minorEastAsia" w:hAnsiTheme="minorHAnsi" w:cstheme="minorBidi"/>'
                  + defaults_r.replace('<w:kern w:val="2"/>', "") + ('<w:kern w:val="2"/>' if variant == "2023" else "")
                  + '<w:lang w:val="en-US" w:eastAsia="en-US" w:bidi="ar-SA"/>')
    # rPr children must be in schema order: rFonts, kern, sz, szCs, lang.
    defaults_r = rpr(*re.findall(r"<w:[^>]+/>", defaults_r))
    out = [f'<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n<w:styles xmlns:w="{W}">'
           f"<w:docDefaults><w:rPrDefault>{defaults_r}</w:rPrDefault><w:pPrDefault>{ppr(defaults_p)}</w:pPrDefault></w:docDefaults>"]
    out.append(style("paragraph", "Normal", "Normal", default=True, ui=0))
    out.append(style("character", "DefaultParagraphFont", "Default Paragraph Font", default=True, ui=1))
    out.append(style("table", "TableNormal", "Normal Table", default=True, ui=99,
                     extra='<w:tblPr><w:tblInd w:w="0" w:type="dxa"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/>'
                           '<w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr>'))
    out.append(style("numbering", "NoList", "No List", default=True, ui=99))
    for n, (pts, col, before, after) in enumerate(h, start=1):
        out.append(style("paragraph", f"Heading{n}", f"heading {n}", based="Normal", nxt="Normal", ui=9,
                         ppr_xml=ppr("<w:keepNext/>", "<w:keepLines/>", spacing(before=before, after=after), f'<w:outlineLvl w:val="{n - 1}"/>'),
                         rpr_xml=rpr(MAJOR, color(col), size(pts))))
    out.append(style("paragraph", "Title", "Title", based="Normal", nxt="Normal", ui=10, ppr_xml=title.split("<w:rPr>")[0],
                     rpr_xml="<w:rPr>" + title.split("<w:rPr>")[1]))
    out.append(style("paragraph", "Subtitle", "Subtitle", based="Normal", nxt="Normal", ui=11,
                     ppr_xml=ppr(spacing(after=160)),
                     rpr_xml=rpr(color("5A5A5A"), '<w:spacing w:val="15"/>', size(11 if variant == "2013" else 14))))
    out.append(style("paragraph", "Quote", "Quote", based="Normal", nxt="Normal", ui=29,
                     ppr_xml=ppr(spacing(before=200, after=160), ind(left=864, right=864), jc("center")),
                     rpr_xml=rpr(I, '<w:iCs/>', color(text_tint))))
    out.append(style("paragraph", "IntenseQuote", "Intense Quote", based="Normal", nxt="Normal", ui=30,
                     ppr_xml=ppr(pbdr(border("top", sz=4, space=10, color=accent), border("bottom", sz=4, space=10, color=accent)),
                                 spacing(before=360, after=360), ind(left=864, right=864), jc("center")),
                     rpr_xml=rpr(I, '<w:iCs/>', color(accent))))
    out.append(style("paragraph", "ListParagraph", "List Paragraph", based="Normal", ui=34,
                     ppr_xml=ppr(ind(left=720), "<w:contextualSpacing/>")))
    out.append(style("character", "Strong", "Strong", based="DefaultParagraphFont", ui=22, rpr_xml=rpr(B, "<w:bCs/>")))
    out.append(style("character", "Emphasis", "Emphasis", based="DefaultParagraphFont", ui=20, rpr_xml=rpr(I, "<w:iCs/>")))
    out.append(style("character", "Hyperlink", "Hyperlink", based="DefaultParagraphFont", ui=99,
                     rpr_xml=rpr('<w:color w:val="0563C1" w:themeColor="hyperlink"/>', '<w:u w:val="single"/>')))
    out.append(style("table", "TableGrid", "Table Grid", based="TableNormal", ui=39,
                     ppr_xml=ppr(spacing(after=0, line=240, rule="auto")),
                     extra=f"<w:tblPr><w:tblBorders>{all_borders(color='auto')}</w:tblBorders></w:tblPr>"))
    out.append(style("table", "GridTable4-Accent1", "Grid Table 4 Accent 1", based="TableNormal", ui=49,
                     ppr_xml=ppr(spacing(after=0, line=240, rule="auto")),
                     extra=(f"<w:tblPr><w:tblStyleRowBandSize w:val=\"1\"/><w:tblStyleColBandSize w:val=\"1\"/>"
                            f"<w:tblBorders>{all_borders(color='8EAADB' if variant == '2013' else '45B0E1')}</w:tblBorders></w:tblPr>"
                            f'<w:tblStylePr w:type="firstRow"><w:rPr><w:b/><w:bCs/><w:color w:val="FFFFFF"/></w:rPr>'
                            f"<w:tblPr/><w:tcPr><w:tcBorders>{all_borders(color=accent, inside=False)}</w:tcBorders>{shd(accent)}</w:tcPr></w:tblStylePr>"
                            f'<w:tblStylePr w:type="lastRow"><w:rPr><w:b/><w:bCs/></w:rPr><w:tblPr/><w:tcPr><w:tcBorders>'
                            f'<w:top w:val="double" w:sz="4" w:space="0" w:color="{accent}"/></w:tcBorders></w:tcPr></w:tblStylePr>'
                            f'<w:tblStylePr w:type="firstCol"><w:rPr><w:b/><w:bCs/></w:rPr></w:tblStylePr>'
                            f'<w:tblStylePr w:type="band1Horz"><w:tblPr/><w:tcPr>{shd("D9E2F3" if variant == "2013" else "C1E4F5")}</w:tcPr></w:tblStylePr>')))
    for n in (1, 2, 3):
        out.append(style("paragraph", f"TOC{n}", f"toc {n}", based="Normal", nxt="Normal", ui=39,
                         ppr_xml=ppr(spacing(after=100), ind(left=220 * (n - 1)) if n > 1 else "")))
    out.append(style("paragraph", "TOCHeading", "TOC Heading", based="Heading1", nxt="Normal", ui=39,
                     ppr_xml=ppr('<w:outlineLvl w:val="9"/>')))
    out.append(style("paragraph", "Caption", "caption", based="Normal", nxt="Normal", ui=35,
                     ppr_xml=ppr(spacing(after=200, line=240, rule="auto")), rpr_xml=rpr(I, "<w:iCs/>", color("44546A"), size(9))))
    out.append(style("paragraph", "FootnoteText", "footnote text", based="Normal", ui=99,
                     ppr_xml=ppr(spacing(after=0, line=240, rule="auto")), rpr_xml=rpr(size(10))))
    out.append(style("character", "FootnoteReference", "footnote reference", based="DefaultParagraphFont", ui=99,
                     rpr_xml=rpr('<w:vertAlign w:val="superscript"/>')))
    out.append(style("paragraph", "Header", "header", based="Normal", ui=99,
                     ppr_xml=ppr(tabs(("center", 4680, None), ("right", 9360, None)), spacing(after=0, line=240, rule="auto"))))
    out.append(style("paragraph", "Footer", "footer", based="Normal", ui=99,
                     ppr_xml=ppr(tabs(("center", 4680, None), ("right", 9360, None)), spacing(after=0, line=240, rule="auto"))))
    out.append("</w:styles>")
    return "".join(out)


# --------------------------------------------------------------- numbering ----

def numbering_xml(definitions):
    """definitions: list of (abstract id, [levels]) where a level is
    (fmt, text, start, left, hanging, font or None, restart or None)."""
    abstract = []
    for aid, levels in definitions:
        lvls = []
        for n, (fmt, text, start, left, hanging, face, extra) in enumerate(levels):
            rpr_xml = f'<w:rPr><w:rFonts w:ascii="{face}" w:hAnsi="{face}" w:hint="default"/></w:rPr>' if face else ""
            lvls.append(
                f'<w:lvl w:ilvl="{n}"><w:start w:val="{start}"/><w:numFmt w:val="{fmt}"/>{extra or ""}<w:lvlText w:val="{esc(text)}"/>'
                f'<w:lvlJc w:val="left"/><w:pPr><w:ind w:left="{left}" w:hanging="{hanging}"/></w:pPr>{rpr_xml}</w:lvl>'
            )
        abstract.append(f'<w:abstractNum w:abstractNumId="{aid}"><w:multiLevelType w:val="hybridMultilevel"/>{"".join(lvls)}</w:abstractNum>')
    nums = "".join(f'<w:num w:numId="{aid + 1}"><w:abstractNumId w:val="{aid}"/></w:num>' for aid, _ in definitions)
    return f'<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n<w:numbering xmlns:w="{W}">{"".join(abstract)}{nums}</w:numbering>'


def nine(fmt_text, base_left=720, step=360, hanging=360, face=None):
    """Nine levels from a function of the level number."""
    return [(*fmt_text(n), 1, base_left + step * n, hanging, face, None) for n in range(9)]


# --------------------------------------------------------------- package ----

class Doc:
    """A python-docx package whose body, styles and parts are written by hand."""

    def __init__(self, styles="2010"):
        self.doc = Document()
        self.styles = styles
        body = self.doc.element.body
        for child in list(body):
            body.remove(child)
        self.body = body
        self.parts = {}
        self.numbering = None
        self.footnotes = []
        self.endnotes = []
        self.settings_extra = ""
        self.even_and_odd = False
        self.page_color = None
        self.final_sect = sect()

    def add(self, *xml):
        for chunk in xml:
            wrapper = etree.fromstring(f"<w:wrap {DECL}>{chunk}</w:wrap>")
            for el in list(wrapper):
                self.body.append(el)

    def set_section(self, sect_xml):
        self.final_sect = sect_xml

    def picture(self, data, w, h, descr="A made-up picture"):
        return inline_picture(self.doc, data, w, h, descr)

    def floating(self, data, w, h, **kw):
        return anchor_picture(self.doc, data, w, h, **kw)

    def header_footer(self, kind, paragraphs_xml, which="default"):
        """Adds a header or footer part and returns its sectPr reference."""
        from docx.opc.constants import CONTENT_TYPE as CT
        n = len([k for k in self.parts if k.startswith(f"/word/{kind}")]) + 1
        name = f"/word/{kind}{n}.xml"
        root = "hdr" if kind == "header" else "ftr"
        xml = f'<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n<w:{root} {DECL}>{paragraphs_xml}</w:{root}>'
        ct = CT.WML_HEADER if kind == "header" else CT.WML_FOOTER
        part = Part(PackURI(name), ct, xml.encode(), self.doc.part.package)
        rid = self.doc.part.relate_to(part, RT.HEADER if kind == "header" else RT.FOOTER)
        self.parts[name] = part
        return f'<w:{kind}Reference w:type="{which}" r:id="{rid}"/>'

    def footnote(self, text):
        n = len(self.footnotes) + 1
        self.footnotes.append(text)
        return (f'<w:r><w:rPr><w:rStyle w:val="FootnoteReference"/></w:rPr><w:footnoteReference w:id="{n}"/></w:r>')

    def endnote(self, text):
        n = len(self.endnotes) + 1
        self.endnotes.append(text)
        return (f'<w:r><w:rPr><w:rStyle w:val="EndnoteReference"/></w:rPr><w:endnoteReference w:id="{n}"/></w:r>')

    def save(self, path):
        from docx.opc.constants import CONTENT_TYPE as CT
        self.add(self.final_sect)
        if self.page_color:
            # w:background is the document's first child, before the body.
            self.doc.element.insert(0, etree.fromstring(f'<w:background {DECL} w:color="{self.page_color}"/>'))
        if self.footnotes:
            notes = [
                '<w:footnote w:type="separator" w:id="-1"><w:p><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:r><w:separator/></w:r></w:p></w:footnote>',
                '<w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>',
            ]
            for n, text in enumerate(self.footnotes, start=1):
                notes.append(
                    f'<w:footnote w:id="{n}"><w:p><w:pPr><w:pStyle w:val="FootnoteText"/></w:pPr>'
                    f'<w:r><w:rPr><w:rStyle w:val="FootnoteReference"/></w:rPr><w:footnoteRef/></w:r>{r(" " + text)}</w:p></w:footnote>'
                )
            xml = f'<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n<w:footnotes {DECL}>{"".join(notes)}</w:footnotes>'
            part = Part(PackURI("/word/footnotes.xml"), CT.WML_FOOTNOTES, xml.encode(), self.doc.part.package)
            self.doc.part.relate_to(part, RT.FOOTNOTES)
            self.settings_extra += '<w:footnotePr><w:footnote w:id="-1"/><w:footnote w:id="0"/></w:footnotePr>'
        if self.endnotes:
            notes = [
                '<w:endnote w:type="separator" w:id="-1"><w:p><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:r><w:separator/></w:r></w:p></w:endnote>',
                '<w:endnote w:type="continuationSeparator" w:id="0"><w:p><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:r><w:continuationSeparator/></w:r></w:p></w:endnote>',
            ]
            for n, text in enumerate(self.endnotes, start=1):
                notes.append(
                    f'<w:endnote w:id="{n}"><w:p><w:pPr><w:pStyle w:val="EndnoteText"/></w:pPr>'
                    f'<w:r><w:rPr><w:rStyle w:val="EndnoteReference"/></w:rPr><w:endnoteRef/></w:r>{r(" " + text)}</w:p></w:endnote>'
                )
            xml = f'<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n<w:endnotes {DECL}>{"".join(notes)}</w:endnotes>'
            part = Part(PackURI("/word/endnotes.xml"), CT.WML_ENDNOTES, xml.encode(), self.doc.part.package)
            self.doc.part.relate_to(part, RT.ENDNOTES)
            self.settings_extra += '<w:endnotePr><w:endnote w:id="-1"/><w:endnote w:id="0"/></w:endnotePr>'
        buffer = io.BytesIO()
        self.doc.save(buffer)
        write_clean(buffer.getvalue(), path, self)


def write_clean(data, path, d):
    """Drops the template's leftovers (thumbnail, stylesWithEffects, custom
    XML), swaps in the chosen style set, numbering and settings, and writes a
    deterministic zip."""
    src = zipfile.ZipFile(io.BytesIO(data))
    drop = {"docProps/thumbnail.jpeg", "word/stylesWithEffects.xml", "customXml/item1.xml", "customXml/itemProps1.xml",
            "customXml/_rels/item1.xml.rels"}
    files = {}
    for name in src.namelist():
        if name in drop:
            continue
        files[name] = src.read(name)

    def edit(name, fn):
        files[name] = fn(files[name].decode()).encode()

    def drop_rel(text):
        return re.sub(r'<Relationship [^>]*Target="[^"]*(thumbnail\.jpeg|stylesWithEffects\.xml|customXml/item1\.xml)"[^>]*/>', "", text)
    edit("_rels/.rels", drop_rel)
    edit("word/_rels/document.xml.rels", drop_rel)
    edit("[Content_Types].xml", lambda t: re.sub(r'<Override PartName="/(docProps/thumbnail\.jpeg|word/stylesWithEffects\.xml|customXml/itemProps1\.xml)"[^>]*/>', "", t))
    edit("[Content_Types].xml", lambda t: t.replace('<Default Extension="jpeg" ContentType="image/jpeg"/>', "") if not any(
        n.endswith((".jpeg", ".jpg")) for n in files if n.startswith("word/media")) else t)
    if d.styles in ("2013", "2023"):
        files["word/styles.xml"] = styles_xml(d.styles).encode()
        files["word/theme/theme1.xml"] = theme_xml(THEME_2013 if d.styles == "2013" else THEME_2023, "Office Theme").encode()
    elif d.styles == "none":
        files.pop("word/styles.xml", None)
        edit("word/_rels/document.xml.rels", lambda t: re.sub(r'<Relationship [^>]*Target="styles\.xml"[^>]*/>', "", t))
        edit("[Content_Types].xml", lambda t: re.sub(r'<Override PartName="/word/styles\.xml"[^>]*/>', "", t))
    if d.numbering:
        files["word/numbering.xml"] = d.numbering.encode()
    if d.settings_extra:
        # footnotePr sits just before compat in CT_Settings.
        edit("word/settings.xml", lambda t: t.replace("<w:compat>", d.settings_extra + "<w:compat>", 1))
    if d.page_color:
        # displayBackgroundShape follows zoom in CT_Settings.
        edit("word/settings.xml", lambda t: t.replace('<w:zoom w:val="bestFit"/>', '<w:zoom w:val="bestFit"/><w:displayBackgroundShape/>', 1))
    if d.even_and_odd:
        # evenAndOddHeaders follows defaultTabStop in CT_Settings.
        edit("word/settings.xml", lambda t: t.replace('<w:defaultTabStop w:val="720"/>', '<w:defaultTabStop w:val="720"/><w:evenAndOddHeaders/>', 1))
    edit("docProps/core.xml", lambda t: re.sub(r"<dcterms:(created|modified)[^>]*>[^<]*</dcterms:\1>",
                                                lambda m: f'<dcterms:{m.group(1)} xsi:type="dcterms:W3CDTF">2026-12-15T00:00:00Z</dcterms:{m.group(1)}>', t))
    out = io.BytesIO()
    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
        for name in sorted(files, key=lambda n: (n != "[Content_Types].xml", n)):
            info = zipfile.ZipInfo(name, date_time=(2026, 12, 15, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            z.writestr(info, files[name])
    Path(path).write_bytes(out.getvalue())


# ---------------------------------------------------------------- corpus ----

CHART, PHOTO, LOGO = chart_png(), photo_jpg(), logo_png()


def styles_sampler(d, title):
    """The same text under any style set: what a reader sees first."""
    d.add(
        p("Spring Market Plan", style="Title"),
        p("A made-up report for the harbor committee", style="Subtitle"),
        p("Overview", style="Heading1"),
        p(prose(3)),
        p(prose(2, 3)),
        p("Stalls and lanes", style="Heading2"),
        p([r("Body text with "), r("bold", B), r(", "), r("italic", I), r(", a "), r("Strong", '<w:rStyle w:val="Strong"/>'),
           r(" character style and an "), r("Emphasis", '<w:rStyle w:val="Emphasis"/>'), r(" one. "), r(prose(1, 5))]),
        p("The bakery stays by the north gate.", style="Quote"),
        p("Lighting", style="Heading3"),
        p(prose(2, 6)),
        p("Every lane needs a light by the end of March.", style="IntenseQuote"),
        p(prose(2, 8)),
    )


def build(out):
    out.mkdir(parents=True, exist_ok=True)
    files = {}

    # 01: Word's three default style sets and a package with no styles at all.
    for variant, name, what in (
        ("2010", "01a-styles-word2010.docx", "Office 2007 and 2010 defaults: Calibri body, Cambria headings, 10 pt after, line 1.15."),
        ("2013", "01b-styles-word2013.docx", "Office 2013 to 2022 defaults: Calibri 11, Calibri Light headings, 8 pt after, line 1.08."),
        ("2023", "01c-styles-word2023.docx", "Office 2023 defaults: Aptos 12, Aptos Display headings, 8 pt after, line 1.16."),
    ):
        d = Doc(styles=variant)
        styles_sampler(d, what)
        files[name] = d
    d = Doc(styles="none")
    d.add(p("No styles part: Word draws Times New Roman 10 pt, single spacing, no space after."),
          p("Heading 1 with no style definition", style="Heading1"), p(prose(3)), p(prose(2, 4)))
    files["01d-no-styles-part.docx"] = d

    # 02: basedOn chains, toggles and character styles.
    d = Doc(styles="2013")
    d.add(label("02: basedOn chains. Each style adds one thing to the one above it."),
          p("Body A (Normal + Georgia 12)", style="BodyA"),
          p("Body B (Body A + blue + 1 cm indent)", style="BodyB"),
          p("Body C (Body B + bold + 24 pt before)", style="BodyC"),
          p("Body D (Body C + bold again: the toggle turns bold off)", style="BodyD"),
          p([r("Direct formatting wins: "), r("red 14 pt", color("C00000"), size(14)), r(" then a "),
             r("character style", '<w:rStyle w:val="Accent"/>'), r(" then the same style with direct italics off ",
                                                                      '<w:rStyle w:val="Accent"/>', '<w:i w:val="0"/>')], style="BodyB"),
          p(prose(3), style="BodyA"))
    d.extra_styles = (
        style("paragraph", "BodyA", "Body A", based="Normal", rpr_xml=rpr(font("Georgia"), size(12)))
        + style("paragraph", "BodyB", "Body B", based="BodyA", ppr_xml=ppr(ind(left=567)), rpr_xml=rpr(color("1F4E79")))
        + style("paragraph", "BodyC", "Body C", based="BodyB", ppr_xml=ppr(spacing(before=480)), rpr_xml=rpr(B))
        + style("paragraph", "BodyD", "Body D", based="BodyC", rpr_xml=rpr(B))
        + style("character", "Accent", "Accent", based="DefaultParagraphFont", rpr_xml=rpr(I, color("C55A11"), '<w:u w:val="dotted"/>')))
    files["02-basedon-chains.docx"] = d

    # 03: fonts and fallback.
    d = Doc(styles="2013")
    d.add(label("03: fonts. Each line names its font; a missing font falls back by its font table entry."))
    for face in ["Calibri", "Calibri Light", "Cambria", "Aptos", "Aptos Display", "Arial", "Times New Roman", "Courier New",
                 "Georgia", "Verdana", "Garamond", "Segoe UI", "Helvetica", "Century Gothic", "Nonexistent Sans"]:
        d.add(p(r(f"{face}: The quick brown fox jumps over the lazy dog 0123456789", font(face))))
    d.add(p([r("Theme minor (body) font, then "), r("theme major (headings) font", MAJOR)]))
    for pts in (8, 10, 11, 12, 14, 18, 24, 36):
        d.add(p(r(f"{pts} pt Calibri sample", font("Calibri"), size(pts))))
    files["03-fonts.docx"] = d

    # 04: run looks.
    d = Doc(styles="2013")
    d.add(label("04: run looks."),
          p([r("Strikethrough", "<w:strike/>"), r(" and "), r("double strikethrough", "<w:dstrike/>"), r(".")]),
          p([r("Highlight: "), r("yellow", '<w:highlight w:val="yellow"/>'), r(" "), r("green", '<w:highlight w:val="green"/>'), r(" "),
             r("cyan", '<w:highlight w:val="cyan"/>'), r(" "), r("light gray", '<w:highlight w:val="lightGray"/>'), r(" and run shading "),
             r("D9E2F3 fill", shd("D9E2F3")), r(".")]),
          p([r("Water is H"), r("2", '<w:vertAlign w:val="subscript"/>'), r("O and E = mc"), r("2", '<w:vertAlign w:val="superscript"/>'),
             r("; raised "), r("6 pt", '<w:position w:val="12"/>'), r(" and lowered "), r("4 pt", '<w:position w:val="-8"/>'), r(".")]),
          p([r("Small Caps Text", "<w:smallCaps/>"), r(" and "), r("all caps text", "<w:caps/>"), r(".")]),
          p([r("Expanded by 3 pt", '<w:spacing w:val="60"/>'), r(", "), r("condensed by 1 pt", '<w:spacing w:val="-20"/>'), r(", "),
             r("scaled to 150%", '<w:w w:val="150"/>'), r(" and "), r("scaled to 66%", '<w:w w:val="66"/>'), r(".")]),
          p([r("Underlines: "), r("single", '<w:u w:val="single"/>'), r(" "), r("double", '<w:u w:val="double"/>'), r(" "),
             r("thick", '<w:u w:val="thick"/>'), r(" "), r("dotted", '<w:u w:val="dotted"/>'), r(" "), r("dash", '<w:u w:val="dash"/>'), r(" "),
             r("wave", '<w:u w:val="wave"/>'), r(" "), r("words only", '<w:u w:val="words"/>'), r(" "),
             r("red single", '<w:u w:val="single" w:color="FF0000"/>'), r(".")]),
          p([r("Hidden text follows:"), r(" THIS SHOULD NOT SHOW", "<w:vanish/>"), r(" and is gone.")]),
          p([r("Colors: "), r("accent1 ", '<w:color w:val="4472C4" w:themeColor="accent1"/>'),
             r("accent2 darker 25% ", '<w:color w:val="C45911" w:themeColor="accent2" w:themeShade="BF"/>'),
             r("accent6 lighter 40% ", '<w:color w:val="A8D08D" w:themeColor="accent6" w:themeTint="99"/>'),
             r("white on dark shading", color("FFFFFF"), shd("2F5496"))]),
          p([r("Bold "), r("and", B), r(" italic "), r("together", B, I), r(", outline ", ), r("Outline", "<w:outline/>"),
             r(", emboss "), r("Emboss", "<w:emboss/>"), r(".")]),
          p(prose(2)))
    files["04-run-looks.docx"] = d

    # 05: paragraph indents and alignment.
    d = Doc(styles="2013")
    d.add(label("05: indents and alignment."),
          p(prose(2), ind(left=720)),
          p(prose(2, 2), ind(left=720, right=1440)),
          p(prose(2, 4), ind(first=720)),
          p("Hanging indent: " + prose(2, 6), ind(left=1440, hanging=1440)),
          p(prose(1, 1), jc("center")),
          p(prose(1, 2), jc("right")),
          p(prose(3, 3), jc("both")),
          p(prose(1, 7), jc("distribute")),
          p(prose(2, 8), ind(left=-360, right=-360)))
    files["05-indents-alignment.docx"] = d

    # 06: tabs.
    d = Doc(styles="2013")
    d.add(label("06: tabs. Default stops every 0.5 inch, then custom stops with leaders."),
          p("A\tB\tC\tD\tE\tF"),
          p("Left\tCenter\tRight\tDecimal 12.50", tabs(("left", 1440, None), ("center", 4680, None), ("right", 7200, None), ("decimal", 8640, None))),
          p("Item\tPrice", tabs(("right", 9360, "dot"))),
          p("Introduction\t1", tabs(("right", 9360, "dot"))),
          p("Chapter One: The Harbor\t12", tabs(("right", 9360, "hyphen"))),
          p("Signature\t", tabs(("right", 9360, "underscore"))),
          p("Name:\tJordan Reyes\tDate:\t12 March", tabs(("left", 1440, None), ("left", 5760, None), ("left", 6840, None))),
          p("A line\nbroken by a soft line break\nand another."),
          p("2025\tJoined the harbor committee and ran the spring market.", tabs(("left", 1080, None)), ind(left=1080, hanging=1080)))
    files["06-tabs-breaks.docx"] = d

    # 07: line spacing rules.
    d = Doc(styles="2013")
    d.add(label("07: line spacing. Auto multiples, exact and at-least heights, and contextual spacing."))
    for line, rule, what in ((240, "auto", "single"), (276, "auto", "1.15"), (360, "auto", "1.5"), (480, "auto", "double"),
                             (240, "exact", "exactly 12 pt"), (360, "exact", "exactly 18 pt"), (480, "atLeast", "at least 24 pt")):
        d.add(p([r(f"{what}: ", B), r(prose(2))], spacing(after=120, line=line, rule=rule)))
    d.add(p("Space before 24 pt and after 0.", spacing(before=480, after=0)),
          p("Space before 0 and after 24 pt.", spacing(before=0, after=480)),
          p("List Paragraph with contextual spacing, one.", style="ListParagraph"),
          p("List Paragraph with contextual spacing, two.", style="ListParagraph"),
          p("List Paragraph with contextual spacing, three.", style="ListParagraph"))
    files["07-line-spacing.docx"] = d

    # 08: paragraph borders and shading.
    d = Doc(styles="2013")
    d.add(label("08: paragraph borders and shading."),
          p("A boxed paragraph with 4 pt padding. " + prose(1),
            pbdr(border("top", sz=8, space=4, color="4472C4"), border("left", sz=8, space=4, color="4472C4"),
                 border("bottom", sz=8, space=4, color="4472C4"), border("right", sz=8, space=4, color="4472C4"))),
          p("A shaded callout. " + prose(1, 2), shd("FFF2CC"), ind(left=360, right=360)),
          p("A rule under a resume heading", pbdr(border("bottom", sz=6, space=1, color="auto")), spacing(after=120)),
          p("A thick left bar, like a pull quote. " + prose(1, 4), pbdr(border("left", sz=24, space=8, color="ED7D31")), ind(left=360)),
          p("Two bordered paragraphs share one box with a line between them.",
            pbdr(border("top"), border("left"), border("bottom"), border("right"), border("between"))),
          p("The second paragraph of the shared box.",
            pbdr(border("top"), border("left"), border("bottom"), border("right"), border("between"))),
          p("Double and dotted: " + prose(1, 6), pbdr(border("top", val="double", sz=6), border("bottom", val="dotted", sz=6))),
          p(r("Dark shading with white text.", color("FFFFFF")), shd("1F3864")),
          p(prose(2, 7)))
    files["08-borders-shading.docx"] = d

    # 09: numbering.
    defs = [
        (0, nine(lambda n: (["decimal", "lowerLetter", "lowerRoman"][n % 3], f"%{n + 1}."))),
        (1, nine(lambda n: ("bullet", ["•", "o", "▪"][n % 3]), face=None)),
        (2, nine(lambda n: ("decimal", ".".join(f"%{k + 1}" for k in range(n + 1)) + "."), step=0, base_left=432, hanging=432)),
        (3, nine(lambda n: ("upperRoman", f"Article %{n + 1}."), hanging=1080, base_left=1080)),
        (4, nine(lambda n: ("lowerLetter", f"(%{n + 1})"))),
        (5, nine(lambda n: ("upperLetter", f"%{n + 1})"))),
        (6, nine(lambda n: ("decimalZero", f"%{n + 1}."))),
        (7, [("bullet", "", 1, 720, 360, "Wingdings", None)] + nine(lambda n: ("bullet", "–"))[1:]),
        (8, nine(lambda n: ("bullet", "■"), face=None)),
        (9, [("decimal", "%1.", 5, 720, 360, None, None)] + nine(lambda n: ("lowerLetter", f"%{n + 1}."))[1:]),
        (10, nine(lambda n: ("ordinal", f"%{n + 1}"))),
    ]
    d = Doc(styles="2013")
    d.numbering = numbering_xml(defs)
    d.add(label("09: numbering formats."))
    for level in range(3):
        for k in range(2):
            d.add(p(f"Outline level {level + 1}, item {k + 1}", numpr(1, level), style="ListParagraph"))
    for text, level in (("A bullet", 0), ("A nested bullet", 1), ("A third level bullet", 2), ("Back to the top", 0)):
        d.add(p(text, numpr(2, level), style="ListParagraph"))
    for text, level in (("Legal style heading", 0), ("Legal style 1.1", 1), ("Legal style 1.1.1", 2), ("Legal style 1.2", 1)):
        d.add(p(text, numpr(3, level)))
    d.add(p("Article one", numpr(4, 0)), p("Article two", numpr(4, 0)),
          p("Parenthesized letter", numpr(5, 0), style="ListParagraph"), p("Parenthesized letter", numpr(5, 0), style="ListParagraph"),
          p("Capital letter", numpr(6, 0), style="ListParagraph"), p("Capital letter", numpr(6, 0), style="ListParagraph"),
          p("Zero padded", numpr(7, 0), style="ListParagraph"), p("Zero padded", numpr(7, 0), style="ListParagraph"),
          p("Wingdings check bullet", numpr(8, 0), style="ListParagraph"), p("En dash bullet", numpr(8, 1), style="ListParagraph"),
          p("Square bullet", numpr(9, 0), style="ListParagraph"),
          p("Starts at five", numpr(10, 0), style="ListParagraph"), p("Then six", numpr(10, 0), style="ListParagraph"),
          p("Ordinal", numpr(11, 0), style="ListParagraph"), p("Ordinal", numpr(11, 0), style="ListParagraph"),
          p("A long numbered item wraps under its own text, not under the number: " + prose(2), numpr(1, 0), style="ListParagraph"))
    files["09-numbering.docx"] = d

    # 10: basic tables.
    d = Doc(styles="2013")
    tg = lambda t, **k: cell(t, **k)
    d.add(label("10: Table Grid with fixed column widths (1.2, 3.6 and 1.7 inch), a shaded header row and cell alignment."),
          table([[tg(p(r("Stall", B)), width=1728, shading="D9D9D9"), tg(p(r("Keeper", B)), width=5184, shading="D9D9D9"),
                  tg(p(r("Fee", B), jc("right")), width=2448, shading="D9D9D9")],
                 [tg("A1", width=1728), tg("Harbor Lane Bakery, north gate", width=5184), tg(p("$120.00", jc("right")), width=2448)],
                 [tg("A2", width=1728), tg("Fish counter with a longer description that wraps onto a second line inside its cell.", width=5184),
                  tg(p("$95.50", jc("right")), width=2448)],
                 [tg("B1", width=1728, valign="center"), tg(p("Centered text", jc("center")), width=5184),
                  tg(p("$80.00", jc("right")), width=2448)]],
                [1728, 5184, 2448], style="TableGrid", width=9360, look=look(), header_rows=1),
          label("No borders at all (the Normal Table style), wide cell margins."),
          table([[tg("Plain", width=3120), tg("table", width=3120), tg("cells", width=3120)],
                 [tg("with", width=3120), tg("no", width=3120), tg("borders", width=3120)]],
                [3120, 3120, 3120], width=9360, cell_margins=margins(top=115, left=230, bottom=115, right=230)),
          label("Custom borders: thick outside, dotted inside, 60% width, centered."),
          table([[tg("North", width=1872), tg("South", width=1872), tg("East", width=1872)],
                 [tg("12", width=1872), tg("7", width=1872), tg("19", width=1872)]],
                [1872, 1872, 1872], width=3000, width_type="pct", align="center",
                borders=("<w:top w:val=\"single\" w:sz=\"18\" w:space=\"0\" w:color=\"1F3864\"/>"
                         "<w:left w:val=\"single\" w:sz=\"18\" w:space=\"0\" w:color=\"1F3864\"/>"
                         "<w:bottom w:val=\"single\" w:sz=\"18\" w:space=\"0\" w:color=\"1F3864\"/>"
                         "<w:right w:val=\"single\" w:sz=\"18\" w:space=\"0\" w:color=\"1F3864\"/>"
                         "<w:insideH w:val=\"dotted\" w:sz=\"4\" w:space=\"0\" w:color=\"7F7F7F\"/>"
                         "<w:insideV w:val=\"dotted\" w:sz=\"4\" w:space=\"0\" w:color=\"7F7F7F\"/>")),
          p(prose(2)))
    files["10-tables-basic.docx"] = d

    # 11: table styles with banded rows.
    d = Doc(styles="2013")
    rows = [["Lane", "Stalls", "Lights", "Benches"], ["North", "14", "6", "4"], ["Harbor", "22", "9", "8"],
            ["Market", "18", "7", "5"], ["Gate", "9", "3", "2"], ["Total", "63", "25", "19"]]

    def styled(style_id, last_row=0):
        return table([[cell(v, width=2340) for v in row] for row in rows], [2340] * 4, style=style_id, width=9360,
                     look=look(last_row=last_row))
    d.add(label("11: table styles with banded rows. Grid Table 4 Accent 1, header row, banded rows, total row."),
          styled("GridTable4-Accent1", last_row=1),
          label("The same table in Table Grid."), styled("TableGrid"),
          p(prose(2)))
    files["11-table-styles.docx"] = d

    d = Doc(styles="2010")
    d.add(label("11b: Office 2010 table styles from the python-docx template: Light Grid Accent 1, Medium Shading 1 Accent 1, Light List Accent 1."))
    for sid in ("LightGrid-Accent1", "MediumShading1-Accent1", "LightList-Accent1"):
        d.add(styled(sid, last_row=1), p(""))
    files["11b-table-styles-2010.docx"] = d

    # 12: merged cells, nested tables, indent.
    d = Doc(styles="2013")
    d.add(label("12: merged cells. A heading across three columns, a cell two rows tall, and a nested table."),
          table([[cell(p(r("Spring market schedule", B), jc("center")), width=9360, span=3, shading="DEEAF6")],
                 [cell("Saturday", width=2340, vmerge="restart", valign="center"), cell("Morning", width=2340), cell("Music stage and bakery", width=4680)],
                 [cell(p(""), width=2340, vmerge="continue"), cell("Afternoon", width=2340), cell("Fish counter demo", width=4680)],
                 [cell("Sunday", width=2340), cell(p("Closed", jc("center")), width=7020, span=2)]],
                [2340, 2340, 4680], style="TableGrid", width=9360),
          label("A table indented 0.5 inch, then a nested table inside a cell."),
          table([[cell("Outer cell", width=3000),
                  cell(p("Inner table:") + table([[cell("a", width=1200), cell("b", width=1200)], [cell("c", width=1200), cell("d", width=1200)]],
                                                [1200, 1200], style="TableGrid") + p(""), width=4500)]],
                [3000, 4500], style="TableGrid", indent=720),
          p(prose(2)))
    files["12-tables-merged-nested.docx"] = d

    # 13: page size and margins.
    d = Doc(styles="2013")
    d.add(label("13: A4 landscape with narrow 0.5 inch margins."), p("A4 landscape", style="Heading1"), p(prose(6)), p(prose(6, 3)))
    d.set_section(sect(width=16838, height=11906, orient="landscape", top=720, right=720, bottom=720, left=720))
    files["13-page-a4-landscape.docx"] = d

    # 14: real page breaks and text that runs past a page.
    d = Doc(styles="2013")
    d.add(label("14: pages. Page 1 ends with an explicit break; page 2's text runs onto page 3."),
          p("Page one", style="Heading1"), p(prose(3)),
          p([r("The page ends here."), '<w:r><w:br w:type="page"/></w:r>']),
          p("Page two", style="Heading1"))
    for k in range(14):
        d.add(p(prose(3, k)))
    d.add(p("Page break before this heading", "<w:pageBreakBefore/>", style="Heading1"), p(prose(2)))
    files["14-page-breaks.docx"] = d

    # 15: sections and columns.
    d = Doc(styles="2013")
    d.add(label("15: sections. One column, then two columns after a continuous break, then a new landscape page."),
          p("One column", style="Heading1"), p(prose(3)),
          p("", sect()))
    d.add(p("Two columns", style="Heading2"), p(prose(4)), p(prose(4, 4)), p(prose(3, 7)),
          p("", sect(kind="continuous", cols='<w:cols w:num="2" w:space="720"/>')),
          p("Landscape section", style="Heading1"), p(prose(4)))
    d.set_section(sect(width=15840, height=12240, orient="landscape"))
    files["15-sections-columns.docx"] = d

    # 16: headers and footers with page numbers.
    d = Doc(styles="2013")
    first_header = d.header_footer("header", p([r("Harbor Committee", B, color("2F5496"))], jc("left"), style="Header"), "first")
    header = d.header_footer("header", p([r("Spring Market Plan\t\t"), r("Draft", I)], style="Header"), "default")
    footer = d.header_footer("footer", p([r("Page "), field("PAGE", "1"), r(" of "), field("NUMPAGES", "3")], jc("center"), style="Footer"), "default")
    d.add(label("16: headers and footers. A different first-page header; later pages show the default header and Page X of Y."),
          p("Headers and footers", style="Title"))
    for k in range(18):
        d.add(p(prose(3, k)))
    d.set_section(sect(refs=first_header + header + footer, title_page=True))
    files["16-headers-footers.docx"] = d

    # 17: inline pictures.
    d = Doc(styles="2013")
    d.add(label("17: inline pictures at their real size."),
          p([d.picture(CHART, 4.0, 2.0, "A made-up bar chart")], jc("center")),
          p("Figure 1: A made-up chart at 4 by 2 inches, centered.", style="Caption"),
          p([r("A small logo "), d.picture(LOGO, 0.3, 0.3, "A made-up logo"), r(" sits inside a line of text, on the baseline.")]),
          p([d.picture(PHOTO, 2.5, 1.667, "A made-up landscape")]),
          p("A JPEG at 2.5 inches wide, left aligned, with no frame or margin around it in Word."),
          p(prose(2)))
    files["17-pictures-inline.docx"] = d

    # 18: floating pictures.
    d = Doc(styles="2013")
    d.add(label("18: floating pictures. Square wrap on the right, top and bottom wrap, and one behind the text."),
          p([d.floating(PHOTO, 2.0, 1.333, wrap="square", h_align="right"), r(prose(5))]),
          p(prose(2, 5)),
          p([d.floating(CHART, 3.0, 1.5, wrap="topbottom", h_align="center", v_offset_in=0.1), r(prose(3, 2))]),
          p([d.floating(LOGO, 1.5, 1.5, wrap="none", behind=True, h_offset_in=2.5, v_offset_in=0.0), r(prose(4, 4))]))
    files["18-pictures-floating.docx"] = d

    # 19: footnotes.
    d = Doc(styles="2013")
    d.add(label("19: footnotes. Numbers in the text, notes at the foot of the page."),
          p([r("The grant covers the awnings"), d.footnote("County arts and markets grant, second round."),
             r(" but not the benches"), d.footnote("Benches are on the wish list for next year."), r(". " + prose(2))]),
          p(prose(3, 3)))
    files["19-footnotes.docx"] = d

    # 20: a text box.
    d = Doc(styles="2013")
    box = p(r("At a glance", B, color("1F3864"))) + p("Stalls: 63") + p("Lights: 25") + p("Benches: 19")
    d.add(label("20: a text box floating on the right, square wrap."),
          p([text_box(box, 2.0, 1.4, h_align="right"), r(prose(6))]),
          p(prose(3, 6)))
    files["20-text-box.docx"] = d

    # 21: table of contents.
    d = Doc(styles="2013")
    toc_rows = [("Overview", 1, "1", "_Toc1"), ("Stalls and lanes", 2, "1", "_Toc2"), ("Lighting", 2, "2", "_Toc3"), ("Budget", 1, "2", "_Toc4")]
    toc = [p("Contents", style="TOCHeading")]
    for n, (text, level, page, mark) in enumerate(toc_rows):
        start = (f'<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> TOC \\o "1-3" \\h \\z \\u </w:instrText></w:r>'
                 '<w:r><w:fldChar w:fldCharType="separate"/></w:r>') if n == 0 else ""
        end = '<w:r><w:fldChar w:fldCharType="end"/></w:r>' if n == len(toc_rows) - 1 else ""
        hyperlink_props = ('<w:rStyle w:val="Hyperlink"/>', "<w:noProof/>")
        page_field = field(f"PAGEREF {mark} " + "\\h", page, "<w:noProof/>", "<w:webHidden/>")
        link = (f'<w:hyperlink w:anchor="{mark}" w:history="1">{r(text, *hyperlink_props)}'
                f'<w:r><w:rPr><w:noProof/><w:webHidden/></w:rPr><w:tab/></w:r>{page_field}</w:hyperlink>')
        toc.append(p(start + link + end, tabs(("right", 9350, "dot")), style=f"TOC{level}"))
    sdt = ('<w:sdt><w:sdtPr><w:docPartObj><w:docPartGallery w:val="Table of Contents"/><w:docPartUnique/></w:docPartObj></w:sdtPr>'
           f'<w:sdtContent>{"".join(toc)}</w:sdtContent></w:sdt>')
    d.add(label("21: a table of contents field inside a content control, with dot leaders and page numbers."), sdt)
    for text, level, _, mark in toc_rows:
        k = toc_rows.index((text, level, _, mark))
        d.add(p(f'<w:bookmarkStart w:id="{k}" w:name="{mark}"/>{r(text)}<w:bookmarkEnd w:id="{k}"/>', style=f"Heading{level}"), p(prose(2, k)))
    files["21-table-of-contents.docx"] = d

    # 22: a mixed report.
    d = Doc(styles="2023")
    d.numbering = numbering_xml([(0, nine(lambda n: ("bullet", ["•", "o", "▪"][n % 3]))),
                                 (1, nine(lambda n: (["decimal", "lowerLetter", "lowerRoman"][n % 3], f"%{n + 1}.")))])
    d.add(p("Spring Market Report", style="Title"),
          p([r("Prepared for the harbor committee. "), r(prose(2))]),
          p("Summary", style="Heading1"), p(prose(3)),
          p("Wider aisles near the fish counters", numpr(1, 0), style="ListParagraph"),
          p("Better light after dark", numpr(1, 0), style="ListParagraph"),
          p("New awnings from the county grant", numpr(1, 0), style="ListParagraph"),
          p("Budget", style="Heading1"),
          table([[cell(v, width=3120) for v in row] for row in [["Item", "Cost", "Source"], ["Awnings", "$4,200", "County grant"],
                                                                   ["Lights", "$1,850", "Market fund"], ["Benches", "$960", "Not funded"]]],
                [3120] * 3, style="GridTable4-Accent1", width=9360, look=look()),
          p(""),
          p("Next steps", style="Heading2"),
          p("Paint the lane markings", numpr(2, 0), style="ListParagraph"),
          p("Publish the layout", numpr(2, 0), style="ListParagraph"),
          p("The bakery keeps the corner spot by the north gate.", style="Quote"),
          p(prose(2, 6)))
    files["22-mixed-report.docx"] = d

    # 23: a resume.
    d = Doc(styles="2013")
    d.numbering = numbering_xml([(0, nine(lambda n: ("bullet", "•")))])
    rule = pbdr(border("bottom", sz=6, space=1, color="2F5496"))
    head = lambda t: p(r(t.upper(), B, color("2F5496"), '<w:spacing w:val="20"/>'), rule, spacing(before=240, after=80))
    job = lambda title, place, when: p([r(title, B), r(", " + place + "\t"), r(when, I)], tabs(("right", 9360, None)), spacing(after=40))
    d.add(p(r("Jordan Reyes", size(26), color("1F3864")), jc("center"), spacing(after=0)),
          p("12 Harbor Lane  |  jordan@example.com  |  555-0142", jc("center"), spacing(after=120)),
          head("Experience"),
          job("Market coordinator", "Harbor Lane Cooperative", "2022 to now"),
          p("Ran the spring and autumn markets for 63 stalls.", numpr(1, 0), style="ListParagraph"),
          p("Wrote the grant that paid for the new awnings and lights along every lane.", numpr(1, 0), style="ListParagraph"),
          job("Volunteer", "Town music stage", "2019 to 2022"),
          p("Booked local bands for Saturday afternoons.", numpr(1, 0), style="ListParagraph"),
          head("Education"),
          job("BA, Community planning", "State College", "2019"),
          head("Skills"),
          p("Budgets, scheduling, grant writing, sign painting."))
    d.set_section(sect(top=1080, bottom=1080, left=1080, right=1080))
    files["23-resume.docx"] = d

    # 24: a letter.
    d = Doc(styles="2013")
    tnr = lambda text, *props: r(text, font("Times New Roman"), size(12), *props)
    d.add(p(tnr("15 December 2026"), spacing(after=240)),
          p([tnr("Town office\n12 Main Street\nHarbor Lane")], spacing(after=240)),
          p(tnr("Dear town office,"), spacing(after=240)),
          *[p(tnr(prose(4, k)), jc("both"), spacing(after=240)) for k in (0, 4, 8)],
          p(tnr("Yours sincerely,"), spacing(after=720)),
          p(tnr("Jordan Reyes"), spacing(after=0)),
          p(tnr("Market coordinator", I)))
    files["24-letter.docx"] = d

    # 25: text boxes with paragraphs of their own (ENG-9523).
    d = Doc(styles="2013")
    box = (p(r("Opening day", B, size(14), color("1F3864")), jc("center"))
           + p("Saturday 3 April, from eight in the morning.", jc("center"))
           + p(r("Bring a bag: the stalls will not hand out plastic.", I), jc("center")))
    tint = solid(scheme("accent1", cmod("lumMod", 20000), cmod("lumOff", 80000)))
    d.add(label("25: text boxes with their own paragraphs. A tinted box on the left, centered text; a Word 2007 box on the right."),
          p([floating_shape("wps", wsp(emu(2.4), emu(1.3), preset("rect"), tint, outline(1.5, scheme("accent1")), box, anchor="ctr"),
                            2.4, 1.3, ("column", 0.0), ("paragraph", 0.05), wrap="square", name="Text Box"),
             r(prose(6))]),
          p(prose(3, 6)),
          p([vml_text_box(p(r("Note", B)) + p("The fish counters move to the north aisle this year.") + p("Ask at the office for a map."),
                          170, 80, "mso-position-horizontal:right;mso-position-horizontal-relative:margin;"
                                   "margin-top:6pt;mso-position-vertical-relative:text", "FFF2CC", "BF9000"),
             r(prose(5, 2))]),
          p(prose(3, 1)))
    files["25-text-box-paragraphs.docx"] = d

    # 26: shapes, a group and an inline shape (ENG-9523).
    d = Doc(styles="2013")
    row = [
        ("rect", preset("rect"), gradient([(0, scheme("accent1")), (100, scheme("accent5"))], 90), outline(), 0.0),
        ("roundRect", preset("roundRect", ("adj", 25000)), solid(scheme("accent2")), outline(1, scheme("accent2", cmod("shade", 50000))), 1.5),
        ("ellipse", preset("ellipse"), solid(scheme("accent6")), outline(), 3.0),
        ("homePlate", preset("homePlate"), solid(scheme("accent4")), outline(), 4.5),
    ]
    shapes = [floating_shape("wps", wsp(emu(1.25), emu(0.8), geom, fill, line), 1.25, 0.8, ("column", left), ("paragraph", 0.1),
                             wrap="topbottom", name=name) for name, geom, fill, line, left in row]
    rule = floating_shape("wps", wsp(emu(6.5), 0, preset("line"), "<a:noFill/>", outline(2, scheme("accent1"), dash="dash")),
                          6.5, 0.0, ("column", 0.0), ("paragraph", 1.1), wrap="topbottom", name="Straight Connector")
    d.add(label("26: shapes. A gradient rectangle, a rounded rectangle, an oval, a pentagon arrow and a dashed rule, top and bottom wrap."),
          p(shapes + [rule, r(prose(2))]),
          p(prose(2, 2)))
    # A group: a frame, a wave in custom geometry and a labelled badge, mapped from its own child space.
    wave = custom(1000, 300, ("m", 0, 150), ("c", 250, 0, 500, 300, 750, 150), ("c", 875, 75, 950, 100, 1000, 150), ("l", 1000, 300), ("l", 0, 300), ("z",))
    children = [
        wsp(4000, 2000, preset("rect"), solid(srgb("F2F2F2")), outline(0.75, srgb("A6A6A6")), in_group=2),
        wsp(4000, 800, wave, solid(scheme("accent1", cmod("lumMod", 75000))), outline(), off=(0, 1200), in_group=3),
        wsp(1600, 700, preset("ellipse"), solid(scheme("accent2")), outline(), off=(2200, 250), in_group=4,
            text=p(r("Group", B, color("FFFFFF")), jc("center")), anchor="ctr", insets=(0, 0, 0, 0)),
    ]
    d.add(p([r("A group of shapes, floating on the right: "),
             floating_shape("wpg", group(emu(2.0), emu(1.0), children, ch=(4000, 2000)), 2.0, 1.0, ("column", "align", "right"),
                            ("paragraph", 0.0), wrap="square", name="Group"),
             r(prose(4, 4))]),
          p([r("A star sits on its own line, inline with the text: ")]),
          p([inline_shape("wps", wsp(emu(0.6), emu(0.6), preset("star5"), solid(scheme("accent4")), outline(0.75, scheme("accent4", cmod("shade", 75000)))),
                          0.6, 0.6, name="Star")], jc("center")),
          p(prose(2, 8)))
    files["26-shapes.docx"] = d

    # 27: a cover page made of boxes and shapes, as Word's cover pages are (ENG-9523).
    d = Doc(styles="2013")
    band = floating_shape("wps", wsp(emu(8.5), emu(4.2), preset("rect"), solid(scheme("accent1")), outline()), 8.5, 4.2,
                          ("page", 0.0), ("page", 0.0), behind=True, name="Rectangle", size_rel=("page", 100000, "page", 0))
    curve = custom(2000, 400, ("m", 0, 0), ("l", 2000, 0), ("l", 2000, 160), ("c", 1500, 420, 700, 0, 0, 260), ("z",))
    wave = floating_shape("wps", wsp(emu(8.5), emu(0.9), curve, solid(scheme("accent1", cmod("lumMod", 75000))), outline()), 8.5, 0.9,
                          ("page", 0.0), ("page", 4.2), behind=True, name="Freeform")
    title = (p(r("Harbor Lane", size(20), color("FFFFFF")), spacing(after=0))
             + p(r("Spring Market Plan", B, size(40), color("FFFFFF")), spacing(after=120))
             + p(r("Stalls, lights and the budget for the 2027 season", size(14), color("DEEAF6"))))
    heading = floating_shape("wps", wsp(emu(6.5), emu(2.0), preset("rect"), "<a:noFill/>", outline(), title, anchor="b"), 6.5, 2.0,
                             ("margin", 0.0), ("page", 1.6), name="Text Box")
    year = floating_shape("wps", wsp(emu(1.9), emu(0.6), preset("homePlate"), solid(scheme("accent2")), outline(),
                                     p(r("2027", B, size(20), color("FFFFFF")), jc("center")), anchor="ctr", insets=(0, 0, 0, 0)),
                          1.9, 0.6, ("page", 0.0), ("page", 5.6), name="Pentagon")
    dots = group(emu(1.2), emu(0.4), [
        wsp(400, 400, preset("ellipse"), solid(scheme("accent1")), outline(), off=(0, 0), in_group=2),
        wsp(400, 400, preset("ellipse"), solid(scheme("accent2")), outline(), off=(800, 0), in_group=3),
        wsp(400, 400, preset("ellipse"), solid(scheme("accent6")), outline(), off=(1600, 0), in_group=4),
    ], ch=(2000, 400))
    dots_shape = floating_shape("wpg", dots, 1.2, 0.4, ("margin", "align", "right"), ("page", 5.7), name="Group")
    # A line break in a box, as Word's cover pages have.
    by = (p(r("Prepared by the market committee\nJordan Reyes, market coordinator", size(12), color("404040")), spacing(after=0))
          + p(r("15 December 2026", size(12), color("7F7F7F"))))
    byline = floating_shape("wps", wsp(emu(6.5), emu(1.0), preset("rect"), "<a:noFill/>",
                                       outline(), by, fit=True), 6.5, 1.0, ("margin", 0.0), ("page", 9.0), name="Text Box")
    top_rule = floating_shape("wps", wsp(emu(6.5), 0, preset("line"), "<a:noFill/>", outline(1, scheme("accent1"))), 6.5, 0.0,
                              ("margin", 0.0), ("page", 8.9), name="Straight Connector")
    cover = (p([band, wave, heading, year, dots_shape, top_rule, byline])
             + p(['<w:r><w:br w:type="page"/></w:r>']))
    # An object placed against the second page.
    tab = floating_shape("wps", wsp(emu(1.0), emu(0.35), preset("rect"), solid(scheme("accent2")), outline(),
                                    p(r("Plan", B, size(10), color("FFFFFF")), jc("center")), anchor="ctr", insets=(0, 0, 0, 0)),
                         1.0, 0.35, ("page", 7.0), ("page", 0.4), name="Text Box")
    d.add(sdt_cover(cover),
          p([tab, r("Overview")], style="Heading1"),
          p(prose(5)),
          p(prose(4, 5)))
    files["27-cover-page.docx"] = d

    # 28: floating pictures in front of the text and behind it (ENG-9523).
    d = Doc(styles="2013")
    d.add(label("28: floating pictures. One in front of the text, one behind it in the middle of the page, one on the left with square wrap."),
          p([d.floating(LOGO, 1.2, 1.2, wrap="none", h_offset_in=4.6, v_offset_in=0.2, descr="A made-up logo in front of the text"), r(prose(5))]),
          p([d.floating(PHOTO, 4.5, 3.0, wrap="none", behind=True, h_from="page", h_align="center", v_from="page", v_offset_in=4.0,
                        descr="A made-up landscape behind the text"), r(prose(6, 3))]),
          p([d.floating(CHART, 2.2, 1.1, wrap="square", h_align="left", descr="A made-up chart on the left"), r(prose(5, 1))]),
          p(prose(4, 6)))
    files["28-pictures-front-behind.docx"] = d

    # 29: a chart drawn from the picture the file carries for it, and an older VML picture (ENG-9523).
    d = Doc(styles="2013")
    d.add(label("29: a chart in a chart type the reader may not know, drawn from its fallback picture; then a picture as older Word writes it."),
          p([chart_with_fallback(d.doc, CHART, 4.0, 2.0, "A made-up bar chart, as a picture")], jc("center")),
          p("Figure 1: Stalls booked by week, drawn from the file's own picture of the chart.", style="Caption"),
          p(prose(2)),
          p([vml_picture(d.doc, LOGO, 72, 72, "A made-up logo in VML")]),
          p(prose(2, 2)))
    files["29-chart-fallback.docx"] = d

    # 30: a Word 2007 text box, the file's only drawing besides an inline picture (ENG-9523).
    d = Doc(styles="2010")
    d.add(label("30: a Word 2007 text box on the right, the only floating object in the file, with no DrawingML copy; an inline picture below."),
          p([vml_text_box(p(r("Market hours", B)) + p("Saturdays, eight until one.") + p("Closed on the first Saturday of May."),
                          180, 76, "mso-position-horizontal:right;mso-position-horizontal-relative:margin;"
                                   "margin-top:0;mso-position-vertical-relative:text", "DEEAF6", "2E75B6"),
             r(prose(5, 3))]),
          p(prose(3, 4)),
          p([d.picture(LOGO, 0.6, 0.6, "A made-up logo")]),
          p(prose(2, 5)))
    files["30-vml-text-box.docx"] = d

    # 40: pages. Word's rules where a page breaks: widows and orphans, keep with
    # next, keep lines together, page break before, and a long table whose
    # header row repeats on every page.
    d = Doc(styles="2013")
    d.add(label("40: pages. Headings keep with the text after them, no paragraph leaves one line alone, and the table's header row repeats."),
          p("Harbor Lane annual report", style="Title"))
    for k in range(9):
        d.add(p(f"Section {k + 1}", style="Heading1"), p(prose(5, k)), p(prose(4, k + 3)))
        if k % 3 == 1:
            d.add(p("A sub-heading that keeps with its text", style="Heading2"), p(prose(6, k + 1)))
    d.add(p("This paragraph keeps its lines together. " + prose(5, 2), "<w:keepLines/>"),
          p("Widow control is off for this paragraph, so it may leave one line alone. " + prose(6, 4), '<w:widowControl w:val="0"/>'),
          p("Stall fees by lane", "<w:pageBreakBefore/>", style="Heading1"))
    rows = [[cell(v, width=w, shading="D9E2F3") for v, w in zip(["Lane", "Stall", "Holder", "Fee"], [1400, 1400, 4160, 2400])]]
    for n in range(60):
        rows.append([cell(v, width=w) for v, w in zip([f"Lane {n // 6 + 1}", f"Stall {n + 1}", ["The bakery", "Fish counter", "Flower cart", "Book table", "Cheese stand"][n % 5], f"${120 + 15 * (n % 7)}"],
                                                     [1400, 1400, 4160, 2400])])
    d.add(table(rows, [1400, 1400, 4160, 2400], width=9360, borders=all_borders(), header_rows=1), p(prose(3, 5)))
    files["40-pages-keep-rules.docx"] = d

    # 41: headers and footers on odd and even pages, and a section that numbers its pages again in roman numerals.
    d = Doc(styles="2013")
    d.even_and_odd = True
    first = d.header_footer("header", p(r("Harbor Lane Cooperative", B, size(16), color("2F5496")), style="Header"), "first")
    odd = d.header_footer("header", p([r("Annual report 2026		"), r("Odd page", I)], style="Header"), "default")
    even = d.header_footer("header", p([r("Even page		", I), r("Harbor Lane Cooperative")], style="Header"), "even")
    odd_foot = d.header_footer("footer", p([r("Page "), field("PAGE", "1"), r(" of "), field("NUMPAGES", "6")], jc("right"), style="Footer"), "default")
    even_foot = d.header_footer("footer", p([r("Page "), field("PAGE", "2")], jc("left"), style="Footer"), "even")
    head_cells = [cell(p(r("HLC", B, color("2F5496"))), width=2000), cell(p(r("Appendix"), jc("center")), width=5360),
                  cell(p(r("December 2026"), jc("right")), width=2000)]
    appendix_head = d.header_footer("header", table([head_cells], [2000, 5360, 2000], width=9360,
                                                    borders=border("bottom", sz=8, color="2F5496")) + p("", style="Header"), "default")
    appendix_foot = d.header_footer("footer", p([r("Appendix page "), field("PAGE", "i"), r(" of "), field("SECTIONPAGES", "ii")], jc("center"), style="Footer"), "default")
    d.add(label("41: headers and footers. A first-page header, odd and even pages, then an appendix numbered i, ii in its own section."),
          p("Odd and even pages", style="Title"))
    for k in range(30):
        d.add(p(prose(4, k)))
    d.add(p("", sect(refs=first + odd + even + odd_foot + even_foot, title_page=True)))
    d.add(p("Appendix", style="Heading1"))
    for k in range(14):
        d.add(p(prose(4, k + 2)))
    d.set_section(sect(refs=appendix_head + appendix_foot, page_start=1, page_format="lowerRoman"))
    files["41-headers-odd-even.docx"] = d

    # 42: a landscape page in the middle of a portrait file, and three columns with a line between them.
    d = Doc(styles="2013")
    d.add(label("42: sections. A portrait page, a landscape page with a wide table, then portrait again with three columns."),
          p("Portrait", style="Heading1"), p(prose(5)), p(prose(4, 3)), p("", sect()))
    wide = [[cell(f"Q{q}" if n == 0 else f"{(n * 37 + q * 11) % 90 + 10}", width=1300) for q in range(10)] for n in range(8)]
    d.add(p("Landscape", style="Heading1"), p(prose(2, 4)),
          table(wide, [1300] * 10, width=13000, borders=all_borders()),
          p("", sect(width=15840, height=12240, orient="landscape")))
    d.add(p("Portrait again", style="Heading1"), p(prose(2, 6)),
          p("", sect(kind="nextPage")))
    for k in range(6):
        d.add(p(prose(4, k)))
    d.set_section(sect(kind="continuous", cols='<w:cols w:num="3" w:sep="1" w:space="432"/>'))
    files["42-landscape-columns.docx"] = d

    # 43: a watermark, a page border and a page color.
    d = Doc(styles="2013")
    d.page_color = "FFF8E5"
    mark = ('<w:r><w:rPr><w:noProof/></w:rPr><w:pict>'
            '<v:shapetype id="_x0000_t136" coordsize="21600,21600" o:spt="136" adj="10800" path="m@7,l@8,m@5,21600l@6,21600e">'
            '<v:formulas><v:f eqn="sum #0 0 10800"/><v:f eqn="prod #0 2 1"/><v:f eqn="sum 21600 0 @1"/><v:f eqn="sum 0 0 @2"/>'
            '<v:f eqn="sum 21600 0 @3"/><v:f eqn="if @0 @3 0"/><v:f eqn="if @0 21600 @1"/><v:f eqn="if @0 0 @2"/><v:f eqn="if @0 @4 21600"/>'
            '<v:f eqn="mid @5 @6"/><v:f eqn="mid @8 @5"/><v:f eqn="mid @7 @8"/><v:f eqn="mid @6 @7"/><v:f eqn="sum @6 0 @5"/></v:formulas>'
            '<v:path textpathok="t" o:connecttype="custom" o:connectlocs="@9,0;@10,10800;@11,21600;@12,10800" o:connectangles="270,180,90,0"/>'
            '<v:textpath on="t" fitshape="t"/><v:handles><v:h position="#0,bottomRight" xrange="6629,14971"/></v:handles>'
            '<o:lock v:ext="edit" text="t" shapetype="t"/></v:shapetype>'
            '<v:shape id="PowerPlusWaterMarkObject1" o:spid="_x0000_s2049" type="#_x0000_t136" '
            'style="position:absolute;margin-left:0;margin-top:0;width:412.4pt;height:247.45pt;rotation:315;z-index:-251657216;'
            'mso-position-horizontal:center;mso-position-horizontal-relative:margin;mso-position-vertical:center;mso-position-vertical-relative:margin" '
            'o:allowincell="f" fillcolor="silver" stroked="f"><v:fill opacity=".5"/>'
            '<v:textpath style="font-family:&quot;Calibri&quot;;font-size:1pt" string="DRAFT"/>'
            '<w10:wrap anchorx="margin" anchory="margin"/></v:shape></w:pict></w:r>')
    header = d.header_footer("header", p(mark, style="Header"), "default")
    box = ('<w:pgBorders w:offsetFrom="page">'
           + "".join(f'<w:{side} w:val="double" w:sz="6" w:space="24" w:color="2F5496"/>' for side in ("top", "left", "bottom", "right"))
           + "</w:pgBorders>")
    d.add(label("43: a DRAFT watermark behind the text, a double page border and a cream page color."),
          p("Draft budget", style="Title"))
    for k in range(10):
        d.add(p(prose(4, k)))
    d.set_section(sect(refs=header, page_borders=box))
    files["43-watermark-border-color.docx"] = d
    build_phase2(files)

    for name, d in sorted(files.items()):
        extra = getattr(d, "extra_styles", None)
        d.save(out / name)
        if extra:
            add_styles(out / name, extra)
    return sorted(files)


def build_phase2(files):
    """Word fidelity phase 2, lane R (ENG-9524): one file per text and font look."""
    # 31: character spacing, kerning and scale.
    d = Doc(styles="2013")
    kern = '<w:kern w:val="28"/>'
    d.add(label("31: character spacing, kerning and scale. Word kerns only where w:kern asks, at that size and above."),
          p(r("AVATAR WAVE Tokyo: kerned at 14 pt and up", size(28), kern)),
          p(r("AVATAR WAVE Tokyo: not kerned", size(28))),
          p(r("AVATAR WAVE Tokyo: kern asks for 14 pt, text is 11", kern)),
          p([r("Expanded 1 pt", '<w:spacing w:val="20"/>'), r(", expanded 3 pt", '<w:spacing w:val="60"/>'), r(", normal, "),
             r("condensed 0.5 pt", '<w:spacing w:val="-10"/>'), r(", condensed 1.5 pt", '<w:spacing w:val="-30"/>'), r(".")]),
          p([r("Scaled 50%", '<w:w w:val="50"/>'), r(" | "), r("scaled 80%", '<w:w w:val="80"/>'), r(" | normal | "),
             r("scaled 150%", '<w:w w:val="150"/>'), r(" | "), r("scaled 200%", '<w:w w:val="200"/>')]),
          p([r("A heading set wide", size(18), B, color("1F3864"), '<w:spacing w:val="100"/>')]),
          p("A Title style tightens by half a point and kerns", style="Title"),
          p([r("Spacing and scale together: "), r("wide and squeezed", '<w:spacing w:val="40"/>', '<w:w w:val="80"/>'),
             r(" then plain text that wraps after it. " + prose(2))]))
    files["31-character-spacing.docx"] = d

    # 32: underline styles and text effects.
    d = Doc(styles="2013")
    lines = ["single", "double", "thick", "dotted", "dottedHeavy", "dash", "dashedHeavy", "dashLong", "dotDash", "dotDotDash",
             "wave", "wavyDouble", "wavyHeavy", "words"]
    runs = [r("Underlines: ")]
    for k, kind in enumerate(lines):
        runs.append(r(f"{kind} style", f'<w:u w:val="{kind}"/>'))
        runs.append(r(", " if k < len(lines) - 1 else "."))
    d.add(label("32: underline styles, underline colors and text effects."),
          p(runs),
          p([r("Colored underlines: "), r("red single", '<w:u w:val="single" w:color="FF0000"/>'), r(", "),
             r("accent 1 double", '<w:u w:val="double" w:color="4472C4" w:themeColor="accent1"/>'), r(", "),
             r("green wave under blue text", color("1F4E79"), '<w:u w:val="wave" w:color="00B050"/>'), r(".")]),
          p([r("Effects at 20 pt: ", size(20)), r("Outline", "<w:outline/>", size(20)), r(" ", size(20)), r("Shadow", "<w:shadow/>", size(20)),
             r(" ", size(20)), r("Both", "<w:outline/>", "<w:shadow/>", size(20)), r(" ", size(20)), r("Emboss", "<w:emboss/>", size(20)),
             r(" ", size(20)), r("Engrave", "<w:imprint/>", size(20))]),
          p([r("Effects in body text: a sentence with an "), r("outlined", "<w:outline/>"), r(" word, a "), r("shadowed", "<w:shadow/>"),
             r(" one, an "), r("embossed", "<w:emboss/>"), r(" one and an "), r("engraved", "<w:imprint/>"), r(" one. " + prose(1))]),
          p([r("A colored outline: "), r("Spring Market", "<w:outline/>", color("C00000"), size(24), B)]),
          p(prose(2)))
    files["32-underlines-effects.docx"] = d

    # 33: nested tables.
    d = Doc(styles="2013")
    inner = lambda rows, w: table([[cell(v, width=w) for v in row] for row in rows], [w] * len(rows[0]), style="TableGrid")
    d.add(label("33: nested tables. A form with a table in a cell, two levels deep, and a styled inner table."),
          table([[cell(p(r("Stall application", B)), width=9360, span=2, shading="DEEAF6")],
                 [cell("Applicant", width=2340),
                  cell(p("Contact details:") + inner([["Name", "Jordan Reyes"], ["Phone", "555-0142"]], 2160) + p(""), width=7020)],
                 [cell("Stalls", width=2340),
                  cell(p("Requested stalls by day:")
                       + table([[cell("Saturday", width=2000), cell(p("Lanes:") + inner([["North", "2"], ["Harbor", "1"]], 900) + p(""), width=3000)],
                                [cell("Sunday", width=2000), cell("Closed", width=3000)]], [2000, 3000], style="TableGrid")
                       + p("Two levels deep, as a form would nest them."), width=7020)]],
                [2340, 7020], style="TableGrid", width=9360),
          p(""),
          table([[cell("Left column text beside a styled inner table.", width=3600),
                  cell(table([[cell(v, width=1800) for v in row] for row in [["Lane", "Lights"], ["North", "6"], ["Gate", "3"]]],
                             [1800, 1800], style="GridTable4-Accent1", look=look()) + p(""), width=5760)]],
                [3600, 5760], width=9360),
          p(prose(2)))
    files["33-nested-tables.docx"] = d

    # 34: footnotes and endnotes together.
    d = Doc(styles="2013")
    d.add(label("34: notes. Footnotes number 1, 2, 3; endnotes number i, ii. Without pages both sit at the end."),
          p([r("The awnings arrive in March"), d.footnote("The supplier confirmed the date by letter."),
             r(" and the lights a week later"), d.endnote("Lights come from the market fund, not the grant."), r(". " + prose(1))]),
          p([r(prose(2, 3)), d.footnote("Volunteers sign up at the town office."), r(" More text after the second mark.")]),
          p([r("A last claim with an endnote"), d.endnote("See the autumn minutes for the full figures."),
             r(" and a footnote"), d.footnote("The committee meets again in May."), r(".")]),
          p(prose(2, 6)))
    d.extra_styles = (
        style("paragraph", "EndnoteText", "endnote text", based="Normal", ui=99,
              ppr_xml=ppr(spacing(after=0, line=240, rule="auto")), rpr_xml=rpr(size(10)))
        + style("character", "EndnoteReference", "endnote reference", based="DefaultParagraphFont", ui=99,
                rpr_xml=rpr('<w:vertAlign w:val="superscript"/>')))
    files["34-footnotes-endnotes.docx"] = d

    # 35: small inline pictures on the baseline.
    d = Doc(styles="2013")
    d.add(label("35: small inline pictures sit on the text's baseline, with no frame or margin."),
          p([r("A logo "), d.picture(LOGO, 0.2, 0.2, "A made-up logo"), r(" mid-sentence, then two in a row "),
             d.picture(LOGO, 0.15, 0.15, "A made-up logo"), d.picture(LOGO, 0.15, 0.15, "A made-up logo"), r(" and the sentence goes on. " + prose(1))]),
          p([d.picture(LOGO, 0.4, 0.4, "A made-up logo"), r(" A taller picture opens this line, so the line grows to hold it.")]),
          p([r("Signed: "), d.picture(CHART, 1.5, 0.4, "A made-up signature"), r("  Jordan Reyes, 15 December 2026")]),
          p([d.picture(PHOTO, 1.2, 0.8, "A made-up landscape"), r(" "), d.picture(PHOTO, 1.2, 0.8, "A made-up landscape")], jc("center")),
          table([[cell(p([d.picture(LOGO, 0.25, 0.25, "A made-up logo"), r(" Harbor Lane Bakery")]), width=4680),
                  cell(p([r("Rating "), d.picture(LOGO, 0.12, 0.12, "A star"), d.picture(LOGO, 0.12, 0.12, "A star"),
                          d.picture(LOGO, 0.12, 0.12, "A star")]), width=4680)]],
                [4680, 4680], style="TableGrid", width=9360),
          p(prose(2)))
    files["35-pictures-baseline.docx"] = d

    # 36: drop caps.
    d = Doc(styles="2013")
    def drop(letter, lines, kind="drop", hspace=None, sz=None):
        frame = f'<w:framePr w:dropCap="{kind}" w:lines="{lines}" w:wrap="around" w:vAnchor="text" w:hAnchor="text"{attrs(hSpace=hspace)}/>'
        return p(r(letter, f'<w:position w:val="-{lines * 2}"/>', size(sz or lines * 12.5)), frame,
                 spacing(after=0, line=lines * 269, rule="exact"))
    d.add(label("36: drop caps. A three-line drop, a two-line drop with space after it, and a letter in the margin."),
          drop("T", 3), p("he harbor committee met on a grey Tuesday to settle the plan for the spring market. " + prose(4, 1)),
          drop("E", 2, hspace=144), p("very stall keeper had sent a short note about space, power and the hours they could staff. " + prose(3, 2)),
          drop("M", 3, kind="margin"), p("ost of the notes asked for the same thing: a wider aisle near the fish counters and better light after dark. " + prose(3, 3)),
          p(prose(2, 6)))
    files["36-drop-caps.docx"] = d

    # 37: bar tabs and right-to-left paragraphs.
    d = Doc(styles="2013")
    bar = lambda pos: f'<w:tab w:val="bar" w:pos="{pos}"/>'
    bars = f'<w:tabs>{bar(2880)}<w:tab w:val="left" w:pos="3024"/>{bar(6480)}<w:tab w:val="left" w:pos="6624"/></w:tabs>'
    rtl = lambda text, *props: r(text, "<w:rtl/>", *props)
    d.add(label("37: bar tabs draw rules between columns; right-to-left paragraphs start at the right."),
          p("Lane\tKeeper\tHours", bars),
          p("North\tHarbor Lane Bakery\t8 to 2", bars),
          p("Gate\tFish counter\t6 to noon", bars),
          p([r("A bar tab at 1 inch in a plain paragraph: the rule shows though no tab character reaches it.")],
            f'<w:tabs>{bar(1440)}</w:tabs>', ind(left=1800)),
          p([rtl("שוק האביב נפתח בשבת בבוקר ליד השער הצפוני.")], "<w:bidi/>"),
          p([rtl("سوق الربيع يفتح صباح السبت عند البوابة الشمالية، والمخبز يبقى في الزاوية.")], "<w:bidi/>", jc("left")),
          p([rtl("עברית ו-English באותה שורה, עם מספר 2026.")], "<w:bidi/>", jc("center")),
          p([r("A left-to-right paragraph with a Hebrew phrase "), rtl("שוק האביב"), r(" inside it, and more text after it.")]),
          p(prose(2)))
    files["37-bar-tabs-rtl.docx"] = d


def add_styles(path, extra):
    data = Path(path).read_bytes()
    src = zipfile.ZipFile(io.BytesIO(data))
    out = io.BytesIO()
    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
        for info in src.infolist():
            blob = src.read(info.filename)
            if info.filename == "word/styles.xml":
                blob = blob.decode().replace("</w:styles>", extra + "</w:styles>").encode()
            z.writestr(info, blob)
    Path(path).write_bytes(out.getvalue())


if __name__ == "__main__":
    target = Path(sys.argv[1]) if len(sys.argv) > 1 else DEFAULT_OUT
    names = build(target)
    print(f"wrote {len(names)} files to {target}")
