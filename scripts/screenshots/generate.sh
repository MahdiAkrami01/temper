#!/usr/bin/env bash
# Regenerate docs/screenshots/{system,setup}.png from the live TUI.
#
# usage: scripts/screenshots/generate.sh
#   TEMPER_SHOT_BIN      binary to capture (default target/release/temper)
#   TEMPER_SHOT_CAP_DIR  where the ANSI captures go (default target/shots/cap)
#   TEMPER_SHOT_OUT_DIR  where the PNGs go          (default docs/screenshots)
#
# needs a release build first: cargo build --release
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
export TEMPER_SHOT_BIN="${TEMPER_SHOT_BIN:-$ROOT/target/release/temper}"
CAP="${TEMPER_SHOT_CAP_DIR:-$ROOT/target/shots/cap}"
OUT="${TEMPER_SHOT_OUT_DIR:-$ROOT/docs/screenshots}"
mkdir -p "$CAP" "$OUT"

"$ROOT/scripts/screenshots/capture.sh" dashboard "$CAP/dashboard.ansi"
"$ROOT/scripts/screenshots/capture.sh" setup "$CAP/setup.ansi"
python3 "$ROOT/scripts/screenshots/render_shots.py" --cap-dir "$CAP" --out-dir "$OUT"
