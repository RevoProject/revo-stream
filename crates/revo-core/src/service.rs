//! Typed, bounded backend service boundary.

use serde::{Deserialize, Serialize};
use std::{
    any::Any,
    error::Error,
    fmt,
    sync::{
        mpsc::{self, Receiver, SyncSender, TrySendError},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MoveDirection {
    Up,
    Down,
    Top,
    Bottom,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum BackendCommand {
    SetStudioMode(bool),
    SetRealtimeRefresh(bool),
    /// Re-read the live Settings catalogs (encoders/devices) from libobs and
    /// the audio system; the engine pushes a fresh snapshot afterwards so
    /// open dropdowns upgrade without a restart (plan §6–8).
    RefreshSelectOptions,
    StartObs,
    StopObs,
    StartRecording,
    StopRecording,
    SetRecordingPaused(bool),
    /// Continues the running recording in a new file.
    SplitRecording,
    /// Marks the current moment in the running recording.
    AddRecordingChapter,
    /// Opens the developer tools for the page of a browser source.
    OpenDevTools(String),
    /// Keeps the last seconds in memory, to be written by `SaveReplay`.
    StartReplay,
    StopReplay,
    SaveReplay,
    StartVirtualCamera,
    StopVirtualCamera,
    /// Replaces the data with that of an older version found in this folder.
    /// The engine only notes it; the client then has to replace the engine.
    MigrateData {
        from: String,
    },
    /// Leaves the data of the older version alone.
    DeclineMigration,
    /// Saves a picture of a scene, or of what viewers see.
    TakeScreenshot {
        scene: Option<String>,
    },
    StartStreaming,
    StopStreaming,
    ForcePreviewResolution,
    SelectScene(String),
    RenameScene {
        from: String,
        to: String,
    },
    ReorderScene {
        name: String,
        to_index: usize,
    },
    SetSceneLock {
        name: String,
        locked: bool,
    },
    RemoveScene(String),
    AddScene(String),
    /// Undoes `RemoveScene`: the scene comes back with its sources.
    RestoreScene(String),
    /// A scene with the same sources as another, placed after it.
    DuplicateScene {
        from: String,
        to: String,
    },
    /// Adds the filters of the source named `from` to those of an item.
    PasteFilters {
        from: String,
        to: String,
    },
    /// Every microphone: that of the settings and those in scenes.
    SetMicrophonesMuted(bool),
    AddSource {
        name: String,
        source_type: String,
        /// Settings the new source starts with, such as the file of an image.
        #[serde(default)]
        params: std::collections::HashMap<String, String>,
    },
    /// Shows a source that exists already in the current scene as well.
    AddExistingSource(String),
    /// Shows another scene in the current one.
    AddSceneAsSource(String),
    SelectSource(String),
    ToggleSourceVisibility(String),
    /// Shows or hides every source of the current scene, or of all scenes.
    SetSourcesVisible {
        visible: bool,
        all_scenes: bool,
    },
    ToggleSourceLock(String),
    MoveSource {
        id: String,
        direction: MoveDirection,
    },
    /// Moves a source to an index of the list, which starts with the lowest one.
    ReorderSource {
        id: String,
        to_index: usize,
    },
    RemoveSource(String),
    /// Update one source's name and/or settings params (Svelte parity:
    /// `obs_update_source`) — powers the quick actions (Edit text, Change
    /// color) and the source editor's General tab.
    UpdateSource {
        update: crate::models::SourceUpdate,
    },
    /// Replace one source's filter list (Svelte `obs_set_source_filters`
    /// parity) — the editor's Filters tab reconciles add/update/remove.
    SetSourceFilters {
        id: String,
        filters: Vec<crate::models::SourceFilterItem>,
    },
    /// Plays, pauses or seeks a media source.
    ControlMedia {
        id: String,
        action: MediaAction,
    },
    SetSourceVolume {
        id: String,
        percent: f64,
    },
    SetSourceMuted {
        id: String,
        muted: bool,
    },
    SetSourceVolumeLocked {
        id: String,
        locked: bool,
    },
    /// The transition between scenes; what the parameters mean depends on the
    /// kind.
    SetTransition {
        kind: String,
        duration_ms: u32,
        params: std::collections::BTreeMap<String, String>,
        /// Name of the profile it comes from, if it does.
        profile: String,
    },
    SetTransitionProfiles(Vec<crate::models::TransitionProfile>),
    /// Studio-mode transition controls (plan §19.2): take the preview scene to
    /// program with an immediate cut.
    StudioCut {
        scene: String,
    },
    /// Take the preview scene to program with a forced fade of `duration_ms`
    /// (the field default is 300; it does not rewrite the transition's own
    /// saved duration).
    StudioFade {
        scene: String,
        duration_ms: u32,
    },
    /// Take the preview scene to program with the configured program
    /// transition, optionally re-timed by `duration_ms`.
    StudioTransition {
        scene: String,
        duration_ms: u32,
    },
    SetSourceTransform {
        id: String,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        rotation: i32,
        /// `None` leaves it as it is.
        crop: Option<crate::planner::Crop>,
    },
    SaveSettings {
        settings: crate::models::AppSettings,
    },
    SetPluginProfile {
        profile_name: String,
        modules: Vec<String>,
    },
    SetActivePluginProfile(String),
    /// Export all scenes to a RevoStream collection JSON file at `path`.
    ExportRevoSceneCollection {
        path: String,
    },
    /// Import scenes from a RevoStream collection JSON file at `path`.
    ImportRevoSceneCollection {
        path: String,
    },
    /// Export all scenes as an OBS scene collection JSON file at `path`.
    ExportObsSceneCollection {
        path: String,
    },
    /// Import scenes from an OBS scene collection JSON file at `path`.
    ImportObsSceneCollection {
        path: String,
    },
    /// Adds scenes and sources; their files are in place already.
    ImportTemplate(Box<crate::template::Template>),
    /// Installs a `.revotheme` file.
    ImportTheme {
        path: String,
    },
    RemoveTheme(String),
    /// Export the active OBS profile to a JSON file at `path` (plan §11.2).
    ExportProfile {
        path: String,
        /// Includes the stream key, which profiles leave out otherwise.
        #[serde(default)]
        include_stream_key: bool,
    },
    /// Import an OBS profile from a JSON file at `path` (plan §11.2).
    ImportProfile {
        path: String,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlacedSource {
    pub id: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub rotation: i32,
    /// Size of the source itself, before scaling.
    #[serde(default)]
    pub base: (i32, i32),
    /// `width` and `height` include what this hides.
    #[serde(default)]
    pub crop: crate::planner::Crop,
    /// Which point of the item `x` and `y` are, in halves of its size: (0, 0)
    /// is its top-left corner, (1, 1) its center.
    #[serde(default)]
    pub anchor: (i32, i32),
}

/// Per-source state lifted out of the real backend for snapshot consumers
/// that need names and media flags beyond the bare source id list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceSnapshotItem {
    pub id: String,
    pub name: String,
    pub source_type: String,
    pub visible: bool,
    pub audio_capable: bool,
}

/// A meter's level on each side, in percent of its range.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StereoLevel {
    pub left: u32,
    pub right: u32,
}

/// Where a media source is in what it plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MediaState {
    Playing,
    Paused,
    /// Opening or buffering.
    Loading,
    Stopped,
    Ended,
    Error,
}

/// The playback of one media source (a video or audio file, a slideshow).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaStatus {
    pub id: String,
    pub state: MediaState,
    pub time_ms: u64,
    /// 0 when the length is not known, as with a stream.
    pub duration_ms: u64,
}

/// What can be done to a media source.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MediaAction {
    Play,
    Pause,
    Restart,
    Stop,
    Next,
    Previous,
    /// To this many milliseconds from the start.
    Seek(u64),
}

