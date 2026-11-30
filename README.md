# RevoStream

![Rust](https://img.shields.io/badge/rust-%23000000.svg?style=for-the-badge&logo=rust&logoColor=white&color=%23CE412B)
![GPUI](https://img.shields.io/badge/UI-GPUI-6E56CF?style=for-the-badge)
![OBS/libobs](https://img.shields.io/badge/OBS-libobs-302E31?style=for-the-badge)

![Linux](https://img.shields.io/badge/Linux-FCC624?style=for-the-badge&logo=linux&logoColor=black)
![Windows](https://img.shields.io/badge/Windows-0078D6?style=for-the-badge)
![License](https://img.shields.io/github/license/revoproject/revo-stream?style=for-the-badge)

Desktop application for streamers and live production teams — build scenes,
manage sources, and run streaming or recording workflows in one place.
Powered by [revo-lib](https://github.com/RevoProject/revo-lib), built with
Rust and [GPUI](https://gpui.rs/).

The application runs as a native GPUI UI process plus a dedicated
`revo-engine` process that owns OBS/libobs. The legacy Tauri 2 + Svelte
adapter is frozen: it is kept only as a behavioral-parity reference until the
final cutover, has no interactive UI, and is not compiled by CI or any script
([ADR-009](docs/adr/ADR-009-tauri-out-of-ci.md)).

> [!WARNING]
> RevoStream is stable on Linux and Windows. macOS is in **beta** — see
> [docs/building.md](docs/building.md).

## Highlights

- Native Rust GPUI desktop UI — no webview and no JavaScript/Rust IPC boundary
- Dedicated `revo-engine` process owning OBS/libobs, connected through typed,
  length-prefixed JSON over a Unix socket or loopback TCP
- Fast libobs backend for scene, source, preview, audio, recording, and
  streaming control
- Streaming and recording workflows out of the box
- RTMP, RTMPS, SRT, RIST, WHIP, WebRTC — official support for Kick
- Built-in and custom themes (`.revotheme` import)
- Dedicated utility windows, including Graphic Planner, Preview, Debug Console,
  and Browser Interaction

## Migration checklist

Status for `0.5.0-pre3` on `feature/gpui-rewrite`.

The project is migrating from Tauri 2 + Svelte 5/SvelteKit to native GPUI.
`docs/migrations/MIGRATIONS.md` contains the full architecture, phase plan, parity contract,
risks, and test strategy.

### Completed

- [x] Extract framework-neutral domain models and helpers into `revo-core`
- [x] Extract the libobs backend into `revo-backend` with zero Tauri dependencies
- [x] Add the bounded, typed `BackendService` worker boundary and snapshots
- [x] Add the dedicated `revo-engine` process with typed IPC
- [x] Add platform-neutral transport: Unix socket and Windows loopback TCP
- [x] Port the main GPUI shell: Header, preview/program, Scenes, Sources, Tools
- [x] Port native modules: Audio Mixer, Transitions, and Graphic Planner
- [x] Port settings, source editor/properties, filters, plugins, history,
      preview, Debug Console, and Browser Interaction workflows
- [x] Replace the legacy Svelte main UI with a parity placeholder
- [x] Implement GPUI packaging for Linux, Windows, and macOS
- [x] Wire the cross-platform release workflow to build the GPUI UI + engine
- [x] Add the `scripts/core/verify.sh` validation gate and service/IPC/transport
      tests
- [x] Refresh `docs/building.md` and `docs/scripts.md` for the GPUI-first
      workflow
- [x] Pin the `revo-lib` Git dependency before cutover

### Remaining

- [x] Remove the Tauri scripts and its CI build to reduce complexity
      ([ADR-009](docs/adr/ADR-009-tauri-out-of-ci.md))
- [ ] Final cutover: remove `src-tauri`, the leftover Svelte files (placeholder
      page, filter/theme helpers), the Vite/pnpm frontend, and Tauri
      configuration
- [ ] Remove WebKitGTK/libsoup and other webview-only dependencies after
      installed-package inspection
- [x] Replace base64 PNG preview frames with a raw-BGRA/native image path
- [ ] Verify the macOS libobs hooks on real hardware
- [ ] Validate installed artifacts on clean Linux, Windows, and macOS machines
- [x] Decide the browser-dock strategy: embedded native browser engine
      (prototype-gated; see [ADR-004](docs/adr/ADR-004-browser-dock-strategy.md))
- [ ] Implement the embedded browser dock and validate the engine prototype
- [x] Decide the WebRTC/native video-surface scope: libobs preview only
      (interactive WebRTC preview retired; see
      [ADR-005](docs/adr/ADR-005-webrtc-video-surface-scope.md))
- [x] Add native clipboard coverage: single-line fields support copy/cut/paste
      and the Debug Console copies a row or all visible rows
- [x] Add the tray icon on Linux (see
      [ADR-006](docs/adr/ADR-006-tray-integration.md))
- [ ] Add the tray icon on Windows and macOS
- [x] Support `.revotheme` files natively, and `.revotemplate` files for scenes
      and sources ([ADR-010](docs/adr/ADR-010-templates.md))
- [x] Carry out the keyboard shortcuts, on X11 also in the background
- [ ] Global shortcuts on Wayland, Windows, and macOS
- [x] Move the macOS privacy helpers into `revo-core` and add the GPUI
      first-run permission onboarding (Request access, Check again, Skip;
      dismissal persisted through `ui_profile`)
- [ ] Verify macOS screen-capture/accessibility onboarding on real hardware
      (see [ADR-007](docs/adr/ADR-007-os-permissions.md))
- [ ] Verify accessibility, IME, high-DPI, and reduced-motion parity (theme/
      accessibility settings include font scaling, high contrast, focus ring,
      and reduced motion; form modals focus their first field on open and the
      Settings and Source Properties forms support Tab/Shift+Tab field
      traversal, but IME and high-DPI behavior still need hardware
      verification)
- [ ] Delete the legacy compatibility paths after parity acceptance

## Quick start

**Stable release** — download from the
[Releases page](https://github.com/RevoProject/revo-stream/releases).

### Native GPUI application (recommended)

Run the UI with representative mock data (no libobs needed):

```bash
cargo run --manifest-path crates/revo-gpui/Cargo.toml
```

Run against the real libobs backend:

```bash
cargo build --manifest-path crates/revo-backend/Cargo.toml --bin revo-engine
cargo run --manifest-path crates/revo-gpui/Cargo.toml --features obs-backend -- --obs
```

Run the standard core/GPUI validation gate:

```bash
bash scripts/core/verify.sh
```

### NixOS

```bash
REVO_GPUI_OBS=1 bash scripts/nix/dev.sh   # build and run UI + real engine
bash scripts/nix/dev.sh                   # UI with mock data
```

Full instructions for all platforms: [docs/building.md](docs/building.md) ·
script reference: [docs/scripts.md](docs/scripts.md).

## Documentation

Human-friendly docs for new contributors and testers:

- [Onboarding](docs/onboarding.md) — quick start and orientation
- [Architecture](docs/architecture.md) — data flow and boundaries
- [How to add a feature](docs/how-to-add-feature.md) — step-by-step guide
- [Troubleshooting](docs/troubleshooting.md) — common issues
- [ADR](docs/adr/README.md) — architecture decisions
- [Building](docs/building.md) — platform build instructions
- [Scripts](docs/scripts.md) — script reference

## Tech stack

| Layer | Technology |
| --- | --- |
| UI | Rust + GPUI 0.2.2 (native rendering) |
| Domain/core | `crates/revo-core` — typed models, settings, planner, plugins, IPC, transport, bounded worker service |
| Engine | Rust + OBS/libobs via `revo-lib` (`crates/revo-backend`, `revo-engine` binary) |
| UI ↔ engine | Length-prefixed JSON over a Unix socket or loopback TCP, with newest-wins preview frames |
| Legacy compatibility | Tauri 2 + Svelte 5/SvelteKit (frozen parity reference, not compiled by CI or scripts; removed at final cutover) |
| Packaging | Linux: tar.gz, `.run`, DEB, RPM, AppImage · Windows: ZIP, NSIS, MSI · macOS: `.app`, DMG (macOS beta) |

### Repository layout

- `crates/revo-core/` — framework-neutral models, settings, planner, typed IPC,
  transport, and the `BackendService` worker.
- `crates/revo-backend/` — libobs runtime, operation modules, IPC server, and
  the `revo-engine` binary.
- `crates/revo-gpui/` — primary native GPUI application and engine client.
- `src-tauri/` — frozen legacy Tauri adapter (parity reference only, not built).
- `src/`, `static/` — leftover Svelte files (placeholder page) and the semantic
  CSS source of truth.
- `scripts/`, `.github/workflows/` — build, packaging, verification, and
  release automation.

## Become a Sponsor

RevoStream is an open-source project built to empower streamers and live production teams. Your support helps us improve the application, develop new features, and build a better streaming experience for everyone.

Interested in supporting the project? We welcome sponsors and partners who share our vision.

**Sponsors and project partners will also be featured on our official website: [revostream.in](https://revostream.in).**

If you'd like to support RevoStream or discuss a partnership, feel free to reach out to us.

## Contributing

The project is in an active migration from Tauri/Svelte to GPUI and
contributions are welcome:

- Open an issue with a bug report or feature request, using the issue templates
  in [`.github/ISSUE_TEMPLATE/`](.github/ISSUE_TEMPLATE/)
- Discuss major changes before implementation
- Submit pull requests with a clear scope and summary — emojis in issue and PR
  titles are welcome

PRs for libobs bindings, GPUI views, and performance optimizations are
especially welcome.

See [CONTRIBUTING.md](CONTRIBUTING.md) for the licensing policy, AI-assisted
contribution rules, validation requirements, and the pull request checklist.

## Code Signing
Windows binaries will be signed using free code signing provided by SignPath.io, certificate by SignPath Foundation

## License

GNU Affero General Public License v3.0 — see [LICENSE](LICENSE).
