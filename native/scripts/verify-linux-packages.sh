#!/usr/bin/env bash
# Build the Linux packages from a release executable and check them.
# Usage: native/scripts/verify-linux-packages.sh <release executable> <version> [<output directory>]
# Set APPIMAGETOOL to the path of appimagetool to make and check the AppImage too.
# The checks: package metadata and files, SHA256SUMS, packaged help with no display,
# the packaged server restart and embedded browser page, the AppImage launcher path and the
# legacy stdio MCP start. Each check prints "ok" or "FAIL". The exit code is the number of failures.
set -uo pipefail
umask 022

if [[ $# -lt 2 ]]; then
  echo 'Usage: verify-linux-packages.sh <release executable> <version> [<output directory>]' >&2
  exit 2
fi
binary="$(realpath "$1")"
version="$2"
native="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
work="$(mktemp -d /tmp/ac-verify-packages.XXXXXX)"
output="$(realpath -m "${3:-$work/out}")"
trap 'rm -rf -- "$work"' EXIT
fails=0

check() {
  local name="$1"
  shift
  if "$@" >"$work/last.log" 2>&1; then
    echo "ok    $name"
  else
    echo "FAIL  $name"
    sed 's/^/      /' "$work/last.log" | tail -20
    fails=$((fails + 1))
  fi
}

# No display in any check: the CLI and the server must work without one.
nodisplay() { env -u DISPLAY -u WAYLAND_DISPLAY -u AC_ID "$@"; }

check "package-linux.sh builds the packages" "$native/scripts/package-linux.sh" "$binary" "$version" "$output"
architecture="$(dpkg --print-architecture)"
deb="$output/ayojak_${version}_${architecture}.deb"

check "SHA256SUMS matches each artifact" bash -c "cd '$output' && sha256sum --check --strict SHA256SUMS"
check "SHA256SUMS lists each artifact" bash -c "
  cd '$output' && for f in *.deb *.AppImage; do [[ -e \$f ]] || continue; grep -q \"  \$f\$\" SHA256SUMS || { echo \"\$f missing\"; exit 1; }; done"

meta() {
  [[ "$(dpkg-deb -f "$deb" Package)" == ayojak ]] &&
    [[ "$(dpkg-deb -f "$deb" Version)" == "$version" ]] &&
    [[ "$(dpkg-deb -f "$deb" Architecture)" == "$architecture" ]] &&
    dpkg-deb -f "$deb" Depends | grep -q '\btmux\b'
}
check "deb metadata: package, version, architecture, tmux dependency" meta
rename() {
  for field in Provides Conflicts Replaces; do
    [[ "$(dpkg-deb -f "$deb" "$field")" == agent-console ]] || { echo "$field is not agent-console"; return 1; }
  done
  dpkg-deb -c "$deb" | grep -q ' ./usr/bin/agent-console -> ayojak$' || { echo 'no agent-console link'; return 1; }
}
check "deb replaces the old agent-console package and keeps the old command name" rename
files() {
  local list
  list="$(dpkg-deb -c "$deb")"
  for f in ./usr/bin/ayojak ./usr/share/applications/ayojak.desktop \
    ./usr/share/icons/hicolor/{32x32,256x256,512x512}/apps/ayojak.png; do
    grep -q " $f\$" <<<"$list" || { echo "missing $f"; return 1; }
  done
  grep -q '^-rwxr-xr-x root/root .* ./usr/bin/ayojak$' <<<"$list" || { echo 'bad mode or owner'; return 1; }
}
check "deb files, modes and owner" files

dpkg-deb -x "$deb" "$work/deb"
packaged="$work/deb/usr/bin/ayojak"
check "packaged executable is the release executable" cmp "$binary" "$packaged"
check "desktop entry starts ayojak" grep -qx 'Exec=ayojak' "$work/deb/usr/share/applications/ayojak.desktop"

help_ok() {
  local out
  for flag in --help -h help; do
    out="$(nodisplay "$1" $flag)" || return 1
    grep -q '^Usage:' <<<"$out" || return 1
  done
}
check "packaged help with no display" help_ok "$packaged"

check "packaged server starts, serves the browser page, and survives a restart" \
  nodisplay python3 "$native/scripts/verify-packaged-server.py" "$packaged"

# The legacy stdio MCP helper: initialize, then list the tools of a worker.
mcp() {
  local out
  out="$(printf '%s\n' \
    '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"verify","version":"1"}}}' \
    '{"jsonrpc":"2.0","method":"notifications/initialized"}' \
    '{"jsonrpc":"2.0","id":2,"method":"tools/list"}' |
    nodisplay AC_ID=nova AC_ROLE=worker AC_URL=http://127.0.0.1:9 AC_TOKEN=x timeout 20 "$1" mcp)" || return 1
  echo "$out"
  python3 - "$out" <<'PY'
import json, sys
msgs = {m.get("id"): m for m in map(json.loads, sys.argv[1].splitlines())}
info = msgs[1]["result"]["serverInfo"]
assert info["name"] == "ayojak", info
names = sorted(t["name"] for t in msgs[2]["result"]["tools"])
assert names == ["list_connections", "send_message"], names
PY
}
check "legacy stdio MCP starts and lists the worker tools" mcp "$packaged"

image="$(ls "$output"/Ayojak-"$version"-*.AppImage 2>/dev/null | head -1)"
if [[ -z "$image" ]]; then
  echo "skip  AppImage checks (set APPIMAGETOOL to build the AppImage)"
else
  export APPIMAGE_EXTRACT_AND_RUN=1
  check "AppImage help with no display" help_ok "$image"
  # The launcher must point at the AppImage file. The extracted copy is gone after the run.
  launcher() {
    local home="$work/home" entry
    mkdir -p "$home"
    nodisplay HOME="$home" XDG_DATA_HOME="$home/.local/share" AC_CONFIG_DIR="$home/.config/ayojak" \
      "$image" install-launcher || return 1
    entry="$(grep -rl '^Name=Ayojak' "$home/.local/share/applications")" || return 1
    cat "$entry"
    grep -q "$image" "$entry" || { echo "the launcher does not name $image"; return 1; }
    ! grep -Eq '/tmp/(\.mount_|appimage_extracted_)' "$entry"
  }
  check "AppImage launcher names the AppImage, not the extracted copy" launcher
  check "AppImage legacy stdio MCP" mcp "$image"
fi

echo "failures: $fails"
exit "$fails"
