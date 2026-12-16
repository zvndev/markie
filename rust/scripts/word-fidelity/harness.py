#!/usr/bin/env python3
"""Word fidelity harness (ENG-9515): draw every corpus file, and the Word
templates installed on this Mac, in LibreOffice (the stand-in for Word) and in
Markie RS on a headless iPad simulator, then write side-by-side pictures and a
report.

    python3 rust/scripts/word-fidelity/harness.py run [--out DIR] [--no-templates]
        [--only SUBSTRING] [--skip-markie] [--markie-shots DIR]
    python3 rust/scripts/word-fidelity/harness.py compare BEFORE AFTER [--out DIR]
        [--only SUBSTRING] [--scale 0.5] [--height PX]

compare takes two run folders (Markie before and after a change) and writes
LibreOffice, Markie before and Markie after side by side, one picture per file.

Steps, each skipped when its tool is missing:

1. The corpus: rust/crates/markie-office/tests/fixtures/word-fidelity (made by
   corpus.py). Pass --regenerate to rebuild it into the output folder instead.
2. Word's templates, local only: each QuickStyles style set applied to the
   corpus's style sampler, and the building blocks of the English Document
   Elements templates (tables, cover pages, contents, headers, footers...) laid
   out as documents. They stay in the output folder. Never commit them or any
   picture of them: they are Microsoft's.
3. LibreOffice, headless, with a scratch profile in the output folder (never the
   user's own). When Word is installed, the profile links Word's own fonts so
   LibreOffice draws Calibri, Cambria and Aptos as Word does; Aptos Display,
   which Word downloads on demand, is drawn as Aptos.
4. Markie RS on the iPad simulator named by MARKIE_SIM_DEVICE, through
   rust/scripts/ios-word-fidelity.sh and its UI test (rust/ipad branch only):
   white paper, 75% zoom, one shot per screen. Install the app first with
   rust/scripts/ios-sim.sh run.
5. Pairs: LibreOffice's pages stacked on the left, Markie's page on the right,
   both at 144 px per inch (75% zoom on a 2x screen is 1.5 CSS px per px), in
   OUT/sbs, and OUT/REPORT.md.

The output folder defaults to .autoloop/runs/word-fidelity, which git ignores.
"""
import argparse
import io
import math
import os
import re
import shutil
import subprocess
import sys
import zipfile
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFont

ROOT = Path(__file__).resolve().parents[3]
CORPUS = ROOT / "rust/crates/markie-office/tests/fixtures/word-fidelity"
WORD = Path("/Applications/Microsoft Word.app/Contents/Resources")
DPI = 144            # LibreOffice pages: 1.5 px per CSS px, as Markie at 75% zoom on a 2x screen
STEP_POINTS = 1000   # points Markie scrolls between screens
VISIBLE_POINTS = 1200
MAX_SCREENS = 6       # long templates are compared on their first pages only
ZOOM = 0.75


LO_TIMEOUT = 90


def write_if_changed(target, data):
    """Keep the old file, and its time, when nothing changed, so reruns reuse its PDF."""
    if not (target.exists() and target.read_bytes() == data):
        target.write_bytes(data)


def sh(cmd, **kw):
    return subprocess.run(cmd, check=True, **kw)


# ------------------------------------------------------------ templates ----

def build_templates(out):
    """Local documents from Word's own templates. Returns their paths."""
    out.mkdir(parents=True, exist_ok=True)
    made = []
    sampler = CORPUS / "01b-styles-word2013.docx"
    quick = sorted((WORD / "QuickStyles").glob("*.dotx")) if (WORD / "QuickStyles").exists() else []
    for template in quick:
        name = "tpl-style-" + re.sub(r"[^A-Za-z0-9]+", "-", template.stem).strip("-").lower()
        made.append(apply_style_set(sampler, template, out / f"{name}.docx"))
    elements = WORD / "en.lproj/Document Elements"
    limits = {"Cover Pages": 6, "Headers": 8, "Footers": 8, "Watermarks": 4, "Equations": 8}
    for template in sorted(elements.glob("*.dotx")) if elements.exists() else []:
        name = "tpl-blocks-" + re.sub(r"[^A-Za-z0-9]+", "-", template.stem).strip("-").lower()
        path = building_blocks(template, out / f"{name}.docx", limits.get(template.stem, 12), template.stem == "Cover Pages")
        if path:
            made.append(path)
    return made


