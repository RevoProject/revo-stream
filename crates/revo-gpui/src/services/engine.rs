//! IPC client for the native engine process.
//!
//! The UI process owns no libobs code on this path: [`EngineClient`] spawns
//! (or connects to) the `revo-engine` binary and speaks `revo_core::ipc` over
//! an authenticated local connection. A reader thread routes every reply to
//! the request it answers and keeps the newest pushed preview frame; requests
//! block the backend worker thread, never the GPUI foreground executor.
//!
//! Connection modes:
//! * Unix: the engine inherits one end of a socket pair as its stdin.
//! * Windows: the engine reports a loopback endpoint through its stdout pipe
//!   and demands a random token received through its stdin pipe.
//! * `REVO_ENGINE_SOCK` + `REVO_ENGINE_TOKEN`: an externally started engine.
//!
//! Binary resolution order:
//! 1. `REVO_ENGINE_BIN` — explicit path,
//! 2. a `revo-engine` sibling of the running UI binary (cargo builds every
//!    package binary into the same target directory),
//! 3. `../revo-backend/target/{debug,release}/revo-engine` next to this
//!    crate's manifest.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use revo_core::ipc::{encode_frame, DebugLogEntry, EngineToUi, PreviewFrame, UiToEngine};
use revo_core::models::{SourceFilterItem, SourceSettingsData, SourceTypeItem};
use revo_core::service::{BackendCommand, BackendError, BackendRuntime, BackendSnapshot};
use revo_core::transport::{connect, EngineEndpoint, EngineStream};
use revo_core::wire::{client_handshake, FrameReader, WireFrame, MAX_REQUEST_BYTES, WRITE_TIMEOUT};

/// UI-side preview poll cadence; the engine pushes frames on its own clock.
pub const UI_PREVIEW_INTERVAL_MS: u64 = 150;

/// Plain state reads.
const QUERY_TIMEOUT: Duration = Duration::from_secs(15);
/// Commands; stopping an output alone may take 12 s (flush, then force).
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
/// Loading every OBS module on a cold disk.
const START_TIMEOUT: Duration = Duration::from_secs(120);
/// Browser sessions launch Chromium and run several 15 s CDP calls.
const INTERACT_TIMEOUT: Duration = Duration::from_secs(60);
/// How long an engine may take to finalize its outputs and exit. Must exceed
/// both outputs' stop limits plus libobs teardown.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(40);
/// How long a spawned Windows engine may take to report its endpoint.
const SPAWN_TIMEOUT: Duration = Duration::from_secs(10);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

enum Reply {
    Control(EngineToUi),
    Preview(PreviewFrame),
}

/// State shared with the reader thread.
#[derive(Default)]
struct Inbound {
    /// Requests awaiting their reply; `None` once the connection is gone.
    pending: Mutex<Option<HashMap<u64, SyncSender<Reply>>>>,
    /// Newest engine-pushed scene frame, newest-wins.
    preview_frame: Mutex<Option<PreviewFrame>>,
}

impl Inbound {
    /// Hands a reply to its waiter. Replies nobody waits for any more (the
    /// request timed out) are dropped, so they can never answer another one.
    fn deliver(&self, request_id: u64, reply: Reply) {
        let waiter = lock(&self.pending)
            .as_mut()
            .and_then(|pending| pending.remove(&request_id));
        if let Some(waiter) = waiter {
            let _ = waiter.try_send(reply);
        }
    }

    /// Drops every waiter's sender, which fails their requests immediately.
    fn close(&self) {
        lock(&self.pending).take();
        lock(&self.preview_frame).take();
    }
}

fn read_replies(mut stream: Box<dyn EngineStream + Send>, inbound: Arc<Inbound>) {
    let mut reader = FrameReader::for_client();
    while let Ok(Some(frame)) = reader.read(&mut stream) {
        match frame {
            WireFrame::Preview(frame) if frame.request_id == 0 => {
                *lock(&inbound.preview_frame) = Some(frame);
            }
            WireFrame::Preview(frame) => {
                inbound.deliver(frame.request_id, Reply::Preview(frame));
            }
            control => {
                let Ok(message) = control.decode::<EngineToUi>() else {
                    break;
                };
                // Only the boot snapshot is uncorrelated; the workspace asks
                // for its own.
                if let Some(request_id) = message.request_id() {
                    inbound.deliver(request_id, Reply::Control(message));
                }
            }
        }
    }
    let _ = stream.shutdown();
    inbound.close();
}

