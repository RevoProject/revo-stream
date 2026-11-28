#!/usr/bin/env bash
set -euo pipefail

OBS_SRC="${REVO_OBS_SRC:-$RUNNER_TEMP/obs-studio-${REVO_TARGET:?REVO_TARGET is required}}"
rm -rf "$OBS_SRC"
git clone \
  --depth 1 \
  --branch "${OBS_VERSION}" \
  --recursive \
  https://github.com/obsproject/obs-studio.git \
  "$OBS_SRC"
git -C "$OBS_SRC" \
  log -1 --oneline
# The tag must still be the commit we reviewed: tags can be moved.
OBS_HEAD="$(git -C "$OBS_SRC" rev-parse HEAD)"
if [ "$OBS_HEAD" != "${OBS_COMMIT:?OBS_COMMIT is required}" ]; then
  echo "ERROR: OBS $OBS_VERSION is $OBS_HEAD, expected $OBS_COMMIT" >&2
  exit 1
fi
