//! Typed command backend over the real libobs runtime.
//!
//! [`ObsBackendRuntime`] implements [`revo_core::service::BackendRuntime`]:
//! it maps every [`BackendCommand`] onto revo-backend operation modules and
//! builds [`BackendSnapshot`]s from the live runtime state. It runs on
//! whatever worker owns it (the GUI [`BackendService`] worker thread or the
//! native `revo-engine` process) and never touches a GUI framework.
//!
//! libobs owns the authoritative scene, source, output, and transition
//! state. Selection, mute, volume, and lock flags have no libobs equivalent
//! yet, so this adapter holds them until those features migrate.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use revo_core::models::{PluginProfile, PluginProfileState};
use revo_core::planner::Crop;
use revo_core::service::{
    BackendCommand, BackendError, BackendRuntime, BackendSnapshot, MoveDirection, PlacedSource,
    SourceSnapshotItem, StereoLevel,
};

use crate::runtime::lifecycle::ObsPlatform;
use crate::runtime::preview::{CapturedScreenshot, ScreenshotCapture};
use crate::runtime::{recording, streaming};
use crate::scenes::{collection_io, scene_ops};
use crate::sources::{source_flags, source_ops};
use std::sync::mpsc::{Receiver, Sender};

use crate::ObsRuntime;

type Screenshot = Result<std::path::PathBuf, String>;

pub const PREVIEW_CAPTURE_INTERVAL_MS: u64 = 150;

/// Box pushed frames fit in until the client reports its display size.
const DEFAULT_PREVIEW_SIZE: (u32, u32) = (1280, 720);

/// Scene edits settle this long before the collection is written.
const AUTOSAVE_DELAY: Duration = Duration::from_secs(2);

/// How many removed scenes can come back.
const MAX_REMOVED_SCENES: usize = 50;

/// Commands whose effect is part of the saved scene collection.
fn changes_collection(command: &BackendCommand) -> bool {
    use BackendCommand::*;
    matches!(
        command,
        SelectScene(_)
            | RenameScene { .. }
            | ReorderScene { .. }
            | RemoveScene(_)
            | AddScene(_)
            | RestoreScene(_)
            | DuplicateScene { .. }
            | PasteFilters { .. }
            | SetMicrophonesMuted(_)
            | AddSource { .. }
            | AddExistingSource(_)
            | AddSceneAsSource(_)
            | SetTransition { .. }
            | SetTransitionProfiles(_)
            | ImportTemplate(_)
            | ToggleSourceVisibility(_)
            | SetSourcesVisible { .. }
            | MoveSource { .. }
            | ReorderSource { .. }
            | SetSourceFilters { .. }
            | UpdateSource { .. }
            | RemoveSource(_)
            | SetSourceVolume { .. }
            | SetSourceMuted { .. }
            | SetSourceVolumeLocked { .. }
            | ToggleSourceLock(_)
            | SetSceneLock { .. }
            | SetSourceTransform { .. }
            | StudioCut { .. }
            | StudioFade { .. }
            | StudioTransition { .. }
            | ImportRevoSceneCollection { .. }
            | ImportObsSceneCollection { .. }
    )
}

/// Whether the user waits for the outcome, good or bad.
fn tells_outcome(command: &BackendCommand) -> bool {
    use BackendCommand::*;
    matches!(
        command,
        ExportRevoSceneCollection { .. }
            | ImportRevoSceneCollection { .. }
            | ExportObsSceneCollection { .. }
            | ImportObsSceneCollection { .. }
            | ExportProfile { .. }
            | ImportProfile { .. }
            | AddRecordingChapter
    )
}

/// Below the time the UI waits for the engine.
const SHUTDOWN_LIMIT: Duration = Duration::from_secs(20);

/// Platform hooks without a GUI framework: libobs startup/shutdown run
/// directly on the calling thread. Used by the native engine process; on
/// macOS the engine wires its own main-thread dispatch before enabling the
/// release path (macOS is in beta).
#[derive(Default)]
pub struct NativeObsPlatform;

impl ObsPlatform for NativeObsPlatform {
    fn startup(&self, locale: &std::ffi::CStr, config: &std::ffi::CStr) -> Result<(), String> {
        // SAFETY: The caller serializes the libobs lifecycle, and both C
        // strings remain valid for the duration of obs_startup.
        if unsafe {
            revo_lib::obs::obs_startup(locale.as_ptr(), config.as_ptr(), std::ptr::null_mut())
        } {
            Ok(())
        } else {
            Err("obs_startup failed".to_string())
        }
    }

    fn shutdown(&self) -> Result<(), String> {
        // SAFETY: The caller established that the libobs core is active, and
        // teardown runs on the same serialized lifecycle.
        // By now outputs are finished and the scenes are saved. A plugin that
        // hangs in its cleanup must not keep the process around for ever.
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let finished = done.clone();
        let _ = std::thread::Builder::new()
            .name("revo-shutdown".into())
            .spawn(move || {
                std::thread::sleep(SHUTDOWN_LIMIT);
                if !finished.load(std::sync::atomic::Ordering::Acquire) {
                    crate::logging::debug::push_debug_log_entry(
                        "libobs did not shut down in time; ending the engine".into(),
                        None,
                    );
                    crate::logging::debug::flush();
                    std::process::abort();
                }
            });
        unsafe { revo_lib::obs::obs_shutdown() };
        done.store(true, std::sync::atomic::Ordering::Release);
        Ok(())
    }
}

/// [`revo_core::service::BackendRuntime`] implementation over the real
/// revo-backend ObsRuntime.
pub struct ObsBackendRuntime {
    pub(crate) runtime: ObsRuntime,
    platform: Box<dyn ObsPlatform + Send>,
    root_dir: Option<String>,
    last_error: Option<String>,
    /// Persisted settings as loaded at construction and updated by
    /// `SaveSettings`; surfaced through the snapshot for the settings UI.
    settings: Option<revo_core::models::AppSettings>,
    // UI-mode and selection state kept on the adapter.
    selected_source: Option<String>,
    studio_mode: bool,
    realtime_refresh: bool,
    preview_resolution_requests: u64,
    /// Box pushed preview frames must fit in.
    pub(crate) preview_size: (u32, u32),
    pub(crate) preview_interval: Duration,
    /// When the oldest unsaved scene edit happened.
    collection_dirty_since: Option<Instant>,
    /// Cleared when a saved collection could neither be restored nor copied
    /// aside, so this session cannot overwrite it.
    autosave_allowed: bool,
    /// Plugin module enablement and profile state. libobs owns the module
    /// list; the adapter tracks per-profile enablement and the active
    /// profile until profile persistence is fully migrated.
    plugin_modules: HashMap<String, bool>,
    plugin_profiles: Vec<PluginProfileState>,
    active_plugin_profile: Option<String>,
    /// What snapshots report from disk and from the module list.
    catalog: RefCell<Option<(Instant, Catalog)>>,
    /// The collection as it was before a scene was removed, for undo.
    removed_scenes: std::collections::VecDeque<(String, String)>,
    /// Data of an older version.
    data_migration: Option<revo_core::service::DataMigration>,
    /// Installed themes, once read.
    themes: RefCell<Option<Vec<revo_core::models::ThemePackage>>>,
    imported_theme: (u32, String),
    imported_template: (u32, String),
    notice: revo_core::service::Notice,
    obs_was_stopped: bool,
    /// Whether the recording was started by the stream and ends with it.
    recording_follows_stream: bool,
    replay_follows_stream: bool,
    /// Screenshots written in the background.
    screenshots: (Sender<Screenshot>, Receiver<Screenshot>),
    started: Instant,
    disk_checked: Instant,
    /// Pages of the browser of OBS the user is working in, by source id.
    pub(crate) pages: HashMap<String, crate::sources::browser_native::Page>,
    /// Levels last pushed, by source id.
    pushed_levels: HashMap<String, StereoLevel>,
    /// Playback last pushed.
    pushed_media: Vec<revo_core::service::MediaStatus>,
    /// Live Settings option catalog (encoders/formats/devices) refreshed on
    /// `StartObs`; surfaced verbatim through every snapshot (plan §6–8).
    select_options: Option<revo_core::service::SnapshotSelectOptions>,
}

