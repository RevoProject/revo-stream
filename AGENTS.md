# RevoStream Agent Guide

## Current State

- Application version: `0.6.0` (`package.json`, `src-tauri/tauri.conf.json`,
  and the four Rust manifests are in sync).
- Migration branch: `feature/gpui-rewrite`.
- `revo-lib` is pinned to the revision
  `66325a65d1e0a0db9a0f3eedc585af554f2440e3` in both `crates/revo-backend` and
  `src-tauri`; keep the manifests and lockfiles in sync when bumping it.
  `libobs-rs` remains a transitive dependency whose commit is pinned by the
  lockfiles.
- Primary application: `crates/revo-gpui/` — the native GPUI shell. It runs on
  `MockBackendRuntime` by default and on the real backend with
  `--features obs-backend` (`--mock` opts out).
- Real backend path: the UI process contains no libobs code. `AnyBackend::Obs`
  is a `BackendService<EngineClient>` that spawns or connects to the dedicated
  `revo-engine` process (`crates/revo-backend/src/bin/revo-engine.rs`), which
  owns `ObsBackendRuntime`/`ObsRuntime`. Commands, snapshots, preview frames,
  browser interaction, logs, source/filter settings, fonts, and devices travel
  over `revo_core::ipc` using the platform transport in
  `revo_core::transport`.
- Legacy compatibility target: `src-tauri/` is a frozen parity reference (Tauri
  commands, `TauriObsPlatform`, webview auxiliary windows) without interactive
  UI; `src/routes/+page.svelte` is a placeholder notice. Neither CI nor any
  script compiles it (ADR-009).
- Extracted backend: `crates/revo-backend/` owns `ObsRuntime`, `SceneState`,
  `ObsState`, preview stats, and the runtime/scenes/sources/settings/devices/
  logging/permissions/utils modules with zero Tauri dependencies. It also hosts
  the IPC server (`engine.rs`), the typed `ObsBackendRuntime` adapter
  (`obs_service.rs`), and the standalone `revo-engine` binary. `src-tauri/`
  is now a thin compatibility adapter: Tauri commands, `TauriObsPlatform`, and
  the webview auxiliary-window UI. The real backend is already wired behind
  `BackendService` for GPUI through `EngineClient`; remaining cutover blockers
  are final Tauri/Svelte removal, macOS on-hardware verification,
  installed-artifact validation, and the open browser and Windows/macOS tray decisions.
- Extracted core slices: framework-neutral source, planner, media-option,
  settings, scene, theme, and plugin models and pure helpers in
  `crates/revo-core/`, consumed through path dependencies.
  `revo-core::settings` owns default providers, normalization, and parsing
  recovery. `revo-core::planner` owns the pure scene-canvas geometry
  (fit/stretch scale, centering, resolution parsing) shared by adapter source
  operations and the GPUI planner. `revo-core::plugins` owns plugin
  naming and enabled-module normalization. Settings file I/O and plugin window
  capability policy remain in `revo-backend`. `revo-core::platform::permissions`
  owns the macOS TCC preflight/request/open-pane contract; the legacy
  `revo-backend` helper delegates to it. `revo-core` also provides a
  bounded, typed `BackendService` worker thread with request/reply operations,
  snapshots, nonblocking GPUI dispatch, and lifecycle tests.
- `crates/revo-gpui/` is the primary application: Header, preview/program,
  Scenes, Sources, Tools, responsive layouts, modal routing, Audio Mixer (with
  context menu and advanced-properties modal), Transitions, the Graphic Planner
  driven by `revo-core::planner` geometry, settings/source/filter/plugin/
  history workflows, and auxiliary Preview, Debug Console, and Browser
  Interaction windows. Default builds run `MockBackendRuntime`;
  `--features obs-backend` selects the engine-backed `AnyBackend::Obs`, which
  reaches libobs through `services/engine.rs::EngineClient` and the separate
  `revo-engine` process. Preview frames arrive as raw BGRA in a bounded
  newest-wins slot and upload as `gpui::RenderImage` textures. The
  settings modal persists through `SaveSettings` with a typed draft state
  machine (dirty tracking, URL/resolution validation, option cycling). A
  first-run macOS permission overlay consumes `revo-core::platform::permissions`,
  requests screen-capture access off the UI executor, and persists dismissal in
  `ui_profile`; non-macOS builds never show it. Form modals focus their first
  field on open; Settings and Source Properties additionally walk their visible
  text fields with Tab/Shift+Tab.
