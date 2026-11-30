# ADR-004: Browser-dock strategy

## Status
Accepted (prototype-gated)

## Context
The legacy Tauri/Svelte UI exposed browser-dock behavior through webviews and
window/browser integration. GPUI 0.2.2 does not provide an embedded browser
surface equivalent to a child webview, and the migration removes the
JavaScript/webview boundary. `docs/migrations/MIGRATIONS.md` requires an explicit decision
before final cutover.

## Options

### 1. External browser
- Open dock URLs in the user's default/system browser.
- Pros: simplest, no embedded engine dependency, smallest packaging/security
  surface.
- Cons: no in-app dock parity; interaction/preview state cannot share the main
  window layout.

### 2. CDP screenshot/interaction surface
- Keep a headless Chromium/CDP process and render screenshots/interaction events
  into a GPUI view.
- Pros: preserves some in-app browser workflow without a webview; can reuse
  existing browser-interaction concepts.
- Cons: limited fidelity/performance, input/IME/focus complexity, process and
  security lifecycle ownership.

### 3. Embedded browser engine
- Integrate a proven native browser engine (e.g. CEF/WebKitGTK-equivalent host)
  if a safe embedding path exists for GPUI windows.
- Pros: closest functional parity.
- Cons: large dependency/packaging/signing burden; platform-specific; current
  `revo-cef` path is not a complete implementation.

### 4. Retire browser dock
- Remove the feature from the GPUI product scope and provide alternatives for
  required workflows.
- Pros: reduces migration risk and maintenance.
- Cons: user-visible feature removal; requires product sign-off.

## Decision
Choose option 3, embedded browser engine.

The GPUI product keeps an in-app browser dock backed by a proven native browser
engine. The existing CDP screenshot path remains the Browser Interaction
transport until the embedded engine replaces it; it is not the dock strategy.
Option 3 is accepted as the product direction, but shipping is gated on a
feasibility prototype: the optional `revo-cef` bridge has no complete rendering
backend, and both the Linux and macOS OBS builds currently disable browser
support.

## Prototype and acceptance gate
The prototype must demonstrate on Linux and macOS:

- A proven engine (CEF or an equivalent native host) builds against the pinned
  OBS 32.1.2 runtime with browser support enabled, or runs as a separately
  versioned host process.
- A GPUI window can present the engine surface with correct input, focus, IME,
  resize, DPI, occlusion, and lifecycle behavior. GPUI 0.2.2 has no child
  webview API, so the prototype must select and validate a native child-surface
  approach.
- Engine helper processes, resources, locales, and GPU fallbacks are staged,
  signed, and verified in the packaged artifacts.
- The custom `browser_source` registration and a native obs-browser module can
  coexist, or one is removed unambiguously.
- Licensing, update cadence, crash isolation, and security posture are reviewed.

If the prototype fails, return to this ADR and select option 1, 2, or 4 rather
than shipping a partial embedded path.

## Consequences
- Cutover keeps a large native dependency with platform-specific packaging,
  signing/notarization, and a browser-process lifecycle owned by the app.
- Linux and macOS OBS builds must enable browser support and stage the engine
  runtime; Windows must validate the complete helper and resource set.
- The runtime block on `obs-browser`/`libcef` must be removed or scoped.
- Browser Interaction can converge on the embedded engine later; the current
  CDP screenshot path stays as the interim implementation.
- Installed artifacts must be validated on clean machines before claiming
  parity.

## Implementation
Not implemented. Coexistence groundwork landed in the backend: custom
`browser_source` registration defers to an existing provider, source listing
exposes `browser_source` when the custom snapshot backend is disabled, and
create/update/status handling is scoped to custom-enabled sources so native
obs-browser instances are not treated as custom snapshot workers. Full
implementation remains gated on the prototype and the blockers in
[OBS_CEF_FEASIBILITY.md](../migrations/OBS_CEF_FEASIBILITY.md).