/// One labelled selectable value shared by every `BackendSnapshot` option
/// catalog (encoders, formats, devices, resolutions, FPS). Mirrors
/// `models::SelectOption` with the full derive set needed for snapshot
/// transport (plan §6–8).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SnapshotOption {
    pub value: String,
    pub label: String,
}

impl From<&crate::models::SelectOption> for SnapshotOption {
    fn from(option: &crate::models::SelectOption) -> Self {
        Self {
            value: option.value.clone(),
            label: option.label.clone(),
        }
    }
}

/// The full Settings option catalog published by the engine: encoder ids
/// with libobs display names, container formats, sample rates, resolutions
/// and FPS values, plus the selectable audio devices.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct SnapshotSelectOptions {
    pub streaming_audio_encoders: Vec<SnapshotOption>,
    pub streaming_video_encoders: Vec<SnapshotOption>,
    pub recording_audio_encoders: Vec<SnapshotOption>,
    pub recording_video_encoders: Vec<SnapshotOption>,
    pub recording_formats: Vec<SnapshotOption>,
    pub audio_sample_rates: Vec<SnapshotOption>,
    pub audio_channels: Vec<SnapshotOption>,
    pub video_resolutions: Vec<SnapshotOption>,
    pub video_downscale_filters: Vec<SnapshotOption>,
    pub video_common_fps: Vec<SnapshotOption>,
    pub audio_output_devices: Vec<SnapshotOption>,
    pub audio_input_devices: Vec<SnapshotOption>,
}

impl SnapshotSelectOptions {
    /// Maps the engine-side `ObsSettingsSelectOptions` payload plus the live
    /// audio device lists into the transport shape.
    pub fn from_parts(
        options: &crate::models::ObsSettingsSelectOptions,
        output_devices: &[crate::models::AudioDevice],
        input_devices: &[crate::models::AudioDevice],
    ) -> Self {
        let map = |list: &Vec<crate::models::SelectOption>| {
            list.iter().map(SnapshotOption::from).collect::<Vec<_>>()
        };
        Self {
            streaming_audio_encoders: map(&options.streaming_audio_encoders),
            streaming_video_encoders: map(&options.streaming_video_encoders),
            recording_audio_encoders: map(&options.recording_audio_encoders),
            recording_video_encoders: map(&options.recording_video_encoders),
            recording_formats: map(&options.recording_formats),
            audio_sample_rates: map(&options.audio_sample_rates),
            audio_channels: map(&options.audio_channels),
            video_resolutions: map(&options.video_resolutions),
            video_downscale_filters: map(&options.video_downscale_filters),
            video_common_fps: map(&options.video_common_fps),
            audio_output_devices: output_devices
                .iter()
                .map(|device| SnapshotOption {
                    value: device.id.clone(),
                    label: device.name.clone(),
                })
                .collect(),
            audio_input_devices: input_devices
                .iter()
                .map(|device| SnapshotOption {
                    value: device.id.clone(),
                    label: device.name.clone(),
                })
                .collect(),
        }
    }
}