/// Reading this takes many file operations, so snapshots share it for a while.
/// Commands that change any of it drop it at once; the age limit covers files
/// added by hand.
#[derive(Clone)]
struct Catalog {
    plugins: Vec<revo_core::models::PluginInfo>,
    plugin_profiles: Vec<String>,
    plugin_profile_states: Vec<PluginProfileState>,
    source_types: Vec<revo_core::models::SourceTypeItem>,
}

const DISK_CHECK_INTERVAL: Duration = Duration::from_secs(2);
const CATALOG_MAX_AGE: Duration = Duration::from_secs(5);

fn changes_catalog(command: &BackendCommand) -> bool {
    use BackendCommand::*;
    matches!(
        command,
        StartObs
            | StopObs
            | SetPluginProfile { .. }
            | SetActivePluginProfile(_)
            | SaveSettings { .. }
            | ImportProfile { .. }
            | RefreshSelectOptions
    )
}

/// Meters know source names; the UI addresses sources by id.
fn levels_by_id(sources: &[crate::SourceInfo]) -> Vec<(String, StereoLevel)> {
    let levels: HashMap<String, (f64, f64)> =
        crate::devices::levels::levels().into_iter().collect();
    let whole = |level: f64| level.round().clamp(0.0, 100.0) as u32;
    let mut by_id: Vec<(String, StereoLevel)> = sources
        .iter()
        .filter_map(|source| {
            let (left, right) = levels.get(&source.name)?;
            Some((
                source.id.clone(),
                StereoLevel {
                    left: whole(*left),
                    right: whole(*right),
                },
            ))
        })
        .collect();
    by_id.sort_by(|a, b| a.0.cmp(&b.0));
    by_id
}

impl ObsBackendRuntime {
    fn catalog(&self) -> Catalog {
        use crate::settings::plugins_profiles as profiles;
        let mut cached = self.catalog.borrow_mut();
        if let Some((read_at, catalog)) = cached.as_ref() {
            if read_at.elapsed() < CATALOG_MAX_AGE {
                return catalog.clone();
            }
        }
        let plugin_profiles = profiles::plugin_profiles_list().unwrap_or_default();
        let catalog = Catalog {
            plugins: profiles::list_runtime_plugins_internal().unwrap_or_default(),
            plugin_profile_states: plugin_profiles
                .iter()
                .filter_map(|name| {
                    let profile = profiles::plugin_profile_get_internal(name).ok()?;
                    Some(PluginProfileState {
                        profile_name: name.clone(),
                        enabled_modules: profile.enabled_modules,
                    })
                })
                .collect(),
            plugin_profiles,
            source_types: if self.runtime.initialized {
                source_ops::list_external_source_types(&self.runtime).unwrap_or_default()
            } else {
                Vec::new()
            },
        };
        *cached = Some((Instant::now(), catalog.clone()));
        catalog
    }

    /// Counters libobs keeps about its own performance.
    fn stats(&self) -> Option<revo_core::service::EngineStats> {
        if !self.runtime.initialized {
            return None;
        }
        let output = |output: *mut revo_lib::obs::obs_output| {
            if output.is_null() {
                return (0, 0);
            }
            // SAFETY: the runtime owns the output.
            unsafe {
                (
                    revo_lib::obs::obs_output_get_frames_dropped(output).max(0) as u64,
                    revo_lib::obs::obs_output_get_total_bytes(output),
                )
            }
        };
        let (stream_dropped, stream_bytes) = output(self.runtime.output_stream);
        let (_, record_bytes) = output(self.runtime.output_record);
        // SAFETY: libobs is running.
        unsafe {
            let video = revo_lib::obs::obs_get_video();
            Some(revo_core::service::EngineStats {
                uptime_s: self.started.elapsed().as_secs(),
                rendered_frames: revo_lib::obs::obs_get_total_frames().into(),
                lagged_frames: revo_lib::obs::obs_get_lagged_frames().into(),
                encoded_frames: revo_lib::obs::video_output_get_total_frames(video).into(),
                skipped_frames: revo_lib::obs::video_output_get_skipped_frames(video).into(),
                stream_dropped,
                stream_bytes,
                record_bytes,
            })
        }
    }

    /// Writes the counters to the log now and then, so a problem report shows
    /// how the engine was doing.
    pub(crate) fn log_stats(&self) {
        if let Some(stats) = self.stats() {
            crate::push_debug_log_entry(
                format!("stats: {}", stats.summary()),
                serde_json::to_value(stats).ok(),
            );
        }
    }

    /// Levels that changed since the last call; empty while nothing moves.
    pub(crate) fn changed_levels(&mut self) -> Vec<(String, StereoLevel)> {
        if !self.runtime.initialized {
            return Vec::new();
        }
        let current = levels_by_id(&crate::collect_sources(&self.runtime));
        let changed: Vec<(String, StereoLevel)> = current
            .iter()
            .filter(|(id, level)| self.pushed_levels.get(id) != Some(level))
            .cloned()
            .collect();
        self.pushed_levels = current.into_iter().collect();
        changed
    }

    /// Every media source's playback, when any of it differs from what was
    /// last sent.
    pub(crate) fn changed_media(&mut self) -> Option<Vec<revo_core::service::MediaStatus>> {
        if !self.runtime.initialized {
            return None;
        }
        let current =
            crate::sources::media::statuses(&self.runtime, &crate::collect_sources(&self.runtime));
        if current == self.pushed_media {
            return None;
        }
        self.pushed_media = current.clone();
        Some(current)
    }

    pub fn new(root_dir: Option<String>, platform: Box<dyn ObsPlatform + Send>) -> Self {
        let migrated = crate::settings::migration::take_outcome();
        let notice = migrated.map(|result| revo_core::service::Notice {
            count: 1,
            important: result.is_err(),
            text: result.unwrap_or_else(|error| error),
            file: None,
        });
        Self {
            data_migration: crate::settings::migration::offer(),
            removed_scenes: Default::default(),
            runtime: ObsRuntime::default(),
            platform,
            root_dir,
            last_error: None,
            settings: crate::settings::core::settings_get().ok(),
            selected_source: None,
            studio_mode: false,
            realtime_refresh: true,
            preview_resolution_requests: 0,
            preview_size: DEFAULT_PREVIEW_SIZE,
            preview_interval: Duration::from_millis(PREVIEW_CAPTURE_INTERVAL_MS),
            collection_dirty_since: None,
            autosave_allowed: true,
            plugin_modules: HashMap::new(),
            plugin_profiles: Vec::new(),
            active_plugin_profile:
                crate::settings::plugins_profiles::plugin_profile_active_name_internal().ok(),
            select_options: None,
            catalog: RefCell::new(None),
            themes: RefCell::new(None),
            imported_theme: Default::default(),
            imported_template: Default::default(),
            notice: notice.unwrap_or_default(),
            obs_was_stopped: false,
            recording_follows_stream: false,
            replay_follows_stream: false,
            screenshots: std::sync::mpsc::channel(),
            started: Instant::now(),
            disk_checked: Instant::now(),
            pages: HashMap::new(),
            pushed_levels: HashMap::new(),
            pushed_media: Vec::new(),
        }
    }