struct Connection {
    /// Sending half; the reader thread owns the receiving one.
    stream: Mutex<Box<dyn EngineStream + Send>>,
    inbound: Arc<Inbound>,
    child: Mutex<Option<Child>>,
    /// Starts at 1: id 0 marks pushed preview frames.
    next_request_id: AtomicU64,
    /// Size last announced for pushed frames.
    preview_size: Mutex<Option<(u32, u32)>>,
}

impl Connection {
    fn open(
        mut stream: Box<dyn EngineStream + Send>,
        token: Option<&str>,
        child: Option<Child>,
    ) -> Result<Self, BackendError> {
        let failed = |error: std::io::Error| {
            BackendError::Runtime(format!("engine connection failed: {error}"))
        };
        client_handshake(&mut stream, token).map_err(failed)?;
        stream
            .set_write_timeout(Some(WRITE_TIMEOUT))
            .map_err(failed)?;
        let inbound = Arc::new(Inbound {
            pending: Mutex::new(Some(HashMap::new())),
            preview_frame: Mutex::new(None),
        });
        let reader = stream.try_clone_stream().map_err(failed)?;
        let shared = Arc::clone(&inbound);
        std::thread::Builder::new()
            .name("revo-engine-reader".into())
            .spawn(move || read_replies(reader, shared))
            .map_err(failed)?;
        Ok(Self {
            stream: Mutex::new(stream),
            inbound,
            child: Mutex::new(child),
            next_request_id: AtomicU64::new(1),
            preview_size: Mutex::new(None),
        })
    }

    fn send(&self, request: &UiToEngine) -> Result<(), BackendError> {
        let frame = encode_frame(request).map_err(|error| {
            BackendError::Runtime(format!("engine frame encode failed: {error}"))
        })?;
        // The engine would drop the connection over it; fail only this request.
        if frame.len() - 4 > MAX_REQUEST_BYTES as usize {
            return Err(BackendError::Runtime("request is too large".into()));
        }
        let mut stream = lock(&self.stream);
        stream
            .write_all(&frame)
            .and_then(|()| stream.flush())
            .map_err(|_| {
                // A partially written frame cannot be recovered from.
                let _ = stream.shutdown();
                BackendError::Disconnected
            })
    }

    /// Sends one request and waits for the reply carrying its id.
    fn request(
        &self,
        timeout: Duration,
        build: impl FnOnce(u64) -> UiToEngine,
    ) -> Result<Reply, BackendError> {
        let request_id = self.next_request_id.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = sync_channel(1);
        lock(&self.inbound.pending)
            .as_mut()
            .ok_or(BackendError::Disconnected)?
            .insert(request_id, sender);
        let forget = || {
            if let Some(pending) = lock(&self.inbound.pending).as_mut() {
                pending.remove(&request_id);
            }
        };
        if let Err(error) = self.send(&build(request_id)) {
            forget();
            return Err(error);
        }
        match receiver.recv_timeout(timeout) {
            Ok(Reply::Control(EngineToUi::Error { message, .. })) => {
                Err(BackendError::Runtime(message))
            }
            Ok(reply) => Ok(reply),
            Err(RecvTimeoutError::Timeout) => {
                forget();
                Err(BackendError::Timeout)
            }
            Err(RecvTimeoutError::Disconnected) => Err(BackendError::Disconnected),
        }
    }

    fn shut_down_engine(&self) -> Result<(), BackendError> {
        self.request(SHUTDOWN_TIMEOUT, |request_id| UiToEngine::Shutdown {
            request_id,
        })
        .map(|_| ())
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        let child = lock(&self.child).take();
        // Only a process we own is worth waiting for; an external engine
        // finalizes on its own once the connection closes.
        if child.is_some() {
            let _ = self.shut_down_engine();
        }
        let _ = lock(&self.stream).shutdown();
        if let Some(child) = child {
            wait_or_kill(child);
        }
    }
}

