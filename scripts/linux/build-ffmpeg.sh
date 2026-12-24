#!/usr/bin/env bash
# Builds the FFmpeg that OBS links against. OBS 33 needs FFmpeg 8, and the
# Ubuntu we build on, chosen so that the packages run on older systems, has 6.
# Usage: build-ffmpeg.sh PREFIX
set -euo pipefail

PREFIX="${1:?Usage: build-ffmpeg.sh PREFIX}"
: "${RUNNER_TEMP:?RUNNER_TEMP must point to the build workspace}"
VERSION=8.1.4
# Of the archive whose signature by the FFmpeg release key was checked.
SHA256=8155bdaf6640bfcec206d543a152832d1737a225eb64edf7d9e4f912f0f04bac
SOURCE="$RUNNER_TEMP/ffmpeg-$VERSION"

curl -fsSL --retry 3 "https://ffmpeg.org/releases/ffmpeg-$VERSION.tar.xz" \
  -o "$SOURCE.tar.xz"
echo "$SHA256  $SOURCE.tar.xz" | sha256sum --check --strict
tar -xJf "$SOURCE.tar.xz" -C "$RUNNER_TEMP"
cd "$SOURCE"
# libvpx decodes WebM with transparency, which stingers and overlays use.
./configure --prefix="$PREFIX" --libdir="$PREFIX/lib" \
  --enable-shared --disable-static --disable-programs --disable-doc \
  --enable-gpl --enable-version3 --enable-gnutls \
  --enable-libx264 --enable-libopus --enable-libvpx --enable-libdav1d \
  --enable-libaom --enable-libsvtav1 --enable-libsrt --enable-librist \
  --enable-libdrm --enable-vaapi --enable-nvenc --disable-vdpau
make -j"$(nproc)"
make install
rm -rf "$PREFIX/share/ffmpeg" "$SOURCE" "$SOURCE.tar.xz"
