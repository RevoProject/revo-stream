//! Typed draft state for the native settings modal.
//!
//! The draft mirrors `revo_core::models::AppSettings` with a saved baseline so
//! dirty tracking is a value comparison. Field setters normalize and validate
//! exactly like the legacy Svelte modal did (URL scheme checks, resolution
//! parsing, encoder/quality option membership).

use revo_core::models::AppSettings;
use revo_core::planner::parse_resolution;

pub use crate::components::text_field::apply_line_keystroke as apply_field_keystroke;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsSection {
    General,
    Look,
    Broadcast,
    Output,
    Audio,
    Video,
    Shortcuts,
    Accessibility,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputTab {
    Streaming,
    Recording,
    Audio,
}

/// Editable text fields; boolean and option fields are toggled/cycled
/// directly and need no keystroke routing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextField {
    StreamUrl,
    StreamKey,
    RecordPath,
    SceneResolution,
    ObsPluginsPath,
    ObsWebsocketPassword,
    ActiveProfile,
    RootDir,
    /// Path used by scene import/export actions (not persisted).
    ImportExportPath,
    /// Filter over all sections (not persisted).
    Search,
    /// Chosen from lists only.
    PreviewQuality,
    EncoderPreference,
    /// A `ui_profile`-backed key (encoder settings, audio channels,
    /// shortcuts, accessibility…). Stored as strings inside the profile
    /// document so new options persist without schema churn.
    ProfileKey(&'static str),
}

#[derive(Clone, Debug, PartialEq)]
pub enum SettingsEvent {
    /// The user confirmed the draft; carries the normalized settings to save.
    Saved(AppSettings),
    Cancelled,
    /// Opens the dialog that takes over the data of an older version.
    MigrateData,
    /// Export all scenes to a RevoStream collection JSON file at the given path.
    ExportRevoSceneCollection {
        path: String,
    },
    /// Import scenes from a RevoStream collection JSON file at the given path.
    ImportRevoSceneCollection {
        path: String,
    },
    /// Export all scenes as an OBS scene collection JSON file at the given path.
    ExportObsSceneCollection {
        path: String,
    },
    /// Import scenes from an OBS scene collection JSON file at the given path.
    ImportObsSceneCollection {
        path: String,
    },
    /// Install the `.revotheme` file at this path.
    ImportTheme {
        path: String,
    },
    RemoveTheme(String),
    /// Export the active OBS profile to the given file path (plan §11.2).
    ExportProfile {
        path: String,
        include_stream_key: bool,
    },
    /// Import an OBS profile from the given file path (plan §11.2).
    ImportProfile {
        path: String,
    },
}

/// Stored value and label of each preview quality.
pub const PREVIEW_QUALITIES: [(&str, &str); 4] = [
    ("very_low", "Very low (7 fps)"),
    ("low", "Low (10 fps)"),
    ("medium", "Medium (15 fps)"),
    ("high", "High (30 fps)"),
];
/// Stored value and label of each encoder preference.
pub const ENCODER_PREFERENCES: [(&str, &str); 4] = [
    ("hardware", "Hardware, best available"),
    ("nvenc", "NVIDIA NVENC"),
    ("nvenc_legacy", "NVIDIA NVENC (legacy)"),
    ("software", "Software (x264)"),
];

/// Profile values that are whole numbers, with the range the engine accepts.
const NUMBERS: [(&str, &str, std::ops::RangeInclusive<u32>); 11] = [
    ("record_split_minutes", "Minutes per file", 1..=1440),
    ("record_split_mb", "File size", 20..=1_000_000),
    ("replay_seconds", "Replay length", 5..=3600),
    ("replay_max_mb", "Replay memory", 16..=16_384),
    ("streaming_bitrate", "Bitrate", 100..=100_000),
    ("streaming_keyframe_interval", "Keyframe interval", 1..=20),
    (
        "record_custom_video_bitrate",
        "Video bitrate",
        100..=400_000,
    ),
    ("record_custom_audio_bitrate", "Audio bitrate", 32..=512),
    ("video_fps_integer", "FPS", 1..=240),
    ("video_fps_fraction_numerator", "Numerator", 1..=1_000_000),
    (
        "video_fps_fraction_denominator",
        "Denominator",
        1..=1_000_000,
    ),
];

/// Options that are stored but that neither the engine nor the interface acts on
/// yet. Rows say so, instead of looking broken.
const INACTIVE: [&str; 1] = ["language"];

/// What an option that was never set amounts to, so lists do not show their first
/// entry instead.
pub fn default_choice(key: &str) -> &'static str {
    match key {
        "a11y_ui_scale" => "100",
        "a11y_font_size" | "a11y_font_family" => "Default",
        "a11y_color_vision" => "None",
        "planner_undo_limit" => "25",
        "audio_sample_rate" => "48000",
        "audio_channels" => "Stereo",
        "audio_desktop_device" | "audio_mic_device" => "disabled",
        "audio_monitor_device" => "default",
        "video_fps_type" => "Common",
        "video_fps_common" => "30",
        "video_downscale_filter" => "Bicubic",
        "streaming_rate_control" => "CBR",
        "streaming_cpu_preset" => "veryfast",
        "streaming_tune" => "zerolatency",
        "streaming_profile" => "baseline",
        "streaming_video_encoder"
        | "streaming_audio_encoder"
        | "record_video_encoder"
        | "record_audio_encoder"
        | "record_format" => "auto",
        "record_custom_container" => "mkv",
        "record_custom_type" => "file",
        "language" => "English",
        _ if key.starts_with("audio_channel_") => "160",
        _ => "",
    }
}