- The GPUI packaging layout is what the release workflow builds:
  `scripts/linux/package-gpui.sh` stages the UI binary, the `revo-engine`
  binary, launcher, desktop entry, icons and OBS runtime (`prepare-runtime.sh`
  layout) into a portable tree and emits `tar.gz` + `.run`;
  `scripts/linux/package-gpui-bundles.sh` turns the same tree into DEB, RPM and
  AppImage, deriving package dependencies from the staged ELF closure instead of
  a hand-maintained list; `scripts/linux/verify-gpui-release.sh` validates all
  five artifacts and writes checksums. `scripts/macos/package-gpui-app.sh`
  assembles `RevoStream.app` (UI + engine +
  `Contents/Resources/resources/revo-root`) so the existing
  ensure-resources/normalize-rpaths/codesign/verify/DMG scripts keep working,
  and `scripts/windows/package-gpui.ps1` produces the portable ZIP, NSIS setup
  EXE and WiX MSI. The engine transport is platform-neutral
  (`revo_core::transport`): a socket pair inherited by the engine on Unix, a
  token-authenticated loopback TCP endpoint reported through the child's stdout
  pipe on Windows. `revo_core::wire` owns framing, the versioned handshake, and
  the writer thread (ADR-008), and the engine derives its own
  resource/data paths (`utils::fs::init_standalone_app_paths`) because no GUI
  adapter injects them.
- Preview frames travel as binary raw-BGRA IPC frames (`revo_core::ipc`
  `PreviewFrame`, `RVPF` magic + header + pixels) and are uploaded as
  `gpui::RenderImage` textures; no capture is PNG-encoded or base64-expanded on
  the engine or UI side. The retained-frame freeze/stale fallback stores the raw
  frame behind an `Arc`, and the engine now publishes frames on that path too.
  Browser-interaction frames remain PNG data URIs (they come from a CDP
  screencast, not libobs). The Tauri parity adapter keeps returning data URIs
  and reuses the same capture/validation/publish phases.
- Remaining cutover blockers: remove the Tauri/Svelte compatibility path,
  verify the macOS libobs hooks on hardware, validate installed artifacts,
  implement the accepted embedded browser-dock strategy (ADR-004), and decide
  the tray strategy. The WebRTC/native video surface is retired at cutover
  (ADR-005: libobs preview only). CI does not compile the Tauri adapter (ADR-009).
- The migrated Svelte component families (`Home`, `Modal`, `QuickModal`,
  `Modules`) and all auxiliary routes are removed. `src/routes/+page.svelte`
  is a placeholder notice; the legacy Tauri adapter has no interactive UI.
  The Tauri Rust backend remains as the behavioral parity reference for the
  remaining cutover.
- Target application: a native Rust GPUI UI process plus the dedicated
  `revo-engine` libobs process, with no webview and no JavaScript/Rust IPC
  boundary. The engine boundary is typed Rust IPC by design.
- Migration specification and dependency analysis: `docs/migrations/MIGRATIONS.md`. Its
  original single-process target is superseded by the engine-process split
  described here and implemented in the code.
- Supported production platforms are Linux and Windows (working as of
  `0.5.0-pre3`). macOS is in beta. All three have active
  release/runtime tooling.

The GPUI application has not replaced the Tauri application yet. The Tauri/Svelte
path is frozen: it is read as the parity reference, need not compile, and changes
in `crates/` need not be mirrored there (ADR-009). Do not remove frontend files, Tauri
configuration, packaging code, or compatibility adapters merely because they
are absent from the final architecture.

- `crates/vendor/gpui` is GPUI 0.2.2 with a few small changes (among them no
  extra presents on software renderers, subpixel text on X11, run-time UI scale, square corners); see its `REVOSTREAM.md` before touching
  or updating it. Views scroll through `components::scroll_area::ScrollArea`, which
  draws the bar GPUI lacks.
