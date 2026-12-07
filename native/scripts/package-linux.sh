#!/usr/bin/env bash
# Build local Linux packages from the combined desktop and CLI executable.
# For a package to share from a local build, remove the home folder from the panic paths first:
#   CARGO_TARGET_DIR=target/deb RUSTFLAGS="--remap-path-prefix=$HOME/.cargo=/cargo \
#     --remap-path-prefix=$PWD=/build/native --remap-path-prefix=$HOME=/home/build" \
#     cargo build -p ac-ui --bin agent-console-desktop --release --locked
# The Depends field comes from dpkg-shlibdeps, so the package needs the glibc and the
# library versions of the build machine (an Ubuntu 24.04 build needs Ubuntu 24.04 or later).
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
Comment=Canvas for Claude Code sessions
Exec=agent-console
Icon=agent-console
Terminal=false
Categories=Development;
StartupWMClass=agent-console
DESKTOP
doc="$appdir/usr/share/doc/agent-console"
mkdir -p "$doc"
cat >"$doc/copyright" <<'COPYRIGHT'
Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/
Upstream-Name: agent-console
Source: https://github.com/chiragbairwa/agent-console

Files: *
Copyright: Agent Console contributors
License: MIT
COPYRIGHT

# The linked libraries come from dpkg-shlibdeps, not from a hand-written list.
# dpkg-shlibdeps needs a debian/control file in its working directory.
mkdir -p "$stage/shlibdeps/debian"
printf 'Source: agent-console\n\nPackage: agent-console\nArchitecture: any\n' \
  >"$stage/shlibdeps/debian/control"
shlibs="$(cd "$stage/shlibdeps" && dpkg-shlibdeps -O -e"$appdir/usr/bin/agent-console" 2>/dev/null)"
shlibs="${shlibs#shlibs:Depends=}"
[[ -n "$shlibs" ]] || { echo 'dpkg-shlibdeps found no libraries.' >&2; exit 1; }
rm -r -- "$stage/shlibdeps"
# The app loads these libraries at run time (dlopen), so dpkg-shlibdeps cannot see them:
# wgpu draws with Vulkan or with OpenGL through EGL; the tray icon uses appindicator.
# The console runs each session in tmux. Remote hosts use ssh, diffs and branches use git.
maintainer="${DEB_MAINTAINER:-Chirag Bairwa <chirag.dev18@gmail.com>}"
cat >"$appdir/DEBIAN/control" <<CONTROL
Package: agent-console
Version: $version
Architecture: $architecture
Section: devel
Priority: optional
Maintainer: $maintainer
Installed-Size: $(du -sk --exclude=DEBIAN "$appdir" | cut -f1)
Depends: $shlibs, libvulkan1 | libegl1, tmux
Recommends: git, mesa-vulkan-drivers, libayatana-appindicator3-1, openssh-client, xdg-utils
Homepage: https://github.com/chiragbairwa/agent-console
Description: Canvas for Claude Code and Codex terminal sessions
 Agent Console shows each Claude Code or Codex session as a live terminal
 box on a canvas. The sessions run in tmux. One executable holds the
 desktop app and the agent-console command.
 .
 Install these separately. They are not Debian packages:
  - Claude Code (the claude command). It is required.
  - Codex CLI (the codex command). It is optional.
 .
 Run "agent-console doctor" after the install to check the setup.
 The settings and the access token are made at the first start in
 ~/.config/agent-console. The package holds no configuration.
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
