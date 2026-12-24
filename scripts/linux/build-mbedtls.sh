#!/usr/bin/env bash
# Builds the MbedTLS that OBS uses for RTMPS. OBS 33 needs version 3, and the
# Ubuntu we build on has 2.28.
# Usage: build-mbedtls.sh PREFIX
set -euo pipefail

PREFIX="${1:?Usage: build-mbedtls.sh PREFIX}"
: "${RUNNER_TEMP:?RUNNER_TEMP must point to the build workspace}"
VERSION=3.6.8
SHA256=bc54b818e87f49c0b3281dd85d24adaede0e63b4e822e3fbd49c005a38b9595b
SOURCE="$RUNNER_TEMP/mbedtls-$VERSION"

curl -fsSL --retry 3 \
  "https://github.com/Mbed-TLS/mbedtls/releases/download/mbedtls-$VERSION/mbedtls-$VERSION.tar.bz2" \
  -o "$SOURCE.tar.bz2"
echo "$SHA256  $SOURCE.tar.bz2" | sha256sum --check --strict
tar -xjf "$SOURCE.tar.bz2" -C "$RUNNER_TEMP"
# As in the packages of Debian: several streams may use it at the same time.
python3 "$SOURCE/scripts/config.py" -f "$SOURCE/include/mbedtls/mbedtls_config.h" \
  set MBEDTLS_THREADING_C
python3 "$SOURCE/scripts/config.py" -f "$SOURCE/include/mbedtls/mbedtls_config.h" \
  set MBEDTLS_THREADING_PTHREAD
# FFmpeg brings version 2.28 into the same process through librist. Static and
# hidden, the functions of both, which share their names, cannot be mixed up.
cmake -S "$SOURCE" -B "$SOURCE/build" -G Ninja \
  -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX="$PREFIX" \
  -DCMAKE_INSTALL_LIBDIR=lib \
  -DCMAKE_POSITION_INDEPENDENT_CODE=ON -DCMAKE_C_VISIBILITY_PRESET=hidden \
  -DUSE_STATIC_MBEDTLS_LIBRARY=ON -DUSE_SHARED_MBEDTLS_LIBRARY=OFF \
  -DENABLE_PROGRAMS=OFF -DENABLE_TESTING=OFF
cmake --build "$SOURCE/build"
cmake --install "$SOURCE/build"
rm -rf "$SOURCE" "$SOURCE.tar.bz2"