- `crates/vendor/xattr` stands in for xattr 0.2.3, which GPUI's HTTP client asks for and
  which does not compile on macOS with the libc that zbus needs.
- On Linux `settings/secrets.rs` talks to Secret Service itself, elsewhere through `keyring`.
  The entries keep the attributes of `keyring`, or saved stream keys would not be found.
- `.revotheme`: `crates/revo-gpui/src/themes.rs` reads the old web theme's colors;
  text on a filled background is `RevoTheme::on_accent` or `text_on`, since themes
  can be light. `.revotemplate`: `src/templates.rs` packs and encrypts, the engine's
  `scenes/templates.rs` describes and creates. See ADR-010.
- `crates/revo-gpui/src/festive.rs`: the Christmas look (palette, snow, hats,
  lights), which lies over the chosen theme from 24 December to 6 January unless
  `festive_look` is "false". Tests always run on a day outside the season.
- `components/modal/welcome_modal.rs`: the five-step setup of a new user, or the news
  for someone with an older profile. `ui_profile.welcome_seen` remembers it. For a new
  version with news, change `NEWS`, `CHANGES`, and the title. Tests do not open it.
- Shortcuts run through `Workspace::run_shortcut`; for those outside the window
  `services::hotkeys` polls the keyboard on X11 and uses the GlobalShortcuts
  portal on Wayland. `runtime/replay.rs` is the replay buffer; it and the
  recording share encoders when set up alike. Transitions are one
  `SetTransition` command and live in the scene collection. A source used in
  several places is one libobs source (`AddExistingSource`). Collections with
  `"format": 2` hold the typed JSON of libobs under `settings`; older ones hold
  flattened text and are only read.
- Without a usable GPU every redraw costs the CPU the whole window. Do not notify a
  view when nothing changed (`services::unless_shown`), and do not draw decorations
  as paths: GPUI goes over the whole window for each group of them.
- The lower panels (`Workspace::lower_panels`) no longer follow the Svelte layout:
  every list scrolls by itself, and the tools are tiles, or below `1200px` a row of
  buttons below the lists. Below `800px`, Scenes and Sources take turns as tabs.
  Rows are dragged through `components/drag_row.rs`; `ReorderScene` and
  `ReorderSource` take the index in the new list.
- Removing a scene or source asks (`PendingConfirm::sure`, a box to check first)
  unless `confirm_delete` is "false"; see `ON_BY_DEFAULT` in `revo-core::settings`.
- Save in the settings runs `settings_state::check_paths` on the background executor: it
  creates the folder of recordings and writes a probe there. `validation_errors` runs with
  every frame and must not touch the disk; what the check found is kept in `path_issues`.
- `output_toasts` compares two snapshots and tells what began or ended; failures have a
  dialog instead. `Notice::file` and `recorded_file` name the file whose folder a click
  opens. Start programs of the desktop with `desktop_command`, without our libraries.
- Microphones are the device of the settings (channel 3, private) and every
  `*input_capture*` source in any scene; `global_audio::mute_microphones` takes them all.
  With keys for push to talk, `Workspace` mutes them whenever a snapshot says one is on and
  the keys are not held. `hotkeys::Event` reports keys going down and up.
- A scene can be a source of another (`SCENE_TYPE`, `place_scene`), unless that would make a
  loop. Its settings are its own scene's, so collections save it without any. Removing a scene
  takes it out of the others first; renaming goes through `rename_scene`.
- `runtime/virtual_camera.rs` is the virtual camera of OBS: `v4l2loopback` on Linux, a DLL
  registered by an administrator on Windows, and nothing yet on macOS. `runtime/screenshot.rs`
  writes PNG files beside the recordings.
- A projector is a `PreviewWindow` of its own (`PreviewWindow::projector`).
  `services/monitors.rs` lists the monitors by connector; Wayland lets no program choose one.
