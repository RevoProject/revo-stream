# ADR-008: Authenticated, correlated engine protocol

## Status
Accepted. Extends ADR-001 and ADR-002.

## Context
Protocol 1 trusted the first client to connect, published its endpoint through a
predictable file in the temp directory, and matched command results by arrival
order. One timeout served both the preview cadence and frame parsing, so a slow
request could end the session, and two blocked writers could deadlock both
processes.

## Decision
- Break compatibility. Both binaries ship together; a versioned handshake turns
  a mixed installation into a clear error.
- Unix: the engine inherits one end of a socket pair as stdin. No path exists
  for another process to find.
- Windows: the engine reports its loopback endpoint through its stdout pipe and
  demands a random 256-bit token received through its stdin pipe.
- Externally started engines need `REVO_ENGINE_TOKEN`.
- Every request carries an id and gets exactly one reply with it; late replies
  are dropped. Timeouts are per operation and differ from a lost connection.
- Reading, libobs work, and writing run on separate threads. Frame parsing is
  incremental. Preview frames have their own clock and are newest-wins.

## Consequences
- Other local users and processes without the token cannot drive the engine.
  Processes of the same user that can debug the UI remain trusted.
- A UI crash still ends the engine session (recordings are finalized);
  reconnecting is out of scope.
- Protocol changes must bump `revo_core::wire::PROTOCOL_VERSION` and update the
  macOS and Windows smoke tests.