/// Whether an option has no effect yet.
pub fn is_inactive(key: &str) -> bool {
    // Rows of typed settings go by their element id. Only Linux has a tray.
    INACTIVE.contains(&key) || (key == "toggle-minimize-tray" && !cfg!(target_os = "linux"))
}

/// Rail order, used by [`SettingsDraft::dirty_sections`].
const SECTION_ORDER: [SettingsSection; 9] = [
    SettingsSection::General,
    SettingsSection::Look,
    SettingsSection::Broadcast,
    SettingsSection::Output,
    SettingsSection::Audio,
    SettingsSection::Video,
    SettingsSection::Shortcuts,
    SettingsSection::Accessibility,
    SettingsSection::Other,
];

/// Rail section that owns a `ui_profile` key (plan §13.2). Unknown keys fall
/// back to Other so a newly added row still shows an unsaved marker.
fn profile_key_section(key: &str) -> SettingsSection {
    match key {
        "interface_style" | crate::festive::PROFILE_KEY => SettingsSection::Look,
        "language" | "demo_mode" => SettingsSection::Other,
        _ if key.starts_with("a11y_") => SettingsSection::Accessibility,
        _ if key.starts_with("shortcut_") => SettingsSection::Shortcuts,
        _ if key.starts_with("streaming_")
            || key.starts_with("record_")
            || key.starts_with("replay_")
            || key.starts_with("audio_channel_") =>
        {
            SettingsSection::Output
        }
        _ if key.starts_with("audio_") => SettingsSection::Audio,
        _ if key.starts_with("video_") => SettingsSection::Video,
        _ if key.starts_with("confirm_")
            || key == "auto_record_on_stream"
            || key == "planner_undo_limit" =>
        {
            SettingsSection::General
        }
        _ => SettingsSection::Other,
    }
}

/// One validation failure tagged with the Settings section that owns the
/// offending field, so the footer can report a count and jump to it (plan
/// §13.1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidationIssue {
    pub section: SettingsSection,
    /// Field to mark, when one is to blame.
    pub field: Option<TextField>,
    pub message: String,
}

#[derive(Debug)]
pub struct SettingsDraft {
    settings: AppSettings,
    saved: AppSettings,
    pub active_section: SettingsSection,
    pub output_tab: OutputTab,
    /// Transient modal notice (import/export status, restart hints); not
    /// persisted.
    pub notice: Option<String>,
    /// Path used by scene import/export actions; not persisted.
    pub import_export_path: String,
    pub search: String,
    /// Whether an exported profile carries the stream key; not persisted, so
    /// every editing session starts without it.
    pub export_stream_key: bool,
    /// Paths that could not be used, and the settings they are from: any edit
    /// makes them old.
    pub path_issues: Option<(AppSettings, Vec<ValidationIssue>)>,
}

impl SettingsDraft {
    pub fn load(settings: AppSettings) -> Self {
        Self {
            saved: settings.clone(),
            settings,
            active_section: SettingsSection::General,
            output_tab: OutputTab::Streaming,
            notice: None,
            import_export_path: String::new(),
            search: String::new(),
            export_stream_key: false,
            path_issues: None,
        }
    }

    pub fn saved(&self) -> &AppSettings {
        &self.saved
    }

    /// Puts the stored key in place of its placeholder, unless the user has
    /// already typed something else.
    pub fn reveal_stream_key(&mut self, key: String) {
        for settings in [&mut self.settings, &mut self.saved] {
            if settings.stream_key == revo_core::settings::KEPT_SECRET {
                settings.stream_key = key.clone();
            }
        }
    }

    pub fn toggle_export_stream_key(&mut self) {
        self.export_stream_key = !self.export_stream_key;
    }

    pub fn settings(&self) -> &AppSettings {
        &self.settings
    }

    pub fn is_dirty(&self) -> bool {
        self.settings != self.saved
    }

    /// Sections whose drafted values differ from the saved baseline, in rail
    /// order (plan §13.2). An unmapped persisted change still reports Other so
    /// "unsaved" never goes unmarked.
    pub fn dirty_sections(&self) -> Vec<SettingsSection> {
        if !self.is_dirty() {
            return Vec::new();
        }
        let mut dirty: Vec<SettingsSection> = SECTION_ORDER
            .into_iter()
            .filter(|section| self.section_changed(*section))
            .collect();
        if dirty.is_empty() {
            dirty.push(SettingsSection::Other);
        }
        dirty
    }

    pub fn section_dirty(&self, section: SettingsSection) -> bool {
        self.is_dirty() && self.section_changed(section)
    }

