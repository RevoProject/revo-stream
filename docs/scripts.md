# Scripts

The GPUI application (`revo-gpui` + `revo-engine`) is the primary build target.
The legacy Tauri adapter has no scripts any more and is not compiled in CI
([ADR-009](adr/ADR-009-tauri-out-of-ci.md)).

## Core validation (`scripts/core/`)

- `verify.sh` — standard validation gate for the framework-neutral crates
  (`revo-core`, `revo-gpui`): whitespace check, `cargo fmt --check`, core and
  GPUI tests, GPUI `cargo check`, and Tauri compatibility metadata. Requires no
  GTK/WebKit/libobs host packages. Run after every core slice:
  `bash scripts/core/verify.sh`

- `verify-backend.sh` — the same for `revo-backend`, the engine, and
  `revo-gpui --features obs-backend`; needs libobs (use `shell.nix`).
- `sanitize.sh [address|thread] [crate...]` — run the crate tests under a
  sanitizer (nightly toolchain).
- `soak.py ENGINE ROOT [--minutes N] [--record]` — run the real engine for a long
  time and fail when memory or open files keep growing (Linux).

Platform equivalents:

- `scripts/macos/verify-core.sh` — runs `scripts/core/verify.sh` on macOS
  (GPUI builds natively via Metal).
- `scripts/windows/verify-core.ps1` — PowerShell equivalent for Windows
  (without the Linux pkg-config metadata step).

## Native GPUI development on NixOS (`scripts/nix/`)

- `dev.sh` — run the native GPUI shell (delegates to `run-gpui.sh`);
  `REVO_GPUI_OBS=1 bash scripts/nix/dev.sh` builds and runs it with the engine.
- `run-gpui.sh` — the verified GPUI launcher: resolves the X11 client libraries
  and the Vulkan loader with nix, extends `LD_LIBRARY_PATH`, stages the
  `revo-root` OBS layout, and runs the shell with the host NVIDIA driver stack
  (works on the NVIDIA container runtime; requires a desktop session with
  `DISPLAY` set). GPU rendering uses default Vulkan device discovery — do not
  set `VK_ICD_FILENAMES`.
  With `REVO_GPUI_OBS=1` the launcher builds `revo-engine` inside `shell.nix`
  and starts the UI with `--obs`:
  `REVO_GPUI_OBS=1 bash scripts/nix/run-gpui.sh`
- `stage-obs-root.sh [OBS_STORE]` — link libobs effects, OBS plugins, and their
  data from the Nix store into `REVO_ROOT` (`.local/revo-root`) and print the
  `obs-studio` store path. Also run by `shell.nix`.
- `compile.sh` — build the native GPUI release binary (mock data, no engine).
- `run.sh` — run a built binary: `gpui` (default,
  `crates/revo-gpui/target/release/revo-gpui`) or an explicit path, with a
  staleness check and Nix-provided media dependencies.
- `all.sh` — full pipeline: compile -> package `.run` -> clean.
- `package-bundle.sh` — package a built binary into a self-extracting `.run`
  archive; the output is `RevoStream-<version>-nixos-<arch>-linux.run` at the
  repository root.
- `repair-debug-profile.sh` — repair an interrupted Cargo debug profile of
  `revo-gpui` or of the given `Cargo.toml`; run it inside `shell.nix`.
- `debug.sh` — run the GPUI shell in debug mode.

## Linux packaging (`scripts/linux/`)

The staged tree is the single source of truth for every Linux artifact:

```text
revo-gpui-<version>-linux-x64/
  revo-gpui          native UI binary
  revo-engine        libobs engine process
  revo-root/         staged OBS runtime
  share/             desktop entry + hicolor icons
  launch.sh          sets REVO_ROOT and private library paths
  README.txt         host requirements
```

- `install-dependencies.sh` — install Linux build and packaging dependencies
  (Debian/Ubuntu).
- `build-obs.sh` — build the matching OBS runtime.
- `prepare-runtime.sh [OBS_INSTALL]` — stage OBS libraries, plugins, and helper
  dependencies into `src-tauri/resources/revo-root`.
- `package-gpui.sh [OBS_INSTALL]` — build the portable tree and emit
  `revo-gpui-<version>-linux-x64-portable.tar.gz` plus a self-extracting
  `.run` (when makeself is available).
- `package-gpui-bundles.sh [STAGED_DIR]` — build DEB, RPM, and AppImage from
  that tree. Package dependencies are derived from the staged ELF closure, not
  a hand-maintained list: libraries resolved inside `revo-root` are bundled,
  host libraries become declared dependencies.
- `verify-gpui-release.sh` — verify all five GPUI artifacts, unpack them, check
  the staged layout, and write `*-linux-x64-SHA256SUMS.txt`.

