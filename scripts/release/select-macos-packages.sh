#!/usr/bin/env bash
# Decides which macOS packages a release gets. One of the two architectures may
# be missing, because its build failed or GitHub had no machine for it. Without
# both there is no release.
# Usage: ARM64=OUTCOME X64=OUTCOME select-macos-packages.sh RELEASE_DIR
# OUTCOME is the outcome of the step that downloaded the package.
set -euo pipefail

ROOT="${1:?Usage: select-macos-packages.sh RELEASE_DIR}"
: "${GITHUB_OUTPUT:?GITHUB_OUTPUT is required for the steps that follow}"
present=()
missing=()
select_arch() {
  if [ "$2" = success ]; then
    present+=("$1")
  else
    # Whatever a download that broke off has left behind.
    rm -rf "${ROOT:?}/macos-$1"
    missing+=("$1")
    echo "::warning::The macOS $1 package is missing; the release goes out without it."
  fi
}
select_arch arm64 "${ARM64:?ARM64 is required}"
select_arch x64 "${X64:?X64 is required}"
if [ "${#present[@]}" -eq 0 ]; then
  echo "::error::Neither macOS package was built; nothing is published."
  exit 1
fi
{
  echo "present=${present[*]}"
  echo "missing=${missing[*]}"
} >> "$GITHUB_OUTPUT"