def apply_style_set(sampler, template, target):
    """The sampler's text with the template's styles, theme and fonts."""
    t = zipfile.ZipFile(template)
    swap = {n: t.read(n) for n in ("word/styles.xml", "word/theme/theme1.xml", "word/fontTable.xml") if n in t.namelist()}
    src = zipfile.ZipFile(sampler)
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as z:
        for info in src.infolist():
            z.writestr(info, swap.get(info.filename, src.read(info.filename)))
    write_if_changed(target, buf.getvalue())
    return target


def building_blocks(template, target, limit, page_breaks):
    """A template's glossary laid out as a document: each building block
    after a small grey label with its name."""
    z = zipfile.ZipFile(template)
    names = z.namelist()
    if "word/glossary/document.xml" not in names:
        return None
    glossary = z.read("word/glossary/document.xml").decode("utf-8")
    root_tag = re.search(r"<w:glossaryDocument\b[^>]*>", glossary).group(0)
    parts = re.findall(r"<w:docPart>(.*?)</w:docPart>", glossary, re.S)
    bodies = []
    for part in parts[:limit]:
        title = re.search(r'<w:name w:val="([^"]*)"', part)
        body = re.search(r"<w:docPartBody>(.*?)</w:docPartBody>", part, re.S)
        if not body:
            continue
        content = re.sub(r"<w:sectPr\b.*?</w:sectPr>", "", body.group(1), flags=re.S)
        label = (title.group(1).strip() if title else "Building block").replace("&", "&amp;").replace("<", "&lt;")
        brk = '<w:r><w:br w:type="page"/></w:r>' if page_breaks and bodies else ""
        bodies.append(f'<w:p><w:pPr><w:spacing w:before="240" w:after="60"/></w:pPr>{brk}<w:r><w:rPr><w:color w:val="7F7F7F"/>'
                      f'<w:sz w:val="16"/></w:rPr><w:t xml:space="preserve">{label}</w:t></w:r></w:p>{content}')
    sect = ('<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" '
            'w:header="720" w:footer="720" w:gutter="0"/><w:cols w:space="720"/></w:sectPr>')
    document = (root_tag.replace("w:glossaryDocument", "w:document")
                + f"<w:body>{''.join(bodies)}{sect}</w:body></w:document>")
    document = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n' + document
    rels = z.read("word/glossary/_rels/document.xml.rels").decode("utf-8")
    rels = re.sub(r'Target="\.\./([^"]+)"', r'Target="\1"', rels)
    rels = re.sub(r'Target="((?:styles|settings|webSettings|fontTable|numbering|stylesWithEffects)\.xml)"', r'Target="glossary/\1"', rels)
    if "word/theme/theme1.xml" in names:
        rels = rels.replace("</Relationships>", '<Relationship Id="rIdMarkieTheme" Type="http://schemas.openxmlformats.org/officeDocument/2006/'
                                                 'relationships/theme" Target="theme/theme1.xml"/></Relationships>')
    referenced = {"word/" + t for t in re.findall(r'Target="([^"]+)"', rels)}
    types = z.read("[Content_Types].xml").decode("utf-8")
    types = re.sub(r'<Override PartName="/word/document\.xml" ContentType="[^"]*"/>',
                   '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>', types)
    keep = {"[Content_Types].xml", "_rels/.rels", "docProps/core.xml", "docProps/app.xml"} | referenced
    for gone in [n for n in names if n not in keep and n != "word/document.xml"]:
        types = re.sub(rf'<Override PartName="/{re.escape(gone)}"[^>]*/>', "", types)
    root_rels = re.sub(r'<Relationship [^>]*Target="docProps/thumbnail[^"]*"[^>]*/>', "", z.read("_rels/.rels").decode("utf-8"))
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as out:
        out.writestr("[Content_Types].xml", types)
        out.writestr("_rels/.rels", root_rels)
        out.writestr("word/document.xml", document)
        out.writestr("word/_rels/document.xml.rels", rels)
        for name in sorted(keep - {"[Content_Types].xml", "_rels/.rels"}):
            if name in names:
                out.writestr(name, z.read(name))
    write_if_changed(target, buf.getvalue())
    return target