    /// Recomputes the Settings catalogs from libobs + the audio system and
    /// caches them on the adapter. Called after successful OBS startup;
    /// failures fall back to the static defaults so the dropdowns are never
    /// empty. Device enumeration runs `pactl` once here (not per snapshot).
    pub(crate) fn refresh_select_options(&mut self) {
        let defaults = crate::settings::encoder_options::defaults_obs_settings_select_options();
        let merged = crate::settings::encoder_options::get_settings_select_options(defaults)
            .unwrap_or_else(|_| {
                crate::settings::encoder_options::defaults_obs_settings_select_options()
            });
        let output_devices =
            crate::devices::audio::list_pulse_devices("output").unwrap_or_default();
        let input_devices = crate::devices::audio::list_pulse_devices("input").unwrap_or_default();
        self.select_options = Some(revo_core::service::SnapshotSelectOptions::from_parts(
            &merged,
            &output_devices,
            &input_devices,
        ));
    }

    /// Rebuilds the session module map so every discovered module maps to
    /// its enabled flag for the given enabled list.
    fn sync_module_map(&mut self, enabled_modules: &[String]) {
        let available =
            crate::settings::plugins_profiles::list_runtime_plugins_internal().unwrap_or_default();
        for plugin in available {
            let enabled = enabled_modules
                .iter()
                .any(|module| *module == plugin.module_name);
            self.plugin_modules.insert(plugin.module_name, enabled);
        }
    }

    /// Enabled module names for the snapshot: explicit session toggles when
    /// any exist, otherwise every discovered module (the Svelte UI defaults
    /// to all-enabled until a profile is applied).
    fn enabled_modules_snapshot(&self) -> Vec<String> {
        if self.plugin_modules.is_empty() {
            let catalog = self.catalog();
            return catalog
                .plugin_profile_states
                .iter()
                .find(|state| Some(&state.profile_name) == self.active_plugin_profile.as_ref())
                .map(|state| state.enabled_modules.clone())
                .unwrap_or_else(crate::settings::plugins_profiles::default_enabled_modules);
        }
        let mut enabled: Vec<String> = self
            .plugin_modules
            .iter()
            .filter(|(_, enabled)| **enabled)
            .map(|(module, _)| module.clone())
            .collect();
        enabled.sort();
        enabled
    }

    /// An id no source of the current scene has.
    fn free_source_id(&self, name: &str) -> String {
        let slug = slugify_source_name(name);
        let existing: HashSet<String> = crate::collect_sources(&self.runtime)
            .into_iter()
            .map(|source| source.id)
            .collect();
        let mut id = slug.clone();
        let mut counter = 1;
        while existing.contains(&id) {
            counter += 1;
            id = format!("{slug}-{counter}");
        }
        id
    }

    /// Captures one preview frame as raw RGBA.
    ///
    /// Without a `source_id` the current scene composite is captured (the
    /// workspace preview loop); with one, the matching source is captured
    /// individually (the preview auxiliary window). The lock-scoped capture
    /// returns an `Arc`, validation and publishing run with the lock released
    /// and re-acquired, and the returned frame is the one the engine writes to
    /// its binary preview wire frame — no PNG encode, no base64 expansion.
    /// Runs on the owner's worker (libobs capture with the runtime lock held)
    /// — never on a GUI main thread.
    pub fn capture_preview_frame(
        &mut self,
        source_id: Option<&str>,
        max_size: Option<(u32, u32)>,
    ) -> Result<Arc<crate::runtime::preview::CapturedPreviewFrame>, BackendError> {
        let capture = crate::runtime::preview::capture_screenshot(
            &mut self.runtime,
            max_size.map(|(width, _)| width),
            max_size.map(|(_, height)| height),
            source_id.map(str::to_owned),
            0,
        )
        .map_err(BackendError::Runtime)?;
        let captured = match capture {
            ScreenshotCapture::Serve(frame) => return Ok(frame),
            ScreenshotCapture::Fresh(captured) => captured,
        };
        let CapturedScreenshot {
            frame,
            capture_seq,
            capture_generation,
            capture_scene_output,
        } = captured;

        // Validation is cheap but deliberately outside the lock, mirroring the
        // encode phase this replaced.
        crate::runtime::preview::validate_screenshot(&frame).map_err(BackendError::Runtime)?;

        let invalidated = crate::runtime::preview::publish_screenshot(
            &mut self.runtime,
            capture_seq,
            capture_generation,
            capture_scene_output,
            Some(&frame),
        );
        if invalidated {
            return Err(BackendError::Runtime(
                "preview frame invalidated by scene change".into(),
            ));
        }
        Ok(frame)
    }

    /// Opens or reuses the source's browser session. The settings are read
    /// here; the returned job launches the browser and may take long.
    pub fn interact_open_job(
        &self,
        source_id: &str,
    ) -> Result<impl FnOnce() -> Result<(), String> + Send + 'static, BackendError> {
        let (url, css, js, user_agent, width, height) =
            source_ops::read_interaction_source(&self.runtime, source_id)
                .map_err(BackendError::Runtime)?;
        let source_id = source_id.to_owned();
        Ok(move || {
            crate::sources::browser_interact::ensure_session(
                &source_id,
                &url,
                &user_agent,
                &css,
                &js,
                (width.clamp(64, 4096) as u32, height.clamp(64, 4096) as u32),
            )
        })
    }
}

impl BackendRuntime for ObsBackendRuntime {
    fn execute(&mut self, command: BackendCommand) -> Result<(), BackendError> {
        let collection_changed = changes_collection(&command);
        let catalog_changed = changes_catalog(&command);
        let told = tells_outcome(&command);
        let result = self.apply(command);
        if catalog_changed {
            *self.catalog.borrow_mut() = None;
        }
        if collection_changed && result.is_ok() && self.runtime.initialized {
            self.collection_dirty_since.get_or_insert_with(Instant::now);
        }
        match &result {
            Err(message) => self.last_error = Some(message.clone()),
            Ok(message) => {
                self.last_error = None;
                if told {
                    let complete = !message.contains(collection_io::INCOMPLETE)
                        && !message.contains(collection_io::HELD_BACK);
                    self.tell(message.clone(), !complete);
                }
            }
        }
        result.map(|_| ()).map_err(BackendError::Runtime)
    }

