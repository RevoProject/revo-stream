# Troubleshooting — RevoStream

## Build: libobs / OBS runtime
**Symptoms:** linker errors, missing `libobs`, `obs.dll` not found.
**Check:**
- Installed dev packages (`libobs-dev`, OpenSSL, GLib).
- `docs/building.md` → platform section.
- Whether you use the real engine: `--features obs-backend -- --obs`.

## Build: missing GTK/WebKit (legacy Tauri)
**Symptoms:** errors with `cargo check --manifest-path src-tauri/Cargo.toml`.
**Note:** this is the legacy path. GPUI does not need these.

## Run: engine does not start
**Check:**
- Whether `revo-engine` is built.
- `REVO_ENGINE_SOCK` and a matching `REVO_ENGINE_TOKEN` if connecting to an
  external engine.
- Whether both binaries come from the same build (the protocol version must match).
- UI and engine logs.

## Run: no sources, no encoders, black preview (NixOS)
**Symptoms:** the log says `registered source types: none` or
`Source ID 'color_source' not found`.
**Cause:** `REVO_ROOT` points at an OBS that was removed or that keeps its plugins
elsewhere.
**Fix:** run `bash scripts/nix/stage-obs-root.sh`, or just enter `shell.nix` again.

## Windows: obs.dll not found
**Known:** Windows is partially supported.
**Check:**
- `launch.cmd` in the package.
- Runtime paths (`revo-root`).
- Whether you use a packaged release artifact.

## macOS: rpaths / signing issues
**Known:** macOS is experimental.
**Check:**
- `REVO_TARGET`, `REVO_ARCH`.
- Scripts in `scripts/macos/*`.
- Diagnostics workflow: `macos-diagnostics.yml`.

## UI: slow preview / low quality
**Known:** preview frames are raw BGRA binary IPC frames uploaded as native
GPUI textures; only browser-interaction frames still travel as PNG data URIs.
**Check:**
- Preview quality setting.
- Real engine vs mock.
- GPU/driver (Vulkan loader on Linux).

## Tests: `verify.sh` fails
**Check:**
- `git diff --check` (whitespace).
- `cargo fmt --check` (formatting).
- No uncommitted formatting changes.

## Where to look next
- `docs/building.md`
- `docs/scripts.md`
- Issue templates (build/performance)