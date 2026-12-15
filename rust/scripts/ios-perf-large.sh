#!/usr/bin/env bash
# iPad lane H (ENG-9447): large files on the simulator. Copies each fixture
# into Markie's Documents/Markie, runs testHPerf (EditorsHTests.swift) on it,
# and prints Markie's perf events and gpui_ios's typing times. Build with
# `cargo build --release` for numbers worth comparing with the Mac (PERF.md).
#   scripts/ios-perf-large.sh <out-dir> <fixture>...
# Make the fixtures with scripts/bench/gen-large.py and gen-fixtures.py.
set -euo pipefail
cd "$(dirname "$0")/.."
DEVICE_NAME="${MARKIE_SIM_DEVICE:-Markie iPad spike}"
UDID="$(xcrun simctl list devices | grep -F "    $DEVICE_NAME (" | sed -n 's/.*(\([0-9A-F-]\{36\}\)).*/\1/p' | head -1)"
[[ -n "$UDID" ]] || { echo "no simulator named $DEVICE_NAME" >&2; exit 1; }
DATA="$(xcrun simctl get_app_container "$UDID" com.zvn.markie.rs.ipadspike data)"
OUT="$1"; shift
mkdir -p "$OUT" "$DATA/Documents/Markie"
for fixture in "$@"; do
  name="$(basename "$fixture")"
  cp "$fixture" "$DATA/Documents/Markie/$name"
  rm -f "$DATA/tmp/markie-perf.log" "$DATA/tmp/gpui-ios-trace.log"
  TEST_RUNNER_H_PERF_FILE="$name" scripts/ios-uitest.sh "$OUT" testHPerf > "$OUT/perf-$name.log" 2>&1 \
    || echo "$name: testHPerf FAILED (see $OUT/perf-$name.log)"
  cp "$DATA/tmp/markie-perf.log" "$OUT/markie-perf-$name.log" 2>/dev/null || true
  cp "$DATA/tmp/gpui-ios-trace.log" "$OUT/trace-$name.log" 2>/dev/null || true
  python3 - "$OUT" "$name" <<'PY'
import json, re, statistics, sys
out, name = sys.argv[1], sys.argv[2]
events = []
for line in open(f"{out}/markie-perf-{name}.log", errors="replace"):
    if line.startswith("markie-perf "):
        events.append(json.loads(line[len("markie-perf "):]))
def summary(values):
    if not values: return "none"
    values = sorted(values)
    return f"n={len(values)} median {statistics.median(values):.1f} ms, max {values[-1]:.1f} ms"
opens = [e for e in events if e["event"] == "open"]
print(name + ": open " + (", ".join("%.0f ms" % e["ms"] for e in opens) or "none"))
print(f"  key (press to painted frame): {summary([e['ms'] for e in events if e['event'] == 'key'])}")
print(f"  scroll frame cost: {summary([e['cost'] for e in events if e['event'] == 'scroll_frame'])}")
typed = [float(m.group(1)) for m in re.finditer(r'insertText "[a-t]" took ([0-9.]+) ms', open(f"{out}/trace-{name}.log", errors="replace").read())]
print(f"  typed character (insertText): {summary(typed)}")
PY
  grep "perf $name" "$OUT/uitest.log" | sed 's/^/  /' || true
  rm -f "$DATA/Documents/Markie/$name"
done
