#!/usr/bin/env bash
# iPad lane J (ENG-9449): kill Markie in the middle of saving a file from
# outside the app, and check the file is never left cut short. Seeds a large
# made-up Markdown file in the Files app's "On My iPad" storage, outside
# Markie's container, then runs SafeSaveJTests on the simulator named by
# MARKIE_SIM_DEVICE. Screenshots land in $1.
#   scripts/ios-uitest-safe-save.sh <out-dir> [testJ2SafeSaveSurvivesAKill]
set -euo pipefail
cd "$(dirname "$0")/.."
DEVICE_NAME="${MARKIE_SIM_DEVICE:-Markie iPad spike}"
UDID="$(xcrun simctl list devices | grep -F "    $DEVICE_NAME (" | sed -n 's/.*(\([0-9A-F-]\{36\}\)).*/\1/p' | head -1)"
[[ -n "$UDID" ]] || { echo "no simulator named $DEVICE_NAME; run scripts/ios-sim.sh run first" >&2; exit 1; }
GROUPS_DIR="$HOME/Library/Developer/CoreSimulator/Devices/$UDID/data/Containers/Shared/AppGroup"
LOCAL=""
for meta in "$GROUPS_DIR"/*/.com.apple.mobile_container_manager.metadata.plist; do
  if [[ "$(plutil -extract MCMMetadataIdentifier raw "$meta" 2>/dev/null)" == group.com.apple.FileProvider.LocalStorage ]]; then
    LOCAL="$(dirname "$meta")/File Provider Storage"
  fi
done
[[ -n "$LOCAL" ]] || { echo "the Files app's local storage was not found" >&2; exit 1; }
ORIGINAL="$(scripts/ios-seed-safe-save.sh "$LOCAL")"
OUTSIDE_DOC="$LOCAL/Lane J/safe-save.md" OUTSIDE_ORIGINAL="$ORIGINAL" \
  MARKIE_UITEST_CLASS=SafeSaveJTests scripts/ios-uitest.sh "$1" ${2:+"$2"}
