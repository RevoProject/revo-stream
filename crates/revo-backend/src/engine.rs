//! Engine IPC server: hosts the typed obs command backend in a dedicated
//! process and speaks `revo_core::ipc` over an authenticated local connection
//! ([`revo_core::transport::EngineStream`]).
//!
//! Three threads: a reader that parses requests, the calling thread that owns
//! libobs and is the only one to touch it, and a writer
//! ([`revo_core::wire::FrameWriter`]). Neither a slow client nor a busy request
//! stream can stall libobs work or the preview cadence.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use revo_core::ipc::{EngineToUi, UiToEngine};
use revo_core::service::{BackendError, BackendRuntime};
use revo_core::transport::EngineStream;
use revo_core::wire::{FrameReader, FrameWriter, PreviewPixels};

use crate::obs_service::ObsBackendRuntime;
use crate::runtime::preview::{CapturedPreviewFrame, PendingSceneFrame};
use crate::sources::{browser_interact, browser_native};

/// Requests parsed but not yet executed.
const REQUEST_QUEUE: usize = 64;

/// Jobs waiting for their thread; more means it is not keeping up.
const JOB_QUEUE: usize = 64;
/// Meters move about 20 times a second.
const LEVELS_INTERVAL: Duration = Duration::from_millis(50);
/// How often the playback of media sources is looked at.
const MEDIA_INTERVAL: Duration = Duration::from_millis(250);
/// Time the GPU gets to copy a frame before it is read.
const READBACK_DELAY: Duration = Duration::from_millis(8);
/// Accepted range of the preview interval.
/// While a transition runs, so that it can be seen.
const TRANSITION_INTERVAL: Duration = Duration::from_millis(33);
const PREVIEW_INTERVAL_MS: std::ops::RangeInclusive<u32> = 16..=1000;
/// How often performance counters are logged.
const STATS_INTERVAL: Duration = Duration::from_secs(60);
/// How often idle browser sessions are looked for.
const BROWSER_REAP_INTERVAL: Duration = Duration::from_secs(30);

/// Set by the termination-signal handler; polled between requests.
static STOP_REQUESTED: AtomicBool = AtomicBool::new(false);

/// Turns SIGTERM/SIGINT/SIGHUP into an orderly stop of the serve loop, so
/// active outputs are finalized instead of dying with the process.
pub fn install_stop_signals() {
    #[cfg(unix)]
    {
        extern "C" fn request_stop(_: libc::c_int) {
            STOP_REQUESTED.store(true, Ordering::Release);
        }
        for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            // SAFETY: the handler only stores to an atomic, which is
            // async-signal-safe.
            unsafe {
                libc::signal(
                    signal,
                    request_stop as extern "C" fn(libc::c_int) as libc::sighandler_t,
                );
            }
        }
    }
}

