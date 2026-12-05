#!/usr/bin/env bash
# Build the arm64 disk image with the macOS SDK and system tools.
set -euo pipefail

if [ "$#" -ne 3 ]; then
  echo "Usage: $0 DESKTOP_BINARY VERSION OUT_DIR" >&2
  exit 2
fi
binary=$1
version=$2
out=$3
scripts="$(cd "$(dirname "$0")" && pwd)"

[ "$(lipo -archs "$binary")" = arm64 ]
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
image="$work/image"
contents="$image/Agent Console Native.app/Contents"
mkdir -p "$contents/MacOS" "$contents/Resources" "$out"
install -m 755 "$binary" "$contents/MacOS/agent-console-desktop"
iconutil -c icns "$scripts/../crates/ac-ui/assets/AgentConsole.iconset" \
  -o "$contents/Resources/AgentConsole.icns"

plist="$contents/Info.plist"
cat > "$plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key>
  <string>dev.agentconsole.native</string>
  <key>CFBundleName</key>
  <string>Agent Console Native</string>
  <key>CFBundleExecutable</key>
  <string>agent-console-desktop</string>
  <key>CFBundleIconFile</key>
  <string>AgentConsole.icns</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
</dict>
</plist>
PLIST
plutil -insert CFBundleShortVersionString -string "$version" "$plist"
plutil -insert CFBundleVersion -string "$version" "$plist"
plutil -lint "$plist"
codesign --force --sign - "$image/Agent Console Native.app"
codesign --verify --strict "$image/Agent Console Native.app"
help="$("$contents/MacOS/agent-console-desktop" --help)"
grep -q '^Usage:' <<< "$help"
ln -s /Applications "$image/Applications"

dmg="$out/AgentConsole-${version}-darwin-arm64.dmg"
hdiutil create -ov -volname "Agent Console Native" -srcfolder "$image" -format UDZO "$dmg"
hdiutil verify "$dmg"
