# ADR-007: OS permission handling

## Status
Accepted (hardware verification pending)

## Context
The legacy Tauri adapter exposes macOS privacy helpers from
`revo-backend::permissions`: screen-capture preflight/request, accessibility
trust, and opening a specific System Settings privacy pane. The Svelte
onboarding component that consumed them is no longer mounted, and the GPUI
application has no equivalent surface. The macOS package already embeds camera
and microphone usage strings, but screen recording and accessibility still need
first-run guidance and hardware verification.

Permissions are scoped to the signed application bundle, not to the
`revo-engine` process. Both the GPUI UI process and the engine process are
inside the same bundle, so either process can trigger the system prompt, but the
UI is the only place that can explain the state to the user.

## Options

### 1. Framework-neutral helpers in `revo-core`
- Move the TCC preflight/request/open-pane helpers into a cfg-gated
  `revo-core::platform::permissions` module; the GPUI app renders onboarding
  from it and the engine can reuse the same status API if needed.
- Pros: one implementation, no engine round-trip for an app-level permission,
  keeps the UI responsive, and gives the backend a shared contract.
- Cons: adds macOS-specific `extern "C"` code to the core crate; the onboarding
  dismissal still needs a settings key; behavior is unverified until hardware is
  available.

### 2. Keep helpers in `revo-backend` and expose them over IPC
- Add permission status/request commands to the engine protocol and let the UI
  call them.
- Pros: all platform integration remains in the backend crate.
- Cons: couples app-level TCC state to engine availability; a stopped or failed
  engine would hide a permission problem the UI could otherwise report.

### 3. Defer to packaging and documentation
- Ship usage strings and a troubleshooting section, and rely on the system
  prompting when a capture source is added.
- Pros: no UI work; macOS already prompts for camera/microphone.
- Cons: screen recording and accessibility are easy to miss, and the legacy
  product already had explicit onboarding.

## Recommendation
Choose option 1. Keep the helpers framework-neutral, add a GPUI onboarding
overlay gated on `cfg(target_os = "macos")`, persist dismissal through the
settings pipeline, and include a "Check again" action. Camera and microphone
remain system-prompted when a source is added; the overlay explains the screen
recording and accessibility states and links to the relevant panes.

## Consequences
- Linux and Windows builds compile the non-macOS stubs and must not show the
  overlay.
- The overlay must not block preview startup and must be dismissible without
  granting access.
- The engine must not assume the UI process has already obtained screen
  recording permission; capture failures still need a clear status path.
- Hardware verification on macOS is required before the onboarding is
  considered complete.

## Implementation
- `revo-core::platform::permissions` owns the preflight/request/open-pane
  contract. `revo-backend::permissions` delegates to it so the legacy Tauri
  adapter keeps its string-pane API over one implementation.
- The GPUI overlay reads `PermissionsStatus` at startup, posts the consent
  request on the background executor, and persists dismissal as
  `permissions_onboarding_dismissed` in `ui_profile`.
- Non-macOS builds report `macos: false`; their status helpers never show the
  overlay and privacy-pane requests fail explicitly.
