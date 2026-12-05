#!/usr/bin/env bash
# Build local Linux packages from the combined desktop and CLI executable.
set -euo pipefail
umask 022

if [[ $# != 3 ]]; then
  echo 'Usage: package-linux.sh <release executable> <version> <output directory>' >&2
  exit 2
fi
binary="$(realpath "$1")"
version="$2"
output="$(realpath -m "$3")"
[[ -x "$binary" && "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || {
  echo 'An executable and a MAJOR.MINOR.PATCH version are required.' >&2
  exit 2
}
native="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
architecture="$(dpkg --print-architecture)"
case "$architecture" in
  amd64) image_arch=x86_64 ;;
  arm64) image_arch=aarch64 ;;
  *) echo "Unsupported Linux package architecture: $architecture" >&2; exit 2 ;;
esac

stage="$(mktemp -d)"
trap 'rm -rf -- "$stage"' EXIT
appdir="$stage/AgentConsole.AppDir"
mkdir -p "$output" "$appdir/DEBIAN"
install -Dm755 "$binary" "$appdir/usr/bin/agent-console"
for size in 32 256 512; do
  install -Dm644 "$native/crates/ac-ui/assets/icon-$size.png" \
    "$appdir/usr/share/icons/hicolor/${size}x${size}/apps/agent-console.png"
done
desktop="$appdir/usr/share/applications/agent-console.desktop"
mkdir -p "$(dirname "$desktop")"
cat >"$desktop" <<'DESKTOP'
[Desktop Entry]
Type=Application
Name=Agent Console
Exec=agent-console
Icon=agent-console
Terminal=false
Categories=Development;
DESKTOP
cat >"$appdir/DEBIAN/control" <<CONTROL
Package: agent-console
Version: $version
Architecture: $architecture
Section: devel
Priority: optional
Maintainer: Agent Console contributors
Depends: libc6, libgcc-s1, libgtk-3-0t64 | libgtk-3-0, libxcb1, libxkbcommon0, libxkbcommon-x11-0, tmux
Recommends: libvulkan1, libayatana-appindicator3-1, openssh-client
Description: Native Agent Console desktop and CLI
CONTROL

deb="agent-console_${version}_${architecture}.deb"
dpkg-deb --root-owner-group --threads-max=2 -Zxz -z3 --build "$appdir" "$stage/$deb"
image="AgentConsole-${version}-${image_arch}.AppImage"
artifacts=("$deb")

if [[ -n "${APPIMAGETOOL:-}" ]]; then
  rm -r -- "$appdir/DEBIAN"
  ln -s usr/bin/agent-console "$appdir/AppRun"
  ln -s usr/share/applications/agent-console.desktop "$appdir/agent-console.desktop"
  ln -s usr/share/icons/hicolor/256x256/apps/agent-console.png "$appdir/agent-console.png"
  ARCH="$image_arch" APPIMAGE_EXTRACT_AND_RUN=1 "$APPIMAGETOOL" --no-appstream \
    --mksquashfs-opt=-processors --mksquashfs-opt=2 "$appdir" "$stage/$image"
  artifacts+=("$image")
fi

(cd "$stage" && sha256sum "${artifacts[@]}" >SHA256SUMS)
for artifact in "${artifacts[@]}" SHA256SUMS; do
  mv -- "$stage/$artifact" "$output/$artifact"
done