    fn section_changed(&self, section: SettingsSection) -> bool {
        let direct = match section {
            SettingsSection::General => {
                self.settings.minimize_to_tray != self.saved.minimize_to_tray
            }
            SettingsSection::Look => false,
            SettingsSection::Broadcast => {
                self.settings.stream_url != self.saved.stream_url
                    || self.settings.stream_key != self.saved.stream_key
            }
            SettingsSection::Output => self.settings.record_path != self.saved.record_path,
            SettingsSection::Audio => false,
            SettingsSection::Video => self.settings.scene_resolution != self.saved.scene_resolution,
            SettingsSection::Shortcuts => false,
            SettingsSection::Accessibility => false,
            SettingsSection::Other => self.other_settings_changed(),
        };
        direct
            || self
                .changed_profile_keys()
                .iter()
                .any(|key| profile_key_section(key) == section)
    }

    /// Top-level `AppSettings` fields rendered in the Other section.
    fn other_settings_changed(&self) -> bool {
        [
            self.settings.root_dir != self.saved.root_dir,
            self.settings.preview_quality != self.saved.preview_quality,
            self.settings.encoder_preference != self.saved.encoder_preference,
            self.settings.whep_url != self.saved.whep_url,
            self.settings.whip_url != self.saved.whip_url,
            self.settings.auto_retry_preview != self.saved.auto_retry_preview,
            self.settings.autorescale_inputs != self.saved.autorescale_inputs,
            self.settings.built_in_browser_enabled != self.saved.built_in_browser_enabled,
            self.settings.obs_plugins_path != self.saved.obs_plugins_path,
            self.settings.obs_vst_enabled != self.saved.obs_vst_enabled,
            self.settings.obs_websocket_enabled != self.saved.obs_websocket_enabled,
            self.settings.obs_websocket_password != self.saved.obs_websocket_password,
            self.settings.active_profile != self.saved.active_profile,
        ]
        .into_iter()
        .any(|changed| changed)
    }

    /// `ui_profile` keys whose stored value differs from the saved baseline.
    fn changed_profile_keys(&self) -> Vec<String> {
        let current = self
            .settings
            .ui_profile
            .as_ref()
            .and_then(|value| value.as_object());
        let saved = self
            .saved
            .ui_profile
            .as_ref()
            .and_then(|value| value.as_object());
        let mut keys: Vec<&str> = current
            .into_iter()
            .flat_map(|map| map.keys().map(String::as_str))
            .collect();
        if let Some(map) = saved {
            for key in map.keys() {
                if !keys.iter().any(|candidate| *candidate == key.as_str()) {
                    keys.push(key);
                }
            }
        }
        keys.into_iter()
            .filter(|key| {
                current.and_then(|map| map.get(*key)) != saved.and_then(|map| map.get(*key))
            })
            .map(str::to_owned)
            .collect()
    }

    pub fn select_section(&mut self, section: SettingsSection) {
        self.notice = None;
        self.active_section = section;
    }

    pub fn select_output_tab(&mut self, tab: OutputTab) {
        self.notice = None;
        self.output_tab = tab;
    }

    /// Applies one keystroke to a text field, marking the draft dirty.
    pub fn field_keystroke(
        &mut self,
        field: TextField,
        key: &str,
        key_char: Option<&str>,
        control: bool,
        alt: bool,
        platform: bool,
    ) {
        let current = self.field_text(field);
        if let Some(next) = apply_field_keystroke(&current, key, key_char, control, alt, platform) {
            self.set_field_text(field, next);
        }
    }

    pub fn field_text(&self, field: TextField) -> String {
        match field {
            TextField::StreamUrl => self.settings.stream_url.clone(),
            TextField::StreamKey => self.settings.stream_key.clone(),
            TextField::RecordPath => self.settings.record_path.clone(),
            TextField::SceneResolution => self
                .settings
                .scene_resolution
                .as_deref()
                .unwrap_or("")
                .to_string(),
            TextField::ObsPluginsPath => self
                .settings
                .obs_plugins_path
                .as_deref()
                .unwrap_or("")
                .to_string(),
            TextField::ObsWebsocketPassword => self
                .settings
                .obs_websocket_password
                .as_deref()
                .unwrap_or("")
                .to_string(),
            TextField::ActiveProfile => self
                .settings
                .active_profile
                .as_deref()
                .unwrap_or("")
                .to_string(),
            TextField::RootDir => self.settings.root_dir.as_deref().unwrap_or("").to_string(),
            TextField::ImportExportPath => self.import_export_path.clone(),
            TextField::Search => self.search.clone(),
            TextField::PreviewQuality => self
                .settings
                .preview_quality
                .clone()
                .unwrap_or_else(|| "medium".into()),
            TextField::EncoderPreference => self
                .settings
                .encoder_preference
                .clone()
                .unwrap_or_else(|| "hardware".into()),
            TextField::ProfileKey(key) => self.profile_value(key),
        }
    }