# ---------------------------------------------------------- LibreOffice ----

SUBSTITUTION = """<?xml version="1.0" encoding="UTF-8"?>
<oor:items xmlns:oor="http://openoffice.org/2001/registry" xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">
<item oor:path="/org.openoffice.Office.Common/Font/Substitution"><prop oor:name="Replacement" oor:op="fuse"><value>true</value></prop></item>
<item oor:path="/org.openoffice.Office.Common/Font/Substitution/FontPairs"><node oor:name="_0" oor:op="replace"><prop oor:name="Always" oor:op="fuse"><value>true</value></prop><prop oor:name="OnScreenOnly" oor:op="fuse"><value>false</value></prop><prop oor:name="ReplaceFont" oor:op="fuse"><value>Aptos Display</value></prop><prop oor:name="SubstituteFont" oor:op="fuse"><value>Aptos</value></prop></node></item>
</oor:items>
"""


def libreoffice(files, out):
    soffice = shutil.which("soffice")
    if not soffice:
        print("LibreOffice is not installed; skipping its pages", file=sys.stderr)
        return {}
    profile = out / "lo-profile"
    user = profile / "user"
    if not (user / "registrymodifications.xcu").exists():
        user.mkdir(parents=True, exist_ok=True)
        (user / "registrymodifications.xcu").write_text(SUBSTITUTION)
    fonts = user / "fonts"
    word_fonts = WORD / "DFonts"
    if word_fonts.exists() and not fonts.exists():
        fonts.mkdir()
        for f in word_fonts.iterdir():
            (fonts / f.name).symlink_to(f)
    pdf_dir = out / "lo-pdf"
    pdf_dir.mkdir(parents=True, exist_ok=True)
    # One file per run with a time limit: a few of Word's building-block
    # templates send LibreOffice into a loop, and one stuck file must not
    # stall the rest. A PDF newer than its source is reused.
    for f in files:
        pdf = pdf_dir / (f.stem + ".pdf")
        if pdf.exists() and pdf.stat().st_mtime >= f.stat().st_mtime:
            continue
        try:
            subprocess.run([soffice, "--headless", f"-env:UserInstallation={profile.as_uri()}", "--convert-to", "pdf", "--outdir", str(pdf_dir), str(f)],
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=LO_TIMEOUT)
        except subprocess.TimeoutExpired:
            print(f"LibreOffice timed out on {f.name}; it gets no LibreOffice pages", file=sys.stderr)
    pages = {}
    png_dir = out / "lo-png"
    png_dir.mkdir(exist_ok=True)
    for f in files:
        pdf = pdf_dir / (f.stem + ".pdf")
        if not pdf.exists():
            continue
        for old in png_dir.glob(f"{f.stem}-p*.png"):
            old.unlink()
        sh(["pdftoppm", "-r", str(DPI), "-png", str(pdf), str(png_dir / f"{f.stem}-p")])
        pages[f.stem] = sorted(png_dir.glob(f"{f.stem}-p*.png"), key=lambda p: int(re.search(r"-p-?(\d+)\.png$", p.name).group(1)))
    return pages


