#!/usr/bin/env bash
set -euo pipefail

: "${RUNNER_TEMP:?RUNNER_TEMP must point to the build workspace}"
: "${OBS_VERSION:?OBS_VERSION is required}"
: "${GITHUB_ENV:?GITHUB_ENV is required for subsequent build steps}"
OBS_SRC="$RUNNER_TEMP/obs-studio"
OBS_BUILD="$RUNNER_TEMP/obs-build"
OBS_INSTALL="$RUNNER_TEMP/obs-install"
# A workflow may have restored the finished build from its cache.
if [ -f "$OBS_INSTALL/lib/libobs.so" ]; then
  echo "Using the OBS build in $OBS_INSTALL"
else
  git clone --depth 1 --branch "$OBS_VERSION" --recursive \
    https://github.com/obsproject/obs-studio.git "$OBS_SRC"
  # The tag must still be the commit we reviewed: tags can be moved.
  OBS_HEAD="$(git -C "$OBS_SRC" rev-parse HEAD)"
  if [ "$OBS_HEAD" != "${OBS_COMMIT:?OBS_COMMIT is required}" ]; then
    echo "ERROR: OBS $OBS_VERSION is $OBS_HEAD, expected $OBS_COMMIT" >&2
    exit 1
  fi
  # Needs Qt, has no switch of its own, and the engine does not load it.
  sed -i '/^add_core_module($/{N;/frontend-tools/{N;N;N;d}}' "$OBS_SRC/plugins/CMakeLists.txt"
  if grep -q frontend-tools "$OBS_SRC/plugins/CMakeLists.txt"; then
    echo "ERROR: frontend-tools could not be left out of OBS" >&2
    exit 1
  fi
  SCRIPTS="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
  python3 "$SCRIPTS/obs/patch-obs-browser.py" "$OBS_SRC/plugins/obs-browser"
  CEF_DIR="$RUNNER_TEMP/cef"
  bash "$SCRIPTS/linux/build-cef.sh" "$CEF_DIR"
  bash "$SCRIPTS/linux/build-ffmpeg.sh" "$OBS_INSTALL"
  bash "$SCRIPTS/linux/build-mbedtls.sh" "$OBS_INSTALL"
  export PKG_CONFIG_PATH="$OBS_INSTALL/lib/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
  export LD_LIBRARY_PATH="$OBS_INSTALL/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
  cmake -S "$OBS_SRC" -B "$OBS_BUILD" -G Ninja \
    -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_INSTALL_PREFIX="$OBS_INSTALL" \
    -DCMAKE_PREFIX_PATH="$OBS_INSTALL" \
    -DCMAKE_INSTALL_LIBDIR=lib \
    -DCMAKE_COMPILE_WARNING_AS_ERROR=OFF \
    -DENABLE_RELOCATABLE=ON \
    -DENABLE_BROWSER=ON -DENABLE_BROWSER_PANELS=OFF -DCEF_ROOT_DIR="$CEF_DIR" \
    -DENABLE_FRONTEND=OFF -DENABLE_SCRIPTING=OFF \
    -DENABLE_AJA=OFF -DENABLE_DECKLINK=OFF -DENABLE_VLC=OFF \
    -DENABLE_VST=OFF -DENABLE_WEBRTC=OFF -DENABLE_WEBSOCKET=OFF \
    -DENABLE_NVENC=OFF -DENABLE_QSV11=OFF
  cmake --build "$OBS_BUILD" --parallel 2
  cmake --install "$OBS_BUILD"
  # The browser runs without the sandbox, whose helper wants to be setuid root.
  PLUGINS="$OBS_INSTALL/lib/obs-modules/core"
  rm "$PLUGINS/chrome-sandbox"
  cp "$CEF_DIR/LICENSE.txt" "$PLUGINS/CEF-LICENSE.txt"
  cp "$CEF_DIR/CREDITS.html" "$PLUGINS/CEF-CREDITS.html"
fi
test -f "$OBS_INSTALL/lib/libobs.so"
test -f "$OBS_INSTALL/lib/obs-modules/core/obs-browser.so"
{
  echo "LIBOBS_PATH=$OBS_INSTALL/lib"
  echo "REVO_OBS_LIB_DIR=$OBS_INSTALL/lib"
  echo "LD_LIBRARY_PATH=$OBS_INSTALL/lib"
  echo "PKG_CONFIG_PATH=$OBS_INSTALL/lib/pkgconfig"
  # Tauri uses the same usr/bin -> usr/lib layout for AppDir and native packages.
  # shellcheck disable=SC2016 # $ORIGIN is expanded by the ELF loader.
  echo 'RUSTFLAGS=-C link-arg=-Wl,-rpath,$ORIGIN/../lib/revo-ui/resources/revo-root/core/lib'
} >> "$GITHUB_ENV"
