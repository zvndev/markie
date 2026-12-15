#!/usr/bin/env bash
# iPad spike (docs/rust-port/IPAD-SPIKE.md): build Markie RS for the iPad
# simulator, wrap it in an .app, and run it on a headless simulator.
#
#   scripts/ios-sim.sh build            # cargo build + .app bundle
#   scripts/ios-sim.sh run [file.md]    # build, boot, install, copy a file into Documents, launch
#   scripts/ios-sim.sh shot out.png     # screenshot of the running simulator
#
# The simulator boots headless: Simulator.app is never opened.
set -euo pipefail
cd "$(dirname "$0")/.."

TARGET=aarch64-apple-ios-sim
TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
APP="$TARGET_DIR/ipad-spike/MarkieRS.app"
BUNDLE_ID=com.zvn.markie.rs.ipadspike
# Each agent or person sets MARKIE_SIM_DEVICE to a simulator of its own.
DEVICE_NAME="${MARKIE_SIM_DEVICE:-Markie iPad spike}"
DEVICE_TYPE=com.apple.CoreSimulator.SimDeviceType.iPad-Pro-13-inch-M5-12GB
JOBS="${JOBS:-6}"

device_udid() {
  xcrun simctl list devices -j | python3 -c '
import json, sys
name = sys.argv[1]
for runtime, devices in json.load(sys.stdin)["devices"].items():
    for d in devices:
        if d["name"] == name and d.get("isAvailable"):
            print(d["udid"]); sys.exit()' "$DEVICE_NAME"
}

ensure_device() {
  local udid; udid="$(device_udid)"
  if [[ -z "$udid" ]]; then
    local runtime
    runtime="$(xcrun simctl list runtimes -j | python3 -c '
import json, sys
rs = [r for r in json.load(sys.stdin)["runtimes"] if r["platform"] == "iOS" and r["isAvailable"] and "iPhone" not in r["identifier"]]
print(sorted(rs, key=lambda r: [int(x) for x in r["version"].split(".")])[-1]["identifier"])')"
    udid="$(xcrun simctl create "$DEVICE_NAME" "$DEVICE_TYPE" "$runtime")"
  fi
  # `simctl boot` starts the device without Simulator.app.
  xcrun simctl bootstatus "$udid" -b >/dev/null
  echo "$udid"
}

build() {
  IPHONEOS_DEPLOYMENT_TARGET=17.0 CARGO_TARGET_DIR="$TARGET_DIR" \
    cargo rustc -p markie-app --bin markie-rs --target "$TARGET" -j "$JOBS" ${PROFILE:+--profile "$PROFILE"} \
    -- -C "link-arg=-Wl,-sectcreate,__TEXT,__entitlements,$PWD/ios/Simulator.entitlements"
  local exe="$TARGET_DIR/$TARGET/${PROFILE:-debug}/markie-rs"
  [[ "${PROFILE:-}" == "dev" ]] && exe="$TARGET_DIR/$TARGET/debug/markie-rs"
  rm -rf "$APP"; mkdir -p "$APP"
  cp "$exe" "$APP/markie-rs"
  cp ios/Info.plist "$APP/Info.plist"
  # MARKIE_IOS_ENTITLEMENTS=1 adds the iCloud entitlements (a placeholder
  # until the iCloud container exists).
  codesign --force --sign - ${MARKIE_IOS_ENTITLEMENTS:+--entitlements ios/Markie.entitlements} "$APP" >/dev/null
  echo "$APP"
}

case "${1:-run}" in
  build) build ;;
  run)
    build
    udid="$(ensure_device)"
    xcrun simctl terminate "$udid" "$BUNDLE_ID" 2>/dev/null || true
    xcrun simctl install "$udid" "$APP"
    if [[ -n "${2:-}" ]]; then
      docs="$(xcrun simctl get_app_container "$udid" "$BUNDLE_ID" data)/Documents"
      mkdir -p "$docs/Markie"
      cp "$2" "$docs/Markie/"
    fi
    xcrun simctl launch "$udid" "$BUNDLE_ID"
    ;;
  shot) xcrun simctl io "$(device_udid)" screenshot "${2:-shot.png}" ;;
  *) echo "usage: $0 build|run [file]|shot [out.png]" >&2; exit 2 ;;
esac