/// The connection closing does not mean the process is done: let it finish on
/// its own before forcing it.
fn wait_or_kill(mut child: Child) {
    let deadline = Instant::now() + SHUTDOWN_TIMEOUT;
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            _ => return,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// UI-side handle to the engine process. Implements
/// [`revo_core::service::BackendRuntime`] so it slots straight into
/// [`revo_core::service::BackendService`] with the same worker-thread
/// semantics the in-process libobs runtime had.
#[derive(Clone)]
pub struct EngineClient {
    connection: Arc<Connection>,
}

/// Extracts one reply variant; anything else is a protocol violation.
macro_rules! expect_reply {
    ($reply:expr, $pattern:pat => $value:expr) => {
        match $reply? {
            Reply::Control($pattern) => Ok($value),
            _ => Err(BackendError::Runtime("unexpected engine reply".into())),
        }
    };
}

impl EngineClient {
    /// Connects (or spawns) the engine process.
    pub fn new() -> Result<Self, BackendError> {
        let connection = match std::env::var("REVO_ENGINE_SOCK") {
            Ok(value) => connect_external(&value)?,
            Err(_) => {
                let binary = engine_binary_path().ok_or_else(|| {
                    BackendError::Runtime(
                        "engine binary not found; build it with `cargo build --manifest-path \
                         crates/revo-backend/Cargo.toml --bin revo-engine`"
                            .into(),
                    )
                })?;
                spawn_engine(&binary)?
            }
        };
        Ok(Self {
            connection: Arc::new(connection),
        })
    }

    /// Newest pushed scene frame as raw RGBA. `max_size` is announced to the
    /// engine whenever it changes, so it captures no more pixels than are
    /// shown; only an empty slot issues a capture request.
    pub fn capture_scene_frame(
        &mut self,
        max_size: (u32, u32),
    ) -> Result<PreviewFrame, BackendError> {
        {
            let mut announced = lock(&self.connection.preview_size);
            if *announced != Some(max_size) {
                self.connection.send(&UiToEngine::SetPreviewSize {
                    width: max_size.0,
                    height: max_size.1,
                })?;
                *announced = Some(max_size);
            }
        }
        if let Some(frame) = lock(&self.connection.inbound.preview_frame).take() {
            return Ok(frame);
        }
        self.request_frame(None, max_size)
    }

    /// Captures one source or scene as raw RGBA; `None` captures the scene
    /// output without taking the frame pushed for the workspace.
    pub fn capture_preview_frame(
        &mut self,
        source_id: Option<&str>,
        max_size: (u32, u32),
    ) -> Result<PreviewFrame, BackendError> {
        self.request_frame(source_id, max_size)
    }

    fn request_frame(
        &self,
        source_id: Option<&str>,
        max_size: (u32, u32),
    ) -> Result<PreviewFrame, BackendError> {
        let reply =
            self.connection
                .request(QUERY_TIMEOUT, |request_id| UiToEngine::PreviewFrameOnce {
                    request_id,
                    source_id: source_id.map(str::to_owned),
                    max_size: Some(max_size),
                })?;
        match reply {
            Reply::Preview(frame) => Ok(frame),
            Reply::Control(_) => Err(BackendError::Runtime("no frame captured".into())),
        }
    }

    /// Opens the browser-interaction CDP session for one source.
    pub fn interact_open(&mut self, source_id: &str) -> Result<(), BackendError> {
        let source_id = source_id.to_owned();
        self.interact(|request_id| UiToEngine::InteractOpen {
            request_id,
            source_id,
        })
        .map(|_| ())
    }

    /// Fetches the newest browser-source frame from its CDP session.
    pub fn interact_frame(&mut self, source_id: &str) -> Result<Option<String>, BackendError> {
        let source_id = source_id.to_owned();
        self.interact(|request_id| UiToEngine::InteractFrame {
            request_id,
            source_id,
        })
    }

    /// Forwards one typed mouse interaction (Svelte payload fields).
    #[allow(clippy::too_many_arguments)]
    pub fn interact_mouse(
        &mut self,
        source_id: &str,
        kind: &str,
        x: f64,
        y: f64,
        button: &str,
        buttons: i64,
        click_count: i64,
        delta_x: f64,
        delta_y: f64,
    ) -> Result<(), BackendError> {
        self.interact(|request_id| UiToEngine::InteractMouse {
            request_id,
            source_id: source_id.to_owned(),
            kind: kind.to_owned(),
            x,
            y,
            button: button.to_owned(),
            buttons,
            click_count,
            delta_x,
            delta_y,
        })
        .map(|_| ())
    }

    /// Forwards one typed key interaction (Svelte payload fields).
    pub fn interact_key(
        &mut self,
        source_id: &str,
        kind: &str,
        key: &str,
        code: &str,
        key_code: i64,
        text: &str,
    ) -> Result<(), BackendError> {
        self.interact(|request_id| UiToEngine::InteractKey {
            request_id,
            source_id: source_id.to_owned(),
            kind: kind.to_owned(),
            key: key.to_owned(),
            code: code.to_owned(),
            key_code,
            text: text.to_owned(),
        })
        .map(|_| ())
    }

    /// Re-runs the session's custom CSS/JS injection.
    pub fn interact_reapply(&mut self, source_id: &str) -> Result<(), BackendError> {
        let source_id = source_id.to_owned();
        self.interact(|request_id| UiToEngine::InteractReapply {
            request_id,
            source_id,
        })
        .map(|_| ())
    }

    /// Closes the source's CDP session and its headless browser.
    /// Fire-and-forget: errors cannot reach the UI once the window is gone.
    pub fn interact_close(&mut self, source_id: &str) {
        let _ = self.connection.send(&UiToEngine::InteractClose {
            source_id: source_id.to_owned(),
        });
    }

    fn interact(
        &self,
        build: impl FnOnce(u64) -> UiToEngine,
    ) -> Result<Option<String>, BackendError> {
        expect_reply!(self.connection.request(INTERACT_TIMEOUT, build),
            EngineToUi::InteractReply { data_uri, .. } => data_uri)
    }

    fn query(&self, build: impl FnOnce(u64) -> UiToEngine) -> Result<Reply, BackendError> {
        self.connection.request(QUERY_TIMEOUT, build)
    }

    /// Fetches the engine process's libobs debug-log history so the debug
    /// console shows revo-lib entries even though the registry lives in the
    /// engine process.
    pub fn debug_log_history(&mut self) -> Result<Vec<DebugLogEntry>, BackendError> {
        expect_reply!(self.query(|request_id| UiToEngine::DebugLogHistory { request_id }),
            EngineToUi::DebugLogHistoryData { entries, .. } => entries)
    }

    /// Clears the engine process's libobs debug-log registry.
    pub fn debug_log_clear(&mut self) -> Result<(), BackendError> {
        expect_reply!(self.query(|request_id| UiToEngine::DebugLogClear { request_id }),
            EngineToUi::DebugLogCleared { .. } => ())
    }

    /// Fetches one source's full settings (params + typed property specs)
    /// over IPC; an error when the engine cannot resolve the source.
    pub fn source_settings(&mut self, id: &str) -> Result<SourceSettingsData, BackendError> {
        let id = id.to_owned();
        let settings: Result<_, BackendError> = expect_reply!(
            self.query(|request_id| UiToEngine::SourceSettings { request_id, id }),
            EngineToUi::SourceSettingsData { settings, .. } => settings);
        settings?.ok_or_else(|| BackendError::Runtime("source settings unavailable".into()))
    }

    /// Fetches one source's filter list over IPC.
    pub fn source_filters(&mut self, id: &str) -> Result<Vec<SourceFilterItem>, BackendError> {
        let id = id.to_owned();
        expect_reply!(self.query(|request_id| UiToEngine::SourceFilters { request_id, id }),
            EngineToUi::SourceFiltersData { filters, .. } => filters)
    }

    /// Fetches one filter's full settings over IPC (typed property specs);
    /// `None` when the filter cannot be resolved and its kind has no
    /// default properties.
    pub fn filter_settings(
        &mut self,
        source_id: &str,
        filter_name: &str,
        kind: &str,
    ) -> Result<Option<SourceSettingsData>, BackendError> {
        expect_reply!(
            self.query(|request_id| UiToEngine::FilterSettings {
                request_id,
                source_id: source_id.to_owned(),
                filter_name: filter_name.to_owned(),
                kind: kind.to_owned(),
            }),
            EngineToUi::FilterSettingsData { settings, .. } => settings)
    }

    /// Enumerates the engine's system font families (engine-side `fc-list`).
    pub fn system_fonts(&mut self) -> Result<Vec<SourceTypeItem>, BackendError> {
        expect_reply!(self.query(|request_id| UiToEngine::SystemFonts { request_id }),
            EngineToUi::SystemFontsData { fonts, .. } => fonts)
    }

    /// Enumerates the engine's device catalog for one source type over IPC
    /// (pulse audio, V4L2/video capture, window picker items). Powers the
    /// "Select device" quick action picker.
    pub fn source_devices(
        &mut self,
        source_type: &str,
    ) -> Result<Vec<SourceTypeItem>, BackendError> {
        let source_type = source_type.to_owned();
        expect_reply!(
            self.query(|request_id| UiToEngine::SourceDevices { request_id, source_type }),
            EngineToUi::SourceDevicesData { devices, .. } => devices)
    }
}

/// Attaches to an engine someone else started. An explicit request that fails
/// is an error: silently spawning a second engine would hide it.
fn connect_external(value: &str) -> Result<Connection, BackendError> {
    let failed = |error: std::io::Error| {
        BackendError::Runtime(format!("REVO_ENGINE_SOCK connection failed: {error}"))
    };
    let token = std::env::var("REVO_ENGINE_TOKEN").map_err(|_| {
        BackendError::Runtime("REVO_ENGINE_SOCK also needs REVO_ENGINE_TOKEN".into())
    })?;
    let stream = connect(&EngineEndpoint::parse(value).map_err(failed)?).map_err(failed)?;
    Connection::open(stream, Some(token.trim()), None)
}

fn spawn_error(error: impl std::fmt::Display) -> BackendError {
    BackendError::Runtime(format!("engine spawn failed: {error}"))
}

/// Finishes opening a spawned engine's connection, not leaving the process
/// behind when that fails.
fn open_spawned(
    mut child: Child,
    stream: Result<Box<dyn EngineStream + Send>, BackendError>,
    token: Option<&str>,
) -> Result<Connection, BackendError> {
    match stream.and_then(|stream| Connection::open(stream, token, None)) {
        Ok(connection) => {
            *lock(&connection.child) = Some(child);
            Ok(connection)
        }
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            Err(error)
        }
    }
}