- libobs 33 on Windows loads libraries without looking at `PATH`. `add_library_directory` in
  `runtime/init.rs` names `core\lib` to the system; without it no graphics library is found.
  `smoke-test-gpui.ps1` starts OBS to catch that.
  The packages bring the C++ runtime along, which a clean Windows does not have.
- The application id is `com.revoproject.stream` since 0.6.0 (`STANDALONE_APP_ID`), before it
  `com.klubuntuprojects.revo` (`OLD_APP_ID`). It names the data directory, the entries in the
  password store, and the desktop entry. `settings/migration.rs` takes old data over: the answer
  is written to `migration.json`, `EngineClient` replaces the engine, and the new process copies
  the data before it reads any. The old directory is never changed.
- `RemoveScene` keeps the collection as it was, and `RestoreScene` rebuilds the scene from it.
- A dialog whose background closes it needs `.occlude()` on its card, or a press on the card
  closes it too.
- On X11 a window has its icon from `set_window_icon`, on Wayland from the desktop entry
  that `app_id` names.
- libobs 33 has no "monitor only" and warns about the old functions. Use
  `source_flags::{monitoring, set_monitoring, tracks, set_tracks}`, never
  `obs_source_*_monitoring_type` or `obs_source_*_audio_mixers`.
- The festive accent is dark because colored smoothing blurs white text on a medium green.
  Icons, words, and lines in the accent use `RevoTheme::accent_line`, fills use `accent`.
- `components/modal/text_editor.rs` is the large editor for text of many lines.
  Properties of the kind `multiline` open it; CSS always does.
- `windows/frame.rs` draws the title bar and resize edges where the desktop does not
  (GNOME on Wayland). Every window has to pass its content through `framed`.
- Browser sources come from `obs-browser` when the runtime has it
  (`sources/browser_native.rs`), and so does the interaction window (`Page` there).
  `browser_interact.rs`, with an installed Chromium, is only used without it. `scripts/obs/patch-obs-browser.py` changes it:
  no Qt tooltips, which crash an engine without a Qt application, the
  procedures `revo_open_dev_tools` behind F12, `revo_page_state` (pointer,
  history, loading), and `revo_navigate`, and the user agent and blocked addresses as
  settings of the source. WebSocket connections cannot be blocked that way.
- The version the program shows comes from `crates/revo-core/build_version.rs`:
  the tag of a clean commit (`v0.5.0`, `build-...`), else `dev-YYYYMMDD-HHMM`
  (UTC). The release workflow sets `REVO_BUILD_VERSION`. A release tag must match
  the Cargo version, which package file names and metadata keep using.
- libobs starts `obs-ffmpeg-mux` from the directory of `revo-engine`. Every package has
  it there, since the engine can add it only where it may write.
  `scripts/core/test-replay.py` saves a replay with a packaged engine.

## Migration Requirements

- Preserve the current component hierarchy and workflows: Header, preview and
  program surfaces, Scenes, Sources, Tools, Audio Mixer, Transitions, Plugins,
  settings, source editors, filters, quick actions, Graphic Planner, Browser
  Interaction, Preview, and Debug Console.
- Preserve RevoClassic and RevoFuture semantic colors exactly. Native GPUI
  views must consume a shared theme rather than hard-coded per-view colors.
- Preserve layout order, proportions, minimum sizes, spacing, radii, dock
  behavior, and responsive breakpoints. See the visual parity contract in
  `docs/migrations/MIGRATIONS.md`.
- Keep backend/business logic independent of both Tauri and GPUI. GUI adapters
  should call typed services rather than expose string-based in-process IPC.
- Keep libobs ownership isolated in the dedicated `revo-engine` process. Do not
  add libobs code to the GPUI UI process or broaden the existing raw pointer
  `Send`/`Sync` assumptions.
- Keep high-frequency preview and audio delivery bounded to the newest value.
  Never block the GPUI foreground executor with libobs work, image encoding,
  filesystem traversal, dialogs, CDP waits, or process waits.
- Treat browser embedding and tray integration as explicit platform decisions:
  ADR-004 selects an embedded browser engine (prototype-gated), ADR-005 keeps
  the libobs preview as the only native video surface, and dialogs and
  packaging remain explicit platform decisions. GPUI does not replace these
  Tauri/webview capabilities automatically.