    fn snapshot(&self) -> Result<BackendSnapshot, BackendError> {
        let runtime = &self.runtime;
        let mut scenes = runtime.scene_order.clone();
        for name in runtime.scenes.keys() {
            if !scenes.iter().any(|scene| scene == name) {
                scenes.push(name.clone());
            }
        }

        let sources = crate::collect_sources(runtime);
        let source_items: Vec<SourceSnapshotItem> = sources
            .iter()
            .map(|source| SourceSnapshotItem {
                id: source.id.clone(),
                name: source.name.clone(),
                source_type: source.source_type.clone(),
                visible: source.visible,
                audio_capable: source.audio_capable,
            })
            .collect();
        let visible_sources = sources
            .iter()
            .filter(|source| source.visible)
            .map(|source| source.id.clone())
            .collect();
        let source_ids = sources.iter().map(|source| source.id.clone()).collect();

        let source_transforms = source_ops::get_sceneitem_transforms(runtime)
            .ok()
            .and_then(|value| transform_value_to_placed_sources(&value).ok())
            .unwrap_or_default();

        let flags = source_flags::source_flags(runtime, &sources);
        let having = |wanted: fn(&source_flags::SourceFlags) -> bool| -> Vec<String> {
            flags
                .iter()
                .filter(|flags| wanted(flags))
                .map(|flags| flags.id.clone())
                .collect()
        };
        let audio_levels = levels_by_id(&sources);
        let catalog = self.catalog();

        use crate::runtime::output_monitor;
        let record_state = output_monitor::state(&runtime.record_monitor, &runtime.record_failure);
        let stream_state = output_monitor::state(&runtime.stream_monitor, &runtime.stream_failure);
        Ok(BackendSnapshot {
            obs_running: runtime.initialized,
            recording: record_state.is_running(),
            streaming: stream_state.is_running(),
            record_state,
            record_failures: runtime.record_failures,
            stream_failures: runtime.stream_failures,
            recording_paused: recording::is_paused(runtime),
            recorded_file: runtime
                .recorded_file
                .as_ref()
                .map(|path| path.to_string_lossy().into_owned()),
            replay_state: crate::runtime::replay::state(runtime),
            virtual_camera: crate::runtime::virtual_camera::state(runtime),
            stream_state,
            studio_mode: self.studio_mode,
            realtime_refresh: self.realtime_refresh,
            preview_resolution_requests: self.preview_resolution_requests,
            selected_scene: runtime.current_scene.clone(),
            selected_source: self.selected_source.clone(),
            scenes,
            locked_scenes: runtime.locked_scenes.iter().cloned().collect(),
            sources: source_ids,
            source_items,
            visible_sources,
            locked_sources: having(|flags| flags.locked),
            source_volumes: flags
                .iter()
                .map(|flags| (flags.id.clone(), flags.volume_percent))
                .collect(),
            muted_sources: having(|flags| flags.muted),
            mic_muted: match runtime.initialized {
                true => crate::runtime::global_audio::microphones_muted(),
                false => None,
            },
            audio_options: flags
                .iter()
                .map(|flags| (flags.id.clone(), flags.audio.clone()))
                .collect(),
            volume_locked_sources: having(|flags| flags.volume_locked),
            transition_kind: Some(runtime.program_transition_kind.clone()),
            themes: self
                .themes
                .borrow_mut()
                .get_or_insert_with(crate::settings::themes::installed_themes)
                .clone(),
            imported_theme: self.imported_theme.clone(),
            imported_template: self.imported_template.clone(),
            notice: self.notice.clone(),
            data_migration: self.data_migration.clone(),
            transition_duration_ms: runtime.program_transition_duration_ms,
            transition_params: runtime.program_transition_params.clone(),
            transition_profiles: runtime.transition_profiles.clone(),
            transition_profile: runtime.transition_profile.clone(),
            source_transforms,
            audio_levels,
            last_error: self.last_error.clone(),
            settings: self
                .settings
                .as_ref()
                .map(crate::settings::core::redact_settings),
            plugins: catalog.plugins,
            plugin_profiles: catalog.plugin_profiles,
            plugin_profile_states: catalog.plugin_profile_states,
            available_source_types: catalog.source_types,
            active_plugin_profile: self.active_plugin_profile.clone(),
            enabled_plugin_modules: self.enabled_modules_snapshot(),
            select_options: self.select_options.clone(),
            stats: self.stats(),
            media: crate::sources::media::statuses(runtime, &sources),
        })
    }

    fn shutdown(&mut self) -> Result<(), BackendError> {
        self.autosave_now();
        self.pages.clear();
        let result =
            crate::runtime::init::shutdown_with_platform(&mut self.runtime, &*self.platform);
        if let Err(message) = &result {
            self.last_error = Some(message.clone());
        } else {
            self.last_error = None;
            // The catalogs describe loaded modules; drop them with the
            // runtime so a later snapshot never serves a stale list.
            self.select_options = None;
        }
        Ok(())
    }
}