/// What a recording or streaming output is doing.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum OutputState {
    #[default]
    Idle,
    /// Started, not delivering yet (for a stream: connecting).
    Starting,
    Active,
    /// The connection dropped and libobs is retrying.
    Reconnecting,
    /// Ended on its own, with the reason; kept until the next start.
    Failed(String),
}

impl OutputState {
    /// Whether there is something to stop.
    pub fn is_running(&self) -> bool {
        matches!(self, Self::Starting | Self::Active | Self::Reconnecting)
    }
}

/// Performance counters since OBS started.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineStats {
    pub uptime_s: u64,
    pub rendered_frames: u64,
    /// Rendered too late: the GPU is overloaded.
    pub lagged_frames: u64,
    pub encoded_frames: u64,
    /// Not encoded in time: the encoder is overloaded.
    pub skipped_frames: u64,
    /// Not sent in time: the connection is too slow.
    pub stream_dropped: u64,
    pub stream_bytes: u64,
    pub record_bytes: u64,
}

impl EngineStats {
    /// One line for people.
    pub fn summary(&self) -> String {
        let share = |part: u64, whole: u64| match whole {
            0 => 0.0,
            whole => part as f64 / whole as f64 * 100.0,
        };
        format!(
            "render lag {:.1}% · encoder skips {:.1}% · network drops {}",
            share(self.lagged_frames, self.rendered_frames),
            share(self.skipped_frames, self.encoded_frames),
            self.stream_dropped
        )
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BackendSnapshot {
    pub obs_running: bool,
    pub recording: bool,
    pub streaming: bool,
    /// Detail behind `recording` and `streaming`.
    #[serde(default)]
    pub record_state: OutputState,
    #[serde(default)]
    pub recording_paused: bool,
    /// The file of the last recording that has ended.
    #[serde(default)]
    pub recorded_file: Option<String>,
    #[serde(default)]
    pub replay_state: OutputState,
    #[serde(default)]
    pub virtual_camera: OutputState,
    #[serde(default)]
    pub data_migration: Option<DataMigration>,
    /// Grow with each failure, so that the same one twice is noticed.
    #[serde(default)]
    pub record_failures: u32,
    #[serde(default)]
    pub stream_failures: u32,
    #[serde(default)]
    pub stream_state: OutputState,
    pub studio_mode: bool,
    pub realtime_refresh: bool,
    pub preview_resolution_requests: u64,
    pub selected_scene: Option<String>,
    pub selected_source: Option<String>,
    pub scenes: Vec<String>,
    pub locked_scenes: Vec<String>,
    pub sources: Vec<String>,
    pub source_items: Vec<SourceSnapshotItem>,
    pub visible_sources: Vec<String>,
    pub locked_sources: Vec<String>,
    pub source_volumes: Vec<(String, u32)>,
    pub muted_sources: Vec<String>,
    /// Whether every microphone is muted; `None` without one.
    #[serde(default)]
    pub mic_muted: Option<bool>,
    #[serde(default)]
    pub audio_options: Vec<(String, AudioOptions)>,
    pub volume_locked_sources: Vec<String>,
    pub transition_kind: Option<String>,
    #[serde(default)]
    pub themes: Vec<crate::models::ThemePackage>,
    /// How many themes were imported, and the id of the last one.
    #[serde(default)]
    pub imported_theme: (u32, String),
    /// How many templates were imported, and what came of the last one.
    #[serde(default)]
    pub imported_template: (u32, String),
    pub transition_duration_ms: u32,
    #[serde(default)]
    pub transition_params: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub transition_profiles: Vec<crate::models::TransitionProfile>,
    /// The profile in use; empty for none.
    #[serde(default)]
    pub transition_profile: String,
    pub source_transforms: Vec<PlacedSource>,
    pub audio_levels: Vec<(String, StereoLevel)>,
    pub last_error: Option<String>,
    /// Outcome of the last import or export.
    #[serde(default)]
    pub notice: Notice,
    /// Persisted application settings as most recently loaded/saved by the
    /// runtime. `None` while the runtime has not read settings yet.
    pub settings: Option<crate::models::AppSettings>,
    /// Plugin modules discovered by the backend, in report order.
    pub plugins: Vec<crate::models::PluginInfo>,
    /// Available plugin profile names (file-backed profiles).
    pub plugin_profiles: Vec<String>,
    /// Name of the currently applied plugin profile.
    pub active_plugin_profile: Option<String>,
    /// Enabled plugin modules of the currently applied profile.
    pub enabled_plugin_modules: Vec<String>,
    /// Saved plugin profiles with their module enablement (profile tabs).
    pub plugin_profile_states: Vec<crate::models::PluginProfileState>,
    /// Source types the engine can create (add-source modal tiles); empty
    /// while libobs is not running.
    pub available_source_types: Vec<crate::models::SourceTypeItem>,
    /// Settings option catalog (encoders/formats/devices/resolutions/FPS)
    /// published by the engine; `None` until the engine supplies one
    /// (plan §6–8). The UI falls back to its static const lists then.
    pub select_options: Option<SnapshotSelectOptions>,
    #[serde(default)]
    pub stats: Option<EngineStats>,
    /// Playback of the sources that have any.
    #[serde(default)]
    pub media: Vec<MediaStatus>,
}

/// Shortest and longest delay of a sound, in milliseconds, as OBS has them.
pub const SYNC_RANGE_MS: (i32, i32) = (-950, 20_000);

/// What the mixer's advanced dialog changes on one source.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioOptions {
    /// 0 off, 1 only to the monitor, 2 to both.
    pub monitoring: u8,
    /// -100 (left) to 100 (right).
    pub balance_pan: i32,
    /// Tracks from 1.
    pub tracks: Vec<u8>,
    pub sync_ms: i32,
}

/// Data of an older version, kept in another place.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataMigration {
    pub from: String,
    /// The user has not said yet what to do with it.
    pub ask: bool,
}

