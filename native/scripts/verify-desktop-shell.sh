#!/usr/bin/env bash
# Check the native error page and second launch without using the current desktop.
# Usage: verify-desktop-shell.sh <combined executable>
set -euo pipefail
if [[ "${1:-}" != --private-bus ]]; then
  bus_config="$(mktemp)"
  trap 'rm -f -- "$bus_config"' EXIT
  # No service directories: a private bus must not activate desktop services.
  cat >"$bus_config" <<'DBUS'
<busconfig>
  <type>session</type>
  <listen>unix:tmpdir=/tmp</listen>
  <policy context="default">
    <allow send_destination="*"/>
    <allow receive_sender="*"/>
    <allow own="*"/>
  </policy>
</busconfig>
DBUS
  dbus-run-session --config-file="$bus_config" -- "$0" --private-bus "$@"
  exit
fi
shift
binary="$(realpath "${1:?Pass the combined executable}")"
scripts="$(cd "$(dirname "$0")" && pwd)"
work="$(mktemp -d)"
xvfb_pid=
app_pid=
blocker_pid=
watcher_pid=
events_pid=
cleanup() {
  [[ -z "$app_pid" ]] || kill "$app_pid" 2>/dev/null || true
  [[ -z "$blocker_pid" ]] || kill "$blocker_pid" 2>/dev/null || true
  [[ -z "$events_pid" ]] || kill "$events_pid" 2>/dev/null || true
  [[ -z "$watcher_pid" ]] || kill "$watcher_pid" 2>/dev/null || true
  [[ -z "$xvfb_pid" ]] || kill "$xvfb_pid" 2>/dev/null || true
  tmux -L "$AC_TMUX_SOCKET" kill-server 2>/dev/null || true
  rm -rf -- "$work"
}
export AC_TMUX_SOCKET="ac-shell-$$"
trap cleanup EXIT
unset WAYLAND_DISPLAY AC_ID AC_ROLE AC_URL AC_TOKEN TMUX
export HOME="$work/home" AC_CONFIG_DIR="$work/config" AC_FORCE_CSD=1 SHELL=/bin/sh
export XDG_RUNTIME_DIR="$work/runtime" XDG_CONFIG_HOME="$work/xdg-config"
install -d -m700 "$XDG_RUNTIME_DIR"
mkdir -p "$HOME" "$AC_CONFIG_DIR" "$work/bin"
printf '#!/bin/sh\nexec sleep 60\n' >"$work/bin/claude"
chmod +x "$work/bin/claude"
for browser in xdg-open gio kde-open kde-open5 kde-open6 gnome-open sensible-browser; do
  printf '#!/bin/sh\nprintf "%%s\\n" "$*" >"$HOME/browser.log"\n' >"$work/bin/$browser"
  chmod +x "$work/bin/$browser"
done
export PATH="$work/bin:$PATH"
export NO_AT_BRIDGE=1
export BROWSER="$work/bin/xdg-open"
printf '{"x":0,"y":0,"width":800,"height":600}\n' >"$AC_CONFIG_DIR/desktop-window.json"
printf '{"advisorCwd":"%s"}\n' "$HOME" >"$AC_CONFIG_DIR/config.json"

"${XVFB:-Xvfb}" -displayfd 3 -screen 0 800x600x24 -nolisten tcp -noreset \
  3>"$work/display" >"$work/xvfb.log" 2>&1 &
xvfb_pid=$!

wait_for() {
  local description="$1"
  shift
  for _ in {1..60}; do
    if "$@"; then return; fi
    sleep 0.2
  done
  printf 'FAIL: %s\n' "$description" >&2
  cat "$work/"*.log >&2
  xwininfo -root -tree >&2 || true
  kill -0 "$app_pid" 2>/dev/null && echo "app process is alive" >&2 || true
  if [[ -n "${AC_SHELL_SCREENSHOT:-}" && -n "${DISPLAY:-}" ]]; then
    python3 "$scripts/xdo.py" --display "$DISPLAY" shot "$AC_SHELL_SCREENSHOT" || true
  fi
  exit 1
}
wait_for 'the isolated display starts' test -s "$work/display"
export DISPLAY=":$(cat "$work/display")"

