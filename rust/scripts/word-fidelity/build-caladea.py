#!/usr/bin/env python3
"""Rebuild the bundled Caladea, Markie's stand-in for Cambria, from ChromeOS's 2013 build.

A maintainer tool, not part of any build: the woff2 files it writes are
committed. Caladea 1.002 from ChromiumOS's "crosextrafonts" is the build that
keeps Cambria's letter widths and line height; the 1.001 build in the Google
Fonts repository does not (it is about 4.5% narrower). It is Apache-2.0, and
the tarball carries no license file, so LICENSE.txt is the font's own
copyright line and license name (its name table) above the Apache-2.0 text.

It downloads one pinned file from ChromiumOS's official mirror, checks its
SHA-256, reads the four TrueType files with fontTools only, and cuts them the
way scripts/fonts/build-fonts.py on main cuts every bundled family: Latin and
Latin Extended, no TrueType hinting, woff2. It writes

  src/assets/fonts/caladea/Caladea-*.woff2   the font files
  src/assets/fonts/caladea/LICENSE.txt       the license

and prints each file's size and SHA-256 for rust/crates/markie-core/data/fonts.json.

Needs Python 3 with fonttools and brotli. Run from the repo root:
  python3 -I rust/scripts/word-fidelity/build-caladea.py
"""
import hashlib
import io
import sys
import tarfile
import urllib.request
from pathlib import Path

from fontTools.subset import Options, Subsetter
from fontTools.ttLib import TTFont

ROOT = Path(__file__).resolve().parents[3]
OUT = ROOT / "src/assets/fonts/caladea"
APACHE = ROOT / "src/assets/fonts/roboto-slab/LICENSE.txt"
URL = "https://commondatastorage.googleapis.com/chromeos-localmirror/distfiles/crosextrafonts-20130214.tar.gz"
SHA256 = "c48d1c2fd613c9c06c959c34da7b8388059e2408d2bb19845dc3ed35f76e4d09"
FILES = ("Caladea-Regular", "Caladea-Italic", "Caladea-Bold", "Caladea-BoldItalic")

# The same ranges as scripts/fonts/build-fonts.py on main: Google Fonts' own
# "latin" and "latin-ext" subsets, plus the arrows and a few comparison signs.
RANGES = (
    "0000-00FF,0131,0152-0153,02BB-02BC,02C6,02DA,02DC,0304,0308,0329,2000-206F,"
    "20AC,2122,2190-2193,2212,2215,FEFF,FFFD,"
    "0100-02BA,02BD-02C5,02C7-02CC,02CE-02D7,02DD-02FF,1D00-1DBF,1E00-1E9F,"
    "1EF2-1EFF,2020,20A0-20AB,20AD-20C0,2113,2C60-2C7F,A720-A7FF,"
    "2260,2264-2265,2248,221E,25CF,25CB,2713,2717"
)


def unicodes():
    result = []
    for part in RANGES.split(","):
        start, _, end = part.partition("-")
        result.extend(range(int(start, 16), int(end or start, 16) + 1))
    return result


def main():
    with urllib.request.urlopen(URL) as response:
        archive = response.read()
    digest = hashlib.sha256(archive).hexdigest()
    if digest != SHA256:
        sys.exit(f"{URL} has SHA-256 {digest}, expected {SHA256}")
    fonts = {}
    with tarfile.open(fileobj=io.BytesIO(archive), mode="r:gz") as tar:
        for member in tar.getmembers():
            name = Path(member.name).name
            if member.isfile() and name.endswith(".ttf") and name[:-4] in FILES:
                fonts[name[:-4]] = tar.extractfile(member).read()
    missing = [name for name in FILES if name not in fonts]
    if missing:
        sys.exit(f"missing from the archive: {', '.join(missing)}")

    OUT.mkdir(parents=True, exist_ok=True)
    for old in OUT.glob("*.woff2"):
        old.unlink()
    first = TTFont(io.BytesIO(fonts[FILES[0]]))
    names = first["name"]
    header = (
        f"Caladea {names.getDebugName(5).replace('Version ', '')}, ChromeOS build (crosextrafonts-20130214)\n"
        f"{names.getDebugName(0)}\n"
        f"{names.getDebugName(13)}: {names.getDebugName(14)}\n"
        f"Source: {URL}\n"
        f"SHA-256 of the source archive: {SHA256}\n"
        # Apache-2.0 section 4(b): modified files carry a notice saying so.
        "Modified for Markie: cut to Latin and Latin Extended, TrueType hinting removed, converted to woff2.\n\n"
    )
    (OUT / "LICENSE.txt").write_text(header + APACHE.read_text())

    for name in FILES:
        # Keep the source's own timestamp, so two runs write the same bytes.
        font = TTFont(io.BytesIO(fonts[name]), recalcTimestamp=False)
        options = Options()
        options.flavor = "woff2"
        options.layout_features += ["tnum", "lnum", "pnum", "onum", "zero", "case"]
        options.name_IDs = [0, 1, 2, 3, 4, 5, 6, 13, 14]
        options.notdef_outline = True
        options.hinting = False
        options.drop_tables += ["DSIG"]
        subsetter = Subsetter(options)
        subsetter.populate(unicodes=unicodes())
        subsetter.subset(font)
        font.flavor = "woff2"
        target = OUT / f"{name}.woff2"
        font.save(target)
        data = target.read_bytes()
        print(f"caladea/{name}.woff2 {len(data)} {hashlib.sha256(data).hexdigest()}")


if __name__ == "__main__":
    main()
