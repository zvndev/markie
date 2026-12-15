#!/usr/bin/env bash
# iPad agent E: matches a face on the simulator named by MARKIE_SIM_DEVICE
# whenever the XCUITest leaves face-match.request in <out-dir>. Run it beside
# scripts/ios-uitest.sh; it stops after 10 minutes.
#   MARKIE_SIM_DEVICE="Markie iPad E" scripts/ios-face-match.sh <out-dir> &
set -euo pipefail
OUT="$1"
DEVICE_NAME="${MARKIE_SIM_DEVICE:-Markie iPad spike}"
UDID="$(xcrun simctl list devices | grep -F "    $DEVICE_NAME (" | sed -n 's/.*(\([0-9A-F-]\{36\}\)).*/\1/p' | head -1)"
# Face ID enrolled, so LocalAuthentication offers it.
xcrun simctl spawn "$UDID" notifyutil -s com.apple.BiometricKit.enrollmentChanged 1
xcrun simctl spawn "$UDID" notifyutil -p com.apple.BiometricKit.enrollmentChanged
end=$((SECONDS + 600))
while (( SECONDS < end )); do
  if [[ -f "$OUT/face-match.request" ]]; then
    rm -f "$OUT/face-match.request"
    sleep 1
    xcrun simctl spawn "$UDID" notifyutil -p com.apple.BiometricKit_Sim.pearl.match
    echo "matched a face"
  fi
  sleep 0.5
done
