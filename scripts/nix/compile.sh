#!/usr/bin/env bash
# Build the native GPUI binary (release) with Nix.
# Usage: bash scripts/nix/compile.sh
set -euo pipefail

cd "$(dirname "$0")/../.."

echo "=== Building native GPUI binary with Nix ==="
nix-shell --run "
  echo '=== Nix shell ready ==='
  cargo build --release --manifest-path crates/revo-gpui/Cargo.toml
  echo '=== Build complete ==='
  ls -la crates/revo-gpui/target/release/revo-gpui
"
