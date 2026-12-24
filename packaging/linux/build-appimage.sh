#!/usr/bin/env bash
# Builds Glassbar-Setup-<version>-x86_64.AppImage from a release build: one file, like the
# Windows setup. Run once, it installs itself (app/src/linux/install.rs). Glassbar links nothing
# but glibc and loads the desktop's own xkbcommon at run time, so the AppImage carries only the
# program, its desktop entry and its icon.
#
#   packaging/linux/build-appimage.sh [path/to/glassbar] [out-dir]
#
# appimagetool is downloaded from AppImage's releases unless APPIMAGETOOL points to one.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
exe=$(realpath "${1:-${CARGO_TARGET_DIR:-$root/target}/release/glassbar}")
out=$(realpath -m "${2:-$root/dist}")
version=$(grep -m1 '^version' "$root/app/Cargo.toml" | cut -d'"' -f2)
arch=${ARCH:-x86_64}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
app="$work/Glassbar.AppDir"

mkdir -p "$app/usr/bin" "$app/usr/share/applications" "$app/usr/share/icons/hicolor/256x256/apps"
install -m755 "$exe" "$app/usr/bin/glassbar"
install -m644 "$here/glassbar.desktop" "$app/usr/share/applications/glassbar.desktop"
install -m644 "$here/glassbar.desktop" "$app/glassbar.desktop"
install -m644 "$root/assets/icon.png" "$app/usr/share/icons/hicolor/256x256/apps/glassbar.png"
install -m644 "$root/assets/icon.png" "$app/glassbar.png"
ln -s glassbar.png "$app/.DirIcon"
ln -s usr/bin/glassbar "$app/AppRun"

tool=${APPIMAGETOOL:-$work/appimagetool}
if [ ! -x "$tool" ]; then
  curl -fsSL -o "$tool" "https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-$arch.AppImage"
  chmod +x "$tool"
fi
mkdir -p "$out"
target="$out/Glassbar-Setup-$version-$arch.AppImage"
# (Containers have no FUSE: appimagetool runs extracted.)
ARCH=$arch APPIMAGE_EXTRACT_AND_RUN=1 "$tool" --no-appstream "$app" "$target"
echo "$target"
