#!/usr/bin/env bash
# Capture one temper TUI screen from a tmux pane as ANSI text.
#
# usage: capture.sh <section-id> <out-file>
#
# The app is a full-screen TUI, so it needs a real terminal of a fixed size:
# this runs it in a detached 125x45 tmux session and dumps the pane with
# colour escapes (tmux capture-pane -e). Works as root (CI) or as a normal
# user through an unprivileged user namespace.
set -euo pipefail
SECT="$1"
OUT="$2"
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
BIN="$ROOT/target/release/temper"
CAP="${TEMPER_SHOT_CAP_DIR:-$ROOT/target/shots/cap}"
SESSION="temper-shots"

[ -x "$BIN" ] || { echo "missing $BIN - run: cargo build --release" >&2; exit 1; }

mkdir -p "$CAP"
printf '{"section":"%s"}\n' "$SECT" > "$CAP/state.json"

# Run the TUI as root: directly when we are root, otherwise via a user namespace.
if [ "$(id -u)" = 0 ]; then
  PREFIX=""
elif unshare -r true 2>/dev/null; then
  PREFIX="unshare -r"
else
  echo "need root (or unprivileged user namespaces) to run the TUI" >&2
  exit 1
fi

tmux kill-server 2>/dev/null || true
tmux new-session -d -s "$SESSION" -x 125 -y 45 \
  "cd '$ROOT' && $PREFIX env -u NO_COLOR COLORTERM=truecolor LANG=C.UTF-8 TEMPER_UI_STATE_FILE='$CAP/state.json' '$BIN'"
sleep 3
# Force a full repaint so stderr noise from unsupported system calls in the
# sandbox never stays visible.
tmux resize-window -t "$SESSION" -x 124 -y 45
sleep 0.5
tmux resize-window -t "$SESSION" -x 125 -y 45
sleep 2
tmux capture-pane -p -e -t "$SESSION" > "$OUT"
tmux kill-server 2>/dev/null || true
echo "captured $SECT -> $OUT"
