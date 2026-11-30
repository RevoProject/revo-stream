# Completed migration work

Checkpoints finished for the Tauri 2 + Svelte to native GPUI migration, as of
`0.5.0-pre3` on `feature/gpui-rewrite`. The open items are tracked in the
[migration checklist](../../README.md#migration-checklist) in the README; the
architecture and phase plan are in [MIGRATIONS.md](MIGRATIONS.md).

## Core and backend

- [x] Extract framework-neutral domain models and helpers into `revo-core`
- [x] Extract the libobs backend into `revo-backend` with zero Tauri dependencies
- [x] Add the bounded, typed `BackendService` worker boundary and snapshots
- [x] Add the dedicated `revo-engine` process with typed IPC
- [x] Add platform-neutral transport: Unix socket and Windows loopback TCP
- [x] Pin the `revo-lib` Git dependency before cutover

## GPUI application

- [x] Port the main GPUI shell: Header, preview/program, Scenes, Sources, Tools
- [x] Port native modules: Audio Mixer, Transitions, and Graphic Planner
- [x] Port settings, source editor/properties, filters, plugins, history,
      preview, Debug Console, and Browser Interaction workflows
- [x] Replace the legacy Svelte main UI with a parity placeholder

## Packaging and release

- [x] Implement GPUI packaging for Linux, Windows, and macOS
- [x] Wire the cross-platform release workflow to build the GPUI UI + engine

## Validation and documentation

- [x] Add the `scripts/core/verify.sh` validation gate and service/IPC/transport
      tests
- [x] Refresh `docs/building.md` and `docs/scripts.md` for the GPUI-first
      workflow