impl ObsBackendRuntime {
    /// Applies one command against the real backend. Every variant maps onto a
    /// revo-backend call; undo/redo history (not yet migrated off the Tauri
    /// command journal) is recorded as a no-op.
    pub(crate) fn apply(&mut self, command: BackendCommand) -> Result<String, String> {
        use BackendCommand::{StartRecording, StartReplay, StartStreaming};
        // Without libobs there is nothing to create an output with; it crashes.
        if matches!(command, StartRecording | StartReplay | StartStreaming)
            && !self.runtime.initialized
        {
            return Err("OBS is not running. Start it first.".into());
        }
        match command {
            BackendCommand::SaveSettings { settings } => {
                let message = crate::settings::core::settings_save(settings)?;
                self.settings = crate::settings::core::settings_get().ok();
                self.apply_audio_devices();
                self.apply_video_settings()?;
                Ok(message)
            }
            BackendCommand::SetStudioMode(enabled) => {
                self.studio_mode = enabled;
                Ok(format!("studio mode: {enabled}"))
            }
            BackendCommand::SetRealtimeRefresh(enabled) => {
                self.realtime_refresh = enabled;
                Ok(format!("realtime refresh: {enabled}"))
            }
            BackendCommand::RefreshSelectOptions => {
                if !self.runtime.initialized {
                    return Err("OBS not initialized".into());
                }
                self.refresh_select_options();
                Ok("select options refreshed".into())
            }
            BackendCommand::StartObs => {
                // Plugins keep globals that point at what obs_shutdown freed
                // (text-freetype2 crashes), so a second start needs a new process.
                if self.obs_was_stopped {
                    return Err("restart the engine to start OBS again".into());
                }
                let started = crate::runtime::init::start_with_platform(
                    &mut self.runtime,
                    &*self.platform,
                    self.root_dir.clone(),
                );
                if started.is_ok() {
                    // Publish the live Settings catalogs once libobs is up
                    // (plan §6–8): encoders come from the loaded modules and
                    // the audio catalog from pulse/alsa.
                    self.refresh_select_options();
                    self.restore_collection();
                    self.apply_audio_devices();
                }
                started
            }
            BackendCommand::MigrateData { from } => {
                if !self.runtime.output_record.is_null()
                    || !self.runtime.output_stream.is_null()
                    || self.runtime.replay.is_some()
                    || self.runtime.virtual_camera.is_some()
                {
                    return Err(
                        "stop the recording, the stream, the replay buffer, and the \
                                virtual camera first"
                            .into(),
                    );
                }
                crate::settings::migration::plan(&from)
            }
            BackendCommand::DeclineMigration => {
                let answered = crate::settings::migration::decline();
                if let Some(migration) = &mut self.data_migration {
                    migration.ask = false;
                }
                answered
            }
            BackendCommand::StopObs => {
                self.autosave_now();
                self.select_options = None;
                self.pages.clear();
                self.obs_was_stopped |= self.runtime.core_started;
                crate::runtime::init::shutdown_with_platform(&mut self.runtime, &*self.platform)
            }
            BackendCommand::StartRecording => {
                let path = self.resolve_record_path();
                recording::start_recording(&mut self.runtime, path)
            }
            BackendCommand::StopRecording => {
                self.recording_follows_stream = false;
                recording::stop_recording(&mut self.runtime)
            }
            BackendCommand::SetRecordingPaused(paused) => {
                recording::set_paused(&mut self.runtime, paused)
            }
            BackendCommand::SplitRecording => recording::split(&self.runtime),
            BackendCommand::AddRecordingChapter => recording::add_chapter(&mut self.runtime),
            BackendCommand::OpenDevTools(id) => {
                crate::sources::browser_native::open_dev_tools(&self.runtime, &id)
            }
            BackendCommand::StartReplay => {
                let path = self.resolve_record_path();
                crate::runtime::replay::start(&mut self.runtime, &path)
            }
            BackendCommand::StopReplay => {
                self.replay_follows_stream = false;
                crate::runtime::replay::stop(&mut self.runtime);
                Ok("Replay buffer stopped".into())
            }
            BackendCommand::SaveReplay => crate::runtime::replay::save(&self.runtime),
            BackendCommand::StartVirtualCamera => {
                crate::runtime::virtual_camera::start(&mut self.runtime)
            }
            BackendCommand::StopVirtualCamera => {
                crate::runtime::virtual_camera::stop(&mut self.runtime);
                Ok("Virtual camera stopped".into())
            }
            BackendCommand::TakeScreenshot { scene } => {
                let path = self.resolve_record_path();
                let write =
                    crate::runtime::screenshot::take(&mut self.runtime, scene.as_deref(), &path)?;
                let done = self.screenshots.0.clone();
                std::thread::Builder::new()
                    .name("screenshot".into())
                    .spawn(move || done.send(write()))
                    .map_err(|e| format!("the screenshot was not saved: {e}"))?;
                Ok("Saving the screenshot…".into())
            }
            BackendCommand::SetSourcesVisible {
                visible,
                all_scenes,
            } => crate::scenes::scene_items::set_all_visible(&self.runtime, visible, all_scenes)
                .map(|count| format!("sources visible: {visible} ({count})")),
            BackendCommand::StartStreaming => {
                let settings = crate::settings::core::settings_get()?;
                if settings.stream_key == revo_core::settings::KEPT_SECRET {
                    return Err("the stream key is locked in the system password store".into());
                }
                let target =
                    streaming::StreamTarget::new(&settings.stream_url, &settings.stream_key)?;
                let started = streaming::start_streaming_to(&mut self.runtime, &target)?;
                use crate::settings::output_config::enabled;
                if enabled(&settings, "replay_on_stream") && self.runtime.replay.is_none() {
                    let path = self.resolve_record_path();
                    match crate::runtime::replay::start(&mut self.runtime, &path) {
                        Ok(_) => self.replay_follows_stream = true,
                        Err(error) => self.last_error = Some(error),
                    }
                }
                let record = enabled(&settings, "auto_record_on_stream");
                if !record || !self.runtime.output_record.is_null() {
                    return Ok(started);
                }
                // The stream runs either way; a failed recording is reported.
                let path = self.resolve_record_path();
                match recording::start_recording(&mut self.runtime, path) {
                    Ok(message) => {
                        self.recording_follows_stream = true;
                        Ok(format!("{started}; {message}"))
                    }
                    Err(error) => {
                        let message = format!("the automatic recording did not start: {error}");
                        crate::runtime::output_monitor::record_failed(&mut self.runtime, message);
                        Ok(started)
                    }
                }
            }
            BackendCommand::StopStreaming => {
                let stopped = streaming::stop_streaming(&mut self.runtime);
                self.stop_what_follows_stream();
                stopped
            }
            BackendCommand::ForcePreviewResolution => {
                self.preview_resolution_requests += 1;
                Ok("preview resolution refresh requested".into())
            }
            BackendCommand::SelectScene(name) => {
                scene_ops::set_current_scene(&mut self.runtime, name)
            }
            BackendCommand::RenameScene { from, to } => {
                scene_ops::rename_scene(&mut self.runtime, from, to)
            }
            BackendCommand::ReorderScene { name, to_index } => {
                scene_ops::reorder_scene(&mut self.runtime, name.clone(), to_index)
                    .map(|()| format!("scene reordered: {name} -> {to_index}"))
            }
            BackendCommand::SetSceneLock { name, locked } => {
                scene_ops::set_scene_lock(&mut self.runtime, name, locked)
            }
            BackendCommand::RemoveScene(name) => {
                let before = crate::scenes::collection_io::build_collection_json(&self.runtime);
                let removed = scene_ops::remove_scene(&mut self.runtime, name.clone())?;
                if self.removed_scenes.len() == MAX_REMOVED_SCENES {
                    self.removed_scenes.pop_front();
                }
                self.removed_scenes
                    .extend(before.ok().map(|before| (name.trim().to_string(), before)));
                Ok(removed)
            }
            BackendCommand::RestoreScene(name) => {
                let known = self.removed_scenes.iter().rposition(|(n, _)| *n == name);
                match known.and_then(|index| self.removed_scenes.remove(index)) {
                    Some((name, before)) => crate::scenes::collection_io::restore_scene(
                        &mut self.runtime,
                        &before,
                        &name,
                    ),
                    // The engine was replaced since.
                    None => scene_ops::create_scene(&mut self.runtime, name),
                }
            }
            BackendCommand::AddScene(name) => scene_ops::create_scene(&mut self.runtime, name),
            BackendCommand::DuplicateScene { from, to } => {
                scene_ops::duplicate_scene(&mut self.runtime, &from, &to)
            }
            BackendCommand::PasteFilters { from, to } => {
                source_ops::paste_filters(&self.runtime, &from, &to)
            }
            BackendCommand::SetMicrophonesMuted(muted) => match self.runtime.initialized {
                true => crate::runtime::global_audio::mute_microphones(muted),
                false => Err("OBS is not running".into()),
            },
            BackendCommand::AddSource {
                name,
                source_type,
                params,
            } => {
                let id = self.free_source_id(&name);
                source_ops::create_source(
                    &mut self.runtime,
                    revo_core::models::SourceCreate {
                        id,
                        name,
                        source_type,
                        params,
                    },
                )
            }
            BackendCommand::AddExistingSource(name) => {
                let id = self.free_source_id(&name);
                source_ops::add_existing_source(&mut self.runtime, id, name)
            }
            BackendCommand::AddSceneAsSource(name) => {
                let id = self.free_source_id(&name);
                source_ops::place_scene(&mut self.runtime, &id, &name, &Default::default())
                    .map(|()| format!("added scene {name}"))
            }
            BackendCommand::SelectSource(id) => {
                self.selected_source = Some(id.clone());
                Ok(format!("selected source: {id}"))
            }
            BackendCommand::ToggleSourceVisibility(id) => {
                let visible = crate::collect_sources(&self.runtime)
                    .iter()
                    .find(|source| source.id == id)
                    .map(|source| source.visible)
                    .ok_or_else(|| format!("unknown source id: {id}"))?;
                source_ops::set_source_visible(&self.runtime, id.clone(), !visible)
                    .map(|()| format!("visibility: {id} -> {}", !visible))
            }
            BackendCommand::ToggleSourceLock(id) => {
                let locked = source_flags::with_scene_item(&self.runtime, &id, |item, _| {
                    // SAFETY: the item is alive for this call.
                    unsafe {
                        let locked = !revo_lib::obs::obs_sceneitem_locked(item);
                        revo_lib::obs::obs_sceneitem_set_locked(item, locked);
                        locked
                    }
                })?;
                Ok(format!("source lock: {id} -> {locked}"))
            }
            BackendCommand::MoveSource { id, direction } => {
                let direction = move_direction_label(direction);
                source_ops::move_source(&self.runtime, id.clone(), direction.to_string())
                    .map(|()| format!("source moved: {id} {direction}"))
            }
            BackendCommand::ReorderSource { id, to_index } => {
                source_ops::reorder_source(&self.runtime, id.clone(), to_index)
                    .map(|()| format!("source moved: {id} -> {to_index}"))
            }
            BackendCommand::SetSourceFilters { id, filters } => {
                source_ops::set_source_filters(&self.runtime, id.clone(), filters)
                    .map(|message| format!("source filters updated: {id}: {message}"))
            }
            BackendCommand::UpdateSource { update } => update_source_runtime(self, update)
                .map(|message| format!("source updated: {message}")),
            BackendCommand::RemoveSource(id) => {
                source_ops::remove_source(&mut self.runtime, id.clone()).map(|message| {
                    if self.selected_source.as_deref() == Some(id.as_str()) {
                        self.selected_source = None;
                    }
                    message
                })
            }
            BackendCommand::SetSourceVolume { id, percent } => {
                let volume = revo_core::service::clamp_volume_percent(percent);
                update_source_runtime(
                    self,
                    SourceUpdateBuilder::new(id.clone())
                        .param("volume_percent".to_string(), volume.to_string())
                        .update()?,
                )
                .map(|message| format!("source volume: {id} -> {volume}% ({message})"))
            }
            BackendCommand::SetSourceMuted { id, muted } => update_source_runtime(
                self,
                SourceUpdateBuilder::new(id.clone())
                    .param("muted".to_string(), muted.to_string())
                    .update()?,
            )
            .map(|message| format!("source muted: {id} -> {muted} ({message})")),
            BackendCommand::ControlMedia { id, action } => {
                crate::sources::media::control(&self.runtime, &id, action)
            }
            BackendCommand::SetSourceVolumeLocked { id, locked } => {
                source_flags::with_scene_item(&self.runtime, &id, |_, source| {
                    // SAFETY: the source is alive for this call.
                    unsafe { source_flags::set_volume_locked(source, locked) }
                })?;
                Ok(format!("source volume lock: {id} -> {locked}"))
            }
            BackendCommand::SetTransition {
                kind,
                duration_ms,
                params,
                profile,
            } => {
                let set = scene_ops::set_program_transition(
                    &mut self.runtime,
                    &kind,
                    duration_ms,
                    params,
                )?;
                self.runtime.transition_profile = profile;
                Ok(set)
            }
            BackendCommand::SetTransitionProfiles(profiles) => {
                scene_ops::set_transition_profiles(&mut self.runtime, profiles)
            }
            BackendCommand::StudioCut { scene } => scene_ops::switch_program_scene(
                &mut self.runtime,
                &scene,
                scene_ops::ProgramSwitch::Cut,
            ),
            BackendCommand::StudioFade { scene, duration_ms } => scene_ops::switch_program_scene(
                &mut self.runtime,
                &scene,
                scene_ops::ProgramSwitch::Fade { duration_ms },
            ),
            BackendCommand::StudioTransition { scene, duration_ms } => {
                scene_ops::switch_program_scene(
                    &mut self.runtime,
                    &scene,
                    scene_ops::ProgramSwitch::Configured { duration_ms },
                )
            }
            BackendCommand::SetSourceTransform {
                id,
                x,
                y,
                width,
                height,
                rotation,
                crop,
            } => {
                apply_transform_command(self, &id, x, y, width, height, rotation)?;
                match crop {
                    Some(crop) => apply_crop(self, id, crop),
                    None => Ok(format!("transform applied to {id}")),
                }
            }
            BackendCommand::SetPluginProfile {
                profile_name,
                modules,
            } => {
                let available: HashSet<String> =
                    crate::settings::plugins_profiles::list_runtime_plugins_internal()?
                        .into_iter()
                        .map(|plugin| plugin.module_name)
                        .collect();
                let normalized = revo_core::plugins::normalize_enabled_modules(modules, &available);
                let profile = PluginProfile {
                    enabled_modules: normalized.clone(),
                };
                crate::settings::plugins_profiles::plugin_profile_save_internal(
                    &profile_name,
                    &profile,
                )?;
                crate::settings::plugin_trust::approve_modules(&normalized)?;
                match self
                    .plugin_profiles
                    .iter_mut()
                    .find(|existing| existing.profile_name == profile_name)
                {
                    Some(existing) => existing.enabled_modules = normalized.clone(),
                    None => self.plugin_profiles.push(PluginProfileState {
                        profile_name: profile_name.clone(),
                        enabled_modules: normalized.clone(),
                    }),
                }
                self.sync_module_map(&normalized);
                Ok(format!("saved plugin profile '{profile_name}'"))
            }
            BackendCommand::SetActivePluginProfile(name) => {
                let profile =
                    crate::settings::plugins_profiles::plugin_profile_get_internal(&name)?;
                // Remembered across restarts, where it decides what is loaded.
                let name = crate::settings::plugins_profiles::plugin_profile_set_active(name)?;
                self.active_plugin_profile = Some(name);
                self.sync_module_map(&profile.enabled_modules);
                Ok(format!(
                    "activated plugin profile '{}'",
                    self.active_plugin_profile.as_deref().unwrap_or_default()
                ))
            }
            BackendCommand::ExportRevoSceneCollection { path } => {
                let json = crate::scenes::collection_io::export_scene_collection(&self.runtime)?;
                crate::scenes::collection_io::export_scene_collection_to_file(json, path, None)
            }
            BackendCommand::ImportRevoSceneCollection { path } => {
                let json = crate::utils::fs::read_limited(std::path::Path::new(&path))
                    .map_err(|e| format!("failed to read '{path}': {e}"))?;
                crate::scenes::collection_io::import_scene_collection(&mut self.runtime, json)
            }
            BackendCommand::ExportObsSceneCollection { path } => {
                let json =
                    crate::scenes::collection_io::export_scene_collection_obs(&self.runtime)?;
                crate::scenes::collection_io::export_scene_collection_to_file(json, path, None)
            }
            BackendCommand::ImportObsSceneCollection { path } => {
                let json = crate::utils::fs::read_limited(std::path::Path::new(&path))
                    .map_err(|e| format!("failed to read '{path}': {e}"))?;
                crate::scenes::collection_io::import_scene_collection(&mut self.runtime, json)
            }
            BackendCommand::ImportTemplate(template) => {
                let imported = crate::scenes::templates::import(&mut self.runtime, *template)?;
                let count = |count: usize, what: &str| match count {
                    1 => format!("1 {what}"),
                    count => format!("{count} {what}s"),
                };
                let mut message = match imported.scenes {
                    0 => format!("Added {}.", count(imported.items, "source")),
                    scenes => format!(
                        "Added {} with {}.",
                        count(scenes, "scene"),
                        count(imported.items, "source")
                    ),
                };
                if imported.hidden > 0 {
                    message += " Browser sources are hidden until you check their address and \
                                show them.";
                }
                if !imported.failed.is_empty() {
                    message += &format!(" Not created: {}.", imported.failed.join(", "));
                }
                self.imported_template =
                    (self.imported_template.0.wrapping_add(1), message.clone());
                Ok(message)
            }
            BackendCommand::ImportTheme { path } => {
                let id = crate::settings::themes::import_theme_file(std::path::Path::new(&path))?;
                *self.themes.borrow_mut() = None;
                self.imported_theme = (self.imported_theme.0.wrapping_add(1), id.clone());
                Ok(format!("theme installed: {id}"))
            }
            BackendCommand::RemoveTheme(id) => {
                *self.themes.borrow_mut() = None;
                crate::settings::themes::remove_theme(&id)
            }
            BackendCommand::ExportProfile {
                path,
                include_stream_key,
            } => crate::settings::profile_obs::export_profile_to_file(path, include_stream_key),
            BackendCommand::ImportProfile { path } => {
                let json = crate::utils::fs::read_limited(std::path::Path::new(&path))
                    .map_err(|e| format!("failed to read '{path}': {e}"))?;
                let message = crate::settings::profile_obs::import_profile_obs(json)?;
                self.settings = crate::settings::core::settings_get().ok();
                self.apply_audio_devices();
                self.apply_video_settings()?;
                Ok(message)
            }
        }
    }