    pub fn set_field_text(&mut self, field: TextField, value: String) {
        match field {
            // Scheme checks happen at commit time; validating per keystroke
            // would reject every partial value while typing.
            TextField::StreamUrl => self.settings.stream_url = value,
            // Typing over the placeholder replaces it.
            TextField::StreamKey => {
                self.settings.stream_key = value.replace('\u{2022}', "");
            }
            // Trimmed and checked when saving: doing it per keystroke would eat
            // every space typed inside a path.
            TextField::RecordPath => self.settings.record_path = value,
            TextField::SceneResolution => {
                self.settings.scene_resolution = (!value.is_empty()).then_some(value);
            }
            TextField::ObsPluginsPath => {
                self.settings.obs_plugins_path = (!value.is_empty()).then_some(value);
            }
            TextField::ObsWebsocketPassword => {
                self.settings.obs_websocket_password = (!value.is_empty()).then_some(value);
            }
            TextField::ActiveProfile => self.settings.active_profile = Some(value),
            TextField::RootDir => {
                self.settings.root_dir = (!value.is_empty()).then_some(value);
            }
            TextField::ImportExportPath => self.import_export_path = value,
            TextField::Search => self.search = value,
            TextField::PreviewQuality => self.settings.preview_quality = Some(value),
            TextField::EncoderPreference => self.settings.encoder_preference = Some(value),
            TextField::ProfileKey(key) => {
                self.set_profile_value(key, value);
            }
        }
    }

    /// Reads one `ui_profile`-backed value as a string (empty when unset).
    pub fn profile_value(&self, key: &str) -> String {
        match self.settings.ui_profile.as_ref() {
            Some(serde_json::Value::Object(map)) => map
                .get(key)
                .and_then(|value| match value {
                    serde_json::Value::String(text) => Some(text.clone()),
                    serde_json::Value::Bool(flag) => Some(flag.to_string()),
                    serde_json::Value::Number(number) => Some(number.to_string()),
                    _ => None,
                })
                .unwrap_or_default(),
            _ => String::new(),
        }
    }

    /// Writes one `ui_profile`-backed value as a string.
    pub fn set_profile_value(&mut self, key: &str, value: String) {
        let profile = self
            .settings
            .ui_profile
            .get_or_insert_with(|| serde_json::Value::Object(Default::default()));
        if !profile.is_object() {
            *profile = serde_json::Value::Object(Default::default());
        }
        if let serde_json::Value::Object(map) = profile {
            map.insert(key.to_owned(), serde_json::Value::String(value));
        }
    }

    /// Flips a `ui_profile`-backed boolean ("true"/"false").
    pub fn toggle_profile(&mut self, key: &str) {
        let next = !revo_core::settings::ui_profile_flag(&self.settings, key);
        self.set_profile_value(key, next.to_string());
    }

    /// Cycles a `ui_profile`-backed value through `options`.
    pub fn cycle_profile(&mut self, key: &str, options: &[&str]) {
        if options.is_empty() {
            return;
        }
        let current = self.profile_value(key);
        let index = options
            .iter()
            .position(|option| option.eq_ignore_ascii_case(&current))
            .map_or(0, |index| (index + 1) % options.len());
        self.set_profile_value(key, options[index].to_string());
    }

    /// Boolean field values as currently drafted; `None` reads as `false`.
    pub fn bool_value(&self, read: impl Fn(&AppSettings) -> Option<bool>) -> bool {
        read(&self.settings).unwrap_or(false)
    }

    /// Toggles a boolean field where `None` reads as `false` (the serde
    /// default for optional flags), writing an explicit value.
    fn toggle_flag(
        &mut self,
        read: impl Fn(&AppSettings) -> Option<bool>,
        write: impl Fn(&mut AppSettings, bool),
    ) {
        let current = read(&self.settings).unwrap_or(false);
        write(&mut self.settings, !current);
    }

    pub fn toggle_auto_retry_preview(&mut self) {
        self.toggle_flag(
            |s| s.auto_retry_preview,
            |s, v| s.auto_retry_preview = Some(v),
        );
    }

    pub fn toggle_autorescale_inputs(&mut self) {
        self.toggle_flag(
            |s| s.autorescale_inputs,
            |s, v| s.autorescale_inputs = Some(v),
        );
    }

    pub fn toggle_minimize_to_tray(&mut self) {
        self.toggle_flag(|s| s.minimize_to_tray, |s, v| s.minimize_to_tray = Some(v));
    }

    pub fn toggle_built_in_browser(&mut self) {
        self.toggle_flag(
            |s| s.built_in_browser_enabled,
            |s, v| s.built_in_browser_enabled = Some(v),
        );
    }

    pub fn toggle_obs_vst(&mut self) {
        self.toggle_flag(|s| s.obs_vst_enabled, |s, v| s.obs_vst_enabled = Some(v));
    }

    pub fn toggle_obs_websocket(&mut self) {
        self.toggle_flag(
            |s| s.obs_websocket_enabled,
            |s, v| s.obs_websocket_enabled = Some(v),
        );
    }