# ---------------------------------------------------------------- Markie ----

def markie(files, pages, out, shots_dir):
    script = ROOT / "rust/scripts/ios-word-fidelity.sh"
    if shots_dir:
        return Path(shots_dir)
    if not script.exists():
        print("rust/scripts/ios-word-fidelity.sh is on the rust/ipad branch only; skipping Markie's pages", file=sys.stderr)
        return None
    shots = out / "markie-shots"
    shots.mkdir(parents=True, exist_ok=True)
    listing = out / "markie.list"
    lines = []
    for f in files:
        # ios-word-fidelity.sh skips a file whose last screen is there, so clear old shots.
        for old in shots.glob(f"{f.stem}-s*.png"):
            old.unlink()
        page_points = 792
        if pages.get(f.stem):
            w, h = Image.open(pages[f.stem][0]).size
            page_points = h / DPI * 72
        n = max(1, len(pages.get(f.stem, [])))
        height = n * page_points * 96 / 72 * ZOOM + 150
        screens = min(MAX_SCREENS, 1 + math.ceil(max(0.0, height - VISIBLE_POINTS) / STEP_POINTS) + (1 if n > 1 else 0))
        lines.append(f"{f}\t{f.stem}\t{screens}")
    listing.write_text("\n".join(lines) + "\n")
    env = dict(os.environ, WF_STEP=str(STEP_POINTS))
    sh([str(script), str(listing), str(shots)], cwd=ROOT / "rust", env=env)
    return shots


def paper_crop(shot):
    """The white page in a Markie screenshot, as an array."""
    a = np.asarray(shot.convert("RGB")).astype(np.int16)
    h, w, _ = a.shape
    white = (a == 255).all(axis=2)
    # The rows the paper covers: a landscape page may end above the screen's middle.
    top, bottom = longest_run(white.mean(axis=1) > 0.25)
    band = white[top:bottom] if bottom - top > h // 10 else white[h // 3: 2 * h // 3]
    cols = band.mean(axis=0) > 0.6
    left, right = longest_run(cols)
    if right - left < w // 4:
        return None
    x = left + 6
    rows = white[:, x] & white[:, min(right - 6, w - 1)]
    top, bottom = longest_run(rows)
    return a[top:bottom, left:right].astype(np.uint8)


def longest_run(mask):
    best, start, best_span = (0, 0), None, 0
    for i, v in enumerate(list(mask) + [False]):
        if v and start is None:
            start = i
        elif not v and start is not None:
            if i - start > best_span:
                best, best_span = (start, i), i - start
            start = None
    return best


def stitch(crops):
    sheet = crops[0]
    for crop in crops[1:]:
        if crop.shape[1] != sheet.shape[1]:
            continue
        offset = find_offset(sheet, crop)
        if offset is None:
            continue
        new_rows = crop[sheet.shape[0] - offset:] if offset < sheet.shape[0] else crop
        if len(new_rows) == 0:
            continue
        sheet = np.concatenate([sheet, new_rows], axis=0)
    return sheet


