#!/usr/bin/env bash
# iPad lane J (ENG-9449): seed made-up fixtures (Word, RTF, ODT, HTML,
# Darkmown, an MP4) in Markie's Documents/Markie folder on the simulator named
# by MARKIE_SIM_DEVICE, then run AuditJTests. Screenshots land in $1.
#   scripts/ios-uitest-audit.sh <out-dir> [testK01WordEditSave]
set -euo pipefail
cd "$(dirname "$0")/.."
DEVICE_NAME="${MARKIE_SIM_DEVICE:-Markie iPad spike}"
UDID="$(xcrun simctl list devices | grep -F "    $DEVICE_NAME (" | sed -n 's/.*(\([0-9A-F-]\{36\}\)).*/\1/p' | head -1)"
[[ -n "$UDID" ]] || { echo "no simulator named $DEVICE_NAME; run scripts/ios-sim.sh run first" >&2; exit 1; }
DATA="$(xcrun simctl get_app_container "$UDID" com.zvn.markie.rs.ipadspike data)"
scripts/ios-seed-audit.sh "$DATA"
TEST_RUNNER_J_AUDIT=1 MARKIE_UITEST_CLASS=AuditJTests scripts/ios-uitest.sh "$1" ${2:+"$2"}
