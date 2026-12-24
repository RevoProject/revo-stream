#!/usr/bin/env bash
set -euo pipefail

OBS_INSTALL="${1:?Usage: prepare-runtime.sh OBS_INSTALL [RESOURCE_ROOT]}"
ROOT="${2:-src-tauri/resources/revo-root}"

test -f "$OBS_INSTALL/lib/libobs.so"
test -f "$OBS_INSTALL/share/obs/libobs/default.effect"
test -d "$OBS_INSTALL/lib/obs-modules/core"
mkdir -p "$ROOT/core/lib" "$ROOT/core/bin" "$ROOT/core/share" "$ROOT/data"
cp -a "$OBS_INSTALL/lib/." "$ROOT/core/lib/"
cp -a "$OBS_INSTALL/share/." "$ROOT/core/share/"
# OBS 33 keeps its own plugins under obs-modules/core. The engine looks in the
# same place on every platform.
rm -rf "$ROOT/core/lib/obs-plugins" "$ROOT/core/share/obs/obs-plugins"
mv "$ROOT/core/lib/obs-modules/core" "$ROOT/core/lib/obs-plugins"
mv "$ROOT/core/share/obs/obs-modules/core" "$ROOT/core/share/obs/obs-plugins"
rmdir "$ROOT/core/lib/obs-modules" "$ROOT/core/share/obs/obs-modules"
if [[ -d "$OBS_INSTALL/bin" ]]; then
  cp -a "$OBS_INSTALL/bin/." "$ROOT/core/bin/"
fi
# Not ./data of the checkout: that holds the scenes, profiles and plugins of
# whoever builds the package.
mkdir -p "$ROOT/data/share/obs/libobs"
cp -a "$OBS_INSTALL/share/obs/libobs/." "$ROOT/data/share/obs/libobs/"

mux="$(find "$OBS_INSTALL" -type f -name obs-ffmpeg-mux -print -quit)"
test -n "$mux"
cp -a "$mux" "$ROOT/core/bin/obs-ffmpeg-mux"

# Keep glibc, desktop/media frameworks and GPU dispatch on the host. The
# package manifests declare them; private OBS/FFmpeg dependencies travel together.
is_host_library() {
  case "$1" in
    ld-linux*.so*|libc.so*|libm.so*|libpthread.so*|libdl.so*|librt.so*|libresolv.so*|libutil.so*|libnss_*.so*) return 0 ;;
    libglib-2.0.so*|libgobject-2.0.so*|libgio-2.0.so*|libgmodule-2.0.so*) return 0 ;;
    libgtk-3.so*|libgdk-3.so*|libgdk_pixbuf-2.0.so*|libpango*.so*|libcairo*.so*|libatk*.so*|libatspi.so*) return 0 ;;
    libwebkit2gtk*.so*|libjavascriptcoregtk*.so*|libsoup*.so*|libgstreamer*.so*|libgst*.so*) return 0 ;;
    libGL.so*|libEGL.so*|libGLX.so*|libOpenGL.so*|libGLdispatch.so*) return 0 ;;
    # Chromium: NSS loads modules of its own version, and the others belong to
    # the graphics driver and the desktop.
    libnss3.so*|libnssutil3.so*|libsmime3.so*|libssl3.so*|libnspr4.so*|libplc4.so*|libplds4.so*) return 0 ;;
    libgbm.so*|libcups.so*|libdbus-1.so*) return 0 ;;
    *) return 1 ;;
  esac
}

# Files of Chromium, which find each other without our help; patchelf would
# break libcef.so.
is_chromium() {
  case "$(basename "$1")" in
    libcef.so|libEGL.so|libGLESv2.so|libvk_swiftshader.so|libvulkan.so.1) [[ "$1" == */obs-plugins/* ]] ;;
    *) return 1 ;;
  esac
}

export LD_LIBRARY_PATH="$OBS_INSTALL/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
while IFS= read -r -d '' binary; do
  if ! file -b "$binary" | grep -q '^ELF '; then
    continue
  fi
  dependencies="$(ldd "$binary")"
  if [[ "$dependencies" == *"not found"* ]]; then
    printf 'Missing runtime dependency for %s:\n%s\n' "$binary" "$dependencies" >&2
    exit 1
  fi
  while IFS= read -r dependency; do
    name="$(basename "$dependency")"
    if is_host_library "$name" || is_chromium "$dependency"; then
      continue
    fi
    if [[ ! -e "$ROOT/core/lib/$name" ]]; then
      cp -aL "$dependency" "$ROOT/core/lib/$name"
    fi
  done < <(printf '%s\n' "$dependencies" | awk '/=> \/[^ ]+/ { print $3 }')
done < <(find "$ROOT/core" -type f -print0)

# patchelf rewrites load commands in place: a runtime staged from a read-only
# store directory (Nix) must be made writable first.
chmod -R u+rwX "$ROOT/core"

# DT_RUNPATH is not transitive: each private library needs its own relative path.
while IFS= read -r -d '' binary; do
  if is_chromium "$binary"; then
    continue
  fi
  if ! patchelf --print-rpath "$binary" >/dev/null 2>&1; then
    continue
  fi
  # shellcheck disable=SC2016 # $ORIGIN is expanded by the ELF loader, not the shell.
  case "$binary" in
    "$ROOT/core/lib/obs-plugins/"*) rpath='$ORIGIN:$ORIGIN/..' ;;
    "$ROOT/core/bin/"*) rpath='$ORIGIN/../lib' ;;
    *) rpath='$ORIGIN' ;;
  esac
  patchelf --set-rpath "$rpath" "$binary"
done < <(find "$ROOT/core" -type f -print0)

LD_LIBRARY_PATH="$(realpath "$ROOT/core/lib")"
export LD_LIBRARY_PATH
while IFS= read -r -d '' binary; do
  if ! file -b "$binary" | grep -q '^ELF '; then
    continue
  fi
  dependencies="$(ldd "$binary")"
  if [[ "$dependencies" == *"not found"* ]]; then
    printf 'Incomplete staged runtime for %s:\n%s\n' "$binary" "$dependencies" >&2
    exit 1
  fi
done < <(find "$ROOT/core" -type f -print0)

test -f "$ROOT/core/lib/obs-plugins/obs-ffmpeg.so"
test -f "$ROOT/core/lib/obs-plugins/obs-x264.so"
test -f "$ROOT/core/lib/obs-plugins/rtmp-services.so"
test -x "$ROOT/core/bin/obs-ffmpeg-mux"
for file in obs-browser.so obs-browser-page libcef.so icudtl.dat resources.pak \
  v8_context_snapshot.bin locales/en-US.pak; do
  test -f "$ROOT/core/lib/obs-plugins/$file"
done