/// Something to tell the user that is not a failure.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notice {
    /// Rises with every notice.
    pub count: u32,
    pub text: String,
    /// Part of the work was not done, so the status line is not enough.
    pub important: bool,
    /// The file it is about.
    #[serde(default)]
    pub file: Option<String>,
}

impl Default for BackendSnapshot {
    fn default() -> Self {
        Self {
            obs_running: false,
            recording: false,
            streaming: false,
            record_state: OutputState::Idle,
            recording_paused: false,
            recorded_file: None,
            replay_state: OutputState::Idle,
            virtual_camera: OutputState::Idle,
            data_migration: None,
            record_failures: 0,
            stream_failures: 0,
            stream_state: OutputState::Idle,
            studio_mode: false,
            realtime_refresh: true,
            preview_resolution_requests: 0,
            selected_scene: None,
            selected_source: None,
            scenes: Vec::new(),
            locked_scenes: Vec::new(),
            sources: Vec::new(),
            source_items: Vec::new(),
            visible_sources: Vec::new(),
            locked_sources: Vec::new(),
            source_volumes: Vec::new(),
            muted_sources: Vec::new(),
            mic_muted: None,
            audio_options: Vec::new(),
            volume_locked_sources: Vec::new(),
            transition_kind: Some("fade".into()),
            themes: Vec::new(),
            imported_theme: Default::default(),
            imported_template: Default::default(),
            transition_duration_ms: 300,
            transition_params: Default::default(),
            transition_profiles: Vec::new(),
            transition_profile: String::new(),
            source_transforms: Vec::new(),
            audio_levels: Vec::new(),
            last_error: None,
            notice: Notice::default(),
            settings: None,
            plugins: Vec::new(),
            plugin_profiles: Vec::new(),
            active_plugin_profile: None,
            enabled_plugin_modules: Vec::new(),
            plugin_profile_states: Vec::new(),
            available_source_types: Vec::new(),
            select_options: None,
            stats: None,
            media: Vec::new(),
        }
    }
}

pub fn clamp_volume_percent(percent: f64) -> u32 {
    if percent.is_finite() {
        percent.round().clamp(0.0, 200.0) as u32
    } else {
        100
    }
}

pub fn upsert_source_list(items: &mut Vec<String>, id: &str, present: bool) {
    if present && !items.iter().any(|item| item == id) {
        items.push(id.to_owned());
    } else if !present {
        items.retain(|item| item != id);
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BackendError {
    InvalidCapacity,
    QueueFull,
    Disconnected,
    /// The engine is connected but did not answer in time; the operation may
    /// still complete.
    Timeout,
    WorkerPanicked,
    Runtime(String),
}

impl fmt::Display for BackendError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidCapacity => formatter.write_str("backend queue capacity must be nonzero"),
            Self::QueueFull => formatter.write_str("backend request queue is full"),
            Self::Disconnected => formatter.write_str("backend service is disconnected"),
            Self::Timeout => formatter.write_str("the engine did not answer in time"),
            Self::WorkerPanicked => formatter.write_str("backend service worker panicked"),
            Self::Runtime(message) => write!(formatter, "backend runtime error: {message}"),
        }
    }
}

impl Error for BackendError {}

/// Runtime implementation owned and called exclusively by the backend worker thread.
pub trait BackendRuntime: Send + 'static {
    fn execute(&mut self, command: BackendCommand) -> Result<(), BackendError>;
    fn snapshot(&self) -> Result<BackendSnapshot, BackendError>;

    fn shutdown(&mut self) -> Result<(), BackendError> {
        Ok(())
    }
}

/// Type-erased compatibility-call closure. The worker calls it with the
/// runtime and boxes the reply so the caller can downcast to the expected
/// result type.
type CallBox<R> = Box<dyn FnOnce(&mut R) -> Result<Box<dyn Any + Send>, BackendError> + Send>;

