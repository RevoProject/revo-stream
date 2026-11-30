# ADR-006: System tray integration (accepted for Linux)

## Status
Accepted for Linux (option 2, `ksni`). Windows and macOS have no tray yet, and the
setting says so there.

## Context
The Tauri adapter creates a `revo-main-tray` icon with Show and Quit actions and
applies the persisted `minimize_to_tray` setting. The GPUI application already
persists and exposes that setting, but GPUI 0.2.2 has no tray API, so the toggle
currently has no visible effect.

GPUI does provide the pieces a tray implementation needs: `activate_window`,
`minimize_window`, `on_window_should_close`, and an `on_app_quit` hook. The
remaining question is which tray library owns the platform icon and menu and how
its events re-enter the foreground executor. `docs/migrations/MIGRATIONS.md` lists `tray-icon` as
a conditional dependency for exactly this case.

## Options

### 1. `tray-icon` + `muda` behind a `tray` feature
- Use one cross-platform tray/menu implementation and forward menu events to the
  GPUI foreground executor.
- Pros: one code path for Linux, Windows, and macOS; closest behavioral match to
  the Tauri tray menu; no per-platform UI code in the repository.
- Cons: on Linux it needs GTK3 and `libayatana-appindicator3`, which are not
  present on the current development/release images; the menu owns a separate
  event loop; packaged dependency and fallback behavior must be validated.

### 2. Platform-native implementations
- Use StatusNotifierItem/`ksni` on Linux, `NSStatusItem` on macOS, and
  `Shell_NotifyIcon` on Windows.
- Pros: no GTK dependency on Linux; can follow platform conventions closely.
- Cons: three implementations to maintain and test, with three different
  lifecycle and menu models.

### 3. Defer and hide the setting
- Remove or disable the `minimize-to-tray` toggle in GPUI until a tray exists
  after cutover.
- Pros: no new dependency, no misleading setting, unblocks final cutover.
- Cons: user-visible feature gap compared with the Tauri product.

## Decision
Linux uses `ksni`: pure Rust over the session bus GPUI already talks to, without
GTK or appindicator. Closing the window minimizes it while the icon is shown,
since GPUI cannot hide windows. Without a tray the window closes as usual. Events
enter the foreground executor through a channel it polls.

## Original recommendation
Choose option 1 only if a prototype proves the Linux appindicator dependency is
acceptable for AppImage/DEB/RPM and the tray event bridge cannot deadlock the
GPUI foreground executor. Otherwise use option 3 for cutover and track tray as
post-cutover work. Do not add `tray-icon` to the default build before that
prototype.

## Consequences
- The tray must share the single shutdown coordinator with normal window close
  and explicit quit so libobs teardown runs exactly once.
- Closing the main window with `minimize_to_tray` enabled must cancel the close
  and minimize or hide the window; when the tray is unavailable, closing must
  follow the normal quit path.
- Linux packaging must either include the appindicator runtime or document that
  the tray is unavailable.
- Windows and macOS require their own clean-machine verification before the
  setting is enabled by default.
