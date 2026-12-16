#!/usr/bin/env bash
# Word fidelity harness, Markie's half (ENG-9515): seed Word files in Markie's
# Documents/Markie/word-fidelity folder on the simulator named by
# MARKIE_SIM_DEVICE and shoot each one with WordFidelityOTests.
#   scripts/ios-word-fidelity.sh <list> <out-dir>
# <list> has one line per file: <path on this Mac> TAB <name> TAB <screens>.
# rust/scripts/word-fidelity/harness.py writes the list and calls this; run
# scripts/ios-sim.sh run first so the app is installed. WF_STEP sets the
# points scrolled between screens (default 1000).
set -euo pipefail
cd "$(dirname "$0")/.."
LIST="$1"
OUT="$(mkdir -p "$2" && cd "$2" && pwd)"
DEVICE_NAME="${MARKIE_SIM_DEVICE:-Markie iPad spike}"
UDID="$(xcrun simctl list devices | grep -F "    $DEVICE_NAME (" | sed -n 's/.*(\([0-9A-F-]\{36\}\)).*/\1/p' | head -1)"
[[ -n "$UDID" ]] || { echo "no simulator named $DEVICE_NAME; run scripts/ios-sim.sh run first" >&2; exit 1; }
DATA="$(xcrun simctl get_app_container "$UDID" com.zvn.markie.rs.ipadspike data)"
DOCS="$DATA/Documents/Markie/word-fidelity"
rm -rf "$DOCS"
mkdir -p "$DOCS" "$DATA/tmp"
SEEDED="$DATA/tmp/word-fidelity.list"
xcrun simctl ui "$UDID" appearance light
# Now and then the simulator fails to start the app ("does not have a process
# ID"), which ends the test. Run again for the files with no last screen yet.
for attempt in 1 2 3; do
  : > "$SEEDED"
  while IFS=$'\t' read -r path name screens; do
    [[ -n "$path" ]] || continue
    [[ -f "$OUT/$name-s$screens.png" ]] && continue
    cp "$path" "$DOCS/$name.docx"
    printf '%s\t%s\t%s\n' "$DOCS/$name.docx" "$name" "$screens" >> "$SEEDED"
  done < "$LIST"
  [[ -s "$SEEDED" ]] || exit 0
  ((attempt == 1)) || echo "ios-word-fidelity: run $attempt for $(wc -l < "$SEEDED" | tr -d ' ') files a failed launch left out" >&2
  TEST_RUNNER_WF_LIST="$SEEDED" TEST_RUNNER_WF_OUT="$OUT" TEST_RUNNER_WF_STEP="${WF_STEP:-1000}" \
    MARKIE_UITEST_CLASS=WordFidelityOTests scripts/ios-uitest.sh "$OUT" && exit 0
done
exit 1