    /// Brings a running libobs in line with the saved video settings.
    /// Ends a recording the stream has started, along with the stream.
    fn stop_what_follows_stream(&mut self) {
        if std::mem::take(&mut self.recording_follows_stream) {
            let _ = recording::stop_recording(&mut self.runtime);
        }
        if std::mem::take(&mut self.replay_follows_stream) {
            crate::runtime::replay::stop(&mut self.runtime);
        }
    }

    fn apply_audio_devices(&mut self) {
        if let Some(settings) = self.settings.as_ref() {
            crate::runtime::global_audio::apply(&mut self.runtime, settings);
        }
    }

    fn apply_video_settings(&mut self) -> Result<(), String> {
        let Some(settings) = self.settings.as_ref().filter(|_| self.runtime.initialized) else {
            return Ok(());
        };
        let config = crate::settings::output_config::VideoConfig::from_settings(settings);
        let rescale = settings.autorescale_inputs.unwrap_or(false);
        let before = self.runtime.video_config.map(|config| config.base);
        let placements = before
            .filter(|before| *before != config.base && before.0 > 0 && before.1 > 0)
            .map(|before| {
                (
                    before,
                    crate::scenes::scene_items::placements(&self.runtime),
                )
            });
        crate::settings::video_settings::apply_video_config(&mut self.runtime, config)
            .map_err(|error| format!("settings saved, but video is unchanged: {error}"))?;
        if let Some((before, placements)) = placements {
            let factor = if rescale {
                (
                    config.base.0 as f32 / before.0 as f32,
                    config.base.1 as f32 / before.1 as f32,
                )
            } else {
                (1.0, 1.0)
            };
            crate::scenes::scene_items::place(placements, factor);
            self.collection_dirty_since.get_or_insert_with(Instant::now);
        }
        Ok(())
    }