Build the binaries before packaging:

```bash
cargo build --release --features obs-backend --manifest-path crates/revo-gpui/Cargo.toml
cargo build --release --bin revo-engine --manifest-path crates/revo-backend/Cargo.toml
```

## Windows packaging (`scripts/windows/`)

- `prepare-revo-root.ps1` — prepare the `revo-root` directory skeleton and
  RevoStream data.
- `patch-libobs-bootstrapper.ps1` — patch the libobs bootstrapper dummy-DLL
  feature for the CI build.
- `verify-obs-runtime.ps1` — verify the bootstrapped OBS runtime.
- `prepare-runtime.ps1` — stage OBS DLLs, plugins, and data into
  `src-tauri/resources/revo-root`.
- `verify-runtime.ps1` — verify the staged Windows runtime.
- `package-gpui.ps1 [-SkipMsi]` — package the UI + engine + runtime into:
  - `revo-gpui-<version>-windows-x64.zip`
  - `revo-gpui-<version>-windows-x64.exe` (NSIS)
  - `revo-gpui-<version>-windows-x64.msi` (WiX)
- `verify-gpui-package.ps1` — check that every artifact exists, the portable ZIP
  extracts to a complete tree, and both binaries are x64 PE images.
- `smoke-test-gpui.ps1` — start the packaged `revo-engine`, wait for its
  loopback endpoint, connect, and verify the boot snapshot. The UI is not
  started because it needs a GPU-backed desktop session.
- `test-msi-install.ps1` — install the MSI, check that its Start Menu and desktop
  shortcuts start `launch.cmd` and have an icon, and remove it again. Needs an
  elevated shell and no RevoStream installed from an MSI.
- `test-window-frame.ps1` — start the packaged UI and move, resize and minimize
  its window with the mouse. Needs a desktop session.

## macOS packaging (`scripts/macos/`)

- `populate-revo-root.sh` — stage the OBS runtime and RevoStream data into
  `src-tauri/resources/revo-root` (requires `REVO_TARGET`, plus optional
  `REVO_OBS_BUILD` / `REVO_OBS_INSTALL`).
- `package-gpui-app.sh` — assemble `RevoStream.app` from the UI binary,
  `revo-engine`, and `Contents/Resources/resources/revo-root` (requires
  `REVO_TARGET` and `REVO_ARCH`; optional `REVO_ROOT_STAGED`). It writes to the
  location the Tauri bundler used, so the shared post-processing scripts keep
  working.
- `ensure-app-resources.sh`, `normalize-app-dylib-paths.sh`,
  `codesign-app.sh`, `verify-app.sh` — post-process the `.app`:
  bundle resources, rewrite dylib paths, sign, and verify it.
- `build-dmg.sh` — build the DMG (requires `REVO_TARGET` and `REVO_ARCH`;
  `REVO_APP_EXTRA_BINARIES=revo-engine` makes `verify-app.sh` check the bundled
  engine as well).
- `smoke-test-gpui.sh <path-to-.app>` — validate the bundle layout,
  `Info.plist`, and signature, then start the bundled engine and check its
  endpoint handshake.

The OBS build and runtime helpers (`checkout-obs.sh`, `configure-obs.sh`,
`install-obs.sh`, `audit-runtime-dependencies.sh`, `verify-*`) support the
release workflow. macOS is in beta until the libobs hooks are verified on
real hardware.

## Release workflow

`.github/workflows/release.yml` builds the GPUI UI and engine for every
platform:

- **Linux:** install dependencies -> build OBS -> stage runtime ->
  build GPUI + engine -> `package-gpui.sh` ->
  `package-gpui-bundles.sh` -> `verify-gpui-release.sh`.
- **Windows:** stage runtime -> bootstrap OBS -> build GPUI + engine ->
  `package-gpui.ps1` -> `verify-gpui-package.ps1` ->
  `smoke-test-gpui.ps1` -> `test-msi-install.ps1` ->
  `test-window-frame.ps1`.
- **macOS:** build/audit OBS -> build GPUI + engine -> `package-gpui-app.sh` ->
  post-processing -> `smoke-test-gpui.sh` -> `build-dmg.sh`.
  Both packages are built on Apple silicon. For a run started by hand,
  `macos_x64_runner` can choose an Intel machine for the Intel package.

A release, official or dev, goes out with the packages whose build succeeded.
For each other one `scripts/release/select-packages.py` puts the reason into the
notes, such as a step that failed or no free machine at GitHub. Without any
package, or when someone cancels the run, nothing is published. To add a missing
package to an official release, run its failed jobs again. A dev release needs a
new run.