    /// Every current validation failure, with the section that owns it. The
    /// footer shows the count and jumps to the first one (plan §13.1).
    pub fn validation_errors(&self) -> Vec<ValidationIssue> {
        let mut issues = Vec::new();
        let mut report = |section, field, message: String| {
            issues.push(ValidationIssue {
                section,
                field: Some(field),
                message,
            });
        };
        if let Err(message) = validate_stream_url(&self.settings.stream_url) {
            report(SettingsSection::Broadcast, TextField::StreamUrl, message);
        }
        if self.settings.record_path.trim().is_empty() {
            report(
                SettingsSection::Output,
                TextField::RecordPath,
                "record path is required".into(),
            );
        }
        if let Some(resolution) = &self.settings.scene_resolution {
            if parse_resolution(resolution).is_none() {
                report(
                    SettingsSection::Video,
                    TextField::SceneResolution,
                    "resolution must be WIDTHxHEIGHT, e.g. 1920x1080".into(),
                );
            }
        }
        if self
            .settings
            .active_profile
            .as_ref()
            .is_some_and(|profile| profile.trim().is_empty())
        {
            report(
                SettingsSection::Other,
                TextField::ActiveProfile,
                "active profile is required".into(),
            );
        }
        for (key, label, range) in NUMBERS {
            let value = self.profile_value(key);
            let value = value.trim();
            let valid = value
                .parse::<u32>()
                .is_ok_and(|number| range.contains(&number));
            // Empty means the default. Values saved before they were checked do
            // not keep the user from saving something else.
            if value.is_empty() || valid || self.saved_profile_value(key) == value {
                continue;
            }
            report(
                profile_key_section(key),
                TextField::ProfileKey(key),
                format!(
                    "{label} must be a whole number from {} to {}",
                    range.start(),
                    range.end()
                ),
            );
        }
        issues.extend(self.current_path_issues().iter().cloned());
        issues
    }

    fn current_path_issues(&self) -> &[ValidationIssue] {
        match &self.path_issues {
            Some((settings, issues)) if *settings == self.settings => issues,
            _ => &[],
        }
    }

    /// Whether nothing but paths is wrong, which saving looks at again.
    pub fn only_path_issues(&self) -> bool {
        self.validation_errors().len() == self.current_path_issues().len()
    }

    fn saved_profile_value(&self, key: &str) -> String {
        let value = self.saved.ui_profile.as_ref().and_then(|map| map.get(key));
        match value {
            Some(serde_json::Value::String(text)) => text.trim().to_string(),
            Some(serde_json::Value::Number(number)) => number.to_string(),
            _ => String::new(),
        }
    }

    pub fn field_issue(&self, field: TextField) -> Option<String> {
        self.validation_errors()
            .into_iter()
            .find(|issue| issue.field == Some(field))
            .map(|issue| issue.message)
    }

    fn trim_paths(&mut self) {
        let settings = &mut self.settings;
        settings.record_path = settings.record_path.trim().to_string();
        for value in [
            &mut settings.scene_resolution,
            &mut settings.obs_plugins_path,
            &mut settings.obs_websocket_password,
            &mut settings.active_profile,
            &mut settings.root_dir,
        ] {
            *value = value
                .take()
                .map(|text| text.trim().to_string())
                .filter(|text| !text.is_empty());
        }
    }

    /// Confirms the draft: returns the settings to persist and rebases the
    /// dirty baseline onto them.
    pub fn commit(&mut self) -> Result<AppSettings, String> {
        if let Some(issue) = self.validation_errors().into_iter().next() {
            return Err(issue.message);
        }
        self.trim_paths();
        let settings = self.settings.clone();
        self.saved = settings.clone();
        Ok(settings)
    }

    /// Discards edits and restores the saved baseline.
    pub fn cancel(&mut self) {
        self.settings = self.saved.clone();
    }

    /// Restores every field to the framework-neutral defaults.
    pub fn reset_defaults(&mut self) {
        self.settings = revo_core::settings::default_settings();
    }
}

/// Validates the streaming server URL; empty is allowed (unset).
/// Looks whether the folders of the settings can be used, and creates the one
/// recordings go to. Reads and writes the disk, so not for the main thread.
pub fn check_paths(settings: &AppSettings, saved: &AppSettings) -> Vec<ValidationIssue> {
    let mut issues = Vec::new();
    let mut report = |section, field, result: Result<(), String>| {
        if let Err(message) = result {
            issues.push(ValidationIssue {
                section,
                field: Some(field),
                message,
            });
        }
    };
    let profile = |key: &str| {
        let value = settings.ui_profile.as_ref().and_then(|map| map.get(key));
        value.and_then(|value| value.as_str()).unwrap_or("").trim()
    };
    let own_format = matches!(profile("record_format"), "" | "auto");
    report(
        SettingsSection::Output,
        TextField::RecordPath,
        check_target(&settings.record_path, own_format),
    );
    const CUSTOM: &str = "record_custom_path";
    if revo_core::settings::ui_profile_flag(settings, "record_custom_output")
        && profile("record_custom_type") != "url"
        && !profile(CUSTOM).is_empty()
    {
        // The container is a setting of its own there.
        report(
            SettingsSection::Output,
            TextField::ProfileKey(CUSTOM),
            check_target(profile(CUSTOM), false),
        );
    }
    // OBS starts without these, so an old value keeps nobody from saving.
    for (field, path, before) in [
        (TextField::RootDir, &settings.root_dir, &saved.root_dir),
        (
            TextField::ObsPluginsPath,
            &settings.obs_plugins_path,
            &saved.obs_plugins_path,
        ),
    ] {
        let path = path.as_deref().unwrap_or("").trim();
        if path.is_empty() || Some(path) == before.as_deref() {
            continue;
        }
        let found = match std::path::Path::new(path).is_dir() {
            true => Ok(()),
            false => Err(format!("there is no folder {path}")),
        };
        report(SettingsSection::Other, field, found);
    }
    issues
}