    /// Whether an output changed state on its own since the last call.
    pub(crate) fn poll_outputs(&mut self) -> bool {
        let mut messages = crate::runtime::output_monitor::poll(&mut self.runtime);
        if self.disk_checked.elapsed() >= DISK_CHECK_INTERVAL {
            self.disk_checked = Instant::now();
            if let Some(message) = crate::runtime::recording::stop_if_disk_full(&mut self.runtime) {
                messages.get_or_insert_with(Vec::new).push(message);
            }
        }
        let next_file = recording::poll_file(&mut self.runtime);
        let replay = crate::runtime::replay::poll(&mut self.runtime);
        let (camera, camera_failure) = crate::runtime::virtual_camera::poll(&mut self.runtime);
        let mut changed = next_file.is_some() || replay != Default::default() || camera;
        if let Some(failure) = camera_failure {
            messages.get_or_insert_with(Vec::new).push(failure);
        }
        while let Ok(screenshot) = self.screenshots.1.try_recv() {
            changed = true;
            match screenshot {
                Ok(path) => {
                    let path = path.to_string_lossy().into_owned();
                    self.tell(format!("Screenshot saved: {path}"), false);
                    self.notice.file = Some(path);
                }
                Err(error) => self.tell(error, true),
            }
        }
        if let Some(path) = next_file {
            self.tell(format!("Recording continues in {path}"), false);
            self.notice.file = Some(path);
        }
        if let Some(path) = replay.saved {
            let text = match path.is_empty() {
                true => "Replay saved".to_string(),
                false => format!("Replay saved: {path}"),
            };
            self.tell(text, false);
            self.notice.file = Some(path).filter(|path| !path.is_empty());
        }
        if let Some(failure) = replay.failure {
            messages.get_or_insert_with(Vec::new).push(failure);
        }
        let Some(messages) = messages else {
            return changed;
        };
        // The stream ended on its own.
        if self.runtime.output_stream.is_null() {
            self.stop_what_follows_stream();
        }
        if let Some(message) = messages.into_iter().last() {
            self.last_error = Some(message);
        }
        true
    }

    /// Writes pending scene edits once they have settled. Called between
    /// requests by the engine loop.
    pub(crate) fn autosave_if_due(&mut self) {
        if self
            .collection_dirty_since
            .is_some_and(|since| since.elapsed() >= AUTOSAVE_DELAY)
        {
            self.autosave_now();
        }
    }

    fn autosave_now(&mut self) {
        if self.collection_dirty_since.is_none()
            || !self.autosave_allowed
            || !self.runtime.initialized
        {
            return;
        }
        let saved = crate::scenes::collection_io::build_collection_json(&self.runtime)
            .and_then(crate::scenes::collection_io::autosave_scene_collection);
        match saved {
            Ok(_) => self.collection_dirty_since = None,
            Err(error) => {
                // Retry after another delay instead of on every loop turn.
                self.collection_dirty_since = Some(Instant::now());
                self.last_error = Some(format!("scene autosave failed: {error}"));
            }
        }
    }

    /// Puts a message in front of the user with the next snapshot.
    fn tell(&mut self, text: String, important: bool) {
        self.notice = revo_core::service::Notice {
            count: self.notice.count.wrapping_add(1),
            text,
            important,
            file: None,
        };
    }

    /// Restores the autosaved collection after startup. A collection that does
    /// not restore completely (a missing plugin, for example) is copied aside
    /// first, because the next autosave would drop what could not be loaded.
    fn restore_collection(&mut self) {
        self.autosave_allowed = true;
        self.collection_dirty_since = None;
        let Ok(path) = collection_io::autosave_path() else {
            return;
        };
        if !path.is_file() {
            return;
        }
        let restored = std::fs::read_to_string(&path)
            .map_err(|e| format!("failed to read scene collection: {e}"))
            .and_then(|json| collection_io::restore_scene_collection(&mut self.runtime, json));
        let problem = match restored {
            Ok(skipped) if skipped.is_empty() => return,
            Ok(skipped) => format!("sources not restored: {}", collection_io::listed(&skipped)),
            Err(error) => error,
        };
        match crate::utils::atomic::preserve(&path, "unrestored") {
            Ok(copy) => {
                eprintln!("[scenes] {problem}; original kept as {}", copy.display());
                self.tell(
                    format!(
                        "Your scenes were not restored completely: {problem}. The original is \
                         kept as {}.",
                        copy.display()
                    ),
                    true,
                );
            }
            Err(error) => {
                self.autosave_allowed = false;
                eprintln!("[scenes] {problem}; autosave disabled, backup failed: {error}");
                self.tell(
                    format!(
                        "Your scenes were not restored completely: {problem}. They could not be \
                         backed up either ({error}), so changes are not saved."
                    ),
                    true,
                );
            }
        }
    }

    fn resolve_record_path(&self) -> String {
        crate::settings::core::settings_get()
            .ok()
            .map(|settings| settings.record_path)
            .filter(|path| !path.trim().is_empty())
            .or_else(|| Some(revo_core::settings::default_record_path()))
            .unwrap_or_default()
    }
}

fn update_source_runtime(
    backend: &mut ObsBackendRuntime,
    mut update: revo_core::models::SourceUpdate,
) -> Result<String, String> {
    // The list of scenes has to learn a new name as well.
    let scene = source_flags::with_scene_item(&backend.runtime, &update.id, |_, source| {
        let mut scenes = backend.runtime.scenes.iter();
        let scene = scenes.find(|(_, scene)| scene.scene_source == source);
        scene.map(|(name, _)| name.clone())
    });
    if let Ok(Some(scene)) = scene {
        let name = std::mem::take(&mut update.name);
        if !name.trim().is_empty() && name.trim() != scene {
            scene_ops::rename_scene(&mut backend.runtime, scene, name)?;
        }
    }
    source_ops::update_source(&backend.runtime, update)
}

/// URL-style slug for generated source ids: lowercase, non-alphanumeric
/// characters collapse to dashes.
fn slugify_source_name(name: &str) -> String {
    let slug: String = name
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        "source".to_string()
    } else {
        trimmed.to_string()
    }
}