enum Request<R> {
    Dispatch(BackendCommand),
    Execute(BackendCommand, SyncSender<Result<(), BackendError>>),
    Snapshot(SyncSender<Result<BackendSnapshot, BackendError>>),
    Call(
        CallBox<R>,
        SyncSender<Result<Box<dyn Any + Send>, BackendError>>,
    ),
    Shutdown(SyncSender<Result<(), BackendError>>),
}

struct ServiceInner<R> {
    sender: Mutex<Option<SyncSender<Request<R>>>>,
    worker: Mutex<Option<JoinHandle<()>>>,
    shutdown: Mutex<()>,
    dispatch_errors: Arc<DispatchErrors>,
}

/// Failures of commands nobody waited for, oldest dropped first.
type DispatchErrors = Mutex<std::collections::VecDeque<DispatchError>>;

#[derive(Clone, Debug, PartialEq)]
pub struct DispatchError {
    pub command: BackendCommand,
    pub error: BackendError,
}

const MAX_DISPATCH_ERRORS: usize = 16;

impl<R> ServiceInner<R> {
    fn sender(&self) -> Result<SyncSender<Request<R>>, BackendError> {
        self.sender
            .lock()
            .expect("backend sender mutex poisoned")
            .clone()
            .ok_or(BackendError::Disconnected)
    }

    fn join_worker(&self) -> Result<(), BackendError> {
        let worker = self
            .worker
            .lock()
            .expect("backend worker mutex poisoned")
            .take();
        if let Some(worker) = worker {
            worker.join().map_err(|_| BackendError::WorkerPanicked)
        } else {
            Ok(())
        }
    }
}

impl<R> Drop for ServiceInner<R> {
    fn drop(&mut self) {
        self.sender
            .get_mut()
            .expect("backend sender mutex poisoned")
            .take();
        if let Some(worker) = self
            .worker
            .get_mut()
            .expect("backend worker mutex poisoned")
            .take()
        {
            let _ = worker.join();
        }
    }
}

/// Cloneable handle to a bounded backend worker that owns a runtime of type
/// `R`. The runtime is constructed on, and used exclusively by, the worker
/// thread; every handle just forwards typed requests to it.
pub struct BackendService<R: BackendRuntime> {
    inner: Arc<ServiceInner<R>>,
}

impl<R: BackendRuntime> Clone for BackendService<R> {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl<R: BackendRuntime> BackendService<R> {
    /// Starts a dedicated worker and constructs its runtime on that worker.
    pub fn new<F>(capacity: usize, create_runtime: F) -> Result<Self, BackendError>
    where
        F: FnOnce() -> R + Send + 'static,
    {
        if capacity == 0 {
            return Err(BackendError::InvalidCapacity);
        }

        let (sender, receiver) = mpsc::sync_channel(capacity);
        let dispatch_errors = Arc::new(DispatchErrors::default());
        let worker_errors = Arc::clone(&dispatch_errors);
        let worker = thread::Builder::new()
            .name("revo-backend-service".into())
            .spawn(move || run_worker(create_runtime(), receiver, worker_errors))
            .map_err(|error| BackendError::Runtime(format!("failed to start worker: {error}")))?;

        Ok(Self {
            inner: Arc::new(ServiceInner {
                sender: Mutex::new(Some(sender)),
                worker: Mutex::new(Some(worker)),
                shutdown: Mutex::new(()),
                dispatch_errors,
            }),
        })
    }

    /// Nonblocking command submission intended for foreground UI code.
    pub fn try_dispatch(&self, command: BackendCommand) -> Result<(), BackendError> {
        match self.inner.sender()?.try_send(Request::Dispatch(command)) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err(BackendError::QueueFull),
            Err(TrySendError::Disconnected(_)) => Err(BackendError::Disconnected),
        }
    }

    /// Failures of commands submitted through [`Self::try_dispatch`] since the
    /// last call.
    pub fn take_dispatch_errors(&self) -> Vec<DispatchError> {
        self.inner
            .dispatch_errors
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .drain(..)
            .collect()
    }

    /// Blocking command execution for tests and background threads only.
    pub fn execute(&self, command: BackendCommand) -> Result<(), BackendError> {
        let (reply_sender, reply_receiver) = mpsc::sync_channel(1);
        self.inner
            .sender()?
            .send(Request::Execute(command, reply_sender))
            .map_err(|_| BackendError::Disconnected)?;
        reply_receiver
            .recv()
            .map_err(|_| BackendError::Disconnected)?
    }

    /// Blocking snapshot request for tests and background threads only.
    pub fn snapshot(&self) -> Result<BackendSnapshot, BackendError> {
        let (reply_sender, reply_receiver) = mpsc::sync_channel(1);
        self.inner
            .sender()?
            .send(Request::Snapshot(reply_sender))
            .map_err(|_| BackendError::Disconnected)?;
        reply_receiver
            .recv()
            .map_err(|_| BackendError::Disconnected)?
    }

