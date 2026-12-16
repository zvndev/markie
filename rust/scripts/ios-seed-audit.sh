#!/usr/bin/env bash
# iPad lane J (ENG-9449): the made-up fixtures AuditJTests opens (Word, RTF,
# ODT, HTML, Darkmown, an MP4), in Markie's Documents/Markie folder.
# Used by ios-uitest-audit.sh and ios-uitest-all.sh.
#   scripts/ios-seed-audit.sh <Markie's data container>
set -euo pipefail
cd "$(dirname "$0")/.."
DOCS="$1/Documents/Markie"
mkdir -p "$DOCS"
TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
[[ -f "$DOCS/report.docx" ]] || CARGO_TARGET_DIR="$TARGET_DIR" cargo run -q -p markie-office-view --example sample_docx -- "$DOCS/report.docx"
cp crates/markie-office/tests/fixtures/textedit-report.rtf "$DOCS/report.rtf"
printf '{\\rtf1\\ansi\\deff0{\\fonttbl{\\f0 Helvetica;}}\n\\f0\\fs24 A plain made-up note.\\par\nA second paragraph.\\par\n}\n' > "$DOCS/simple.rtf"
cp crates/markie-office/tests/fixtures/libreoffice-report.odt "$DOCS/report.odt"
cp crates/markie-web/tests/fixtures/Everything.wd "$DOCS/Everything.wd"
# The picture Everything.wd names, so its preview shows one (18.5, 18.10).
if [[ ! -f "$DOCS/pic.png" ]] && command -v ffmpeg >/dev/null; then
  ffmpeg -loglevel error -f lavfi -i testsrc=size=320x180 -frames:v 1 "$DOCS/pic.png"
fi
cp ios/iPad-spike.md "$DOCS/iPad-spike.md"
cat > "$DOCS/page.html" <<'HTML'
<!doctype html><html><head><title>A made-up page</title></head>
<body><h1>A made-up page</h1><p>Markie asks before it turns this into a document.</p></body></html>
HTML
if [[ ! -f "$DOCS/clip.mp4" ]] && command -v ffmpeg >/dev/null; then
  ffmpeg -loglevel error -f lavfi -i testsrc=duration=4:size=640x360:rate=24 -pix_fmt yuv420p "$DOCS/clip.mp4"
fi
printf '# A clip\n\nAn MP4 beside the file plays inline.\n\n![A test clip](clip.mp4)\n' > "$DOCS/clip.md"
