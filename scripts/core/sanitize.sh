#!/usr/bin/env bash
# Runs the crate tests under a sanitizer: sanitize.sh [address|thread] [crate...]
# Needs a nightly toolchain; revo-backend also needs libobs (use shell.nix).
# ThreadSanitizer rebuilds std, which needs the rust-src component.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/../.."
kind="${1:-address}"
shift || true
[ "$#" -gt 0 ] || set -- revo-core revo-backend
target="$(rustc -vV | sed -n 's/^host: //p')"

extra=()
case "$kind" in
  address) export ASAN_OPTIONS="detect_leaks=0:${ASAN_OPTIONS:-}" ;;
  thread) extra=(-Zbuild-std) ;;
  *) echo "unknown sanitizer: $kind" >&2; exit 2 ;;
esac

for crate in "$@"; do
  echo "==> $kind sanitizer: $crate"
  RUSTFLAGS="-Zsanitizer=$kind" CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=line-tables-only \
    cargo test --locked "${extra[@]}" --target "$target" --lib \
    --target-dir "${SANITIZER_TARGET_DIR:-crates/$crate/target/sanitizer-$kind}" \
    --manifest-path "crates/$crate/Cargo.toml"
done