    /// Temporary compatibility escape hatch for migrating legacy
    /// runtime-locking call sites ahead of the atomic ObsRuntime ownership
    /// cutover.
    ///
    /// Runs an arbitrary closure on the dedicated worker thread with exclusive
    /// `&mut R` access to the runtime. The operation blocks the calling thread
    /// until the worker replies, so it must never be called from GUI
    /// foreground executors (it would stall the UI); use it from background
    /// threads or tests only. New code must use typed commands
    /// ([`BackendService::execute`], [`BackendService::try_dispatch`],
    /// [`BackendService::snapshot`]) instead; this mechanism exists only so
    /// legacy call sites keep working while they are migrated one at a time.
    pub fn call<T, F>(&self, operation: F) -> Result<T, BackendError>
    where
        T: Send + 'static,
        F: FnOnce(&mut R) -> Result<T, BackendError> + Send + 'static,
    {
        let (reply_sender, reply_receiver) = mpsc::sync_channel(1);
        let wrapped: CallBox<R> = Box::new(move |runtime: &mut R| {
            operation(runtime).map(|value| Box::new(value) as Box<dyn Any + Send>)
        });
        self.inner
            .sender()?
            .send(Request::Call(wrapped, reply_sender))
            .map_err(|_| BackendError::Disconnected)?;
        let response = reply_receiver
            .recv()
            .map_err(|_| BackendError::Disconnected)?;
        match response {
            Ok(boxed) => boxed.downcast::<T>().map(|value| *value).map_err(|_| {
                BackendError::Runtime(format!(
                    "backend call reply type mismatch: expected {}",
                    std::any::type_name::<T>()
                ))
            }),
            Err(error) => Err(error),
        }
    }

    /// Stops the worker cleanly. Repeated calls on any handle are idempotent.
    pub fn shutdown(&self) -> Result<(), BackendError> {
        let _shutdown = self
            .inner
            .shutdown
            .lock()
            .expect("backend shutdown mutex poisoned");
        if self
            .inner
            .worker
            .lock()
            .expect("backend worker mutex poisoned")
            .is_none()
        {
            return Ok(());
        }

        let sender = self.inner.sender()?;
        let (reply_sender, reply_receiver) = mpsc::sync_channel(1);
        let request_result = sender
            .send(Request::Shutdown(reply_sender))
            .map_err(|_| BackendError::Disconnected)
            .and_then(|()| {
                reply_receiver
                    .recv()
                    .map_err(|_| BackendError::Disconnected)?
            });
        self.inner
            .sender
            .lock()
            .expect("backend sender mutex poisoned")
            .take();
        let join_result = self.inner.join_worker();
        request_result.and(join_result)
    }
}

