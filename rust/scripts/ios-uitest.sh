#!/usr/bin/env bash
# iPad spike: run the XCUITest steps against the installed Markie RS on the
# headless simulator named by MARKIE_SIM_DEVICE (default "Markie iPad spike"). Screenshots land in $1.
#   scripts/ios-uitest.sh <out-dir> [test name, e.g. test3Typing]
set -euo pipefail
cd "$(dirname "$0")/.."
OUT="$(cd "$1" && pwd)"
DEVICE_NAME="${MARKIE_SIM_DEVICE:-Markie iPad spike}"
UDID="$(xcrun simctl list devices | grep -F "    $DEVICE_NAME (" | sed -n 's/.*(\([0-9A-F-]\{36\}\)).*/\1/p' | head -1)"
DATA="$(xcrun simctl get_app_container "$UDID" com.zvn.markie.rs.ipadspike data)"
ONLY=()
[[ -n "${2:-}" ]] && ONLY=(-only-testing:"SpikeUITests/MarkieSpikeTests/$2")
cd ios/UITests
[[ -d MarkieSpikeUITests.xcodeproj ]] || xcodegen generate >/dev/null
# SPIKE_DOC picks another file to launch with; SPIKE_ROW_X and _Y a Recent card (lane D).
TEST_RUNNER_SPIKE_OUT="$OUT" TEST_RUNNER_SPIKE_DOC="${SPIKE_DOC:-$DATA/Documents/Markie/iPad-spike.md}" \
  TEST_RUNNER_SPIKE_ROW_X="${SPIKE_ROW_X:-}" TEST_RUNNER_SPIKE_ROW_Y="${SPIKE_ROW_Y:-}" \
  xcodebuild test -project MarkieSpikeUITests.xcodeproj -scheme SpikeUITests \
  -destination "id=$UDID" -derivedDataPath "${CARGO_TARGET_DIR:-../../target}/uitest-dd" ${ONLY[@]+"${ONLY[@]}"}