fn spawn_engine(binary: &std::path::Path) -> Result<Connection, BackendError> {
    // Lets the Windows connection path be exercised on any platform.
    if cfg!(unix) && std::env::var("REVO_ENGINE_TRANSPORT").as_deref() != Ok("tcp") {
        #[cfg(unix)]
        return spawn_inherited(binary);
    }
    spawn_loopback(binary)
}

#[cfg(unix)]
fn spawn_inherited(binary: &std::path::Path) -> Result<Connection, BackendError> {
    use std::os::unix::net::UnixStream;
    let (ours, theirs) = UnixStream::pair().map_err(spawn_error)?;
    // The parent's copy of `theirs` dies with the Command, so the engine's
    // exit is visible as EOF.
    let child = Command::new(binary)
        .arg("--inherited")
        .stdin(Stdio::from(std::os::fd::OwnedFd::from(theirs)))
        .spawn()
        .map_err(spawn_error)?;
    open_spawned(child, Ok(Box::new(ours)), None)
}

fn spawn_loopback(binary: &std::path::Path) -> Result<Connection, BackendError> {
    let token = random_token()?;
    let mut child = Command::new(binary)
        .arg("--spawned")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(spawn_error)?;
    let stream = loopback_stream(&mut child, &token);
    open_spawned(child, stream, Some(&token))
}

