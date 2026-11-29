#!/usr/bin/env bash
# RevoStream — full NixOS build pipeline
# 1. Build native GPUI binary
# 2. Package self-extracting .run
# 3. Clean build artifacts (keeps .run)

set -euo pipefail
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
PROJECT_DIR="$(cd "$SCRIPT_DIR/../.." && pwd)"

echo "=== 1/3: Building app ==="
bash "$SCRIPT_DIR/compile.sh"

echo "=== 2/3: Packaging .run bundle ==="
bash "$SCRIPT_DIR/package-bundle.sh"

echo "=== 3/3: Cleaning build artifacts ==="
# Keep only: .run, bundles, source code
rm -rf "$PROJECT_DIR/crates/revo-gpui/target/release/build"
rm -rf "$PROJECT_DIR/crates/revo-gpui/target/release/.fingerprint"
rm -rf "$PROJECT_DIR/crates/revo-gpui/target/release/deps"
rm -rf "$PROJECT_DIR/crates/revo-gpui/target/release/incremental"

echo "=== Done ==="
echo "    .run: $(ls -1t "$PROJECT_DIR"/RevoStream-*.run 2>/dev/null | head -1)"
echo "    gpui binary: $PROJECT_DIR/crates/revo-gpui/target/release/revo-gpui"
