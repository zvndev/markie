#!/usr/bin/env bash
# Hardware keys XCUITest cannot send on the iPad simulator (Escape, Home,
# End, Delete, Forward Delete), sent with idb to MARKIE_SIM_DEVICE only.
#
#   MARKIE_SIM_DEVICE="Markie iPad A" scripts/ios-idb.sh ui key 41      # Escape
#   MARKIE_SIM_DEVICE="Markie iPad A" scripts/ios-idb.sh ui tap 452 258
#
# Needs `brew install facebook/fb/idb-companion` and `pip install fb-idb`.
# idb_companion looks for SimulatorKit under Developer/Library, where newer
# Xcodes no longer keep it, so it runs against a symlinked copy of Xcode's
# layout. It starts one companion for this device, on its own port, and
# never touches another simulator.
set -euo pipefail
cd "$(dirname "$0")/.."

DEVICE_NAME="${MARKIE_SIM_DEVICE:?set MARKIE_SIM_DEVICE to your own simulator}"
XCODE="$(xcode-select -p | sed 's#/Contents/Developer$##')"
UDID="$(xcrun simctl list devices -j | python3 -c '
import json, sys
for devices in json.load(sys.stdin)["devices"].values():
    for d in devices:
        if d["name"] == sys.argv[1] and d.get("isAvailable"):
            print(d["udid"]); sys.exit()' "$DEVICE_NAME")"
[[ -n "$UDID" ]] || { echo "no simulator named $DEVICE_NAME" >&2; exit 1; }

STATE="${TMPDIR:-/tmp}/markie-idb-$UDID"
FAKE="$STATE/Xcode.app/Contents"
if [[ ! -d "$FAKE/Developer/Library/PrivateFrameworks" ]]; then
  mkdir -p "$FAKE/Developer/Library/PrivateFrameworks"
  for item in "$XCODE"/Contents/*; do
    [[ "$(basename "$item")" == Developer ]] || ln -sfn "$item" "$FAKE/$(basename "$item")"
  done
  for item in "$XCODE"/Contents/Developer/*; do
    [[ "$(basename "$item")" == Library ]] || ln -sfn "$item" "$FAKE/Developer/$(basename "$item")"
  done
  for item in "$XCODE"/Contents/Developer/Library/*; do
    [[ "$(basename "$item")" == PrivateFrameworks ]] || ln -sfn "$item" "$FAKE/Developer/Library/$(basename "$item")"
  done
  ln -sfn "$XCODE/Contents/SharedFrameworks/SimulatorKit.framework" \
    "$FAKE/Developer/Library/PrivateFrameworks/SimulatorKit.framework"
fi

# A port of this device's own, from its UDID.
PORT=$((10900 + $(printf '%d' "0x${UDID:0:4}") % 500))
if ! { [[ -f "$STATE/pid" ]] && kill -0 "$(cat "$STATE/pid")" 2>/dev/null; }; then
  DEVELOPER_DIR="$FAKE/Developer" nohup idb_companion --udid "$UDID" --grpc-port "$PORT" \
    >"$STATE/companion.log" 2>&1 &
  echo $! >"$STATE/pid"
  sleep 3
fi
exec idb --companion "localhost:$PORT" "$@"
