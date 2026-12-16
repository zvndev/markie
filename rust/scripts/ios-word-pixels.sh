#!/usr/bin/env bash
# iPad lane M (ENG-9512): the Word view at fixed places (top, middle, end,
# zoomed in and out), for comparing two builds pixel for pixel. Copies the
# fixture into Markie's Documents/Markie on the simulator named by
# MARKIE_SIM_DEVICE, pins the status bar's clock, and runs testMWordPixels
# (WordViewMTests.swift) on the installed app. Screenshots land in $1 as
# m-<n>-<place>.png. The places are set for scripts/bench/gen-fixtures.py's
# doc-50p.docx.
#   scripts/ios-word-pixels.sh <out-dir> <fixture.docx>
set -euo pipefail
cd "$(dirname "$0")/.."
DEVICE_NAME="${MARKIE_SIM_DEVICE:-Markie iPad spike}"
UDID="$(xcrun simctl list devices | grep -F "    $DEVICE_NAME (" | sed -n 's/.*(\([0-9A-F-]\{36\}\)).*/\1/p' | head -1)"
[[ -n "$UDID" ]] || { echo "no simulator named $DEVICE_NAME; run scripts/ios-sim.sh run first" >&2; exit 1; }
DATA="$(xcrun simctl get_app_container "$UDID" com.zvn.markie.rs.ipadspike data)"
OUT="$1"; name="$(basename "$2")"
mkdir -p "$OUT" "$DATA/Documents/Markie"
cp "$2" "$DATA/Documents/Markie/$name"
# The same clock and battery in every shot.
xcrun simctl status_bar "$UDID" override --time 9:41 --batteryState charged --batteryLevel 100 --wifiBars 3
TEST_RUNNER_M_PIXELS_FILE="$name" scripts/ios-uitest.sh "$OUT" testMWordPixels
