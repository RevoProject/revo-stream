# ADR-004: Browser-dock strategy (proposed)

## Status
Proposed

## Context
The legacy Tauri/Svelte UI exposed browser-dock behavior through webviews and
window/browser integration. GPUI 0.2.2 does not provide an embedded browser
surface equivalent to a child webview, and the migration removes the
JavaScript/webview boundary. `MIGRATIONS.md` requires an explicit decision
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

## Recommendation
No decision yet. Choose based on required parity for Browser Interaction/dock
workflows, packaging constraints, and whether CDP screenshot fidelity is
acceptable. A prototype should be required before selecting option 2 or 3.

## Consequences
- Option 1/4 simplifies cutover and dependency removal.
- Option 2/3 keeps libobs-adjacent/browser process complexity and requires
  validation on clean installed artifacts.
