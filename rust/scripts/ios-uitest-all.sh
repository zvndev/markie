#!/usr/bin/env bash
# The whole iPad UI suite in one xcodebuild run: every lane's tests, after
# seeding every lane's files, on the simulator named by MARKIE_SIM_DEVICE.
# Screenshots and logs land in $1.
#   scripts/ios-uitest-all.sh <out-dir>
# Install the app first (scripts/ios-sim.sh run). Lane H's perf test runs only
# from scripts/ios-perf-large.sh, and its two probes only with H_PROBE set
# (ios-uitest-editors.sh). Lane I's Cloud test runs
# when I_CLOUD, I_EMAIL and I_PASSWORD name a scratch server and a made-up
# account on it (see ios-uitest-library-cloud.sh); otherwise it is skipped.
# Lane J's suites (AuditJTests, SafeSaveJTests) run here too, seeded by the
# same scripts as ios-uitest-audit.sh and ios-uitest-safe-save.sh. Lane L's
# LaunchLTests checks every launch draws; L_LAUNCHES sets how many relaunches.
# Lane O's WordFidelityOTests and lane M's testMWordPixels skip here: only
# ios-word-fidelity.sh and ios-word-pixels.sh run them.
set -euo pipefail
cd "$(dirname "$0")/.."
OUT="$1"
mkdir -p "$OUT"
DEVICE_NAME="${MARKIE_SIM_DEVICE:-Markie iPad spike}"
UDID="$(xcrun simctl list devices | grep -F "    $DEVICE_NAME (" | sed -n 's/.*(\([0-9A-F-]\{36\}\)).*/\1/p' | head -1)"
[[ -n "$UDID" ]] || { echo "no simulator named $DEVICE_NAME; run scripts/ios-sim.sh run first" >&2; exit 1; }
SIM="$HOME/Library/Developer/CoreSimulator/Devices/$UDID/data"
GROUPS_DIR="$SIM/Containers/Shared/AppGroup"
LOCAL=""
for meta in "$GROUPS_DIR"/*/.com.apple.mobile_container_manager.metadata.plist; do
  if [[ "$(plutil -extract MCMMetadataIdentifier raw "$meta" 2>/dev/null)" == group.com.apple.FileProvider.LocalStorage ]]; then
    LOCAL="$(dirname "$meta")/File Provider Storage"
  fi
done
[[ -n "$LOCAL" ]] || { echo "the Files app's local storage was not found" >&2; exit 1; }
DATA="$(xcrun simctl get_app_container "$UDID" com.zvn.markie.rs.ipadspike data)"
# The tests read the screen in light appearance: LaunchLTests counts a launch
# as drawn once its screenshot is bright (as ios-word-fidelity.sh also sets).
xcrun simctl ui "$UDID" appearance light

# The spike's and lane E's documents.
mkdir -p "$DATA/Documents/Markie" "$DATA/tmp" "$LOCAL/Field notes"
cp ios/iPad-spike.md ios/iPad-services.md "$DATA/Documents/Markie/"
# Lanes C and G: the selection fixtures.
# Each test edits its fixture, so the tests copy it fresh from these clean ones.
mkdir -p "$DATA/tmp/selection-fixtures"
cp ios/selection/selection.md ios/selection/selection.txt ios/selection/selection.docx "$DATA/Documents/Markie/"
cp ios/selection/selection.md ios/selection/selection.txt ios/selection/selection.docx "$DATA/tmp/selection-fixtures/"
# Lane H: the editors fixtures, fresh in Documents/Markie and clean in tmp.
cp ios/editors/* "$DATA/Documents/Markie/"
cp ios/editors/* "$DATA/tmp/selection-fixtures/"
# Lane B: a file in On My iPad, a file to drop, a document to paste into.
printf '# Opened from On My iPad\n\nThis file lives in the Files app'"'"'s local storage, outside Markie'"'"'s container.\nMarkie opened it in place through the Files picker.\n' > "$LOCAL/lane-b-open.md"
rm -f "$LOCAL"/document*.pdf
printf '# Dropped on Markie\n\nThis file arrived through UIKit drag and drop.\n' > "$DATA/tmp/lane-b-dropped.md"
printf '# Paste an image\n\nThe image goes below this line.\n' > "$DATA/Documents/Markie/lane-b-paste.md"
# Lane I: a folder in On My iPad for Add Folder.
printf '# Trail log\n\nMade-up notes from a walk, for the Add Folder test.\n' > "$LOCAL/Field notes/Trail log.md"
printf '# Gear list\n\n- Boots\n- Water\n' > "$LOCAL/Field notes/Gear list.md"
# Lane J: the audit fixtures, and a large file in On My iPad saved from outside.
scripts/ios-seed-audit.sh "$DATA"
OUTSIDE_ORIGINAL="$(scripts/ios-seed-safe-save.sh "$LOCAL")"
export TEST_RUNNER_J_AUDIT=1 OUTSIDE_DOC="$LOCAL/Lane J/safe-save.md" OUTSIDE_ORIGINAL
[[ -z "${L_LAUNCHES:-}" ]] || export TEST_RUNNER_L_LAUNCHES="$L_LAUNCHES"
# Paste from other apps: Allow, for Markie and the test runner (lanes B, C, G).
for client in com.zvn.markie.rs.ipadspike com.zvn.markie.spike.SpikeUITests.xctrunner; do
  sqlite3 "$SIM/Library/TCC/TCC.db" \
    "insert or replace into access (service, client, client_type, auth_value, auth_reason, auth_version)
     values ('kTCCServicePasteboard', '$client', 0, 2, 4, 2)"
done

# Only when set: an empty variable still reaches the test, which would then
# try a server that is not there instead of skipping.
if [[ -n "${I_CLOUD:-}" ]]; then
  export TEST_RUNNER_I_CLOUD="$I_CLOUD" TEST_RUNNER_I_EMAIL="${I_EMAIL:-}" TEST_RUNNER_I_PASSWORD="${I_PASSWORD:-}"
fi
status=0
MARKIE_UITEST_CLASS= scripts/ios-uitest.sh "$OUT" > "$OUT/xcodebuild.log" 2>&1 || status=$?
grep -E "^Test Case .*(passed|failed|skipped)" "$OUT/xcodebuild.log" | sed -E 's/^Test Case .-\[SpikeUITests\.//; s/\]. / /' | tee "$OUT/summary.txt"
pdf="$LOCAL/document.pdf"
if [[ -s "$pdf" && "$(head -c 5 "$pdf")" == "%PDF-" ]]; then
  echo "export check: a PDF of $(wc -c < "$pdf" | tr -d ' ') bytes in On My iPad" | tee -a "$OUT/summary.txt"
else
  echo "export check: no PDF in On My iPad" | tee -a "$OUT/summary.txt"; status=1
fi
echo "$(grep -c ' passed ' "$OUT/summary.txt") passed, $(grep -c ' failed ' "$OUT/summary.txt") failed, $(grep -c ' skipped ' "$OUT/summary.txt") skipped" | tee -a "$OUT/summary.txt"
exit $status
