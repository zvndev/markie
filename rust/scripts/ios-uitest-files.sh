#!/usr/bin/env bash
# iPad lane B (ENG-9429): seed the files the Files picker and drag and drop
# tests use, then run LaneBFilesTests on the simulator named by
# MARKIE_SIM_DEVICE. Screenshots land in $1.
#   scripts/ios-uitest-files.sh <out-dir> [testB1OpenFromOnMyIPad]
set -euo pipefail
cd "$(dirname "$0")/.."
DEVICE_NAME="${MARKIE_SIM_DEVICE:-Markie iPad spike}"
UDID="$(xcrun simctl list devices | grep -F "    $DEVICE_NAME (" | sed -n 's/.*(\([0-9A-F-]\{36\}\)).*/\1/p' | head -1)"
[[ -n "$UDID" ]] || { echo "no simulator named $DEVICE_NAME; run scripts/ios-sim.sh run first" >&2; exit 1; }
GROUPS_DIR="$HOME/Library/Developer/CoreSimulator/Devices/$UDID/data/Containers/Shared/AppGroup"
# "On My iPad" is the Files app's local storage, a shared app group.
LOCAL=""
for meta in "$GROUPS_DIR"/*/.com.apple.mobile_container_manager.metadata.plist; do
  if [[ "$(plutil -extract MCMMetadataIdentifier raw "$meta" 2>/dev/null)" == group.com.apple.FileProvider.LocalStorage ]]; then
    LOCAL="$(dirname "$meta")/File Provider Storage"
  fi
done
[[ -n "$LOCAL" ]] || { echo "the Files app's local storage was not found" >&2; exit 1; }
mkdir -p "$LOCAL"
cat > "$LOCAL/lane-b-open.md" <<'MD'
# Opened from On My iPad

This file lives in the Files app's local storage, outside Markie's container.
Markie opened it in place through the Files picker.
MD
# Exports land here too; clear the last run's.
rm -f "$LOCAL"/document*.pdf
DATA="$(xcrun simctl get_app_container "$UDID" com.zvn.markie.rs.ipadspike data)"
mkdir -p "$DATA/tmp"
cat > "$DATA/tmp/lane-b-dropped.md" <<'MD'
# Dropped on Markie

This file arrived through UIKit drag and drop.
MD
# The paste test pastes into a fresh document beside the spike document.
mkdir -p "$DATA/Documents/Markie"
rm -f "$DATA/Documents/Markie"/pasted-image-*.png
cat > "$DATA/Documents/Markie/lane-b-paste.md" <<'MD'
# Paste an image

The image goes below this line.
MD
# The paste test: set Markie's "Paste from Other Apps" to Allow on this
# simulator only. Left at Ask, the simulator hands the paste nothing and shows
# no prompt, even for the keyboard's Paste button. simctl privacy has no
# pasteboard service, so write the simulator's own TCC row.
sqlite3 "$HOME/Library/Developer/CoreSimulator/Devices/$UDID/data/Library/TCC/TCC.db" \
  "insert or replace into access (service, client, client_type, auth_value, auth_reason, auth_version)
   values ('kTCCServicePasteboard', 'com.zvn.markie.rs.ipadspike', 0, 2, 4, 2)"
echo "seeded: $LOCAL"
status=0
MARKIE_UITEST_CLASS=LaneBFilesTests scripts/ios-uitest.sh "$1" ${2:+"$2"} || status=$?
# The export test leaves a PDF in On My iPad.
if [[ -z "${2:-}" || "${2:-}" == testB2* ]]; then
  pdf="$LOCAL/document.pdf"
  if [[ -s "$pdf" && "$(head -c 5 "$pdf")" == "%PDF-" ]]; then
    echo "export check: $pdf is a PDF of $(wc -c < "$pdf" | tr -d ' ') bytes" | tee -a "$1/lane-b.log"
  else
    echo "export check: no PDF at $pdf" | tee -a "$1/lane-b.log"; status=1
  fi
fi
exit $status
