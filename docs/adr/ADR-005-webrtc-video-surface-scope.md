# ADR-005: WebRTC/native video-surface scope

## Status
Accepted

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
- Cons: interactive WebRTC/video-surface parity may be reduced or removed;
  libobs remains responsible for stinger and media-source playback.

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

## Decision
Choose option 1, libobs preview only.

The raw-RGBA libobs preview remains the only native preview surface at GPUI
cutover. Interactive WebRTC preview and in-app `<video>` playback are retired
from the initial native scope rather than implemented with a new decoder.
Stinger transitions and media sources continue to be handled by libobs, not by
a GPUI media player. If interactive WebRTC preview becomes a required product
workflow later, revisit this ADR with a concrete use case and prototype.

## Consequences
- No media decoder, protocol stack, or platform video surface is added to the
  GPUI UI process.
- The preview path stays bounded to newest-wins raw-RGBA frames and the
  existing `RenderImage` upload.
- Any legacy workflow that relied on an in-app interactive WebRTC preview is
  removed or replaced by the libobs program/preview output.
- Browser sources keep their existing engine-side capture path; this decision
  does not change browser interaction.
- Clean-machine artifact validation no longer needs media-stack checks.

## Implementation
- The supported preview path is the existing raw-RGBA libobs pipeline
  (`PreviewFrame` IPC, newest-wins slot, `RenderImage` upload).
- No further video-surface implementation is planned for cutover.
