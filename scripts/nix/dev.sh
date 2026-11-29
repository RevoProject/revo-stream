#!/usr/bin/env bash
# Run the native GPUI shell in the Nix environment.
# Usage: bash scripts/nix/dev.sh            # mock data
#        REVO_GPUI_OBS=1 bash scripts/nix/dev.sh   # real engine
set -euo pipefail

# Resolves the X11/Vulkan runtime stack and stages REVO_ROOT by itself.
exec bash "$(cd "$(dirname "$0")" && pwd)/run-gpui.sh"