- Make one logical change per Conventional Commit. Keep cleanup,
  documentation, backend extraction, and UI implementation in separate
  commits.

## Repository Layout

- `src/`: legacy Svelte entry points and remaining parity components.
- `static/`: legacy semantic theme and component CSS retained as the visual
  source of truth during migration.
- `crates/revo-core/`: framework-neutral Rust domain models, settings, planner,
  plugins, typed IPC/transport, and the bounded `BackendService` worker.
- `crates/revo-backend/`: framework-neutral libobs backend, IPC server,
  `ObsBackendRuntime`, and the `revo-engine` binary.
- `crates/revo-gpui/`: primary native GPUI application and engine client.
- `src-tauri/src/`: legacy Tauri compatibility adapter — commands,
  `TauriObsPlatform`, and webview auxiliary windows.
- `src-tauri/Cargo.toml`: legacy compatibility manifest; not the primary
  application manifest. Tauri dependencies remain until final cutover.
- `src-tauri/resources/revo-root/`: generated/staged OBS runtime resources;
  ignored by Git.
- There is no root Cargo workspace manifest yet: each crate has its own
  manifest and lockfile, and commands build/test them by manifest path.
- `scripts/linux/`, `scripts/macos/`, `scripts/windows/`: platform runtime,
  packaging, verification, and release scripts.
- `scripts/nix/`: Nix development, build, run, repair, and packaging scripts.
- `docs/migrations/MIGRATIONS.md`: authoritative migration architecture, dependency mapping,
  phases, visual targets, risks, and test strategy.
- `docs/building.md`: GPUI-first platform build instructions, with the legacy
  Tauri/Svelte path documented separately at the end.
- `docs/scripts.md`: GPUI-first script reference (core gate, NixOS, Linux,
  Windows, macOS, release workflow) plus a separate legacy Tauri script list;
  verify entries against the filesystem before relying on them because
  migration cleanup may make it stale.
- `CONTRIBUTING.md`: contributor policy for licensing, closed-source code,
  AI-assisted contributions, validation, and pull requests.
- `.github/`: issue templates, the pull request template, funding metadata, and
  the release/diagnostic workflows.

## Development Commands

The native GPUI application is the primary target. The legacy Tauri/Svelte
path has no commands any more.

### Native GPUI

- `bash scripts/core/verify.sh`: run the standard validation pipeline for
  `revo-core`/`revo-gpui` (formatting, tests, checks, compatibility metadata)
  without Tauri/GTK/WebKit/libobs host dependencies.
- `bash scripts/core/verify-backend.sh`: the same for `revo-backend`, the engine,
  and `revo-gpui --features obs-backend`; needs libobs (use `shell.nix`).
- `bash scripts/core/sanitize.sh [address|thread]` and
  `python3 scripts/core/soak.py ENGINE ROOT`: sanitizer and long-running checks.
- `cargo test --manifest-path crates/revo-core/Cargo.toml`: run the extracted
  core tests without Tauri, WebKit, GTK, or libobs system dependencies.
- `cargo test --manifest-path crates/revo-gpui/Cargo.toml`: run native GPUI
  application tests.
- `cargo check --manifest-path crates/revo-gpui/Cargo.toml`: check the native
  GPUI application.
- `cargo run --manifest-path crates/revo-gpui/Cargo.toml`: run the native GPUI
  mock-data shell.
- `cargo build --manifest-path crates/revo-backend/Cargo.toml --bin revo-engine`:
  build the libobs engine process (requires libobs/libssl development
  packages).
- `cargo run --manifest-path crates/revo-gpui/Cargo.toml --features obs-backend -- --obs`:
  run the GPUI application against the real engine instead of mock data.
- `REVO_ENGINE_SOCK=<endpoint>`: connect to an externally started engine
  (`unix:<path>` or `tcp:127.0.0.1:<port>`) instead of spawning one; both
  processes need the same `REVO_ENGINE_TOKEN` (32+ characters).

### Legacy Tauri/Svelte compatibility

Frozen and not compiled; there are no commands for it (ADR-009).

### NixOS

