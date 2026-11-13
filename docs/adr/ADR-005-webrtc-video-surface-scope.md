# ADR-005: WebRTC/native video-surface scope (proposed)

## Status
Proposed

## Context
Some legacy preview/interactive workflows relied on web/video surfaces. GPUI is a
UI framework, not a media player, and preview frames are already delivered as
raw RGBA `RenderImage` textures for libobs preview. WebRTC or native video
playback requires an explicit scope decision and likely a dedicated decoding or
platform-surface integration.

## Options

### 1. Libobs preview only (retire interactive WebRTC preview)
- Keep the current raw-RGBA libobs preview path as the supported preview surface.
- Pros: aligns with existing engine/preview architecture, avoids adding a media
  stack, lowest cutover risk.
- Cons: interactive WebRTC/stinger/video-surface parity may be reduced or removed.

### 2. Native video decoder/surface integration
- Add a bounded native player/surface for required formats/protocols and present
  frames through GPUI-compatible textures.
- Pros: native control and no webview dependency.
- Cons: codec/protocol/platform complexity, synchronization, and packaging cost.

### 3. External/player-assisted flow
- Delegate WebRTC or complex video playback to an external application or a
  narrowly scoped helper process.
- Pros: avoids embedding full playback in GPUI.
- Cons: weaker UX parity and integration complexity.

## Recommendation
No decision yet. Define the exact required use cases first (libobs output
preview, file stinger playback, interactive WebRTC, browser/media source
monitoring). Prototype before committing to option 2.

## Consequences
- Choosing option 1 simplifies final cutover but may be a product-visible scope
  reduction.
- Choosing option 2 or 3 requires performance, synchronization, and clean-machine
  artifact validation.
