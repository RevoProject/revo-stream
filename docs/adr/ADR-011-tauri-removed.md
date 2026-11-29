# ADR-011: The Tauri adapter and the Svelte frontend are removed

## Status
Accepted. Completes ADR-009.

## Context
Nothing built, packaged, or shipped `src-tauri/`, `src/`, and `static/` any more.
The packaging still took its icons, `Info.plist`, and staging directories from
`src-tauri/`, and the dependency bots kept updating code nobody runs.

## Decision
- `src-tauri/`, `src/`, `static/`, and the Vite, Svelte, and pnpm files are gone.
- `packaging/` holds the icons and `Info.plist`.
- Everything generated is staged in `build/`, which Git ignores: the runtime in
  `build/revo-root`, the Windows OBS build in `build/obs`, the macOS bundle in
  `build/<target>/release/bundle`.
- `cargo obs-build` runs in `crates/revo-backend`.
- The version of a package is read from `crates/revo-gpui/Cargo.toml`.

## Consequences
- The old code is read in the Git history, before the commit of this decision.
- Ignored files in a local `src-tauri/` stay there and can be deleted by hand. A
  runtime staged in `src-tauri/resources/revo-root` has to be staged again.
- WebKitGTK and the other old host packages are still installed by
  `install-dependencies.sh`; removing them is a separate step.
