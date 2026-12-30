#!/usr/bin/env bash
# Capture the demo workspace views as PNGs for the website.
#
# Prerequisite: the demo data directory exists and is seeded (see seed.py).
# Each shot relaunches the app with LOCALOG_START_VIEW, waits, captures the
# window that belongs to the launched process, and quits it again.
#
# The data directory must live inside the app's own application-data folder so
# the audio player can reach the recordings (the asset protocol only serves
# from there). One exception: the storage page prints the workspace path, so
# shot 15 runs against NEUTRAL_DATA, a copy of the seeded directory at a path
# that does not name the person capturing. Copy the seeded directory there
# first: cp -R "$DATA" "$NEUTRAL_DATA"
#
# Usage: website/demo/capture.sh [output-dir] [name-filter]
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
DATA="${LOCALOG_DATA_DIR:-$HOME/Library/Application Support/app.localog.desktop/demo}"
NEUTRAL_DATA="${LOCALOG_NEUTRAL_DATA_DIR:-/Users/Shared/localog-demo}"
OUT="${1:-$ROOT/website/screenshots}"
FILTER="${2:-}"
BIN="$ROOT/src-tauri/target/debug/localog"
DB="$DATA/localog.sqlite3"
mkdir -p "$OUT"

M1=$(sqlite3 "$DB" "SELECT id FROM meetings WHERE title LIKE 'Board meeting%'")
M3=$(sqlite3 "$DB" "SELECT id FROM meetings WHERE title LIKE 'Spring fair%'")
M4=$(sqlite3 "$DB" "SELECT id FROM meetings WHERE title LIKE 'Repair Café%'")
P1=$(sqlite3 "$DB" "SELECT id FROM projects WHERE name='Riverside Community Center'")

# name|view|data directory override (empty means the default DATA)
SHOTS=(
  "01-start|start|"
  "02-projects|projects|"
  "03-project|project:$P1|"
  "04-new-meeting|new-meeting:$P1|"
  "05-meeting-source|meeting:$M3|"
  "06-recording-review|recording-review:$M3|"
  "07-transcript|transcript:$M1|"
  "08-protocol-formal|protocol:$M1|"
  "09-protocol-working-note|protocol:$M4|"
  "10-styles|styles|"
  "11-vocabulary|vocabulary|"
  "12-settings-general|settings:General|"
  "13-settings-models|settings:Models|"
  "14-settings-transcription|settings:Transcription|"
  "15-settings-storage|settings:Storage|$NEUTRAL_DATA"
  "16-settings-appearance|settings:Appearance|"
)

for shot in "${SHOTS[@]}"; do
  name="${shot%%|*}"
  rest="${shot#*|}"
  view="${rest%%|*}"
  shot_data="${rest#*|}"
  [ -n "$FILTER" ] && [[ "$name" != *"$FILTER"* ]] && continue
  shot_data="${shot_data:-$DATA}"
  if [ ! -f "$shot_data/localog.sqlite3" ]; then
    echo "no seeded workspace at $shot_data (needed for $name)" >&2
    exit 1
  fi
  LOCALOG_DATA_DIR="$shot_data" LOCALOG_START_VIEW="$view" "$BIN" &
  app_pid=$!
  sleep 8
  window_id=$(python3 "$ROOT/website/demo/windows.py" | python3 -c "
import sys, json
for line in sys.stdin:
    w = json.loads(line)
    if w['pid'] == $app_pid and w['w'] > 500:
        print(w['id'])
        break
")
  if [ -z "${window_id:-}" ]; then
    echo "no window found for $name (pid $app_pid)" >&2
    kill "$app_pid" 2>/dev/null || true
    exit 1
  fi
  screencapture -l "$window_id" "$OUT/$name.png"
  kill "$app_pid" 2>/dev/null || true
  wait "$app_pid" 2>/dev/null || true
  rm -f "$shot_data/.workspace-open.lock"
  echo "captured $name ($view)"
done
echo "screenshots in $OUT"