- `bash scripts/nix/dev.sh`: run the native GPUI shell in the Nix
  environment (delegates to `run-gpui.sh`); with `REVO_GPUI_OBS=1` it builds the
  engine as well and runs against it.
- `bash scripts/nix/stage-obs-root.sh`: relink `.local/revo-root` to the current
  Nix OBS; `shell.nix` does this on entry.
- `bash scripts/nix/run-gpui.sh`: launch the native GPUI shell with the
  X11/Vulkan runtime stack resolved by nix and the host NVIDIA driver stack
  (verified on the NVIDIA container runtime; requires a desktop session).
- `bash scripts/nix/compile.sh`: build the native GPUI release binary (mock
  data; `obs-backend` is off).
- `bash scripts/nix/run.sh`: run the default release binary with Nix-provided
  media dependencies; an explicit binary path may be supplied.
- `bash scripts/nix/all.sh`: run the compile, portable-package, and cleanup
  pipeline.
- `bash scripts/nix/package-bundle.sh`: create the self-extracting `.run`
  archive.
- `bash scripts/nix/repair-debug-profile.sh`: repair interrupted Cargo debug
  profile artifacts.
- `bash scripts/nix/debug.sh`: run the Nix debug workflow.

### Release and packaging

- `bash scripts/linux/package-gpui.sh [OBS_INSTALL]`: stage the GPUI tree and
  build the portable tar.gz and self-extracting `.run`.
- `bash scripts/linux/package-gpui-bundles.sh [STAGED_DIR]`: build the GPUI
  DEB, RPM and AppImage from that staged tree.
- `bash scripts/linux/verify-gpui-release.sh`: validate every Linux GPUI
  artifact and write `*-linux-x64-SHA256SUMS.txt`.
- `./scripts/windows/package-gpui.ps1`: GPUI ZIP/NSIS/MSI, checked by
  `verify-gpui-package.ps1` and `smoke-test-gpui.ps1` (the smoke test drives the
  packaged engine's endpoint and reads its boot snapshot).
- `bash scripts/macos/package-gpui-app.sh`: assemble the GPUI `.app` (needs
  `REVO_TARGET` and `REVO_ARCH`); `scripts/macos/smoke-test-gpui.sh` starts the
  engine from inside the bundle.
- `scripts/linux/`: build/stage OBS, install dependencies, package portable
  releases, and verify Linux artifacts.
- `scripts/macos/`: prepare OBS/runtime dependencies, build and sign the DMG,
  and verify architecture, rpaths, dependencies, and bundle contents.
- `scripts/windows/`: prepare and verify OBS runtime files, create the portable
  ZIP, and smoke-test Windows packages.
- `.github/workflows/release.yml`: current cross-platform release pipeline.

Do not assume Tauri bundle paths or WebKit dependencies apply to the GPUI
packages: the GPUI pipeline stages the runtime itself (`revo-root` next to the
binary on Linux, `Contents/Resources/resources/revo-root` inside the macOS
`.app`) and resolves it through `revo_backend::settings::core::resolve_root_dir`
plus `revo_backend::utils::fs::init_standalone_app_paths`, not through the Tauri
resource directory.

## Validation Rules

- Run `git diff --check` for documentation and source edits.
- Run the narrowest relevant checks first, then broader checks when native
  dependencies are available.
- A missing host package such as DBus, GTK, GLib, Pango, Cairo, libsoup,
  JavaScriptCoreGTK, WebKitGTK, or libobs is an environment failure, not a
  reason to bypass tests or rewrite unrelated code.
- Preserve and report pre-existing working-tree changes. Do not stage or commit
  unrelated user changes.
- For visual work, compare RevoClassic and RevoFuture at `1080x600`,
  `1280x720`, and `1440x900`, including the `1200px` and `800px` responsive
  transitions. Semantic colors must match exactly; major layout metrics should
  remain within the documented `2px` tolerance.
- Validate installed release artifacts, not only development builds, before
  removing any Tauri packaging or runtime dependency.
- Keep the `README.md` migration checklist and this guide's Current State
  section synchronized when a migration checkpoint lands or the application
  version changes.