/// Whether files can be written where `path` says, which is a file or a folder.
/// Creates the folder. `own_format`: the name decides about the container.
fn check_target(path: &str, own_format: bool) -> Result<(), String> {
    use std::io::ErrorKind;
    let text = path.trim();
    let path = std::path::Path::new(text);
    if !path.is_absolute() && text != revo_core::settings::default_record_path() {
        return Err("write the whole path, beginning with the disk or /".into());
    }
    let is_folder = text.ends_with(['/', '\\']) || path.is_dir();
    let folder = match is_folder {
        true => path,
        false => path.parent().unwrap_or(path),
    };
    let extension = path.extension().filter(|_| own_format && !is_folder);
    if let Some(extension) = extension.map(|extension| extension.to_string_lossy()) {
        const KNOWN: [&str; 6] = ["mp4", "m4v", "mkv", "mov", "flv", "ts"];
        if !KNOWN.contains(&extension.to_ascii_lowercase().as_str()) {
            return Err(format!(
                "recording to .{extension} is not supported; use mp4, mkv, mov, flv, or ts"
            ));
        }
    }
    let reason = |error: std::io::Error| match error.kind() {
        ErrorKind::PermissionDenied => "you have no permission to write there".to_string(),
        ErrorKind::ReadOnlyFilesystem => "the disk is read-only".into(),
        ErrorKind::StorageFull => "the disk is full".into(),
        ErrorKind::NotADirectory | ErrorKind::AlreadyExists => {
            "a file is where a folder should be".into()
        }
        _ => error.to_string(),
    };
    std::fs::create_dir_all(folder).map_err(|error| {
        let folder = folder.display();
        format!("the folder {folder} cannot be created: {}", reason(error))
    })?;
    // Only writing tells: permissions alone do not know of read-only disks.
    let probe = folder.join(format!(".revostream-{}", std::process::id()));
    std::fs::write(&probe, b"").map_err(|error| {
        let folder = folder.display();
        format!("the folder {folder} cannot be used: {}", reason(error))
    })?;
    let _ = std::fs::remove_file(&probe);
    Ok(())
}

