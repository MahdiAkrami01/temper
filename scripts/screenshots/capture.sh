#!/usr/bin/env bash
# Capture one temper TUI screen from a tmux pane as ANSI text.
#
# usage: capture.sh <section-id> <out-file>
#
# The app is a full-screen TUI, so it needs a real terminal of a fixed size:
# this runs it in a detached 125x45 tmux session on an isolated socket and
# dumps the pane with colour escapes (tmux capture-pane -e). Works as root (CI)
# or as a normal user through an unprivileged user namespace.
set -euo pipefail
SECT="${1:?usage: capture.sh <section-id> <out-file>}"
OUT="${2:?usage: capture.sh <section-id> <out-file>}"
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
BIN="${TEMPER_SHOT_BIN:-$ROOT/target/release/temper}"
CAP="${TEMPER_SHOT_CAP_DIR:-$ROOT/target/shots/cap}"
SESSION="temper-shots"
TMUX_SOCKET="temper-shots-$$"

case "$SECT" in
  dashboard) READY_A="OS & Hardware"; READY_B="Server Status" ;;
  setup) READY_A="Modules ("; READY_B="" ;;
  *) echo "unknown section '$SECT' (expected: dashboard, setup)" >&2; exit 1 ;;
esac

[ -x "$BIN" ] || { echo "missing $BIN - run: cargo build --release" >&2; exit 1; }

cleanup() {
  tmux -L "$TMUX_SOCKET" kill-server 2>/dev/null || true
}
trap cleanup EXIT

mkdir -p "$CAP" "$(dirname "$OUT")"
printf '{"section":"%s"}\n' "$SECT" > "$CAP/state.json"

# Truecolor + a modern terminal type so the TUI emits 24-bit SGR sequences.
cat > "$CAP/tmux.conf" <<'CONF'
set -g default-terminal "tmux-256color"
set -g terminal-overrides ",*:RGB"
CONF

# Run the TUI as root: directly when we are root, otherwise via a user namespace.
if [ "$(id -u)" = 0 ]; then
  PREFIX=""
elif unshare -r true 2>/dev/null; then
  PREFIX="unshare -r"
else
  echo "need root (or unprivileged user namespaces) to run the TUI" >&2
  exit 1
fi

STATE_Q="$(printf '%q' "$CAP/state.json")"
BIN_Q="$(printf '%q' "$BIN")"
ROOT_Q="$(printf '%q' "$ROOT")"
CMD="cd $ROOT_Q && ${PREFIX:+$PREFIX }env -u NO_COLOR TERM=tmux-256color COLORTERM=truecolor LANG=C.UTF-8 TEMPER_TARGET_USER=root TEMPER_AUTO_UPDATE_CHECK=0 TEMPER_UI_STATE_FILE=$STATE_Q $BIN_Q --no-state"

tmux -L "$TMUX_SOCKET" -f "$CAP/tmux.conf" \
  new-session -d -s "$SESSION" -x 125 -y 45 "$CMD"

pane="$(tmux -L "$TMUX_SOCKET" capture-pane -p -t "$SESSION" 2>/dev/null || true)"
ready=""
navigated=""
for _ in $(seq 1 30); do
  if tmux -L "$TMUX_SOCKET" has-session -t "$SESSION" 2>/dev/null; then
    pane="$(tmux -L "$TMUX_SOCKET" capture-pane -p -t "$SESSION" 2>/dev/null || true)"
    if [ "$SECT" = "setup" ] && [ -z "$navigated" ] && [[ "$pane" == *"temper v"* ]]; then
      # --no-state ignores ui-state.json, so open Setup through the command
      # palette instead of relying on the persisted last page.
      tmux -L "$TMUX_SOCKET" send-keys -t "$SESSION" C-k
      sleep 0.2
      tmux -L "$TMUX_SOCKET" send-keys -t "$SESSION" -l "setup"
      sleep 0.2
      tmux -L "$TMUX_SOCKET" send-keys -t "$SESSION" Enter
      navigated=1
      sleep 0.3
      continue
    fi
    if [[ "$pane" == *"$READY_A"* ]] \
      && { [ -z "$READY_B" ] || [[ "$pane" == *"$READY_B"* ]]; } \
      && [[ "$pane" != *"Collecting system information"* ]]; then
      ready=1
      break
    fi
    # Force a full TUI repaint so startup stderr from sandboxed system calls
    # cannot leave the screen scrolled past the readiness markers.
    tmux -L "$TMUX_SOCKET" resize-window -t "$SESSION" -x 124 -y 45 2>/dev/null || true
    tmux -L "$TMUX_SOCKET" resize-window -t "$SESSION" -x 125 -y 45 2>/dev/null || true
  fi
  sleep 0.5
done

if [ -z "$ready" ]; then
  pane="$(tmux -L "$TMUX_SOCKET" capture-pane -p -t "$SESSION" 2>/dev/null || true)"
  {
    echo "capture.sh: $SECT did not reach readiness in 15s" >&2
    tmux -L "$TMUX_SOCKET" list-sessions >&2 2>&1 || true
    echo "--- pane ---" >&2
    printf '%s\n' "$pane" >&2
  }
  exit 1
fi

# Force a full repaint so stderr noise from unsupported system calls in the
# sandbox never stays visible.
tmux -L "$TMUX_SOCKET" resize-window -t "$SESSION" -x 124 -y 45
sleep 0.5
tmux -L "$TMUX_SOCKET" resize-window -t "$SESSION" -x 125 -y 45
sleep 1
tmux -L "$TMUX_SOCKET" capture-pane -p -e -t "$SESSION" > "$OUT"
echo "captured $SECT -> $OUT"