fn run_worker<R: BackendRuntime>(
    mut runtime: R,
    receiver: Receiver<Request<R>>,
    dispatch_errors: Arc<DispatchErrors>,
) {
    // A panicking request fails alone; the service keeps answering.
    fn guarded<T>(operation: impl FnOnce() -> Result<T, BackendError>) -> Result<T, BackendError> {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(operation))
            .unwrap_or(Err(BackendError::WorkerPanicked))
    }
    while let Ok(request) = receiver.recv() {
        match request {
            Request::Dispatch(command) => {
                let copy = command.clone();
                if let Err(error) = guarded(|| runtime.execute(copy)) {
                    let mut errors = dispatch_errors
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if errors.len() == MAX_DISPATCH_ERRORS {
                        errors.pop_front();
                    }
                    errors.push_back(DispatchError { command, error });
                }
            }
            Request::Execute(command, reply) => {
                let _ = reply.send(guarded(|| runtime.execute(command)));
            }
            Request::Snapshot(reply) => {
                let _ = reply.send(guarded(|| runtime.snapshot()));
            }
            Request::Call(operation, reply) => {
                let _ = reply.send(guarded(|| operation(&mut runtime)));
            }
            Request::Shutdown(reply) => {
                let _ = reply.send(guarded(|| runtime.shutdown()));
                return;
            }
        }
    }
    let _ = runtime.shutdown();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    };

    struct RecordingRuntime {
        snapshot: BackendSnapshot,
        commands: Vec<BackendCommand>,
        thread_ids: mpsc::Sender<(&'static str, thread::ThreadId)>,
        shutdowns: Arc<AtomicUsize>,
        fail_next: bool,
    }

    impl BackendRuntime for RecordingRuntime {
        fn execute(&mut self, command: BackendCommand) -> Result<(), BackendError> {
            let _ = self.thread_ids.send(("execute", thread::current().id()));
            if self.fail_next {
                self.fail_next = false;
                return Err(BackendError::Runtime("expected failure".into()));
            }
            match &command {
                BackendCommand::StartObs => self.snapshot.obs_running = true,
                BackendCommand::SelectScene(scene) => {
                    self.snapshot.selected_scene = Some(scene.clone())
                }
                BackendCommand::SelectSource(source) => {
                    self.snapshot.selected_source = Some(source.clone())
                }
                _ => {}
            }
            self.commands.push(command);
            self.snapshot.scenes = self
                .commands
                .iter()
                .map(|command| format!("{command:?}"))
                .collect();
            Ok(())
        }

        fn snapshot(&self) -> Result<BackendSnapshot, BackendError> {
            let _ = self.thread_ids.send(("snapshot", thread::current().id()));
            Ok(self.snapshot.clone())
        }

        fn shutdown(&mut self) -> Result<(), BackendError> {
            let _ = self.thread_ids.send(("shutdown", thread::current().id()));
            self.shutdowns.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    impl Drop for RecordingRuntime {
        fn drop(&mut self) {
            let _ = self.thread_ids.send(("drop", thread::current().id()));
        }
    }

    fn service(
        fail_next: bool,
    ) -> (
        BackendService<RecordingRuntime>,
        mpsc::Receiver<(&'static str, thread::ThreadId)>,
        Arc<AtomicUsize>,
    ) {
        let (thread_ids, receiver) = mpsc::channel();
        let shutdowns = Arc::new(AtomicUsize::new(0));
        let runtime_shutdowns = shutdowns.clone();
        let service = BackendService::new(4, move || {
            let _ = thread_ids.send(("construct", thread::current().id()));
            RecordingRuntime {
                snapshot: BackendSnapshot::default(),
                commands: Vec::new(),
                thread_ids,
                shutdowns: runtime_shutdowns,
                fail_next,
            }
        })
        .unwrap();
        (service, receiver, shutdowns)
    }

    #[test]
    fn runtime_lifecycle_stays_on_worker_thread() {
        let caller = thread::current().id();
        let (service, events, _) = service(false);
        service.execute(BackendCommand::StartObs).unwrap();
        service.snapshot().unwrap();
        service.shutdown().unwrap();

        let captured: Vec<_> = events.iter().collect();
        let worker = captured[0].1;
        assert_ne!(worker, caller);
        assert_eq!(
            captured.iter().map(|(event, _)| *event).collect::<Vec<_>>(),
            ["construct", "execute", "snapshot", "shutdown", "drop"]
        );
        assert!(captured.iter().all(|(_, id)| *id == worker));
    }

    #[test]
    fn commands_are_ordered_and_snapshot_reflects_results() {
        let (service, _, _) = service(false);
        service.execute(BackendCommand::StartObs).unwrap();
        service
            .execute(BackendCommand::SelectScene("Main".into()))
            .unwrap();
        service
            .execute(BackendCommand::SelectSource("camera".into()))
            .unwrap();

        let snapshot = service.snapshot().unwrap();
        assert!(snapshot.obs_running);
        assert_eq!(snapshot.selected_scene.as_deref(), Some("Main"));
        assert_eq!(snapshot.selected_source.as_deref(), Some("camera"));
        assert_eq!(
            snapshot.scenes,
            [
                "StartObs",
                "SelectScene(\"Main\")",
                "SelectSource(\"camera\")"
            ]
        );
    }

    #[test]
    fn runtime_errors_propagate_to_blocking_callers() {
        let (service, _, _) = service(true);
        assert_eq!(
            service.execute(BackendCommand::StartObs),
            Err(BackendError::Runtime("expected failure".into()))
        );
    }

    #[test]
    fn stats_summaries_show_shares_and_survive_zero() {
        assert!(EngineStats::default().summary().contains("lag 0.0%"));
        let stats = EngineStats {
            rendered_frames: 200,
            lagged_frames: 5,
            ..EngineStats::default()
        };
        assert!(stats.summary().contains("lag 2.5%"));
    }

    #[test]
    fn a_panicking_request_fails_alone() {
        struct Fragile;
        impl BackendRuntime for Fragile {
            fn execute(&mut self, command: BackendCommand) -> Result<(), BackendError> {
                match command {
                    BackendCommand::StartObs => panic!("expected by the test"),
                    _ => Ok(()),
                }
            }
            fn snapshot(&self) -> Result<BackendSnapshot, BackendError> {
                Ok(BackendSnapshot::default())
            }
        }
        let service = BackendService::new(4, || Fragile).unwrap();
        assert_eq!(
            service.execute(BackendCommand::StartObs),
            Err(BackendError::WorkerPanicked)
        );
        assert_eq!(service.execute(BackendCommand::StopObs), Ok(()));
        service.try_dispatch(BackendCommand::StartObs).unwrap();
        assert!(service.snapshot().is_ok());
        let errors = service.take_dispatch_errors();
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].error, BackendError::WorkerPanicked);
    }

    #[test]
    fn dispatched_command_failures_are_reported_once() {
        struct Failing;
        impl BackendRuntime for Failing {
            fn execute(&mut self, _: BackendCommand) -> Result<(), BackendError> {
                Err(BackendError::Runtime("refused".into()))
            }
            fn snapshot(&self) -> Result<BackendSnapshot, BackendError> {
                Ok(BackendSnapshot::default())
            }
        }
        let service = BackendService::new(64, || Failing).unwrap();
        for _ in 0..20 {
            service.try_dispatch(BackendCommand::StartObs).unwrap();
        }
        service.snapshot().unwrap(); // FIFO: every command has run by now
        assert_eq!(service.take_dispatch_errors().len(), MAX_DISPATCH_ERRORS);
        assert!(service.take_dispatch_errors().is_empty());
    }

    #[test]
    fn queue_capacity_is_enforced_without_waiting() {
        struct BlockingRuntime {
            entered: mpsc::SyncSender<()>,
            release: mpsc::Receiver<()>,
            blocked_once: bool,
        }

        impl BackendRuntime for BlockingRuntime {
            fn execute(&mut self, _: BackendCommand) -> Result<(), BackendError> {
                if !self.blocked_once {
                    self.blocked_once = true;
                    self.entered.send(()).unwrap();
                    self.release.recv().unwrap();
                }
                Ok(())
            }

            fn snapshot(&self) -> Result<BackendSnapshot, BackendError> {
                Ok(BackendSnapshot::default())
            }
        }

        let (entered_tx, entered_rx) = mpsc::sync_channel(1);
        let (release_tx, release_rx) = mpsc::sync_channel(1);
        let service = BackendService::new(1, move || BlockingRuntime {
            entered: entered_tx,
            release: release_rx,
            blocked_once: false,
        })
        .unwrap();
        service.try_dispatch(BackendCommand::StopObs).unwrap();
        entered_rx.recv().unwrap();
        service.try_dispatch(BackendCommand::StopObs).unwrap();
        assert_eq!(
            service.try_dispatch(BackendCommand::StartObs),
            Err(BackendError::QueueFull)
        );
        release_tx.send(()).unwrap();
        service.shutdown().unwrap();
    }

    #[test]
    fn shutdown_is_idempotent_and_hook_runs_once() {
        let (service, _, shutdowns) = service(false);
        let second_handle = service.clone();
        service.shutdown().unwrap();
        second_handle.shutdown().unwrap();
        assert_eq!(shutdowns.load(Ordering::SeqCst), 1);
        assert_eq!(
            service.try_dispatch(BackendCommand::StopObs),
            Err(BackendError::Disconnected)
        );
    }

    #[test]
    fn dropping_all_handles_stops_worker_and_calls_shutdown() {
        let (service, events, shutdowns) = service(false);
        let second_handle = service.clone();
        drop(service);
        assert_eq!(shutdowns.load(Ordering::SeqCst), 0);
        drop(second_handle);
        assert_eq!(shutdowns.load(Ordering::SeqCst), 1);
        assert_eq!(events.iter().last().unwrap().0, "drop");
    }

    #[test]
    fn zero_capacity_is_rejected() {
        struct Runtime;
        impl BackendRuntime for Runtime {
            fn execute(&mut self, _: BackendCommand) -> Result<(), BackendError> {
                Ok(())
            }
            fn snapshot(&self) -> Result<BackendSnapshot, BackendError> {
                Ok(BackendSnapshot::default())
            }
        }

        assert!(matches!(
            BackendService::new(0, || Runtime),
            Err(BackendError::InvalidCapacity)
        ));
    }

    #[test]
    fn call_returns_values_and_operates_on_worker_thread_runtime() {
        struct StateRuntime {
            counter: u64,
            calls: usize,
        }

        impl BackendRuntime for StateRuntime {
            fn execute(&mut self, _: BackendCommand) -> Result<(), BackendError> {
                Ok(())
            }

            fn snapshot(&self) -> Result<BackendSnapshot, BackendError> {
                Ok(BackendSnapshot::default())
            }
        }

        let service = BackendService::new(4, || StateRuntime {
            counter: 0,
            calls: 0,
        })
        .unwrap();

        let value = service
            .call(|runtime: &mut StateRuntime| {
                runtime.calls += 1;
                runtime.counter += 7;
                Ok(runtime.counter)
            })
            .unwrap();
        assert_eq!(value, 7);

        // The same runtime instance persists on the worker between calls, so a
        // follow-up call observes mutations made through earlier `&mut` access.
        let value = service
            .call(|runtime| {
                runtime.calls += 1;
                Ok(runtime.counter)
            })
            .unwrap();
        assert_eq!(value, 7);

        let calls = service.call(|runtime| Ok(runtime.calls)).unwrap();
        assert_eq!(calls, 2);
    }

    #[test]
    fn call_propagates_runtime_errors() {
        struct Runtime;

        impl BackendRuntime for Runtime {
            fn execute(&mut self, _: BackendCommand) -> Result<(), BackendError> {
                Ok(())
            }

            fn snapshot(&self) -> Result<BackendSnapshot, BackendError> {
                Ok(BackendSnapshot::default())
            }
        }

        let service = BackendService::new(4, || Runtime).unwrap();
        let error = service
            .call::<(), _>(|_| Err(BackendError::Runtime("boom".into())))
            .unwrap_err();
        assert_eq!(error, BackendError::Runtime("boom".into()));
    }

    #[test]
    fn call_after_shutdown_returns_disconnected() {
        struct Runtime;

        impl BackendRuntime for Runtime {
            fn execute(&mut self, _: BackendCommand) -> Result<(), BackendError> {
                Ok(())
            }

            fn snapshot(&self) -> Result<BackendSnapshot, BackendError> {
                Ok(BackendSnapshot::default())
            }
        }

        let service = BackendService::new(4, || Runtime).unwrap();
        service.shutdown().unwrap();
        assert_eq!(service.call(|_| Ok(0u32)), Err(BackendError::Disconnected));
    }
}