fn move_direction_label(direction: MoveDirection) -> &'static str {
    match direction {
        MoveDirection::Up => "up",
        MoveDirection::Down => "down",
        MoveDirection::Top => "top",
        MoveDirection::Bottom => "bottom",
    }
}

/// Applies one SetSourceTransform command: `pos`/`rot` move through
/// `apply_sceneitem_transform` directly and pixel width/height are turned
/// into item scale against the source's current base size read from
/// `get_sceneitem_transforms` (kept exact even when dimensions drift).
fn apply_transform_command(
    backend: &mut ObsBackendRuntime,
    id: &str,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    rotation: i32,
) -> Result<String, String> {
    let mut params: HashMap<String, String> = HashMap::new();
    params.insert("pos_x".to_string(), x.to_string());
    params.insert("pos_y".to_string(), y.to_string());
    params.insert("rot".to_string(), rotation.to_string());

    if let Ok(transforms) = source_ops::get_sceneitem_transforms(&backend.runtime) {
        if let Some(entry) = transforms.get(id) {
            let base_width = get_i32(entry, "base_width");
            let base_height = get_i32(entry, "base_height");
            if base_width > 0 && base_height > 0 && width > 0 && height > 0 {
                let scale_x = (width as f32) / (base_width as f32);
                let scale_y = (height as f32) / (base_height as f32);
                params.insert("scale_x".to_string(), scale_x.to_string());
                params.insert("scale_y".to_string(), scale_y.to_string());
            }
        }
    }

    source_ops::apply_sceneitem_transform(&backend.runtime, id.to_string(), params)
}

fn get_i32(json: &serde_json::Value, key: &str) -> i32 {
    json.get(key)
        .and_then(|value| value.as_str())
        // Positions are fractional; parsing them as integers would yield 0.
        .and_then(|raw| raw.trim().parse::<f64>().ok())
        .map(|value| value.round() as i32)
        .or_else(|| {
            json.get(key)
                .and_then(|value| value.as_i64())
                .map(|value| value as i32)
        })
        .unwrap_or(0)
}

fn apply_crop(backend: &ObsBackendRuntime, id: String, crop: Crop) -> Result<String, String> {
    let params = [
        ("crop_left", crop.left),
        ("crop_top", crop.top),
        ("crop_right", crop.right),
        ("crop_bottom", crop.bottom),
    ];
    let params = params.map(|(key, value)| (key.to_string(), value.max(0).to_string()));
    source_ops::apply_sceneitem_transform(&backend.runtime, id, params.into())
}

fn transform_value_to_placed_sources(json: &serde_json::Value) -> Result<Vec<PlacedSource>, ()> {
    let object = json.as_object().ok_or(())?;
    let mut out = Vec::new();
    for (id, value) in object {
        let x = get_i32(value, "pos_x");
        let y = get_i32(value, "pos_y");
        let width = get_i32(value, "item_width");
        let height = get_i32(value, "item_height");
        let rotation = get_i32(value, "rot");
        if width == 0 && height == 0 && x == 0 && y == 0 && rotation == 0 {
            continue;
        }
        out.push(PlacedSource {
            id: id.clone(),
            x,
            y,
            width,
            height,
            rotation,
            base: (get_i32(value, "base_width"), get_i32(value, "base_height")),
            anchor: (get_i32(value, "anchor_x"), get_i32(value, "anchor_y")),
            crop: Crop {
                left: get_i32(value, "crop_left"),
                top: get_i32(value, "crop_top"),
                right: get_i32(value, "crop_right"),
                bottom: get_i32(value, "crop_bottom"),
            },
        });
    }
    Ok(out)
}

/// Helper to assemble a typed `SourceUpdate`.
struct SourceUpdateBuilder {
    id: String,
    params: HashMap<String, String>,
}

impl SourceUpdateBuilder {
    fn new(id: String) -> Self {
        Self {
            id,
            params: HashMap::new(),
        }
    }

    fn param(mut self, key: String, value: String) -> Self {
        self.params.insert(key, value);
        self
    }

    fn update(self) -> Result<revo_core::models::SourceUpdate, String> {
        Ok(revo_core::models::SourceUpdate {
            id: self.id,
            name: String::new(),
            source_type: String::new(),
            params: self.params,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn movable() -> ObsBackendRuntime {
        ObsBackendRuntime::new(None, Box::new(NativeObsPlatform))
    }

    #[test]
    fn new_runtime_defaults_track_libobs_reference_values() {
        let runtime = movable();
        assert_eq!(runtime.runtime.program_transition_kind, "cut");
        assert_eq!(runtime.runtime.program_transition_duration_ms, 300);
        assert!(!runtime.runtime.initialized);
        assert_eq!(runtime.last_error, None);
    }

    #[test]
    fn transform_value_converts_into_placed_scene_items() {
        let json = serde_json::json!({
            "accent": {
                "pos_x": "60.4",
                "pos_y": "29.5",
                "anchor_x": "1",
                "crop_left": "40",
                "crop_right": "20",
                "scale_x": "0.5",
                "rot": "0",
                "base_width": "640",
                "item_width": "320",
                "item_height": "180"
            },
            "title": {
                "pos_x": "0",
                "pos_y": "0",
                "rot": "0",
                "item_width": "0",
                "item_height": "0"
            }
        });
        let placed = transform_value_to_placed_sources(&json).unwrap();
        assert_eq!(
            placed,
            vec![PlacedSource {
                id: "accent".into(),
                x: 60,
                y: 30,
                width: 320,
                height: 180,
                rotation: 0,
                base: (640, 0),
                crop: Crop {
                    left: 40,
                    right: 20,
                    ..Crop::default()
                },
                anchor: (1, 0),
            }]
        );
    }

    #[test]
    fn only_scene_edits_schedule_an_autosave() {
        assert!(changes_collection(&BackendCommand::AddScene("a".into())));
        assert!(!changes_collection(&BackendCommand::SetStudioMode(true)));
        assert!(!changes_collection(&BackendCommand::StartObs));
    }

    #[test]
    fn move_direction_labels_map_to_svelte_order_strings() {
        assert_eq!(move_direction_label(MoveDirection::Up), "up");
        assert_eq!(move_direction_label(MoveDirection::Down), "down");
        assert_eq!(move_direction_label(MoveDirection::Top), "top");
        assert_eq!(move_direction_label(MoveDirection::Bottom), "bottom");
    }

    #[test]
    fn plugin_profile_commands_persist_and_apply() {
        let mut backend = movable();
        backend
            .apply(BackendCommand::SetPluginProfile {
                profile_name: "native-test".into(),
                modules: vec!["obs-websocket".into()],
            })
            .expect("profile save should succeed");
        let snapshot = backend.snapshot().expect("snapshot should build");
        assert!(snapshot
            .plugin_profiles
            .iter()
            .any(|name| name == "native-test"));
        // Module enablement normalizes against the discovered module list;
        // the test runtime discovers nothing, so the persisted profile
        // stores an empty set. The profile tabs read exactly what the
        // backend persisted (the mock test covers the full module
        // round-trip without normalization).
        let saved_state = snapshot
            .plugin_profile_states
            .iter()
            .find(|state| state.profile_name == "native-test")
            .expect("saved profile state in snapshot");
        assert_eq!(saved_state.enabled_modules, Vec::<String>::new());

        backend
            .apply(BackendCommand::SetActivePluginProfile("native-test".into()))
            .expect("profile activation should succeed");
        let snapshot = backend.snapshot().expect("snapshot should build");
        assert_eq!(
            snapshot.active_plugin_profile.as_deref(),
            Some("native-test")
        );
    }
}
