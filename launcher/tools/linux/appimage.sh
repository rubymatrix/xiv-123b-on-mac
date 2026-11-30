#!/bin/sh
# The launcher as build/XIV-on-Anything-linux-x86_64.AppImage (run in the Docker image beside this
# script, or on Ubuntu 22.04 with the same packages).
set -e
cd "$(dirname "$0")/../.."
# linuxdeploy (Tauri's AppImage step) and its appimage plugin are AppImages themselves, and with no
# FUSE in a container they will not start: both are unpacked, with a wrapper where Tauri looks for
# each (~/.cache/tauri)
export APPIMAGE_EXTRACT_AND_RUN=1 NO_STRIP=1
cache="$HOME/.cache/tauri"
mkdir -p "$cache"
unpacked() { # name url
    if [ ! -d "$cache/$1.d" ]; then
        curl -fsSL -o "$cache/$1.dl" "$2"
        # the squashfs starts where the runtime's ELF ends: section headers' offset + count * size
        f="$cache/$1.dl"
        shoff=$(od -An -t u8 -j 40 -N 8 "$f" | tr -d ' ')
        shentsize=$(od -An -t u2 -j 58 -N 2 "$f" | tr -d ' ')
        shnum=$(od -An -t u2 -j 60 -N 2 "$f" | tr -d ' ')
        unsquashfs -q -o "$((shoff + shentsize * shnum))" -d "$cache/$1.d" "$f" >/dev/null
        rm -f "$f"
    fi
    printf '#!/bin/sh\n[ "$1" = --appimage-extract-and-run ] && shift\nexec "%s/%s.d/AppRun" "$@"\n' "$cache" "$1" > "$cache/$1"
    chmod +x "$cache/$1"
}
tools() {
    unpacked linuxdeploy-07333c6-x86_64.AppImage https://github.com/tauri-apps/binary-releases/releases/download/linuxdeploy-07333c6/linuxdeploy-x86_64.AppImage
    unpacked linuxdeploy-plugin-appimage.AppImage https://github.com/linuxdeploy/linuxdeploy-plugin-appimage/releases/download/continuous/linuxdeploy-plugin-appimage-x86_64.AppImage
}
tools
cd src-tauri
target="${CARGO_TARGET_DIR:-$PWD/target}"
bundle="$target/release/bundle/appimage"
rm -f "$bundle"/*.AppImage
# Tauri makes the AppDir; the packing is done here, always the same way, carrying along what a
# minimal system may lack (fribidi: SteamOS makes no promise of it)
cargo tauri build --bundles appimage ${XIV_VERBOSE:+-v} || true
appdir=$(ls -d "$bundle"/*.AppDir | head -1)
[ -d "$appdir" ] || { echo "no AppDir: the build itself failed" >&2; exit 1; }
tools # Tauri deletes a linuxdeploy that failed
[ -x "$cache/linuxdeploy-plugin-gtk.sh" ] || {
    curl -fsSL -o "$cache/linuxdeploy-plugin-gtk.sh" https://raw.githubusercontent.com/tauri-apps/linuxdeploy-plugin-gtk/master/linuxdeploy-plugin-gtk.sh
    chmod +x "$cache/linuxdeploy-plugin-gtk.sh"
}
out="$bundle/XIV-on-Anything.AppImage"
rm -f "$out"
(cd "$cache" && LDAI_OUTPUT="$out" "./linuxdeploy-07333c6-x86_64.AppImage" --appdir "$appdir" --plugin gtk \
    --library "/usr/lib/$(uname -m)-linux-gnu/libfribidi.so.0" --output appimage)
mkdir -p ../build
cp "$out" ../build/XIV-on-Anything-linux-x86_64.AppImage
echo "built build/XIV-on-Anything-linux-x86_64.AppImage"
