#!/usr/bin/env bash
# Start or stop a GUI lab: the desktop executable on an isolated Xvfb display, with a private
# config folder, tmux socket and port, a fake `claude`, and fakes for the browser and the editor.
# Usage: native/scripts/gui-lab.sh start <desktop executable> [<lab directory>]
#        native/scripts/gui-lab.sh app [<args>]   start the app again (after `quit`)
#        native/scripts/gui-lab.sh quit           stop the app only (the sessions keep running)
#        native/scripts/gui-lab.sh stop           stop everything and remove the lab
# `start` writes <lab>/lab.env (DISPLAY, AC_PORT, the token and the paths). Source it to call the API.
# Environment: XVFB (default Xvfb), SCREEN (default 1600x1000x24).
set -euo pipefail

lab="${LAB:-/tmp/opencode/gui-lab}"
cmd="${1:-}"
shift || true

case "$cmd" in
start)
  bin="$(realpath "$1")"
  lab="$(realpath -m "${2:-$lab}")"
  [[ ! -e "$lab/lab.env" ]] || { echo "a lab runs in $lab; stop it first" >&2; exit 1; }
  mkdir -p "$lab"/{bin,cfg,home,repos/w1/notes,repos/w2,repos/w3,repos/adv}
  display=""
  for n in $(seq 95 120); do
    if [[ ! -e "/tmp/.X11-unix/X$n" && ! -e "/tmp/.X$n-lock" ]]; then display=":$n"; break; fi
  done
  port="$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')"
  cat >"$lab/bin/claude" <<'FAKE'
#!/bin/sh
printf 'Fake agent in %s\r\n' "$(pwd)"
printf 'See notes/plan.md for the plan.\r\n'
printf 'Ready.\r\n'
exec sleep 100000
FAKE
  for b in xdg-open gio google-chrome google-chrome-stable chromium chromium-browser microsoft-edge \
    microsoft-edge-stable brave-browser code; do
    printf '#!/bin/sh\necho "%s $*" >> "%s/opened.log"\n' "$b" "$lab" >"$lab/bin/$b"
  done
  chmod 755 "$lab"/bin/*
  for r in w1 w2 w3; do git -C "$lab/repos/$r" init -q; done
  cat >"$lab/repos/w1/notes/plan.md" <<'MD'
# Plan

| Step | Owner |
|---|---|
| Read | w1 |
| Fix | w2 |

- [x] Read the code
- [ ] Fix the bug

```rust
fn main() { println!("hi"); }
```

```mermaid
graph TD; A-->B;
```
MD
  printf '<h1>Page</h1><p>An HTML page.</p>\n' >"$lab/repos/w1/page.html"
  printf '# Hidden\n' >"$lab/repos/w1/.hidden.md"
  printf '{"roots":["%s"],"advisorCwd":"%s","advisorDigestMin":0}\n' "$lab/repos" "$lab/repos/adv" >"$lab/cfg/config.json"
  printf '{"x":0,"y":0,"width":1600,"height":1000}\n' >"$lab/cfg/desktop-window.json"
  screen="${SCREEN:-1600x1000x24}"
  "${XVFB:-Xvfb}" "$display" -screen 0 "$screen" -nolisten tcp -noreset >"$lab/xvfb.log" 2>&1 &
  echo $! >"$lab/xvfb.pid"
  for _ in $(seq 50); do [[ -e "/tmp/.X11-unix/X${display#:}" ]] && break; sleep 0.1; done
  cat >"$lab/lab.env" <<ENV
export LAB='$lab' BIN='$bin' DISPLAY='$display' AC_PORT='$port'
export HOME='$lab/home' AC_CONFIG_DIR='$lab/cfg' AC_TMUX_SOCKET='ac-lab-$$' SHELL=/bin/sh
export PATH='$lab/bin:$PATH'
unset WAYLAND_DISPLAY AC_ID AYOJAK_DESKTOP AGENT_CONSOLE_DESKTOP
api() { local p="\$1"; shift; curl -sS -H "x-ac-token: \$(cat "\$AC_CONFIG_DIR/token")" -H 'content-type: application/json' "\$@" "http://127.0.0.1:\$AC_PORT\$p"; }
ENV
  "$0" app
  # shellcheck disable=SC1091
  source "$lab/lab.env"
  for r in w1 w2 w3; do api /api/workers -d "{\"name\":\"$r\",\"repo\":\"$lab/repos/$r\"}" >/dev/null; done
  echo "lab ready: $lab (display $display, port $port)"
  ;;
app)
  # shellcheck disable=SC1091
  source "$lab/lab.env"
  "$BIN" "$@" >>"$LAB/app.log" 2>&1 &
  echo $! >"$LAB/app.pid"
  for _ in $(seq 150); do
    if [[ -s "$AC_CONFIG_DIR/token" ]] && api /api/state 2>/dev/null | grep -q '"id":"advisor"'; then sleep 2; exit 0; fi
    sleep 0.2
  done
  echo 'the app did not start' >&2
  tail -20 "$LAB/app.log" >&2
  exit 1
  ;;
quit)
  pid="$(cat "$lab/app.pid" 2>/dev/null || true)"
  [[ -n "$pid" ]] && kill "$pid" 2>/dev/null && while kill -0 "$pid" 2>/dev/null; do sleep 0.1; done
  rm -f "$lab/app.pid"
  ;;
stop)
  "$0" quit || true
  if [[ -e "$lab/lab.env" ]]; then
    # shellcheck disable=SC1091
    source "$lab/lab.env"
    tmux -L "$AC_TMUX_SOCKET" kill-server 2>/dev/null || true
  fi
  kill "$(cat "$lab/xvfb.pid" 2>/dev/null)" 2>/dev/null || true
  rm -rf -- "$lab"
  ;;
*)
  sed -n '2,10p' "$0"
  exit 2
  ;;
esac
