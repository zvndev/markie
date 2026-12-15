#!/usr/bin/env bash
# iPad lane I (ENG-9448): the library, settings and Markie Cloud checks.
# Seeds a folder in "On My iPad" for Add Folder, then runs
# IpadILibraryCloudTests on the simulator named by MARKIE_SIM_DEVICE.
# Screenshots land in $1.
#   scripts/ios-uitest-library-cloud.sh <out-dir> [testI1ProjectsDragByFinger]
# The Cloud test needs a scratch server: set I_CLOUD (a localhost address),
# I_EMAIL and I_PASSWORD for an account on it, for example one started with
# docs/rust-port/SCREEN.md's servers.sh and seeded with made-up users. Without
# them it is skipped. Never point it at Markie Cloud or a real account.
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
mkdir -p "$LOCAL/Field notes"
printf '# Trail log\n\nMade-up notes from a walk, for the Add Folder test.\n' > "$LOCAL/Field notes/Trail log.md"
printf '# Gear list\n\n- Boots\n- Water\n' > "$LOCAL/Field notes/Gear list.md"
DATA="$(xcrun simctl get_app_container "$UDID" com.zvn.markie.rs.ipadspike data)"
mkdir -p "$DATA/Documents/Markie"
cp ios/iPad-services.md "$DATA/Documents/Markie/"
# xcodebuild hands TEST_RUNNER_ variables to the test runner.
export TEST_RUNNER_I_CLOUD="${I_CLOUD:-}" TEST_RUNNER_I_EMAIL="${I_EMAIL:-}" TEST_RUNNER_I_PASSWORD="${I_PASSWORD:-}"
MARKIE_UITEST_CLASS=IpadILibraryCloudTests scripts/ios-uitest.sh "$1" ${2:+"$2"}
