#!/usr/bin/env bash
# iPad spike: run the XCUITest steps against the installed Markie RS on the
# headless "Markie iPad spike" simulator. Screenshots land in $1.
#   scripts/ios-uitest.sh <out-dir> [test name, e.g. test3Typing]
set -euo pipefail
cd "$(dirname "$0")/.."
OUT="$(cd "$1" && pwd)"
UDID="$(xcrun simctl list devices | sed -n 's/.*Markie iPad spike (\([0-9A-F-]*\)).*/\1/p' | head -1)"
DATA="$(xcrun simctl get_app_container "$UDID" com.zvn.markie.rs.ipadspike data)"
ONLY=()
[[ -n "${2:-}" ]] && ONLY=(-only-testing:"SpikeUITests/MarkieSpikeTests/$2")
cd ios/UITests
[[ -d MarkieSpikeUITests.xcodeproj ]] || xcodegen generate >/dev/null
TEST_RUNNER_SPIKE_OUT="$OUT" TEST_RUNNER_SPIKE_DOC="$DATA/Documents/Markie/iPad-spike.md" \
  xcodebuild test -project MarkieSpikeUITests.xcodeproj -scheme SpikeUITests \
  -destination "id=$UDID" -derivedDataPath "${CARGO_TARGET_DIR:-../../target}/uitest-dd" ${ONLY[@]+"${ONLY[@]}"}