/// Serves one authenticated UI client until it disconnects, asks for
/// [`UiToEngine::Shutdown`], or the process is told to stop. Every exit path,
/// a panicking request included, shuts the backend down so recordings are
/// finalized.
pub fn serve_connection(stream: Box<dyn EngineStream + Send>, backend: &mut ObsBackendRuntime) {
    let served = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        serve_requests(&*stream, backend)
    }));
    // Idempotent after an explicit Shutdown request.
    let _ = backend.shutdown();
    // Releases the reader thread if the client is still connected.
    let _ = stream.shutdown();
    match served {
        Ok(Ok(())) => {}
        Ok(Err(error)) => {
            use std::io::Write;
            let _ = writeln!(std::io::stderr(), "[engine] connection failed: {error}");
        }
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

fn serve_requests(
    stream: &(dyn EngineStream + Send),
    backend: &mut ObsBackendRuntime,
) -> std::io::Result<()> {
    let writer = Arc::new(FrameWriter::spawn(stream.try_clone_stream()?)?);
    let (sender, requests) = sync_channel(REQUEST_QUEUE);
    let reader = stream.try_clone_stream()?;
    std::thread::Builder::new()
        .name("revo-ipc-reader".into())
        .spawn(move || read_requests(reader, sender))?;
    // First push: the UI boots its workspace on this snapshot before any
    // command arrives (parity with the in-process boot refresh).
    if let Ok(snapshot) = backend.snapshot() {
        writer.send(&EngineToUi::Snapshot(snapshot))?;
    }
    let browser = Jobs::spawn("revo-browser", &writer)?;
    let background = Jobs::spawn("revo-background", &writer)?;
    run_loop(&writer, &browser, &background, &requests, backend)
}

type Job = (u64, Box<dyn FnOnce() -> Result<EngineToUi, String> + Send>);

/// Slow work gets its own thread: a hung page may take 15 s to answer, and the
/// libobs thread has outputs to stop and frames to capture meanwhile.
struct Jobs {
    sender: SyncSender<Job>,
    writer: Weak<FrameWriter>,
}

impl Jobs {
    fn spawn(name: &str, writer: &Arc<FrameWriter>) -> std::io::Result<Self> {
        let (sender, jobs) = sync_channel::<Job>(JOB_QUEUE);
        // Weak: a job still running must not keep the connection open.
        let replies = Arc::downgrade(writer);
        std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                for (request_id, job) in jobs {
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job))
                        .unwrap_or_else(|_| Err("the request failed".into()));
                    Self::reply(&replies, request_id, result);
                }
            })?;
        Ok(Self {
            sender,
            writer: Arc::downgrade(writer),
        })
    }

    /// Queues one job answering with any message; id 0 expects no reply.
    fn run(
        &self,
        request_id: u64,
        job: impl FnOnce() -> Result<EngineToUi, String> + Send + 'static,
    ) {
        if self.sender.try_send((request_id, Box::new(job))).is_err() {
            Self::reply(&self.writer, request_id, Err("the engine is busy".into()));
        }
    }

    /// Queues one browser interaction.
    fn interact(
        &self,
        request_id: u64,
        job: impl FnOnce() -> Result<Option<String>, String> + Send + 'static,
    ) {
        self.run(request_id, move || {
            job().map(|data_uri| EngineToUi::InteractReply {
                request_id,
                data_uri,
            })
        });
    }

    fn reply(writer: &Weak<FrameWriter>, request_id: u64, result: Result<EngineToUi, String>) {
        let Some(writer) = writer.upgrade().filter(|_| request_id != 0) else {
            return;
        };
        let _ = writer.send(&result.unwrap_or_else(|message| EngineToUi::Error {
            request_id,
            message,
        }));
    }
}

/// Ends, dropping the channel, on EOF or on any malformed request.
fn read_requests(mut stream: Box<dyn EngineStream + Send>, requests: SyncSender<UiToEngine>) {
    if stream.set_read_timeout(None).is_err() {
        return;
    }
    let mut reader = FrameReader::for_engine();
    while let Ok(Some(frame)) = reader.read(&mut stream) {
        let Ok(request) = frame.decode() else { return };
        if requests.send(request).is_err() {
            return;
        }
    }
}

const PAGE_CLOSED: &str = "the page is not open any more";

