#!/usr/bin/env bash
# Stages the shared OBS runtime layout (REVO_ROOT, .local/revo-root by default)
# from the Nix store and prints the obs-studio store path (empty when Nix could
# not resolve it). Used by shell.nix and the launchers, so every native path
# boots the real libobs engine against the same layout.
# Usage: stage-obs-root.sh [obs-studio-store-path]
set -euo pipefail

PROJECT_DIR="$(cd "$(dirname "$0")/../.." && pwd)"
REVO_ROOT="${REVO_ROOT:-$PROJECT_DIR/.local/revo-root}"

# The same nixpkgs as shell.nix: libobs and its plugins have to match.
OBS_STORE="${1:-$(nix-build '<nixpkgs>' -A obs-studio --no-out-link 2>/dev/null || true)}"

# First of the given directories that exists.
existing() {
	local dir
	for dir in "$@"; do
		if [ -d "$dir" ]; then
			printf '%s' "$dir"
			return
		fi
	done
	echo "stage-obs-root: none of these exist: $*" >&2
	return 1
}

if [ -n "$OBS_STORE" ]; then
	# OBS 33 moved its plugins and their data.
	plugins="$(existing "$OBS_STORE/lib/obs-plugins" "$OBS_STORE/lib/obs-modules/core")"
	plugin_data="$(existing "$OBS_STORE/share/obs/obs-plugins" "$OBS_STORE/share/obs/obs-modules/core")"

	# Used to be a single link; the plugin data now has its own.
	[ -L "$REVO_ROOT/core/share/obs" ] && rm "$REVO_ROOT/core/share/obs"
	mkdir -p "$REVO_ROOT/share/obs" "$REVO_ROOT/core/lib" "$REVO_ROOT/core/share/obs"

	# libobs shader effects
	mkdir -p "$REVO_ROOT/share/obs/libobs"
	ln -sf "$OBS_STORE/share/obs/libobs/"* "$REVO_ROOT/share/obs/libobs/"
	# Relinked every time, so an updated OBS replaces the old one everywhere.
	# The helper that writes recordings
	ln -sfnT "$OBS_STORE/bin" "$REVO_ROOT/core/bin"
	ln -sfnT "$plugins" "$REVO_ROOT/core/lib/obs-plugins"
	ln -sfnT "$plugin_data" "$REVO_ROOT/core/share/obs/obs-plugins"
	for dir in libobs obs-studio; do
		ln -sfnT "$OBS_STORE/share/obs/$dir" "$REVO_ROOT/core/share/obs/$dir"
	done
fi

printf '%s' "$OBS_STORE"
