#!/usr/bin/env bash
# Measure the desktop executable on an isolated Xvfb display.
# Usage: native/scripts/bench-linux.sh <desktop executable> [<evidence directory>]
# Environment: XVFB (default Xvfb), REAL=1 (use the current display instead of Xvfb; the latency
#   probe is skipped, because XTest keys could reach another window), WORKERS (default 5; the advisor makes 6 sessions),
#   ELECTROBUN=1 (the executable is the Electrobun launcher; it reads the port from config.json and
#   starts the installed Bun server, which is measured with it),
#   SETTLE (seconds before a measurement, default 15), SAMPLES (latency samples, default 20).
#
# The run uses a private config folder, a private tmux socket and a fake `claude` that writes
# lines only while a flag file exists. It never uses the real display or the real sessions.
# It prints: the tmux attachments of the app, idle and streaming PSS and CPU (measure.sh),
# and the focus key-to-pixel latency (key-latency.py). Screens go to the evidence directory.
set -euo pipefail

[[ $# -ge 1 ]] || { echo 'Usage: bench-linux.sh <desktop executable> [<evidence directory>]' >&2; exit 2; }
bin="$(realpath "$1")"
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
evidence="$(realpath -m "${2:-$here/../target/parity-evidence/$(date +%F)/bench}")"
xvfb="${XVFB:-Xvfb}"
workers="${WORKERS:-5}"
settle="${SETTLE:-15}"
samples="${SAMPLES:-20}"
mkdir -p "$evidence"

work="$(mktemp -d /tmp/ac-bench.XXXXXX)"
socket="ac-bench-$$"
app_pid=""
xvfb_pid=""
cleanup() {
  [[ -n "$app_pid" ]] && kill "$app_pid" 2>/dev/null && wait "$app_pid" 2>/dev/null
  local s; s="$(server_pid)"; [[ -n "$s" ]] && kill "$s" 2>/dev/null
  tmux -L "$socket" kill-server 2>/dev/null || true
  [[ -n "$xvfb_pid" ]] && kill "$xvfb_pid" 2>/dev/null
  rm -rf -- "$work"
}
trap cleanup EXIT

real="${REAL:-}"
display=""
[[ -n "$real" ]] && display="${DISPLAY:-}"
for n in $( [[ -n "$real" ]] || seq 90 120); do
  if [[ ! -e "/tmp/.X11-unix/X$n" && ! -e "/tmp/.X$n-lock" ]]; then display=":$n"; break; fi
done
[[ -n "$display" || -n "$real" ]] || { echo 'no free display number' >&2; exit 1; }
port="$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')"

mkdir -p "$work/bin" "$work/cfg" "$work/home" "$work/repos"
cat >"$work/bin/claude" <<'FAKE'
#!/bin/sh
# A fake agent: quiet, or about 20 lines a second while the flag file exists.
n=0
while :; do
  if [ -e "$AC_CONFIG_DIR/stream" ]; then
    n=$((n + 1))
    printf 'line %06d the quick brown fox jumps over the lazy dog 0123456789\n' "$n"
    sleep 0.05
  else
    sleep 0.2
  fi
done
FAKE
chmod 755 "$work/bin/claude"
printf '{"roots":["%s"],"advisorCwd":"%s","advisorDigestMin":0,"port":%s}\n' "$work/repos" "$work/repos" "$port" >"$work/cfg/config.json"
# The whole window is on the screen, and the saved zoom shows all six boxes. The app attaches
# only the terminals in view (K5), so a box out of view has no tmux attachment.
printf '{"x":0,"y":0,"width":1600,"height":1000}\n' >"$work/cfg/desktop-window.json"
printf '{"ac.canvas":"{\\"view\\":{\\"x\\":20,\\"y\\":20,\\"z\\":0.4},\\"sel\\":[],\\"focus\\":null}"}\n' >"$work/cfg/ui-state.json"

export HOME="$work/home" AC_CONFIG_DIR="$work/cfg" AC_TMUX_SOCKET="$socket" AC_PORT="$port"
export PATH="$work/bin:$PATH" SHELL=/bin/sh
unset AC_ID
if [[ -z "$real" ]]; then
  export DISPLAY="$display"
  unset WAYLAND_DISPLAY
  "$xvfb" "$display" -screen 0 1920x1200x24 -nolisten tcp -noreset >"$work/xvfb.log" 2>&1 &
  xvfb_pid=$!
  for _ in $(seq 50); do [[ -e "/tmp/.X11-unix/X${display#:}" ]] && break; sleep 0.1; done
  [[ -e "/tmp/.X11-unix/X${display#:}" ]] || { cat "$work/xvfb.log" >&2; exit 1; }
fi

api() {
  local path="$1" body="${2:-}"
  if [[ -n "$body" ]]; then
    curl -fsS -H "x-ac-token: $(cat "$AC_CONFIG_DIR/token")" -H 'content-type: application/json' \
      -d "$body" "http://127.0.0.1:$port$path"
  else
    curl -fsS -H "x-ac-token: $(cat "$AC_CONFIG_DIR/token")" "http://127.0.0.1:$port$path"
  fi
}

start_app() {
  "$bin" "$@" >>"$work/app.log" 2>&1 &
  app_pid=$!
  for _ in $(seq 150); do
    if [[ -s "$AC_CONFIG_DIR/token" ]] && api /api/state 2>/dev/null | grep -q '"id":"advisor"'; then return 0; fi
    kill -0 "$app_pid" 2>/dev/null || break
    sleep 0.2
  done
  echo 'the app did not start' >&2
  tail -20 "$work/app.log" >&2
  exit 1
}

stop_app() {
  kill "$app_pid" 2>/dev/null || true
  wait "$app_pid" 2>/dev/null || true
  app_pid=""
}

shot() { [[ -n "$real" ]] || xwd -root -silent -display "$display" >"$evidence/$1.xwd"; }

# The process and all its descendants, and the process that listens on the console port (the Bun
# server of the Electrobun app runs in its own session).
tree() { local p; echo "$1"; for p in $(pgrep -P "$1" || true); do tree "$p"; done; }
server_pid() { ss -ltnpH "sport = :$port" 2>/dev/null | grep -o 'pid=[0-9]*' | head -1 | cut -d= -f2; }
family() {
  local s
  s="$(server_pid)"
  { tree "$1"; [[ -n "$s" ]] && tree "$s"; } | sort -un
}

measure() {
  echo "## $1"
  echo "app process only:"
  "$here/measure.sh" "$app_pid"
  echo "app process, its descendants and the console server:"
  # shellcheck disable=SC2046
  "$here/measure.sh" $(family "$app_pid")
}

echo "display ${display:-none} (real=${real:-0}, wayland=${WAYLAND_DISPLAY:-none}), port $port, tmux socket $socket, executable $bin"
echo "executable sha256 $(sha256sum "$bin" | cut -d' ' -f1)"
start_app
for i in $(seq "$workers"); do
  mkdir -p "$work/repos/r$i"
  api /api/workers "{\"name\":\"w$i\",\"repo\":\"$work/repos/r$i\"}" >/dev/null
done
sleep "$settle"
sessions="$(tmux -L "$socket" list-sessions -F '#{session_name}' | wc -l)"
clients="$(tmux -L "$socket" list-clients -F '#{client_tty} #{session_name}')"
echo "tmux sessions: $sessions"
echo "tmux attachments of the app: $(grep -c . <<<"$clients")"
echo "$clients" | sed 's/^/  /'
shot canvas-idle
measure "idle, $sessions sessions on the canvas"

touch "$AC_CONFIG_DIR/stream"
sleep 5
shot canvas-streaming
measure "streaming, about 20 lines a second in each session"
rm -f "$AC_CONFIG_DIR/stream"

stop_app
echo "sessions after the app stopped: $(tmux -L "$socket" list-sessions -F x | wc -l)"
if [[ -n "$real" ]]; then
  echo "latency: skipped on a real display"
  exit 0
fi
start_app --worker advisor
sleep "$settle"
shot focus-before
echo "## focus key-to-pixel latency (advisor terminal)"
python3 "$here/key-latency.py" --display "$display" --samples "$samples" | tee "$evidence/latency.json" || true
shot focus-after
stop_app
(cd "$evidence" && sha256sum ./*.xwd >SHA256SUMS)
python3 "$here/xwd2png.py" "$evidence"/*.xwd >/dev/null 2>&1 || echo 'no PNG copies (Pillow is missing)'
echo "evidence: $evidence"
