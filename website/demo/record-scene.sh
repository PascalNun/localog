#!/usr/bin/env bash
# Record one view of the seeded demo workspace as a video clip.
#
# Launches the app with LOCALOG_START_VIEW / LOCALOG_THEME, waits until its
# window actually exists (a stale workspace lock must not silently record the
# desktop instead), captures the screen cropped to the window, and quits.
# The crop assumes a 2x Retina display with the window at 180,65 1440x940
# points; adjust CROP for other geometry.
#
# Usage: website/demo/record-scene.sh <out-dir> <name> <start-view> [seconds]
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
OUT="$1"; NAME="$2"; VIEW="$3"; SECS="${4:-6}"
DATA="${LOCALOG_DATA_DIR:-$HOME/Library/Application Support/app.localog.desktop/demo}"
CROP="crop=2880:1880:360:130,scale=1440:940"
mkdir -p "$OUT"

rm -f "$DATA/.workspace-open.lock"
LOCALOG_DATA_DIR="$DATA" LOCALOG_START_VIEW="$VIEW" LOCALOG_THEME=light \
  "$ROOT/src-tauri/target/debug/localog" &
PID=$!

for _ in $(seq 1 20); do
  sleep 1
  python3 "$ROOT/website/demo/windows.py" | grep -q "\"pid\": $PID" && break
done
if ! python3 "$ROOT/website/demo/windows.py" | grep -q "\"pid\": $PID"; then
  echo "no window for $NAME — aborting rather than recording the desktop" >&2
  kill "$PID" 2>/dev/null || true
  exit 1
fi
sleep 2

ffmpeg -y -hide_banner -loglevel error -f avfoundation \
  -capture_cursor 0 -capture_mouse_clicks 0 -i "3:none" -t "$SECS" \
  -vf "$CROP" -r 30 -c:v libx264 -pix_fmt yuv420p -preset veryfast \
  "$OUT/$NAME.mp4"

kill "$PID" 2>/dev/null || true
wait "$PID" 2>/dev/null || true
rm -f "$DATA/.workspace-open.lock"
echo "recorded $NAME ($SECS s)"