reserve_port() {
  rm -f -- "$work/port"
  python3 -u - >"$work/port" <<'PY' &
import signal
import socket

with socket.socket() as listener:
    # Bind without listening so the health probe fails immediately.
    listener.bind(("127.0.0.1", 0))
    print(listener.getsockname()[1])
    signal.pause()
PY
  blocker_pid=$!
  wait_for 'the blocker reserves the port' test -s "$work/port"
  export AC_PORT="$(cat "$work/port")"
}
release_port() {
  kill "$blocker_pid"
  wait "$blocker_pid" 2>/dev/null || true
  blocker_pid=
}
launch_blocked_app() {
  rm -f -- "$work/tray"
  reserve_port
  "$binary" >>"$work/app.log" 2>&1 &
  app_pid=$!
  wait_for 'the startup error window opens' has_window
  wait_for 'the tray registers on the isolated bus' test -s "$work/tray"
  sleep 1
  release_port
  if health; then
    echo 'FAIL: the server started before Retry' >&2
    exit 1
  fi
}

window_id() { xwininfo -root -tree | awk '/"Agent Console":/ { print $1 }'; }
has_window() { [[ -n "$(window_id)" ]]; }
health() { curl -fsS --max-time 1 -H "x-ac-token: $(cat "$AC_CONFIG_DIR/token")" "http://127.0.0.1:$AC_PORT/api/health" >/dev/null 2>&1; }

tray_click() { /usr/bin/python3 "$scripts/tray-lab.py" click "$work/tray" "$1"; }
/usr/bin/python3 "$scripts/tray-lab.py" watch "$work/tray" >"$work/tray.log" 2>&1 &
watcher_pid=$!
wait_for 'the isolated D-Bus tray watcher starts' test -e "$work/tray.ready"
launch_blocked_app
# The page places Retry below the error text in the top-left content area.
python3 "$scripts/xdo.py" --display "$DISPLAY" click 50 148
wait_for 'on-page Retry starts the server' health
echo 'ok    on-page Retry starts the server'

first_window="$(window_id)"
stdbuf -oL xev -root -event substructure >"$work/xevents" 2>&1 &
events_pid=$!
sleep 0.2
timeout 10 "$binary"
activation_requested() {
  awk -v id="$first_window" '
    /ClientMessage event/ { target = index($0, "window " id ",") }
    target && /message_type.*_NET_ACTIVE_WINDOW/ { found = 1 }
    END { exit !found }
  ' "$work/xevents"
}
wait_for 'second launch requests activation of the first window' activation_requested
[[ "$(window_id)" == "$first_window" ]]
kill -0 "$app_pid"
echo 'ok    second launch requests activation of the existing window'

# The forced client title bar places its close button at the upper right.
python3 "$scripts/xdo.py" --display "$DISPLAY" click 781 20
closed() { ! has_window && health && kill -0 "$app_pid"; }
wait_for 'the window closes while the first instance keeps running' closed
timeout 10 "$binary"
wait_for 'second launch reopens the closed window' has_window
kill -0 "$app_pid"
echo 'ok    second launch reopens the closed window in the first process'

sleep 0.5
python3 "$scripts/xdo.py" --display "$DISPLAY" click 781 20
wait_for 'the app returns to the tray' closed
tray_click 'Open Agent Console'
wait_for 'the tray Open item reopens the window' has_window
tray_click 'Open in Browser'
wait_for 'the tray launches the browser' test -s "$HOME/browser.log"
grep -Fq "http://127.0.0.1:$AC_PORT/" "$HOME/browser.log"
wait_for 'the fake advisor is running before tray Quit' tmux -L "$AC_TMUX_SOCKET" has-session -t =ac-advisor
tray_click 'Quit (Sessions Keep Running)'
app_exited() { ! kill -0 "$app_pid" 2>/dev/null; }
wait_for 'tray Quit exits the app' app_exited
wait "$app_pid"
app_pid=
tmux -L "$AC_TMUX_SOCKET" has-session -t =ac-advisor
echo 'ok    tray Open, Open in Browser, and Quit (Sessions Keep Running)'

launch_blocked_app
tray_click Retry
wait_for 'tray Retry starts the server' health
tray_click 'Quit (Sessions Keep Running)'
wait_for 'tray Quit exits after Retry' app_exited
wait "$app_pid"
app_pid=
echo 'ok    tray Retry starts the server'