fn run_loop(
    writer: &FrameWriter,
    browser: &Jobs,
    background: &Jobs,
    requests: &Receiver<UiToEngine>,
    backend: &mut ObsBackendRuntime,
) -> std::io::Result<()> {
    // An absolute deadline: requests delay a frame, they never cancel it.
    let mut next_preview = Instant::now() + backend.preview_interval;
    let mut pending: Option<(Instant, PendingSceneFrame)> = None;
    let mut next_levels = Instant::now() + LEVELS_INTERVAL;
    let mut next_media = Instant::now() + MEDIA_INTERVAL;
    let mut next_stats = Instant::now() + STATS_INTERVAL;
    let mut next_reap = Instant::now() + BROWSER_REAP_INTERVAL;
    while !STOP_REQUESTED.load(Ordering::Acquire) {
        backend.autosave_if_due();
        if backend.poll_outputs() {
            if let Ok(snapshot) = backend.snapshot() {
                writer.send(&EngineToUi::StateChanged(snapshot))?;
            }
        }
        if Instant::now() >= next_reap {
            browser_interact::reap_idle();
            next_reap = Instant::now() + BROWSER_REAP_INTERVAL;
        }
        if Instant::now() >= next_stats {
            backend.log_stats();
            next_stats = Instant::now() + STATS_INTERVAL;
        }
        if Instant::now() >= next_levels {
            let changed = backend.changed_levels();
            if !changed.is_empty() && !writer.congested() {
                writer.send(&EngineToUi::AudioLevels(changed))?;
            }
            next_levels = Instant::now() + LEVELS_INTERVAL;
        }
        if Instant::now() >= next_media {
            if let Some(media) = backend.changed_media() {
                if !writer.congested() {
                    writer.send(&EngineToUi::MediaStates(media))?;
                }
            }
            next_media = Instant::now() + MEDIA_INTERVAL;
        }
        // Reading a frame shortly after staging it spares waiting for the GPU
        // with the graphics lock held, which would delay the output's frames.
        if pending
            .as_ref()
            .is_some_and(|(ready, _)| Instant::now() >= *ready)
        {
            if let Some((_, frame)) = pending.take() {
                if let Ok(frame) =
                    crate::runtime::preview::finish_scene_frame(&mut backend.runtime, frame)
                {
                    // Refusals (oversized canvas, closing connection) only cost
                    // this frame.
                    let _ = writer.push_preview(frame as Arc<dyn PreviewPixels>);
                }
            }
        }
        // A changed interval takes effect at once instead of after the old one.
        let interval = match crate::runtime::preview::transitioning(&backend.runtime) {
            true => backend.preview_interval.min(TRANSITION_INTERVAL),
            false => backend.preview_interval,
        };
        next_preview = next_preview.min(Instant::now() + interval);
        let due = pending
            .as_ref()
            .map_or(next_preview, |(ready, _)| *ready)
            .min(next_levels)
            .min(next_media);
        let wait = due.saturating_duration_since(Instant::now());
        if !wait.is_zero() {
            match requests.recv_timeout(wait) {
                Ok(request) => {
                    if !apply_request(writer, browser, background, backend, request)? {
                        return Ok(());
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            }
            continue;
        }
        if pending.is_none() && Instant::now() >= next_preview {
            // A client that has not taken the previous frame gets no new one.
            if backend.runtime.initialized && !writer.preview_pending() {
                let size = backend.preview_size;
                pending = crate::runtime::preview::begin_scene_frame(&mut backend.runtime, size)
                    .ok()
                    .map(|frame| (Instant::now() + READBACK_DELAY, frame));
            }
            next_preview += interval;
            let now = Instant::now();
            if next_preview <= now {
                // Behind schedule: skip the missed frames instead of bursting,
                // and leave time for requests between two slow captures.
                next_preview = now + interval;
            }
        }
    }
    Ok(())
}

/// Applies one request; `Ok(false)` when the serve loop should stop, `Err`
/// when the client can no longer be answered.
fn apply_request(
    writer: &FrameWriter,
    browser: &Jobs,
    background: &Jobs,
    backend: &mut ObsBackendRuntime,
    request: UiToEngine,
) -> std::io::Result<bool> {
    match request {
        UiToEngine::Shutdown { request_id } => {
            let _ = backend.shutdown();
            writer.send(&EngineToUi::ShutdownComplete { request_id })?;
            return Ok(false);
        }
        UiToEngine::Command {
            request_id,
            command,
        } => {
            let result = backend.execute(command).map_err(error_message);
            writer.send(&EngineToUi::CommandResult { request_id, result })?;
        }
        UiToEngine::RequestSnapshot { request_id } => {
            let reply = match backend.snapshot() {
                Ok(snapshot) => EngineToUi::SnapshotData {
                    request_id,
                    snapshot,
                },
                Err(error) => error_to_reply(request_id, error),
            };
            writer.send(&reply)?;
        }
        UiToEngine::SetPreviewSize {
            width,
            height,
            interval_ms,
        } => {
            backend.preview_size = (width, height);
            let interval =
                interval_ms.clamp(*PREVIEW_INTERVAL_MS.start(), *PREVIEW_INTERVAL_MS.end());
            backend.preview_interval = Duration::from_millis(interval.into());
        }
        UiToEngine::PreviewFrameOnce {
            request_id,
            source_id,
            max_size,
        } => {
            let frame = {
                // Without a limit a scene would be captured at canvas size,
                // which an 8K canvas makes too large to send.
                let limit = max_size.unwrap_or(backend.preview_size);
                backend.capture_preview_frame(source_id.as_deref(), Some(limit))
            }
            .ok();
            // A frame the protocol cannot carry is reported, not sent: it
            // must not cost the connection.
            let sent = frame.is_some_and(|frame| writer.reply_preview(request_id, frame).is_ok());
            if !sent {
                writer.send(&EngineToUi::PreviewUnavailable { request_id })?;
            }
        }
        UiToEngine::InteractOpen {
            request_id,
            source_id,
        } if browser_native::available() => {
            let opened = browser_native::Page::open(&backend.runtime, &source_id);
            let opened = opened.map(|page| backend.pages.insert(source_id, page));
            browser.interact(request_id, move || opened.map(|_| None));
        }
        UiToEngine::InteractOpen {
            request_id,
            source_id,
        } => match backend.interact_open_job(&source_id) {
            Ok(open) => browser.interact(request_id, move || {
                open()?;
                browser_interact::reset_shown(&source_id);
                Ok(None)
            }),
            Err(error) => writer.send(&error_to_reply(request_id, error))?,
        },
        UiToEngine::InteractFrame {
            request_id,
            source_id,
        } if browser_native::available() => {
            let frame = match backend.pages.get_mut(&source_id) {
                Some(page) => page.frame(&mut backend.runtime),
                None => Err(PAGE_CLOSED.into()),
            };
            let answer = match frame {
                Ok(Some(frame)) => match writer.reply_preview(request_id, frame) {
                    Ok(()) => return Ok(true),
                    Err(error) => Err(format!("The page cannot be shown: {error}")),
                },
                Ok(None) => Ok(None),
                Err(error) => Err(error),
            };
            browser.interact(request_id, move || answer);
        }
        UiToEngine::InteractFrame {
            request_id,
            source_id,
        } => browser.interact(request_id, move || {
            use base64::Engine as _;
            Ok(browser_interact::changed_frame_png(&source_id)?.map(|png| {
                format!(
                    "data:image/png;base64,{}",
                    base64::engine::general_purpose::STANDARD.encode(png)
                )
            }))
        }),
        UiToEngine::InteractMouse {
            request_id,
            source_id,
            kind,
            x,
            y,
            button,
            buttons,
            click_count,
            delta_x,
            delta_y,
        } if browser_native::available() => {
            let sent = backend.pages.get(&source_id).ok_or(PAGE_CLOSED.into());
            let sent = sent.and_then(|page| {
                let wheel = (delta_x, delta_y);
                page.mouse(&kind, (x, y), &button, buttons, click_count, wheel)
            });
            browser.interact(request_id, move || sent.map(|()| None));
        }
        UiToEngine::InteractMouse {
            request_id,
            source_id,
            kind,
            x,
            y,
            button,
            buttons,
            click_count,
            delta_x,
            delta_y,
        } => browser.interact(request_id, move || {
            browser_interact::dispatch_mouse(
                &source_id,
                &kind,
                x,
                y,
                &button,
                buttons,
                click_count,
                delta_x,
                delta_y,
            )
            .map(|()| None)
        }),
        UiToEngine::InteractKey {
            request_id,
            source_id,
            kind,
            key,
            code,
            key_code,
            text,
        } => {
            if browser_native::available() {
                let sent = backend.pages.get(&source_id).ok_or(PAGE_CLOSED.into());
                let sent = sent.and_then(|page| page.key(&kind, &key, &text));
                browser.interact(request_id, move || sent.map(|()| None));
            } else {
                browser.interact(request_id, move || {
                    browser_interact::dispatch_key(&source_id, &kind, &key, &code, key_code, &text)
                        .map(|()| None)
                });
            }
        }
        UiToEngine::InteractState {
            request_id,
            source_id,
        } => {
            let state = if browser_native::available() {
                let page = backend.pages.get(&source_id).ok_or(PAGE_CLOSED.into());
                page.and_then(|page| page.state())
            } else {
                Ok(browser_interact::page_state())
            };
            browser.run(request_id, move || {
                state.map(|state| EngineToUi::InteractStateData { request_id, state })
            });
        }
        UiToEngine::InteractNavigate {
            request_id,
            source_id,
            forward,
        } => {
            if browser_native::available() {
                let page = backend.pages.get(&source_id).ok_or(PAGE_CLOSED.into());
                let sent = page.and_then(|page| page.navigate(forward));
                browser.interact(request_id, move || sent.map(|()| None));
            } else {
                browser.interact(request_id, move || {
                    browser_interact::go(&source_id, forward).map(|()| None)
                });
            }
        }
        UiToEngine::InteractReapply {
            request_id,
            source_id,
        } if browser_native::available() => {
            let sent = backend.pages.get(&source_id).ok_or(PAGE_CLOSED.into());
            let sent = sent.and_then(|page| page.reload());
            browser.interact(request_id, move || sent.map(|()| None));
        }
        UiToEngine::InteractReapply {
            request_id,
            source_id,
        } => browser.interact(request_id, move || {
            browser_interact::reapply_code(&source_id).map(|()| None)
        }),
        UiToEngine::InteractClose { source_id } if browser_native::available() => {
            backend.pages.remove(&source_id);
        }
        UiToEngine::InteractClose { source_id } => browser.interact(0, move || {
            // A visible source keeps rendering from the same page.
            if !crate::sources::browser::renders_from_session(&source_id) {
                browser_interact::close_session(&source_id);
            }
            Ok(None)
        }),
        UiToEngine::StreamKey { request_id } => {
            let key = crate::settings::core::settings_get()
                .map(|settings| settings.stream_key)
                .unwrap_or_default();
            writer.send(&EngineToUi::StreamKeyData { request_id, key })?;
        }
        UiToEngine::DebugLogHistory { request_id } => {
            let entries = crate::logging::debug::get_debug_log_entries()
                .into_iter()
                .map(|event| revo_core::ipc::DebugLogEntry {
                    timestamp_ms: event.timestamp_ms,
                    action: event.action,
                    detail_json: event
                        .detail
                        .as_ref()
                        .map(serde_json::to_string)
                        .transpose()
                        .ok()
                        .flatten(),
                })
                .collect();
            writer.send(&EngineToUi::DebugLogHistoryData {
                request_id,
                entries,
            })?;
        }
        UiToEngine::DebugLogClear { request_id } => {
            crate::logging::debug::clear_debug_log_entries();
            writer.send(&EngineToUi::DebugLogCleared { request_id })?;
        }
        UiToEngine::SourceFilters { request_id, id } => {
            // An error is not an empty list: the editor would save it back.
            let reply = match crate::sources::source_ops::get_source_filters(&backend.runtime, id) {
                Ok(filters) => EngineToUi::SourceFiltersData {
                    request_id,
                    filters,
                },
                Err(message) => EngineToUi::Error {
                    request_id,
                    message,
                },
            };
            writer.send(&reply)?;
        }
        UiToEngine::TemplateExport {
            request_id,
            scenes,
            sources,
        } => {
            let exported = crate::scenes::templates::export(&backend.runtime, &scenes, &sources);
            let reply = match exported {
                Ok(template) => EngineToUi::TemplateData {
                    request_id,
                    template,
                },
                Err(message) => EngineToUi::Error {
                    request_id,
                    message,
                },
            };
            // One too large to send is reported; it must not cost the
            // connection.
            if writer.send(&reply).is_err() {
                writer.send(&EngineToUi::Error {
                    request_id,
                    message: "the template is too large".into(),
                })?;
            }
        }
        UiToEngine::TemplateCheck { request_id, .. } if !backend.runtime.initialized => {
            writer.send(&EngineToUi::Error {
                request_id,
                message: "OBS is not running. Start it first.".into(),
            })?;
        }
        UiToEngine::TemplateCheck { request_id, types } => {
            let directory = crate::settings::core::runtime_data_dir()
                .map(|dir| dir.join("templates").to_string_lossy().into_owned())
                .unwrap_or_default();
            writer.send(&EngineToUi::TemplateTypes {
                request_id,
                available: crate::scenes::templates::types_available(&types),
                directory,
            })?;
        }
        UiToEngine::ExistingSources {
            request_id,
            source_type,
        } => {
            let sources =
                crate::sources::source_ops::list_reusable_sources(&backend.runtime, source_type)
                    .unwrap_or_default();
            writer.send(&EngineToUi::ExistingSourcesData {
                request_id,
                sources,
            })?;
        }
        UiToEngine::SourceSettings {
            request_id,
            id,
            draft,
        } => {
            let settings =
                crate::sources::source_ops::get_source_settings(&backend.runtime, id, &draft)
                    .ok()
                    .and_then(|value| serde_json::from_value(value).ok());
            writer.send(&EngineToUi::SourceSettingsData {
                request_id,
                settings,
            })?;
        }
        UiToEngine::FilterSettings {
            request_id,
            source_id,
            filter_name,
            kind,
            draft,
        } => {
            let settings = crate::sources::source_ops::get_filter_settings(
                &backend.runtime,
                source_id,
                filter_name,
                kind,
                &draft,
            )
            .ok()
            .and_then(|value| serde_json::from_value(value).ok());
            writer.send(&EngineToUi::FilterSettingsData {
                request_id,
                settings,
            })?;
        }
        UiToEngine::SystemFonts { request_id } => background.run(request_id, move || {
            let fonts = crate::sources::fonts::list_system_fonts().unwrap_or_default();
            Ok(EngineToUi::SystemFontsData { request_id, fonts })
        }),
        UiToEngine::SourceDevices {
            request_id,
            source_type,
        } => background.run(request_id, move || {
            let devices = crate::sources::device_catalog::list_device_catalog(&source_type)
                .unwrap_or_default();
            Ok(EngineToUi::SourceDevicesData {
                request_id,
                devices,
            })
        }),
    }
    Ok(true)
}

/// Correlates a request failure back to the client.
fn error_to_reply(request_id: u64, error: BackendError) -> EngineToUi {
    EngineToUi::Error {
        request_id,
        message: error_message(error),
    }
}

/// Runtime failures carry their message, queue/protocol failures their display
/// form.
fn error_message(error: BackendError) -> String {
    match error {
        BackendError::Runtime(message) => message,
        other => other.to_string(),
    }
}

impl PreviewPixels for CapturedPreviewFrame {
    fn dimensions(&self) -> (u32, u32) {
        (self.width(), self.height())
    }

    fn pixels(&self) -> &[u8] {
        CapturedPreviewFrame::pixels(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use revo_core::ipc::encode_frame;
    use revo_core::service::BackendCommand;
    use revo_core::transport::test_pair;
    use revo_core::wire::WireFrame;
    use std::io::Write;

    type Stream = Box<dyn EngineStream + Send>;

    struct Client {
        stream: Stream,
        reader: FrameReader,
        worker: std::thread::JoinHandle<()>,
    }

    impl Client {
        /// Connects to a served backend and consumes the boot snapshot.
        fn connect() -> Self {
            let (mut stream, server) = test_pair().expect("engine transport pair");
            let worker = std::thread::spawn(move || {
                let mut backend =
                    ObsBackendRuntime::new(None, Box::new(crate::obs_service::NativeObsPlatform));
                serve_connection(server, &mut backend);
            });
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut client = Self {
                stream,
                reader: FrameReader::for_client(),
                worker,
            };
            match client.read() {
                EngineToUi::Snapshot(snapshot) => assert!(!snapshot.obs_running),
                other => panic!("expected boot snapshot, got {other:?}"),
            }
            client
        }

        fn send(&mut self, request: &UiToEngine) {
            let frame = encode_frame(request).unwrap();
            self.stream.write_all(&frame).unwrap();
        }

        fn read(&mut self) -> EngineToUi {
            match self.reader.read(&mut self.stream).expect("engine message") {
                Some(WireFrame::Control(bytes)) => WireFrame::Control(bytes).decode().unwrap(),
                other => panic!("expected a control frame, got {other:?}"),
            }
        }

        fn shut_down(mut self) {
            self.send(&UiToEngine::Shutdown { request_id: 99 });
            assert_eq!(self.read(), EngineToUi::ShutdownComplete { request_id: 99 });
            assert!(self.reader.read(&mut self.stream).unwrap().is_none());
            self.worker.join().expect("serve loop exits cleanly");
        }
    }

    #[test]
    fn requests_are_answered_with_their_own_ids() {
        let mut client = Client::connect();
        client.send(&UiToEngine::Command {
            request_id: 1,
            command: BackendCommand::SetStudioMode(true),
        });
        client.send(&UiToEngine::RequestSnapshot { request_id: 2 });
        client.send(&UiToEngine::PreviewFrameOnce {
            request_id: 3,
            source_id: None,
            max_size: None,
        });
        assert_eq!(
            client.read(),
            EngineToUi::CommandResult {
                request_id: 1,
                result: Ok(())
            }
        );
        match client.read() {
            EngineToUi::SnapshotData {
                request_id: 2,
                snapshot,
            } => assert!(snapshot.studio_mode),
            other => panic!("expected snapshot, got {other:?}"),
        }
        // The engine is offline, so there is no frame to return.
        assert_eq!(
            client.read(),
            EngineToUi::PreviewUnavailable { request_id: 3 }
        );
        client.shut_down();
    }

    #[test]
    fn failed_commands_report_their_error() {
        let mut client = Client::connect();
        client.send(&UiToEngine::Command {
            request_id: 5,
            command: BackendCommand::RefreshSelectOptions,
        });
        match client.read() {
            EngineToUi::CommandResult {
                request_id: 5,
                result: Err(message),
            } => assert!(message.contains("not initialized"), "{message}"),
            other => panic!("expected failure, got {other:?}"),
        }
        client.shut_down();
    }

    #[test]
    fn a_request_slower_than_the_preview_interval_still_arrives() {
        let mut client = Client::connect();
        let frame = encode_frame(&UiToEngine::RequestSnapshot { request_id: 7 }).unwrap();
        let (first, rest) = frame.split_at(2);
        let (second, third) = rest.split_at(5);
        for part in [first, second, third] {
            client.stream.write_all(part).unwrap();
            std::thread::sleep(Duration::from_millis(
                crate::obs_service::PREVIEW_CAPTURE_INTERVAL_MS + 50,
            ));
        }
        assert_eq!(client.read().request_id(), Some(7));
        client.shut_down();
    }

    #[test]
    fn malformed_and_oversized_requests_end_the_session() {
        for bytes in [
            u32::MAX.to_le_bytes().to_vec(),
            encode_frame(&"NoSuchRequest").unwrap(),
        ] {
            let mut client = Client::connect();
            client.stream.write_all(&bytes).unwrap();
            assert!(client.reader.read(&mut client.stream).unwrap().is_none());
            client.worker.join().expect("serve loop exits cleanly");
        }
    }

    #[test]
    fn a_client_that_never_reads_cannot_block_command_processing() {
        let mut client = Client::connect();
        for request_id in 1..=20_000 {
            client.send(&UiToEngine::PreviewFrameOnce {
                request_id,
                source_id: Some("missing".into()),
                max_size: None,
            });
        }
        for request_id in 1..=20_000 {
            assert_eq!(client.read(), EngineToUi::PreviewUnavailable { request_id });
        }
        client.shut_down();
    }

    #[test]
    fn a_hung_browser_job_delays_neither_other_replies_nor_shutdown() {
        let (near, mut far) = test_pair().unwrap();
        let writer = Arc::new(FrameWriter::spawn(near).unwrap());
        let browser = Jobs::spawn("test", &writer).unwrap();
        let (release, hang) = sync_channel::<()>(0);
        browser.interact(1, move || {
            let _ = hang.recv();
            Ok(None)
        });
        for request_id in 2..=(JOB_QUEUE as u64 + 10) {
            browser.interact(request_id, || Ok(None));
        }
        writer
            .send(&EngineToUi::DebugLogCleared { request_id: 500 })
            .unwrap();
        // Dropping the writer flushes it without waiting for the hung job.
        drop(writer);
        let mut reader = FrameReader::for_client();
        let mut ids = Vec::new();
        while let Some(frame) = reader.read(&mut far).unwrap() {
            ids.push(frame.decode::<EngineToUi>().unwrap().request_id().unwrap());
        }
        assert!(ids.contains(&500), "{ids:?}");
        // Which ones are refused depends on when the thread took the first job.
        let refused = |id: &u64| (2..=JOB_QUEUE as u64 + 10).contains(id);
        assert!(ids.iter().any(refused), "busy reply");
        assert!(!ids.contains(&1));
        drop(release);
    }

    #[test]
    fn debug_log_requests_are_correlated() {
        let _registry = crate::logging::debug::REGISTRY_TESTS
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut client = Client::connect();
        client.send(&UiToEngine::DebugLogHistory { request_id: 5 });
        // The registry is process-global and other tests may have written
        // rows, so only the correlation contract is asserted here.
        assert!(matches!(
            client.read(),
            EngineToUi::DebugLogHistoryData { request_id: 5, .. }
        ));
        client.send(&UiToEngine::DebugLogClear { request_id: 6 });
        assert_eq!(client.read(), EngineToUi::DebugLogCleared { request_id: 6 });
        client.shut_down();
    }
}
