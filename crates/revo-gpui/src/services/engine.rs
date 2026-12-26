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

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use revo_core::ipc::{
    encode_frame, DebugLogEntry, EngineToUi, PageState, PreviewFrame, UiToEngine,
};
use revo_core::models::{SourceFilterItem, SourceSettingsData, SourceTypeItem};
use revo_core::service::{BackendCommand, BackendError, BackendRuntime, BackendSnapshot};
use revo_core::transport::{connect, EngineEndpoint, EngineStream};
use revo_core::wire::{client_handshake, FrameReader, WireFrame, MAX_REQUEST_BYTES, WRITE_TIMEOUT};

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

/// A picture of a page: from the browser of OBS as it is, from a separately
/// installed one as a PNG data URI.
pub enum PagePicture {
    Raw(PreviewFrame),
    Png(String),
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
    /// Newest state the engine reported on its own.
    state: Mutex<Option<BackendSnapshot>>,
    /// Meter levels not collected yet, newest per source.
    levels: Mutex<HashMap<String, revo_core::service::StereoLevel>>,
    /// Newest playback of the media sources, until collected.
    media: Mutex<Option<Vec<revo_core::service::MediaStatus>>>,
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
        lock(&self.state).take();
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
                // The boot snapshot is ignored: the workspace asks for its own.
                if let EngineToUi::StateChanged(snapshot) = message {
                    *lock(&inbound.state) = Some(snapshot);
                } else if let EngineToUi::AudioLevels(levels) = message {
                    lock(&inbound.levels).extend(levels);
                } else if let EngineToUi::MediaStates(media) = message {
                    *lock(&inbound.media) = Some(media);
                } else if let Some(request_id) = message.request_id() {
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
    preview_size: Mutex<Option<((u32, u32), u32)>>,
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
            ..Inbound::default()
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

    /// How a dead engine ended, when it is our child and has exited already.
    fn exit_reason(&self) -> Option<String> {
        let status = lock(&self.child).as_mut()?.try_wait().ok()??;
        #[cfg(unix)]
        if let Some(signal) = std::os::unix::process::ExitStatusExt::signal(&status) {
            return Some(format!("signal {signal}"));
        }
        (!status.success()).then(|| match status.code() {
            Some(code) => format!("exit code {code}"),
            None => "an unknown exit status".into(),
        })
    }

    fn is_alive(&self) -> bool {
        lock(&self.inbound.pending).is_some()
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

/// Automatic restarts allowed within [`RESTART_WINDOW`] before giving up: a
/// scene or plugin that crashes the engine would do so every time.
const MAX_RESTARTS: usize = 3;
const RESTART_WINDOW: Duration = Duration::from_secs(300);
const RESTART_DELAY: Duration = Duration::from_secs(1);

enum Link {
    Unstarted,
    Up(Arc<Connection>),
    /// Lost; retried by [`EngineClient::poll`] once the delay is over.
    Down {
        retry_at: Instant,
    },
    /// Being opened by another call.
    Opening,
    /// Given up, with the reason. Only an explicit `StartObs` tries again.
    Failed(String),
    Closed,
}

struct Supervisor {
    link: Link,
    restarts: VecDeque<Instant>,
    /// Whether libobs should be running, i.e. must be started again after a
    /// restart. Recording and streaming are never resumed: going live needs
    /// the user.
    want_obs: bool,
    connector: Arc<dyn Fn() -> Result<Connection, BackendError> + Send + Sync>,
    restartable: bool,
    /// How the previous engine ended.
    last_exit: Option<String>,
    /// Whether the running engine has stopped OBS. It cannot start it again:
    /// plugins do not survive that within one process.
    used_up: bool,
}

impl Supervisor {
    /// Notices a dead connection and schedules its replacement.
    fn refresh(&mut self) -> Option<Arc<Connection>> {
        let Link::Up(connection) = &self.link else {
            return None;
        };
        if connection.is_alive() {
            return None;
        }
        let dead = Arc::clone(connection);
        let now = Instant::now();
        while self
            .restarts
            .front()
            .is_some_and(|at| now.duration_since(*at) > RESTART_WINDOW)
        {
            self.restarts.pop_front();
        }
        self.link = if !self.restartable {
            Link::Failed("the external engine disconnected".into())
        } else if self.restarts.len() >= MAX_RESTARTS {
            Link::Failed("the engine keeps stopping; use Restart engine to try again".into())
        } else {
            Link::Down {
                retry_at: now + RESTART_DELAY * (1 << self.restarts.len()),
            }
        };
        Some(dead)
    }
}

/// What happened since the last [`EngineClient::poll`].
#[derive(Default)]
pub struct EngineEvents {
    pub snapshot: Option<BackendSnapshot>,
    pub notice: Option<String>,
    /// Meter levels that changed, by source id.
    pub levels: Vec<(String, revo_core::service::StereoLevel)>,
    /// The playback of the media sources, when it changed.
    pub media: Option<Vec<revo_core::service::MediaStatus>>,
}

/// UI-side handle to the engine process, replacing the process when it dies.
/// Implements [`revo_core::service::BackendRuntime`] so it slots straight into
/// [`revo_core::service::BackendService`]. Clones share one engine, so slow
/// calls can run on a clone without occupying the service worker.
#[derive(Clone)]
pub struct EngineClient {
    supervisor: Arc<Mutex<Supervisor>>,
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
    /// Creates the handle; the engine starts with the first request, so a
    /// failure is reported by that request instead of ending the service.
    pub fn new() -> Self {
        match std::env::var("REVO_ENGINE_SOCK") {
            Ok(value) => Self::with_connector(false, move || connect_external(&value)),
            Err(_) => Self::with_connector(true, || {
                let binary = engine_binary_path().ok_or_else(|| {
                    BackendError::Runtime(
                        "engine binary not found; build it with `cargo build --manifest-path \
                         crates/revo-backend/Cargo.toml --bin revo-engine`"
                            .into(),
                    )
                })?;
                spawn_engine(&binary)
            }),
        }
    }

    fn with_connector(
        restartable: bool,
        connector: impl Fn() -> Result<Connection, BackendError> + Send + Sync + 'static,
    ) -> Self {
        Self {
            supervisor: Arc::new(Mutex::new(Supervisor {
                link: Link::Unstarted,
                restarts: VecDeque::new(),
                want_obs: false,
                connector: Arc::new(connector),
                restartable,
                last_exit: None,
                used_up: false,
            })),
        }
    }

    /// Opens the connection without holding the supervisor lock.
    fn open(&self) -> Result<Arc<Connection>, BackendError> {
        let connector = {
            let mut supervisor = lock(&self.supervisor);
            supervisor.link = Link::Opening;
            Arc::clone(&supervisor.connector)
        };
        let opened = connector().map(Arc::new);
        let mut supervisor = lock(&self.supervisor);
        if matches!(supervisor.link, Link::Closed) {
            return Err(BackendError::Disconnected);
        }
        supervisor.link = match &opened {
            Ok(connection) => Link::Up(Arc::clone(connection)),
            Err(error) => Link::Failed(error.to_string()),
        };
        opened
    }

    /// The live connection. Never replaces a lost one: a command queued before
    /// a crash must fail rather than act on the new engine.
    fn connection(&self) -> Result<Arc<Connection>, BackendError> {
        let (dead, result) = {
            let mut supervisor = lock(&self.supervisor);
            let dead = supervisor.refresh();
            let result = match &supervisor.link {
                Link::Up(connection) => Some(Ok(Arc::clone(connection))),
                Link::Unstarted => None,
                Link::Failed(reason) => Some(Err(BackendError::Runtime(reason.clone()))),
                Link::Down { .. } | Link::Opening | Link::Closed => {
                    Some(Err(BackendError::Disconnected))
                }
            };
            (dead, result)
        };
        if let Some(dead) = &dead {
            let reason = dead.exit_reason();
            lock(&self.supervisor).last_exit = reason;
        }
        // May wait for the old process; nobody else should wait with us.
        drop(dead);
        result.unwrap_or_else(|| self.open())
    }

    /// Regular heartbeat: collects what the engine reported on its own and
    /// restarts it after a crash. `Err` while there is no engine.
    /// Gives the next start a fresh process when the current one had its run.
    fn replace_used_up_engine(&self) -> Result<(), BackendError> {
        let old = {
            let mut supervisor = lock(&self.supervisor);
            if !supervisor.restartable || !std::mem::take(&mut supervisor.used_up) {
                return Ok(());
            }
            match supervisor.link {
                Link::Up(_) => std::mem::replace(&mut supervisor.link, Link::Opening),
                // A crashed engine is replaced by the usual path.
                _ => return Ok(()),
            }
        };
        if let Link::Up(connection) = &old {
            let _ = connection.shut_down_engine();
        }
        // Waits for the old process, which still owns the devices.
        drop(old);
        self.open().map(|_| ())
    }

    pub fn poll(&mut self) -> Result<EngineEvents, BackendError> {
        let lost = match self.connection() {
            Ok(connection) => {
                return Ok(EngineEvents {
                    snapshot: lock(&connection.inbound.state).take(),
                    notice: None,
                    levels: lock(&connection.inbound.levels).drain().collect(),
                    media: lock(&connection.inbound.media).take(),
                })
            }
            Err(error) => error,
        };
        let restart = {
            let mut supervisor = lock(&self.supervisor);
            let due =
                matches!(supervisor.link, Link::Down { retry_at } if Instant::now() >= retry_at);
            if due {
                supervisor.restarts.push_back(Instant::now());
            }
            due.then_some(supervisor.want_obs)
        };
        let Some(start_obs) = restart else {
            return Err(lost);
        };
        self.open()?;
        let reason = lock(&self.supervisor)
            .last_exit
            .take()
            .map(|reason| format!(" ({reason})"))
            .unwrap_or_default();
        let mut notice = format!(
            "The engine stopped unexpectedly{reason} and was restarted. \
             Recording and streaming were not resumed."
        );
        if start_obs {
            if let Err(error) = self.send_command(BackendCommand::StartObs) {
                notice = format!("The engine was restarted, but OBS did not start: {error}");
            }
        }
        Ok(EngineEvents {
            snapshot: Some(self.snapshot()?),
            notice: Some(notice),
            levels: Vec::new(),
            media: None,
        })
    }

    fn send_command(&self, command: BackendCommand) -> Result<(), BackendError> {
        let timeout = match command {
            BackendCommand::StartObs => START_TIMEOUT,
            _ => COMMAND_TIMEOUT,
        };
        let result: Result<_, BackendError> = expect_reply!(
            self.connection()?.request(timeout, |request_id| UiToEngine::Command {
                request_id,
                command,
            }),
            EngineToUi::CommandResult { result, .. } => result);
        result?.map_err(BackendError::Runtime)
    }

    /// Newest pushed scene frame as raw RGBA. `max_size` is announced to the
    /// engine whenever it changes, so it captures no more pixels than are
    /// shown; only an empty slot issues a capture request.
    pub fn capture_scene_frame(
        &mut self,
        max_size: (u32, u32),
        interval_ms: u32,
    ) -> Result<PreviewFrame, BackendError> {
        let connection = self.connection()?;
        {
            let mut announced = lock(&connection.preview_size);
            if *announced != Some((max_size, interval_ms)) {
                connection.send(&UiToEngine::SetPreviewSize {
                    width: max_size.0,
                    height: max_size.1,
                    interval_ms,
                })?;
                *announced = Some((max_size, interval_ms));
            }
        }
        if let Some(frame) = lock(&connection.inbound.preview_frame).take() {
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
        let reply = self.connection()?.request(QUERY_TIMEOUT, |request_id| {
            UiToEngine::PreviewFrameOnce {
                request_id,
                source_id: source_id.map(str::to_owned),
                max_size: Some(max_size),
            }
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

    /// The page as it looks now; `None` when it looks the same as last time.
    pub fn interact_frame(&mut self, source_id: &str) -> Result<Option<PagePicture>, BackendError> {
        let source_id = source_id.to_owned();
        let reply =
            self.connection()?
                .request(INTERACT_TIMEOUT, |request_id| UiToEngine::InteractFrame {
                    request_id,
                    source_id,
                });
        match reply? {
            Reply::Preview(frame) => Ok(Some(PagePicture::Raw(frame))),
            reply => expect_reply!(Ok::<_, BackendError>(reply),
                EngineToUi::InteractReply { data_uri, .. } => data_uri.map(PagePicture::Png)),
        }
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

    pub fn interact_state(&mut self, source_id: &str) -> Result<PageState, BackendError> {
        let source_id = source_id.to_owned();
        expect_reply!(
            self.connection()?.request(INTERACT_TIMEOUT, |request_id| {
                UiToEngine::InteractState { request_id, source_id }
            }),
            EngineToUi::InteractStateData { state, .. } => state)
    }

    pub fn interact_navigate(
        &mut self,
        source_id: &str,
        forward: bool,
    ) -> Result<(), BackendError> {
        let source_id = source_id.to_owned();
        self.interact(|request_id| UiToEngine::InteractNavigate {
            request_id,
            source_id,
            forward,
        })
        .map(|_| ())
    }

    /// Closes the source's CDP session and its headless browser.
    /// Fire-and-forget: errors cannot reach the UI once the window is gone.
    pub fn interact_close(&mut self, source_id: &str) {
        if let Ok(connection) = self.connection() {
            let _ = connection.send(&UiToEngine::InteractClose {
                source_id: source_id.to_owned(),
            });
        }
    }

    fn interact(
        &self,
        build: impl FnOnce(u64) -> UiToEngine,
    ) -> Result<Option<String>, BackendError> {
        expect_reply!(self.connection()?.request(INTERACT_TIMEOUT, build),
            EngineToUi::InteractReply { data_uri, .. } => data_uri)
    }

    fn query(&self, build: impl FnOnce(u64) -> UiToEngine) -> Result<Reply, BackendError> {
        self.connection()?.request(QUERY_TIMEOUT, build)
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
    pub fn source_settings(
        &mut self,
        id: &str,
        draft: HashMap<String, String>,
    ) -> Result<SourceSettingsData, BackendError> {
        let id = id.to_owned();
        let settings: Result<_, BackendError> = expect_reply!(
            self.query(|request_id| UiToEngine::SourceSettings { request_id, id, draft }),
            EngineToUi::SourceSettingsData { settings, .. } => settings);
        settings?.ok_or_else(|| BackendError::Runtime("source settings unavailable".into()))
    }

    /// Fetches one source's filter list over IPC.
    pub fn source_filters(&mut self, id: &str) -> Result<Vec<SourceFilterItem>, BackendError> {
        let id = id.to_owned();
        expect_reply!(self.query(|request_id| UiToEngine::SourceFilters { request_id, id }),
            EngineToUi::SourceFiltersData { filters, .. } => filters)
    }

    pub fn template_export(
        &mut self,
        scenes: Vec<String>,
        sources: Vec<String>,
    ) -> Result<revo_core::template::Template, BackendError> {
        expect_reply!(
            self.query(|request_id| UiToEngine::TemplateExport { request_id, scenes, sources }),
            EngineToUi::TemplateData { template, .. } => template)
    }

    /// Which types exist, and where the files of templates belong.
    pub fn template_check(
        &mut self,
        types: Vec<String>,
    ) -> Result<(Vec<bool>, String), BackendError> {
        expect_reply!(
            self.query(|request_id| UiToEngine::TemplateCheck { request_id, types }),
            EngineToUi::TemplateTypes { available, directory, .. } => (available, directory))
    }

    /// Sources of one type that exist already.
    pub fn existing_sources(
        &mut self,
        source_type: &str,
    ) -> Result<Vec<revo_core::models::ReusableSourceInfo>, BackendError> {
        let source_type = source_type.to_owned();
        expect_reply!(
            self.query(|request_id| UiToEngine::ExistingSources { request_id, source_type }),
            EngineToUi::ExistingSourcesData { sources, .. } => sources)
    }

    /// Fetches one filter's full settings over IPC (typed property specs);
    /// `None` when the filter cannot be resolved and its kind has no
    /// default properties.
    pub fn filter_settings(
        &mut self,
        source_id: &str,
        filter_name: &str,
        kind: &str,
        draft: HashMap<String, String>,
    ) -> Result<Option<SourceSettingsData>, BackendError> {
        expect_reply!(
            self.query(|request_id| UiToEngine::FilterSettings {
                request_id,
                source_id: source_id.to_owned(),
                filter_name: filter_name.to_owned(),
                kind: kind.to_owned(),
                draft,
            }),
            EngineToUi::FilterSettingsData { settings, .. } => settings)
    }

    /// The stored stream key, for the settings editor only.
    pub fn stream_key(&mut self) -> Result<String, BackendError> {
        expect_reply!(self.query(|request_id| UiToEngine::StreamKey { request_id }),
            EngineToUi::StreamKeyData { key, .. } => key)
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
    // A release must not run a binary from the build machine's path.
    if !cfg!(debug_assertions) {
        return None;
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
        let stops = matches!(command, BackendCommand::StopObs);
        match command {
            BackendCommand::StartObs => {
                self.replace_used_up_engine()?;
                let mut supervisor = lock(&self.supervisor);
                supervisor.want_obs = true;
                // An explicit start overrides waiting or having given up.
                if matches!(supervisor.link, Link::Failed(_) | Link::Down { .. }) {
                    supervisor.link = Link::Unstarted;
                    supervisor.restarts.clear();
                }
            }
            BackendCommand::StopObs => lock(&self.supervisor).want_obs = false,
            _ => {}
        }
        let migrates = matches!(command, BackendCommand::MigrateData { .. });
        self.send_command(command)?;
        if migrates {
            // The next engine takes the data over before it reads any.
            let _ = self.send_command(BackendCommand::StopObs);
            lock(&self.supervisor).used_up = true;
            return self.execute(BackendCommand::StartObs);
        }
        if stops {
            lock(&self.supervisor).used_up = true;
        }
        Ok(())
    }

    fn snapshot(&self) -> Result<BackendSnapshot, BackendError> {
        expect_reply!(self.query(|request_id| UiToEngine::RequestSnapshot { request_id }),
            EngineToUi::SnapshotData { snapshot, .. } => snapshot)
    }

    fn shutdown(&mut self) -> Result<(), BackendError> {
        let link = std::mem::replace(&mut lock(&self.supervisor).link, Link::Closed);
        match link {
            Link::Up(connection) if connection.is_alive() => connection.shut_down_engine(),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests;