fn loopback_stream(
    child: &mut Child,
    token: &str,
) -> Result<Box<dyn EngineStream + Send>, BackendError> {
    let mut stdin = child.stdin.take().ok_or_else(|| spawn_error("no stdin"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| spawn_error("no stdout"))?;
    writeln!(stdin, "{token}").map_err(spawn_error)?;
    let (sender, receiver) = sync_channel(1);
    std::thread::Builder::new()
        .name("revo-engine-stdout".into())
        .spawn(move || {
            let mut stdout = BufReader::new(stdout);
            let mut line = String::new();
            let _ = stdout.read_line(&mut line);
            let _ = sender.send(line);
            // Keep draining: a full pipe would block the engine.
            let _ = std::io::copy(&mut stdout, &mut std::io::stdout());
        })
        .map_err(spawn_error)?;
    let line = receiver
        .recv_timeout(SPAWN_TIMEOUT)
        .map_err(|_| spawn_error("the engine never reported its endpoint"))?;
    let endpoint = EngineEndpoint::parse(&line).map_err(spawn_error)?;
    connect(&endpoint).map_err(spawn_error)
}

/// 256 random bits, hex encoded.
fn random_token() -> Result<String, BackendError> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(spawn_error)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn engine_binary_path() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("REVO_ENGINE_BIN") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }
    let executable = std::env::current_exe().ok()?;
    let sibling = executable.with_file_name(format!("revo-engine{}", std::env::consts::EXE_SUFFIX));
    if sibling.is_file() {
        return Some(sibling);
    }
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    for profile in ["debug", "release"] {
        let candidate = manifest.join(format!(
            "../revo-backend/target/{profile}/revo-engine{}",
            std::env::consts::EXE_SUFFIX
        ));
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

impl BackendRuntime for EngineClient {
    fn execute(&mut self, command: BackendCommand) -> Result<(), BackendError> {
        let timeout = match command {
            BackendCommand::StartObs => START_TIMEOUT,
            _ => COMMAND_TIMEOUT,
        };
        let result: Result<_, BackendError> = expect_reply!(
            self.connection.request(timeout, |request_id| UiToEngine::Command {
                request_id,
                command,
            }),
            EngineToUi::CommandResult { result, .. } => result);
        result?.map_err(BackendError::Runtime)
    }

    fn snapshot(&self) -> Result<BackendSnapshot, BackendError> {
        expect_reply!(self.query(|request_id| UiToEngine::RequestSnapshot { request_id }),
            EngineToUi::SnapshotData { snapshot, .. } => snapshot)
    }

    fn shutdown(&mut self) -> Result<(), BackendError> {
        self.connection.shut_down_engine()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use revo_core::wire::server_handshake;

    /// Minimal in-test engine speaking the real wire protocol.
    struct StubEngine {
        stream: Box<dyn EngineStream + Send>,
        reader: FrameReader,
    }

    impl StubEngine {
        fn request(&mut self) -> UiToEngine {
            self.reader
                .read(&mut self.stream)
                .expect("request frame")
                .expect("request before EOF")
                .decode()
                .expect("request decodes")
        }

        fn send(&mut self, message: &EngineToUi) {
            let frame = encode_frame(message).expect("stub frame");
            self.stream.write_all(&frame).expect("stub send");
        }

        fn preview(&mut self, frame: &PreviewFrame) {
            let encoded = revo_core::ipc::encode_preview_frame(frame).expect("stub preview");
            self.stream.write_all(&encoded).expect("stub preview send");
        }

        fn snapshot(&mut self, request_id: u64, running: bool) {
            self.send(&EngineToUi::SnapshotData {
                request_id,
                snapshot: BackendSnapshot {
                    obs_running: running,
                    ..BackendSnapshot::default()
                },
            });
        }
    }

    fn client_and_stub() -> (EngineClient, StubEngine) {
        let (near, mut far) = revo_core::transport::test_pair().expect("transport pair");
        let server = std::thread::spawn(move || {
            server_handshake(&mut far, None).expect("handshake");
            far
        });
        let connection = Connection::open(near, None, None).expect("client connects");
        let client = EngineClient {
            connection: Arc::new(connection),
        };
        let stub = StubEngine {
            stream: server.join().unwrap(),
            reader: FrameReader::for_engine(),
        };
        (client, stub)
    }

    fn wait_for_push(client: &EngineClient) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while lock(&client.connection.inbound.preview_frame).is_none() {
            assert!(Instant::now() < deadline, "pushed frame never arrived");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn execute_reports_the_result_of_its_own_command() {
        let (mut client, mut stub) = client_and_stub();
        let engine = std::thread::spawn(move || {
            for result in [Ok(()), Err("obs_startup failed".to_string())] {
                match stub.request() {
                    UiToEngine::Command { request_id, .. } => {
                        stub.send(&EngineToUi::CommandResult { request_id, result })
                    }
                    other => panic!("expected a command, got {other:?}"),
                }
            }
        });
        client.execute(BackendCommand::StartObs).expect("success");
        let error = client
            .execute(BackendCommand::StartObs)
            .expect_err("engine error propagates");
        assert!(error.to_string().contains("obs_startup failed"));
        engine.join().unwrap();
    }

    #[test]
    fn a_late_reply_never_answers_the_next_request() {
        let (client, mut stub) = client_and_stub();
        let engine = std::thread::spawn(move || {
            let first = stub.request();
            let second = stub.request();
            let (
                UiToEngine::RequestSnapshot { request_id: late },
                UiToEngine::RequestSnapshot {
                    request_id: current,
                },
            ) = (first, second)
            else {
                panic!("expected snapshot requests");
            };
            stub.snapshot(late, true);
            stub.snapshot(current, false);
        });
        let timed_out = client
            .connection
            .request(Duration::from_millis(20), |request_id| {
                UiToEngine::RequestSnapshot { request_id }
            });
        assert!(matches!(timed_out, Err(BackendError::Timeout)));
        assert!(!client.snapshot().expect("second reply").obs_running);
        engine.join().unwrap();
    }

    #[test]
    fn replies_return_without_a_settle_delay() {
        let (client, mut stub) = client_and_stub();
        let engine = std::thread::spawn(move || {
            for _ in 0..100 {
                let UiToEngine::RequestSnapshot { request_id } = stub.request() else {
                    panic!("expected a snapshot request");
                };
                stub.snapshot(request_id, true);
            }
        });
        let started = Instant::now();
        for _ in 0..100 {
            client.snapshot().unwrap();
        }
        // The previous protocol spent at least 30 ms on each of them.
        assert!(started.elapsed() < Duration::from_millis(1500));
        engine.join().unwrap();
    }

    #[test]
    fn scene_frames_come_from_the_push_slot_and_sizes_are_announced_once() {
        let (mut client, mut stub) = client_and_stub();
        for size in [(640, 368), (640, 368), (800, 464)] {
            stub.preview(&PreviewFrame::new(2, 2, vec![9; 16]));
            wait_for_push(&client);
            let frame = client.capture_scene_frame(size).expect("pushed frame");
            assert_eq!((frame.width, frame.height), (2, 2));
        }
        assert_eq!(client.connection.next_request_id.load(Ordering::Relaxed), 1);
        let announced = |width, height| UiToEngine::SetPreviewSize { width, height };
        assert_eq!(stub.request(), announced(640, 368));
        assert_eq!(stub.request(), announced(800, 464));
    }

    #[test]
    fn preview_capture_correlates_the_request_id() {
        let (mut client, mut stub) = client_and_stub();
        let engine = std::thread::spawn(move || {
            let UiToEngine::PreviewFrameOnce { request_id, .. } = stub.request() else {
                panic!("expected PreviewFrameOnce");
            };
            let stale = PreviewFrame::new(1, 1, vec![1; 4]);
            stub.preview(&stale.clone());
            stub.preview(&stale.with_request_id(request_id + 100));
            stub.preview(&PreviewFrame::new(2, 2, vec![5; 16]).with_request_id(request_id));
        });
        let frame = client
            .capture_preview_frame(Some("camera"), (640, 360))
            .expect("correlated frame");
        assert_eq!((frame.width, frame.height), (2, 2));
        engine.join().unwrap();
    }

    #[test]
    fn preview_capture_reports_unavailable_replies() {
        let (mut client, mut stub) = client_and_stub();
        let engine = std::thread::spawn(move || {
            let UiToEngine::PreviewFrameOnce { request_id, .. } = stub.request() else {
                panic!("expected PreviewFrameOnce");
            };
            stub.send(&EngineToUi::PreviewUnavailable { request_id });
        });
        let error = client
            .capture_preview_frame(Some("camera"), (640, 360))
            .expect_err("missing frame errors");
        assert!(error.to_string().contains("no frame captured"));
        engine.join().unwrap();
    }

    #[test]
    fn eof_fails_waiting_and_later_requests() {
        let (mut client, mut stub) = client_and_stub();
        let engine = std::thread::spawn(move || {
            let _ = stub.request();
        });
        let error = client.snapshot().expect_err("eof disconnects");
        assert_eq!(error, BackendError::Disconnected);
        let error = client
            .execute(BackendCommand::StartObs)
            .expect_err("still disconnected");
        assert_eq!(error, BackendError::Disconnected);
        engine.join().unwrap();
    }

    #[test]
    fn oversized_requests_fail_alone() {
        let (mut client, mut stub) = client_and_stub();
        let huge = "x".repeat(MAX_REQUEST_BYTES as usize + 1);
        assert!(matches!(
            client.execute(BackendCommand::AddScene(huge)),
            Err(BackendError::Runtime(_))
        ));
        let engine = std::thread::spawn(move || {
            let UiToEngine::RequestSnapshot { request_id } = stub.request() else {
                panic!("expected a snapshot request");
            };
            stub.snapshot(request_id, true);
        });
        assert!(client.snapshot().is_ok());
        engine.join().unwrap();
    }

    #[test]
    fn large_transfers_in_both_directions_do_not_deadlock() {
        let (mut client, mut stub) = client_and_stub();
        let engine = std::thread::spawn(move || {
            // Far more than the socket buffers hold, before reading anything.
            for _ in 0..8 {
                stub.preview(&PreviewFrame::new(1024, 1024, vec![1; 1024 * 1024 * 4]));
            }
            let UiToEngine::Command { request_id, .. } = stub.request() else {
                panic!("expected a command");
            };
            stub.send(&EngineToUi::CommandResult {
                request_id,
                result: Ok(()),
            });
        });
        let name = "x".repeat(4 * 1024 * 1024);
        client
            .execute(BackendCommand::AddScene(name))
            .expect("no deadlock");
        engine.join().unwrap();
    }

    /// Drives the real binary over both transports:
    /// `REVO_ENGINE_BIN=... cargo test --features obs-backend -- --ignored real_engine`
    #[test]
    #[ignore = "requires a built revo-engine and its libraries"]
    fn real_engine_serves_both_transports_and_exits() {
        let binary = PathBuf::from(std::env::var("REVO_ENGINE_BIN").expect("REVO_ENGINE_BIN"));
        let spawners: Vec<fn(&std::path::Path) -> Result<Connection, BackendError>> = vec![
            #[cfg(unix)]
            spawn_inherited,
            spawn_loopback,
        ];
        for spawn in spawners {
            let client = EngineClient {
                connection: Arc::new(spawn(&binary).expect("engine starts")),
            };
            assert!(!client.snapshot().expect("snapshot").obs_running);
            let started = Instant::now();
            drop(client);
            assert!(started.elapsed() < Duration::from_secs(10));
        }
    }

    #[test]
    fn tokens_are_long_and_unique() {
        let (first, second) = (random_token().unwrap(), random_token().unwrap());
        assert_eq!(first.len(), 64);
        assert_ne!(first, second);
    }
}