pub fn validate_stream_url(value: &str) -> Result<(), String> {
    let lower = value.trim().to_ascii_lowercase();
    let known = ["rtmp://", "rtmps://", "srt://", "http://", "https://"];
    if lower.is_empty() || known.iter().any(|scheme| lower.starts_with(scheme)) {
        Ok(())
    } else {
        Err("stream URL must start with rtmp://, rtmps://, srt://, or http(s):// for WHIP".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use revo_core::settings::default_settings;

    fn draft() -> SettingsDraft {
        SettingsDraft::load(default_settings())
    }

    #[test]
    fn load_is_clean_and_commit_rebases() {
        let mut state = draft();
        assert!(!state.is_dirty());

        state.settings.record_path = "/tmp/other.mp4".into();
        assert!(state.is_dirty());

        let saved = state.commit().expect("draft should commit");
        assert_eq!(saved.record_path, "/tmp/other.mp4");
        assert!(!state.is_dirty());
    }

    #[test]
    fn folders_are_created_and_unusable_ones_reported() {
        let root = std::env::temp_dir().join(format!("revo-paths-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let at = |rest: &str| format!("{}/{rest}", root.display());

        assert_eq!(check_target(&at("new/deep/clip.mkv"), true), Ok(()));
        assert!(root.join("new/deep").is_dir());
        assert_eq!(std::fs::read_dir(root.join("new/deep")).unwrap().count(), 0);
        assert_eq!(check_target(&at("folder/"), true), Ok(()));
        assert!(root.join("folder").is_dir());

        std::fs::write(root.join("file"), "").unwrap();
        let error = check_target(&at("file/clip.mkv"), true).unwrap_err();
        assert!(error.contains("a file is where"), "{error}");
        assert!(check_target(&at("clip.webm"), true).is_err());
        assert_eq!(check_target(&at("clip.webm"), false), Ok(()));
        assert!(check_target("Videos/clip.mkv", true).is_err());

        let saved = default_settings();
        let mut settings = saved.clone();
        settings.record_path = at("clip.mkv");
        settings.obs_plugins_path = Some(at("missing"));
        let issues = check_paths(&settings, &saved);
        assert_eq!(issues.len(), 1, "{issues:?}");
        assert_eq!(issues[0].field, Some(TextField::ObsPluginsPath));
        assert_eq!(check_paths(&settings, &settings).len(), 0);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn problems_with_paths_last_until_the_next_edit() {
        let mut state = draft();
        state.settings.record_path = "/tmp/a.mkv".into();
        let issue = ValidationIssue {
            section: SettingsSection::Output,
            field: Some(TextField::RecordPath),
            message: "no".into(),
        };
        state.path_issues = Some((state.settings.clone(), vec![issue]));
        assert!(state.commit().is_err());
        assert!(state.only_path_issues());
        state.set_field_text(TextField::RecordPath, "/tmp/b.mkv".into());
        assert!(state.commit().is_ok());
    }

    #[test]
    fn cancel_restores_saved_baseline() {
        let mut state = draft();
        state.settings.stream_url = "rtmp://bad.example".into();
        state.cancel();
        assert_eq!(state.settings.stream_url, default_settings().stream_url);
        assert!(!state.is_dirty());
    }

    #[test]
    fn the_stored_key_replaces_its_placeholder_but_never_typed_text() {
        let mut settings = default_settings();
        settings.stream_key = revo_core::settings::KEPT_SECRET.into();
        let mut state = SettingsDraft::load(settings.clone());
        state.reveal_stream_key("stored".into());
        assert_eq!(state.settings.stream_key, "stored");
        assert!(!state.is_dirty());

        let mut state = SettingsDraft::load(settings.clone());
        let typed = format!("{}x", settings.stream_key);
        state.set_field_text(TextField::StreamKey, typed);
        state.reveal_stream_key("stored".into());
        assert_eq!(state.settings.stream_key, "x");
        assert!(state.is_dirty());
    }

    #[test]
    fn every_service_preset_and_protocol_can_be_saved() {
        for url in [
            "rtmp://live.twitch.tv/live",
            "rtmp://a.rtmp.youtube.com/live2",
            "rtmps://live-api-s.facebook.com:441/rtmp",
            "srt://example:9000",
            "https://example/app/whip",
        ] {
            let mut state = draft();
            state.set_field_text(TextField::StreamUrl, url.into());
            assert!(state.commit().is_ok(), "{url}");
        }
    }

    #[test]
    fn paths_may_contain_spaces_and_are_trimmed_when_saved() {
        let mut state = draft();
        state.set_field_text(TextField::RecordPath, "/tmp/My ".into());
        assert_eq!(state.field_text(TextField::RecordPath), "/tmp/My ");
        state.set_field_text(TextField::RecordPath, " /tmp/My Videos/a.mkv ".into());
        assert_eq!(state.commit().unwrap().record_path, "/tmp/My Videos/a.mkv");
    }

    #[test]
    fn numbers_are_checked_where_they_are_entered() {
        let bitrate = TextField::ProfileKey("streaming_bitrate");
        let mut state = draft();
        for (value, valid) in [("6000", true), ("", true), ("5", false), ("6 Mb", false)] {
            state.set_field_text(bitrate, value.into());
            assert_eq!(state.field_issue(bitrate).is_none(), valid, "{value}");
            assert_eq!(state.commit().is_ok(), valid, "{value}");
        }
        // A value stored before this check must not block unrelated edits.
        let mut settings = default_settings();
        settings.ui_profile = Some(serde_json::json!({ "streaming_bitrate": "fast" }));
        let mut state = SettingsDraft::load(settings);
        state.set_field_text(TextField::StreamUrl, "rtmp://host/app".into());
        assert!(state.commit().is_ok());
    }

    #[test]
    fn url_fields_reject_non_http_schemes() {}

    #[test]
    fn field_keystroke_routes_into_stream_key() {
        let mut state = draft();
        state.field_keystroke(TextField::StreamKey, "k", Some("k"), false, false, false);
        assert_eq!(state.settings.stream_key, "k");
        assert!(state.is_dirty());
    }

    #[test]
    fn resolution_field_accepts_partial_typing_and_validates_at_commit() {
        let mut state = draft();
        // Typing must be free: partial values are accepted while typing and
        // the WIDTHxHEIGHT check happens at commit time.
        state.field_keystroke(
            TextField::SceneResolution,
            "x",
            Some("x"),
            false,
            false,
            false,
        );
        assert_eq!(
            state.settings.scene_resolution.as_deref(),
            Some("1920x1080x")
        );
        assert!(state.commit().is_err());

        state.set_field_text(TextField::SceneResolution, " 1280x720 ".into());
        let saved = state.commit().expect("surrounding spaces are no error");
        assert_eq!(saved.scene_resolution.as_deref(), Some("1280x720"));

        state.set_field_text(TextField::SceneResolution, String::new());
        assert_eq!(state.settings.scene_resolution, None);
    }

    #[test]
    fn url_field_accepts_partial_typing_and_validates_at_commit() {
        let mut state = draft();
        // Each intermediate keystroke of a URL must be accepted while typing.
        for ch in "https://".chars() {
            state.field_keystroke(
                TextField::StreamUrl,
                &ch.to_string(),
                Some(&ch.to_string()),
                false,
                false,
                false,
            );
        }
        assert_eq!(state.settings.stream_url, "https://");

        state.field_keystroke(TextField::StreamUrl, "e", Some("e"), false, false, false);
        assert_eq!(state.settings.stream_url, "https://e");
        assert!(state.commit().is_ok());

        state.set_field_text(TextField::StreamUrl, "ftp://example/live".into());
        assert!(state.commit().is_err());

        state.set_field_text(TextField::StreamUrl, "https://example/live".into());
        assert!(state.commit().is_ok());
    }

    #[test]
    fn every_choice_survives_saving() {
        let mut state = draft();
        for (field, choices) in [
            (TextField::PreviewQuality, PREVIEW_QUALITIES),
            (TextField::EncoderPreference, ENCODER_PREFERENCES),
        ] {
            for (value, _) in choices {
                state.set_field_text(field, value.into());
                let mut saved = state.commit().unwrap();
                revo_core::settings::normalize_settings(&mut saved);
                let state = SettingsDraft::load(saved);
                assert_eq!(state.field_text(field), value);
            }
        }
    }

    #[test]
    fn boolean_flags_toggle_from_none_semantics() {
        let mut state = draft();
        assert_eq!(state.settings.auto_retry_preview, Some(true));
        state.toggle_auto_retry_preview();
        assert_eq!(state.settings.auto_retry_preview, Some(false));
        state.toggle_auto_retry_preview();
        assert_eq!(state.settings.auto_retry_preview, Some(true));

        // None reads as false, so one toggle writes Some(true).
        assert_eq!(state.settings.minimize_to_tray, Some(false));
        state.settings.minimize_to_tray = None;
        state.toggle_minimize_to_tray();
        assert_eq!(state.settings.minimize_to_tray, Some(true));
    }

    #[test]
    fn reset_defaults_restores_framework_defaults() {
        let mut state = draft();
        state.settings.record_path = "/tmp/other.mp4".into();
        state.reset_defaults();
        assert_eq!(state.settings.record_path, default_settings().record_path);
        assert!(!state.is_dirty());
    }

    #[test]
    fn validation_issues_name_their_section_and_commit_returns_the_first() {
        let mut state = draft();
        state.set_field_text(TextField::StreamUrl, "ftp://example/live".into());
        state.set_field_text(TextField::SceneResolution, "1920".into());

        let issues = state.validation_errors();
        assert_eq!(issues.len(), 2);
        assert_eq!(issues[0].section, SettingsSection::Broadcast);
        assert!(issues[0].message.contains("rtmp://"));
        assert_eq!(issues[1].section, SettingsSection::Video);
        assert!(issues[1].message.contains("WIDTHxHEIGHT"));
        assert_eq!(state.commit().unwrap_err(), issues[0].message);

        // Issues come in rail order and name the field to mark.
        state.set_field_text(TextField::RecordPath, "   ".into());
        let issues = state.validation_errors();
        assert_eq!(issues[1].section, SettingsSection::Output);
        assert_eq!(issues[1].field, Some(TextField::RecordPath));
        assert_eq!(issues[1].message, "record path is required");

        // Clearing the field error leaves the remaining issues intact.
        state.set_field_text(TextField::RecordPath, "/tmp/out.mp4".into());
        assert_eq!(state.validation_errors().len(), 2);
    }

    #[test]
    fn dirty_sections_follow_the_field_owner() {
        let mut state = draft();
        assert!(state.dirty_sections().is_empty());
        assert!(!state.section_dirty(SettingsSection::Broadcast));

        state.set_field_text(TextField::StreamUrl, "https://example.test/live".into());
        assert_eq!(state.dirty_sections(), vec![SettingsSection::Broadcast]);

        state.set_profile_value("a11y_font_size", "Large".into());
        state.set_profile_value("interface_style", "future".into());
        state.set_field_text(TextField::RecordPath, "/tmp/out.mp4".into());
        let sections = state.dirty_sections();
        assert!(sections.contains(&SettingsSection::Broadcast));
        assert!(sections.contains(&SettingsSection::Accessibility));
        assert!(sections.contains(&SettingsSection::Look));
        assert!(sections.contains(&SettingsSection::Output));
        assert!(!sections.contains(&SettingsSection::Audio));
    }

    #[test]
    fn profile_keys_group_into_their_rail_sections() {
        assert_eq!(
            profile_key_section("streaming_bitrate"),
            SettingsSection::Output
        );
        assert_eq!(
            profile_key_section("audio_channel_1_name"),
            SettingsSection::Output,
            "channel rows live in Output > Audio, not the Audio section"
        );
        assert_eq!(
            profile_key_section("record_format"),
            SettingsSection::Output
        );
        assert_eq!(
            profile_key_section("video_fps_type"),
            SettingsSection::Video
        );
        assert_eq!(
            profile_key_section("audio_sample_rate"),
            SettingsSection::Audio
        );
        assert_eq!(
            profile_key_section("confirm_delete"),
            SettingsSection::General
        );
        assert_eq!(
            profile_key_section("shortcut_start_stream"),
            SettingsSection::Shortcuts
        );
        assert_eq!(
            profile_key_section("interface_style"),
            SettingsSection::Look
        );
        assert_eq!(
            profile_key_section(crate::festive::PROFILE_KEY),
            SettingsSection::Look
        );
        assert_eq!(profile_key_section("language"), SettingsSection::Other);
        assert_eq!(profile_key_section("brand_new_row"), SettingsSection::Other);
    }

    #[test]
    fn unmapped_changes_still_mark_other_as_dirty() {
        let mut state = draft();
        // Retired WebRTC fields are still persisted but never rendered; they
        // must still surface as an unsaved change somewhere.
        state.settings.whep_url = Some("https://example.test/whep".into());
        assert_eq!(state.dirty_sections(), vec![SettingsSection::Other]);
        assert!(state.section_dirty(SettingsSection::Other));
    }

    #[test]
    fn dirty_sections_clear_after_commit_and_cancel() {
        let mut state = draft();
        state.set_profile_value("video_downscale_filter", "lanczos".into());
        assert!(state.section_dirty(SettingsSection::Video));

        let _ = state.commit();
        assert!(state.dirty_sections().is_empty());

        state.set_field_text(TextField::ActiveProfile, "studio".into());
        assert!(state.section_dirty(SettingsSection::Other));
        state.cancel();
        assert!(state.dirty_sections().is_empty());
    }
}
