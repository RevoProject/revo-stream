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

Finished checkpoints are listed in
[docs/migrations/COMPLETED.md](docs/migrations/COMPLETED.md).

### Remaining

- [ ] Final cutover, after parity acceptance: delete the legacy compatibility
      paths — `src-tauri/`, the leftover Svelte files in `src/` (placeholder
      page, filter/theme helpers), `static/`, the Vite/pnpm/SvelteKit
      frontend (`package.json`, `vite.config.js`, `svelte.config.js`), and the
      Tauri configuration
- [ ] Remove the webview-only Linux dependencies (`libwebkit2gtk-4.1-dev`,
      `libayatana-appindicator3-dev`, `libxdo-dev`, `librsvg2-dev` in
      `scripts/linux/install-dependencies.sh`, and the WebKit/libsoup filter
      in `prepare-runtime.sh`) once a CI run proves OBS and the packages build
      without them ([ADR-009](docs/adr/ADR-009-tauri-out-of-ci.md))
- [ ] Verify the macOS libobs hooks on real hardware
- [ ] Validate installed artifacts on clean Linux, Windows, and macOS machines
- [ ] Implement the embedded browser dock and validate the engine prototype
      (no embedded engine exists in the crates yet; ADR-004)
- [ ] Add the tray icon on Windows and macOS (`services/tray.rs` is
      Linux-only; other platforms return an error)
- [ ] Global shortcuts on Wayland, Windows, and macOS (`services/hotkeys.rs`
      polls the keyboard on X11 only)
- [ ] Verify macOS screen-capture/accessibility onboarding on real hardware
      (see [ADR-007](docs/adr/ADR-007-os-permissions.md))
- [ ] Verify accessibility, IME, high-DPI, and reduced-motion parity (theme/
      accessibility settings include font scaling, high contrast, focus ring,
      and reduced motion; form modals focus their first field on open and the
      Settings and Source Properties forms support Tab/Shift+Tab field
      traversal, but IME and high-DPI behavior still need hardware
      verification)

## Requirements

- Linux (X11 or Wayland), Windows 10/11, or macOS (beta), 64-bit.
- **Linux graphics:** a Vulkan driver with `VK_KHR_dynamic_rendering` (part of
  Vulkan 1.3). Without it, for example with NVIDIA driver 470, RevoStream still
  runs, but the processor draws the window and the preview shows fewer frames.
  `vulkaninfo | grep dynamic_rendering` tells whether your driver has it.
- OpenGL 3.3 (Linux, macOS) or Direct3D 11 (Windows) for OBS itself.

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
