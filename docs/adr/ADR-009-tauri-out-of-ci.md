# ADR-009: The Tauri adapter is no longer compiled in CI

## Status
Accepted, completed by ADR-011. Step of the migration plan before the final cutover (Phase 8).

## Context
`src-tauri/` was kept compiling as the parity reference while features moved to
`crates/`. The GPUI application and `revo-engine` have since become the only
shipped artifacts. The adapter has no interactive UI, and its run, build, and
packaging scripts are gone. Compiling it still cost every release build a second
dependency tree (Tauri, GTK, WebKitGTK), the macOS diagnostics even a Node
toolchain and a Tauri bundle nobody ships, and every backend change had to be
mirrored in the adapter.

## Decision
Removing it from CI is an intentional migration step, taken to reduce the
complexity of the code and of the build:

- No workflow compiles `src-tauri/`. The release workflow drops its check, and
  the macOS diagnostics build and test the GPUI bundle that is released.
- The adapter is frozen. Its sources remain as a readable behavior reference;
  changes in `crates/` need not be mirrored, so it may stop compiling.
- `src-tauri/` itself stays until Phase 8, because the GPUI build still uses its
  icons, `Info.plist`, lockfile, staged runtime directory
  (`src-tauri/resources/revo-root`), and, on Windows, its directory for
  `cargo obs-build`. These move before the directory is deleted.

## Consequences
- Release and diagnostics builds have fewer dependencies and fail for fewer
  reasons unrelated to the product.
- Parity is checked by the `crates/` tests and on installed packages, no longer
  by a compiling adapter.
- WebKitGTK and the other Tauri host packages are still installed by
  `install-dependencies.sh`; removing them needs a CI run to prove that OBS and
  GPUI build without them.
- Reviving the adapter means checking out the commit before this decision.