def find_offset(sheet, crop):
    """Where crop's first rows sit in sheet: the busiest band of crop's top
    third, matched against every row of sheet."""
    gray_sheet = sheet.mean(axis=2)
    gray_crop = crop.mean(axis=2)
    band = 160
    third = max(band + 1, len(gray_crop) // 3)
    busy = [gray_crop[y:y + band].std() for y in range(0, third - band, 20)]
    if not busy:
        return None
    y0 = int(np.argmax(busy)) * 20
    probe = gray_crop[y0:y0 + band]
    best, best_y = None, None
    for y in range(0, len(gray_sheet) - band + 1, 2):
        d = np.abs(gray_sheet[y:y + band] - probe).mean()
        if best is None or d < best:
            best, best_y = d, y
    if best is None or best > 6:
        return None
    return best_y - y0


def markie_sheet(shots, name):
    files = sorted(shots.glob(f"{name}-s*.png"), key=lambda p: int(re.search(r"-s(\d+)\.png$", p.name).group(1)))
    crops = [c for c in (paper_crop(Image.open(f)) for f in files) if c is not None]
    if not crops:
        return None
    return Image.fromarray(stitch(crops))


# ----------------------------------------------------------------- pairs ----

def label_font(size):
    for path in ("/System/Library/Fonts/Helvetica.ttc", "/System/Library/Fonts/SFNS.ttf"):
        if Path(path).exists():
            return ImageFont.truetype(path, size)
    return ImageFont.load_default()


def ink_rows(image):
    a = np.asarray(image.convert("L"))
    return int((a < 200).any(axis=1).sum())


def side_by_side(name, lo_pages, sheet, target):
    gap, head = 24, 64
    lo = [Image.open(p).convert("RGB") for p in lo_pages]
    width = max([im.width for im in lo] + ([sheet.width] if sheet else []) + [400])
    lo_height = sum(im.height for im in lo) + gap * max(0, len(lo) - 1)
    height = head + max(lo_height, sheet.height if sheet else 0)
    canvas = Image.new("RGB", (width * 2 + gap * 3, height + gap), (210, 214, 220))
    draw = ImageDraw.Draw(canvas)
    f = label_font(28)
    draw.text((gap, 18), f"LibreOffice (Word's fonts): {name}", fill=(30, 30, 30), font=f)
    draw.text((width + gap * 2, 18), "Markie RS on iPad, 75% zoom, white paper", fill=(30, 30, 30), font=f)
    y = head
    for im in lo:
        canvas.paste(im, (gap, y))
        y += im.height + gap
    if sheet:
        canvas.paste(sheet, (width + gap * 2, head))
    else:
        draw.text((width + gap * 2, head + 20), "(no Markie shot)", fill=(120, 0, 0), font=f)
    canvas.save(target, optimize=True)
    return canvas


def compare(args):
    before, after = Path(args.before).resolve(), Path(args.after).resolve()
    out = Path(args.out).resolve() if args.out else after / "compare"
    out.mkdir(parents=True, exist_ok=True)
    names = sorted({p.name.rsplit("-s", 1)[0] for p in (after / "markie-shots").glob("*-s*.png")})
    if args.only:
        names = [n for n in names if args.only in n]
    gap, head = 24, 64
    for name in names:
        lo_pages = sorted((after / "lo-png").glob(f"{name}-p*.png"), key=lambda p: int(re.search(r"-p-?(\d+)\.png$", p.name).group(1)))
        lo = [Image.open(p).convert("RGB") for p in lo_pages]
        sheets = [markie_sheet(before / "markie-shots", name), markie_sheet(after / "markie-shots", name)]
        width = max([im.width for im in lo] + [s.width for s in sheets if s] + [400])
        lo_height = sum(im.height for im in lo) + gap * max(0, len(lo) - 1)
        height = max([lo_height] + [s.height for s in sheets if s])
        if args.height:
            height = min(height, args.height)
        canvas = Image.new("RGB", (width * 3 + gap * 4, head + height + gap), (210, 214, 220))
        draw = ImageDraw.Draw(canvas)
        f = label_font(28)
        labels = ["LibreOffice, with Word's fonts", "Markie before", "Markie after"]
        for i, label in enumerate(labels):
            draw.text((gap + i * (width + gap), 18), label, fill=(30, 30, 30), font=f)
        y = head
        for im in lo:
            canvas.paste(im, (gap, y))
            y += im.height + gap
        for i, sheet in enumerate(sheets, start=1):
            x = gap + i * (width + gap)
            if sheet:
                canvas.paste(sheet, (x, head))
            else:
                draw.text((x, head + 20), "(no Markie shot)", fill=(120, 0, 0), font=f)
        canvas = canvas.crop((0, 0, canvas.width, head + height + gap))
        if args.scale != 1:
            canvas = canvas.resize((round(canvas.width * args.scale), round(canvas.height * args.scale)), Image.LANCZOS)
        canvas.save(out / f"{name}.png", optimize=True)
        print(f"wrote {out / (name + '.png')}")


def report(out, rows, notes):
    lines = ["# Word fidelity run", "",
             "Left: LibreOffice with Word's own fonts when Word is installed (the stand-in for Word). "
             "Right: Markie RS on the iPad simulator. Both at 144 px per inch.", "",
             "| File | LibreOffice pages | Markie sheet, in pages | Ink rows, Markie / LibreOffice | Picture |", "|---|---|---|---|---|"]
    for name, lo_n, sheet_pages, ratio in rows:
        lines.append(f"| {name} | {lo_n} | {sheet_pages} | {ratio} | [sbs/{name}.png](sbs/{name}.png) |")
    lines += ["", *notes, ""]
    (out / "REPORT.md").write_text("\n".join(lines))


def run(args):
    out = Path(args.out).resolve()
    out.mkdir(parents=True, exist_ok=True)
    corpus = CORPUS
    if args.regenerate:
        corpus = out / "corpus"
        sh([sys.executable, str(Path(__file__).with_name("corpus.py")), str(corpus)])
    files = sorted(corpus.glob("*.docx"))
    notes = []
    if not args.no_templates and WORD.exists():
        files += build_templates(out / "templates")
        notes.append("Files named tpl-* come from Word's templates on this Mac. They stay local: never commit them or their pictures.")
    if args.only:
        files = [f for f in files if args.only in f.name]
    pages = libreoffice(files, out)
    notes.append("LibreOffice drew Word's own fonts from Word.app." if (WORD / "DFonts").exists()
                 else "Word is not installed: LibreOffice drew its own stand-ins.")
    shots = None if args.skip_markie else markie(files, pages, out, args.markie_shots)
    sbs = out / "sbs"
    sbs.mkdir(exist_ok=True)
    rows = []
    for f in files:
        lo_pages = pages.get(f.stem, [])
        sheet = markie_sheet(shots, f.stem) if shots else None
        side_by_side(f.stem, lo_pages, sheet, sbs / f"{f.stem}.png")
        page_px = Image.open(lo_pages[0]).height if lo_pages else 1584
        sheet_pages = f"{sheet.height / page_px:.2f}" if sheet else "n/a"
        lo_ink = sum(ink_rows(Image.open(p)) for p in lo_pages)
        ratio = f"{ink_rows(sheet) / lo_ink:.2f}" if sheet and lo_ink else "n/a"
        rows.append((f.stem, len(lo_pages), sheet_pages, ratio))
        print(f"{f.stem}: {len(lo_pages)} LibreOffice pages, Markie sheet {sheet_pages} pages, ink ratio {ratio}")
    report(out, rows, notes)
    print(f"wrote {out / 'REPORT.md'}")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="command", required=True)
    r = sub.add_parser("run")
    r.add_argument("--out", default=str(ROOT / ".autoloop/runs/word-fidelity"))
    r.add_argument("--no-templates", action="store_true")
    r.add_argument("--regenerate", action="store_true", help="rebuild the corpus into OUT/corpus instead of using the committed one")
    r.add_argument("--only", help="only files whose name contains this")
    r.add_argument("--skip-markie", action="store_true")
    r.add_argument("--markie-shots", help="use screenshots already taken (NAME-sN.png)")
    c = sub.add_parser("compare")
    c.add_argument("before")
    c.add_argument("after")
    c.add_argument("--out")
    c.add_argument("--only")
    c.add_argument("--scale", type=float, default=1.0)
    c.add_argument("--height", type=int, help="crop to this many pixels of page, before scaling")
    args = parser.parse_args()
    if args.command == "run":
        run(args)
    elif args.command == "compare":
        compare(args)


if __name__ == "__main__":
    main()
