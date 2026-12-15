#!/usr/bin/env bash
# iPad lane G (ENG-9434): touch selection polish. Copies lane C's fixtures
# fresh into Markie's Documents/Markie, lets the test runner read what Markie
# copies, then runs the G tests (SelectionGTests.swift) on the simulator named
# by MARKIE_SIM_DEVICE. Screenshots land in $1.
#   scripts/ios-uitest-selection.sh <out-dir> [testG1RichAcrossParagraphs ...]
set -euo pipefail
cd "$(dirname "$0")/.."
DEVICE_NAME="${MARKIE_SIM_DEVICE:-Markie iPad spike}"
UDID="$(xcrun simctl list devices | grep -F "    $DEVICE_NAME (" | sed -n 's/.*(\([0-9A-F-]\{36\}\)).*/\1/p' | head -1)"
[[ -n "$UDID" ]] || { echo "no simulator named $DEVICE_NAME; run scripts/ios-sim.sh run first" >&2; exit 1; }
DATA="$(xcrun simctl get_app_container "$UDID" com.zvn.markie.rs.ipadspike data)"
OUT="$1"; shift
mkdir -p "$OUT"
TESTS=("$@")
if [[ ${#TESTS[@]} -eq 0 ]]; then
  TESTS=(testG1RichAcrossParagraphs testG2WordAcrossParagraphs testG3MenuOrderMatchesIOS
    testG4SourceHighlightClears testG5AutoscrollWhileDragging testG6DoubleAndTripleTap
    testG7KeyboardAfterSelection testG8DragTextOut testG9DragFileOut)
fi
# The runner reads the pasteboard after Markie copies; set its "Paste from
# Other Apps" to Allow on this simulator only (as ios-uitest-files.sh does
# for Markie).
for client in com.zvn.markie.spike.SpikeUITests.xctrunner com.zvn.markie.rs.ipadspike; do
  sqlite3 "$HOME/Library/Developer/CoreSimulator/Devices/$UDID/data/Library/TCC/TCC.db" \
    "insert or replace into access (service, client, client_type, auth_value, auth_reason, auth_version)
     values ('kTCCServicePasteboard', '$client', 0, 2, 4, 2)"
done
status=0
for test in "${TESTS[@]}"; do
  # Each test edits its fixture; start from the committed one.
  mkdir -p "$DATA/Documents/Markie"
  cp ios/selection/selection.md ios/selection/selection.txt ios/selection/selection.docx "$DATA/Documents/Markie/"
  if scripts/ios-uitest.sh "$OUT" "$test" > "$OUT/$test.log" 2>&1; then
    echo "$test passed"
  else
    echo "$test FAILED (see $OUT/$test.log)"; status=1
  fi
done
exit $status
