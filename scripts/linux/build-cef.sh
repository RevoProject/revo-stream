#!/usr/bin/env bash
# Fetches the Chromium (CEF) that OBS builds its browser with, and compiles the
# wrapper library that obs-browser links.
# Usage: build-cef.sh DIRECTORY
set -euo pipefail

CEF_DIR="${1:?Usage: build-cef.sh DIRECTORY}"
: "${RUNNER_TEMP:?RUNNER_TEMP must point to the build workspace}"
# Version, revision and hash as in CMakePresets.json of OBS 33.0.3.
NAME=cef_binary_7871_linux_x86_64_v2
SHA256=3f5c74f8c4c4b24dbbe9ff4cff7ba764aa4d0a72127b96976342e4360e435db3
ARCHIVE="$RUNNER_TEMP/$NAME.tar.xz"

curl -fsSL --retry 3 "https://cdn-fastly.obsproject.com/downloads/$NAME.tar.xz" -o "$ARCHIVE"
echo "$SHA256  $ARCHIVE" | sha256sum --check --strict
mkdir -p "$CEF_DIR"
tar -xJf "$ARCHIVE" -C "$CEF_DIR" --strip-components=1
rm "$ARCHIVE"
# The archive brings the build directory of whoever packed it, and CMake refuses
# a cache that was made in another place.
rm -rf "$CEF_DIR/build"
cmake -S "$CEF_DIR" -B "$CEF_DIR/build" -G Ninja -DCMAKE_BUILD_TYPE=Release
cmake --build "$CEF_DIR/build" --target libcef_dll_wrapper
# More than a third of the library is symbols.
strip --strip-unneeded "$CEF_DIR/Release/"*.so
