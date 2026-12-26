use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui::{
    div, prelude::*, px, rgb, size, svg, App, Application, AssetSource, Bounds, Context, Entity,
    IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Render, SharedString,
    Subscription, TitlebarOptions, Window, WindowBounds, WindowHandle, WindowOptions,
};
use revo_core::models::AppSettings;
use revo_core::service::{BackendCommand, BackendError, BackendSnapshot, MoveDirection};

#[cfg(feature = "obs-backend")]
use gpui::RenderImage;

use crate::services::AnyBackend;
#[cfg(feature = "obs-backend")]
use crate::services::{
    capture_preview_frame, capture_scene_frame, preview_frame_image, unless_shown,
};

use crate::{
    actions::{
        AuxiliaryWindowKind, ComponentEvent, ContextMenuAction, ContextMenuTarget, DropdownField,
        QuickSourceAction,
    },
    components::{
        color_picker::{ColorPickerEvent, ColorPickerPopup},
        context_menu::{ContextMenuEvent, WorkspaceContextMenu},
        dropdown_picker::{DropdownPickerEvent, DropdownPickerPopup},
        font_picker::{FontPickerEvent, FontPickerPopup},
        home::{
            DemoMode, HeaderBar, HeaderBarState, MediaBar, SceneItem, ScenesPanel, SourceItem,
            SourcesPanel,
        },
        icon::icon,
        modal::{
            first_page, AddSceneEvent, AddSceneModal, AddSourceEvent, AddSourceModal, Import,
            MigrationEvent, MigrationModal, Page, PluginsEvent, PluginsModal, SettingsEvent,
            SettingsModal, SourcePropertiesEvent, SourcePropertiesModal, TemplatesEvent,
            TemplatesModal, Then, WelcomeEvent, WelcomeModal, PUSH_TO_TALK,
        },
        modal_shell::{
            action_button, modal_card, modal_shell_with_body, ButtonKind, ModalConfig, ModalSize,
        },
        modules::{
            audio_mixer::{AudioChannel, AudioMixerPanel, MixerEvent},
            audio_mixer_advanced_modal::{AdvancedDraft, AudioMixerAdvancedModal, Monitoring},
            audio_mixer_context_menu::AudioMixerContextMenu,
            graphic_planner::{GraphicPlannerPanel, PlannerApplyItem, PlannerEvent},
            transitions::{TransitionEvent, TransitionsPanel},
        },
        quick_modal::{QuickActionEvent, QuickActionModal},
        scroll_area::ScrollArea,
    },
    theme::RevoTheme,
    windows::{
        debug_console::DebugConsoleWindow, frame::framed, interact::InteractWindow,
        preview::PreviewWindow,
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutMode {
    Wide,
    Medium,
    Compact,
}

/// The lists that take turns in a narrow window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelKind {
    Scenes,
    Sources,
}

/// Smallest height of the lower panels unless the user makes them lower.
const BAND_HEIGHT: f32 = 240.;
/// Room for two tools beside each other, in the largest case with explanations.
const TOOLS_WIDTH: (f32, f32) = (320., 400.);
/// Space at the sides of the preview, and below it.
const PREVIEW_PAD: (f32, f32) = (24., 4.);
/// Keeps the preview clear of the header.
const PREVIEW_TOP: f32 = 16.;

impl LayoutMode {
    pub fn for_width(width: f32) -> Self {
        if width >= 1200.0 {
            Self::Wide
        } else if width >= 800.0 {
            Self::Medium
        } else {
            Self::Compact
        }
    }

    /// Height of the lower panels. They grow with the window until the user
    /// `chose` a height; the row of tools and the tabs come on top.
    fn band_height(self, chosen: Option<f32>, window_height: f32) -> f32 {
        let lists = chosen.unwrap_or((window_height * 0.2).clamp(BAND_HEIGHT, 360.));
        lists
            + match self {
                Self::Wide => 0.,
                Self::Medium => 56.,
                Self::Compact => 96.,
            }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActiveModal {
    None,
    Settings,
    History,
    Plugins,
    AudioMixer,
    Transitions,
    Templates,
    AddScene,
    AddSource,
    SourceProperties(String),
    SourceEditor(String),
    AudioMixerAdvanced(String),
    GraphicPlanner,
    QuickAction {
        source_id: String,
        action: QuickSourceAction,
    },
    /// Lifecycle confirmation dialog awaiting Accept/Cancel (plan §12).
    Confirm,
}

/// One gated lifecycle action: the backend command plus the originating
/// event (for the optimistic header flip on Accept) and the dialog copy.
#[derive(Clone, Debug, PartialEq)]
pub struct PendingConfirm {
    /// Backend command dispatched on Accept; `None` for UI-only actions
    /// (the official-website confirmation, plan §24).
    pub command: Option<BackendCommand>,
    pub event: ComponentEvent,
    pub title: SharedString,
    pub message: SharedString,
    pub accept_label: SharedString,
    /// Optional non-default cancel label ("No" instead of "Cancel", §24).
    pub cancel_label: Option<SharedString>,
    /// History entry computed at gate time from the pre-dispatch snapshot;
    /// recorded on Accept so undo/redo keeps working behind the dialog
    /// (plan §15.4).
    pub history: Option<crate::history::HistoryEntry>,
    /// Whether the box that has to be checked first is; `None` without one.
    pub sure: Option<bool>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WorkspaceState {
    pub active_modal: ActiveModal,
    pub last_command: Option<BackendCommand>,
    pub status: String,
    /// Settings > Accessibility options currently applied (plan §10).
    pub accessibility: crate::theme::Accessibility,
    /// Workspace-side undo/redo log fed by the routed component events.
    pub history: crate::history::HistoryLog,
    /// One-shot auxiliary-window request routed from the Tools panel;
    /// consumed (`take`) by the Workspace to open/focus the window.
    pub requested_window: Option<AuxiliaryWindowKind>,
    /// One-shot right-click context-menu request routed from panel rows or
    /// the preview surface; consumed (`take`) by the Workspace to open the
    /// shared menu at the cursor position.
    pub requested_menu: Option<(ContextMenuTarget, (f32, f32))>,
    /// Name of the source whose filters can be pasted.
    pub copied_filters: Option<String>,
    pub scene_names: Vec<String>,
    /// Persisted settings as most recently reported by the backend snapshot;
    /// seeds the settings draft when the modal opens.
    pub settings: Option<AppSettings>,
    /// macOS screen-capture/accessibility state for the first-run overlay.
    /// Always "not macOS" on other platforms, so the overlay stays hidden.
    pub permissions: revo_core::platform::permissions::PermissionsStatus,
    /// True while the system screen-capture consent request is in flight.
    pub permissions_requesting: bool,
    /// Set after a grant so the overlay confirms the change and asks for a
    /// restart (macOS does not apply screen-recording access retroactively).
    pub permissions_just_granted: bool,
    /// A lifecycle action held behind the confirmation dialog (plan §12).
    pub pending_confirm: Option<PendingConfirm>,
    /// The engine-published Settings option catalog (plan §6–8), kept on
    /// the workspace so a newly opened Settings modal seeds its dropdowns.
    pub select_options: Option<revo_core::service::SnapshotSelectOptions>,
    /// Discovered libobs modules from the backend snapshot; seeds the
    /// plugins modal.
    pub plugins: Vec<revo_core::models::PluginInfo>,
    /// Saved plugin profile names from the backend snapshot.
    pub plugin_profiles: Vec<String>,
    /// Saved plugin profiles with their module enablement.
    pub plugin_profile_states: Vec<revo_core::models::PluginProfileState>,
    /// Name of the currently applied plugin profile.
    pub active_plugin_profile: Option<String>,
    /// Enabled module names of the currently applied profile.
    pub enabled_plugin_modules: Vec<String>,
    /// Source types the engine can create; seeds the add-source modal.
    pub available_source_types: Vec<revo_core::models::SourceTypeItem>,
    /// Placed source transforms from the last snapshot; seeds the source
    /// properties modal and mirrors the Svelte properties window.
    pub source_transforms: Vec<revo_core::service::PlacedSource>,
    /// False until the first backend snapshot has been applied; drives the
    /// boot splash instead of the workspace shell.
    pub booted: bool,
    /// Rotation angle of the boot-splash spinner (degrees); animated by a
    /// foreground task while [`Self::booted`] is false.
    pub splash_spin: f32,
}

impl Default for WorkspaceState {
    fn default() -> Self {
        Self {
            active_modal: ActiveModal::None,
            last_command: None,
            status: "Starting core...".into(),
            accessibility: crate::theme::Accessibility::default(),
            history: crate::history::HistoryLog::default(),
            requested_window: None,
            requested_menu: None,
            copied_filters: None,
            scene_names: Vec::new(),
            settings: None,
            permissions: revo_core::platform::permissions::PermissionsStatus::default(),
            permissions_requesting: false,
            permissions_just_granted: false,
            pending_confirm: None,
            select_options: None,
            plugins: Vec::new(),
            plugin_profiles: Vec::new(),
            plugin_profile_states: Vec::new(),
            active_plugin_profile: None,
            enabled_plugin_modules: Vec::new(),
            available_source_types: Vec::new(),
            source_transforms: Vec::new(),
            booted: false,
            splash_spin: 0.0,
        }
    }
}

fn transform_commands(items: Vec<PlannerApplyItem>) -> Vec<BackendCommand> {
    items
        .into_iter()
        .map(|item| BackendCommand::SetSourceTransform {
            id: item.id,
            x: item.x,
            y: item.y,
            width: item.width,
            height: item.height,
            rotation: item.rotation,
            crop: Some(item.crop),
        })
        .collect()
}

/// Pure snapshot panels: maps a `BackendSnapshot` onto the Scenes panel items
/// in backend scene-order, keyed by the snapshot's active/locked sets.
fn snapshot_scene_items(snapshot: &BackendSnapshot) -> Vec<SceneItem> {
    snapshot
        .scenes
        .iter()
        .map(|name| SceneItem {
            name: name.clone(),
            active: snapshot.selected_scene.as_deref() == Some(name.as_str()),
            locked: snapshot.locked_scenes.iter().any(|locked| locked == name),
        })
        .collect()
}

/// Pure snapshot panels: maps the snapshot's source items onto the Sources
/// panel rows, with locks taken from the snapshot's locked-source id list.
fn snapshot_source_items(snapshot: &BackendSnapshot) -> Vec<SourceItem> {
    snapshot
        .source_items
        .iter()
        .map(|source| SourceItem {
            id: source.id.clone(),
            name: source.name.clone(),
            source_type: source.source_type.clone(),
            visible: source.visible,
            audio_capable: source.audio_capable,
            locked: snapshot
                .locked_sources
                .iter()
                .any(|locked| locked == &source.id),
        })
        .collect()
}

impl WorkspaceState {
    /// Reads a `ui_profile` boolean ("true"/"false" strings or a JSON bool).
    pub fn ui_flag(&self, key: &str) -> bool {
        self.settings
            .as_ref()
            .is_some_and(|settings| revo_core::settings::ui_profile_flag(settings, key))
    }

    /// Plan §12: a lifecycle event gated by its Settings > General toggle
    /// turns into a confirmation request instead of dispatching.
    pub fn confirm_request(&self, event: &ComponentEvent) -> Option<PendingConfirm> {
        let (command, title, message, accept_label) = match event {
            ComponentEvent::StartStreaming => {
                if !self.ui_flag("confirm_start_stream") {
                    return None;
                }
                (
                    BackendCommand::StartStreaming,
                    "Start streaming?",
                    "Start streaming to the configured service?".into(),
                    "Start streaming",
                )
            }
            ComponentEvent::StopStreaming => {
                if !self.ui_flag("confirm_stop_stream") {
                    return None;
                }
                (
                    BackendCommand::StopStreaming,
                    "Stop streaming?",
                    "Stop the current broadcast stream?".into(),
                    "Stop streaming",
                )
            }
            ComponentEvent::StartRecording => {
                if !self.ui_flag("confirm_start_record") {
                    return None;
                }
                let target = self
                    .settings
                    .as_ref()
                    .map(|s| s.record_path.clone())
                    .unwrap_or_else(|| "the default output folder".into());
                (
                    BackendCommand::StartRecording,
                    "Start recording?",
                    format!("Record to {target}?").into(),
                    "Start recording",
                )
            }
            ComponentEvent::StopRecording => {
                if !self.ui_flag("confirm_stop_record") {
                    return None;
                }
                (
                    BackendCommand::StopRecording,
                    "Stop recording?",
                    "Stop the current recording?".into(),
                    "Stop recording",
                )
            }
            ComponentEvent::RemoveScene(name) => {
                if !self.ui_flag("confirm_delete") {
                    return None;
                }
                (
                    BackendCommand::RemoveScene(name.clone()),
                    "Remove scene?",
                    format!("\"{name}\" will be removed. You can undo this.").into(),
                    "Remove scene",
                )
            }
            ComponentEvent::RemoveSource(id) => {
                if !self.ui_flag("confirm_delete") {
                    return None;
                }
                (
                    BackendCommand::RemoveSource(id.clone()),
                    "Remove source?",
                    format!("\"{id}\" will be removed. You can undo this.").into(),
                    "Remove source",
                )
            }
            _ => return None,
        };
        Some(PendingConfirm {
            command: Some(command),
            event: event.clone(),
            title: title.into(),
            message,
            accept_label: accept_label.into(),
            cancel_label: None,
            history: None,
            sure: matches!(
                event,
                ComponentEvent::RemoveScene(_) | ComponentEvent::RemoveSource(_)
            )
            .then_some(false),
        })
    }

    pub fn route(&mut self, event: ComponentEvent) -> Option<BackendCommand> {
        let command = match event {
            ComponentEvent::OpenSettings => {
                self.active_modal = ActiveModal::Settings;
                return None;
            }
            ComponentEvent::OpenOfficialWebsite => {
                // Plan §24: clicking the brand asks first; the browser only
                // opens on an explicit Yes.
                if self.pending_confirm.is_some() {
                    return None;
                }
                self.pending_confirm = Some(PendingConfirm {
                    command: None,
                    event: event.clone(),
                    title: "Open official website?".into(),
                    message: format!("Open {OFFICIAL_WEBSITE_URL} in your browser?").into(),
                    accept_label: "Yes".into(),
                    cancel_label: Some("No".into()),
                    history: None,
                    sure: None,
                });
                self.active_modal = ActiveModal::Confirm;
                return None;
            }
            ComponentEvent::OpenHistory => {
                self.active_modal = ActiveModal::History;
                return None;
            }
            ComponentEvent::OpenPlugins => {
                self.active_modal = ActiveModal::Plugins;
                return None;
            }
            ComponentEvent::OpenMixer => {
                self.active_modal = ActiveModal::AudioMixer;
                self.status = "Audio Mixer opened".into();
                return None;
            }
            ComponentEvent::OpenTransitions => {
                self.active_modal = ActiveModal::Transitions;
                self.status = "Transitions opened".into();
                return None;
            }
            ComponentEvent::OpenTemplates => {
                self.active_modal = ActiveModal::Templates;
                return None;
            }
            ComponentEvent::OpenGraphicPlanner => {
                self.active_modal = ActiveModal::GraphicPlanner;
                return None;
            }
            ComponentEvent::OpenPreviewWindow => {
                self.requested_window = Some(AuxiliaryWindowKind::Preview { source_id: None });
                self.status = "Preview window requested".into();
                return None;
            }
            ComponentEvent::OpenPreviewInWindow { target_id } => {
                self.requested_window = Some(AuxiliaryWindowKind::Preview {
                    source_id: target_id.clone(),
                });
                self.status = match &target_id {
                    Some(id) => format!("Preview window requested for {id}"),
                    None => "Preview window requested".into(),
                };
                return None;
            }
            ComponentEvent::OpenProjector { target_id, monitor } => {
                self.requested_window = Some(AuxiliaryWindowKind::Projector {
                    source_id: target_id,
                    monitor,
                });
                return None;
            }
            ComponentEvent::OpenDebugConsoleWindow => {
                self.requested_window = Some(AuxiliaryWindowKind::DebugConsole);
                self.status = "Debug console window requested".into();
                return None;
            }
            ComponentEvent::AddScene => {
                self.active_modal = ActiveModal::AddScene;
                return None;
            }
            ComponentEvent::AddSource => {
                self.active_modal = ActiveModal::AddSource;
                return None;
            }
            ComponentEvent::EditSource(id) => {
                self.active_modal = ActiveModal::SourceEditor(id);
                return None;
            }
            ComponentEvent::QuickSourceAction { id, action } => {
                // Browser sources skip the modal and go straight to the
                // interaction window (Svelte parity: the Interact button).
                if action == QuickSourceAction::Interact {
                    self.requested_window = Some(AuxiliaryWindowKind::BrowserInteraction);
                    self.status = "Opening browser interaction window".into();
                    return None;
                }
                self.active_modal = ActiveModal::QuickAction {
                    source_id: id,
                    action,
                };
                return None;
            }
            // The workspace replays its own history before it comes to this.
            ComponentEvent::Undo | ComponentEvent::Redo => return None,
            ComponentEvent::SetStudioMode(enabled) => BackendCommand::SetStudioMode(enabled),
            ComponentEvent::SetRealtimeRefresh(enabled) => {
                BackendCommand::SetRealtimeRefresh(enabled)
            }
            ComponentEvent::StartObs => BackendCommand::StartObs,
            ComponentEvent::StopObs => BackendCommand::StopObs,
            ComponentEvent::StartRecording => BackendCommand::StartRecording,
            ComponentEvent::StopRecording => BackendCommand::StopRecording,
            ComponentEvent::SplitRecording => BackendCommand::SplitRecording,
            ComponentEvent::AddRecordingChapter => BackendCommand::AddRecordingChapter,
            ComponentEvent::OpenDevTools(id) => BackendCommand::OpenDevTools(id),
            ComponentEvent::StartReplay => BackendCommand::StartReplay,
            ComponentEvent::StopReplay => BackendCommand::StopReplay,
            ComponentEvent::SaveReplay => BackendCommand::SaveReplay,
            ComponentEvent::SetVirtualCamera(true) => BackendCommand::StartVirtualCamera,
            ComponentEvent::SetVirtualCamera(false) => BackendCommand::StopVirtualCamera,
            ComponentEvent::TakeScreenshot(scene) => BackendCommand::TakeScreenshot { scene },
            ComponentEvent::StartStreaming => BackendCommand::StartStreaming,
            ComponentEvent::StopStreaming => BackendCommand::StopStreaming,
            ComponentEvent::ForcePreviewResolution => BackendCommand::ForcePreviewResolution,
            ComponentEvent::SelectScene(name) => BackendCommand::SelectScene(name),
            ComponentEvent::SetScenePreview(_) | ComponentEvent::SetSceneProgram(_) => return None,
            ComponentEvent::StudioCut { scene } => BackendCommand::StudioCut { scene },
            ComponentEvent::StudioFade { scene, duration_ms } => {
                BackendCommand::StudioFade { scene, duration_ms }
            }
            ComponentEvent::StudioTransition { scene, duration_ms } => {
                BackendCommand::StudioTransition { scene, duration_ms }
            }
            ComponentEvent::RenameScene { from, to } => BackendCommand::RenameScene { from, to },
            ComponentEvent::ReorderScene { name, to_index } => {
                BackendCommand::ReorderScene { name, to_index }
            }
            ComponentEvent::SetSceneLock { name, locked } => {
                BackendCommand::SetSceneLock { name, locked }
            }
            ComponentEvent::RemoveScene(name) => BackendCommand::RemoveScene(name),
            ComponentEvent::SelectSource(id) => BackendCommand::SelectSource(id),
            ComponentEvent::ToggleSourceVisibility(id) => {
                BackendCommand::ToggleSourceVisibility(id)
            }
            ComponentEvent::SetMicrophonesMuted(muted) => {
                self.status = match muted {
                    true => "Microphone muted".into(),
                    false => "Microphone on".into(),
                };
                let command = BackendCommand::SetMicrophonesMuted(muted);
                self.last_command = Some(command.clone());
                return Some(command);
            }
            // The workspace asks for the present filters first.
            ComponentEvent::PasteFilters(_) => return None,
            ComponentEvent::DuplicateScene(from) => {
                let to = crate::components::naming::copy_name(&self.scene_names, &from);
                self.status = format!("Scene '{from}' duplicated as '{to}'");
                let command = BackendCommand::DuplicateScene { from, to };
                self.last_command = Some(command.clone());
                return Some(command);
            }
            ComponentEvent::CopyFilters(name) => {
                self.status = format!("Filters of '{name}' copied");
                self.copied_filters = Some(name);
                return None;
            }
            ComponentEvent::SetRecordingPaused(paused) => {
                BackendCommand::SetRecordingPaused(paused)
            }
            ComponentEvent::SetSourcesVisible {
                visible,
                all_scenes,
            } => BackendCommand::SetSourcesVisible {
                visible,
                all_scenes,
            },
            ComponentEvent::ToggleSourceLock(id) => BackendCommand::ToggleSourceLock(id),
            ComponentEvent::ControlMedia { id, action } => {
                BackendCommand::ControlMedia { id, action }
            }
            ComponentEvent::MoveSource { id, direction } => {
                BackendCommand::MoveSource { id, direction }
            }
            ComponentEvent::ReorderSource { id, to_index } => {
                BackendCommand::ReorderSource { id, to_index }
            }
            ComponentEvent::RemoveSource(id) => BackendCommand::RemoveSource(id),
            ComponentEvent::OpenContextMenu { target, position } => {
                self.requested_menu = Some((target, position));
                return None;
            }
            // Picker requests never reach this arm: the Workspace intercepts
            // them in `route_event` before `route` (they carry no modal or
            // backend state). Kept here only for exhaustiveness.
            ComponentEvent::OpenColorPicker { .. }
            | ComponentEvent::OpenFontPicker { .. }
            | ComponentEvent::OpenDropdown { .. } => {
                return None;
            }
        };

        self.status = format!("Backend command: {command:?}");
        self.last_command = Some(command.clone());
        Some(command)
    }

    pub fn close_modal(&mut self) {
        self.active_modal = ActiveModal::None;
    }

    /// Inline pure state reflecting one backend snapshot: header/navigation
    /// flags live on their panels, but the status line surfaces the backend's
    /// last error (real libobs runtime failures do not interrupt dispatch).
    pub fn apply_snapshot(&mut self, snapshot: &BackendSnapshot) {
        self.scene_names.clone_from(&snapshot.scenes);
        if let Some(last_error) = &snapshot.last_error {
            self.status = format!("Backend error: {last_error}");
        } else if self.status.starts_with("Backend error: ") || self.status.starts_with("Backend: ")
        {
            self.status = "Backend state synced".into();
        }
        if let Some(text) = output_status(snapshot) {
            self.status = text;
        } else if self.status.starts_with("Output: ") {
            self.status = "Backend state synced".into();
        }
        self.settings = snapshot.settings.clone();
        self.plugins = snapshot.plugins.clone();
        self.plugin_profiles = snapshot.plugin_profiles.clone();
        self.plugin_profile_states = snapshot.plugin_profile_states.clone();
        self.active_plugin_profile = snapshot.active_plugin_profile.clone();
        self.enabled_plugin_modules = snapshot.enabled_plugin_modules.clone();
        self.available_source_types = snapshot.available_source_types.clone();
        self.source_transforms = snapshot.source_transforms.clone();
        self.select_options = snapshot.select_options.clone();
    }

    pub fn route_mixer(&mut self, event: MixerEvent) -> Option<BackendCommand> {
        let command = match event {
            MixerEvent::VolumeChanged { id, percent, mode } => {
                self.status = format!("Mixer {id} holds {percent:.1}% as {mode:?}");
                return None;
            }
            MixerEvent::VolumeCommitted { id, percent } => BackendCommand::SetSourceVolume {
                id,
                percent: percent as f64,
            },
            MixerEvent::MuteToggled { id, muted } => BackendCommand::SetSourceMuted { id, muted },
            MixerEvent::LockToggled { id, locked } => {
                BackendCommand::SetSourceVolumeLocked { id, locked }
            }
            MixerEvent::ContextMenuRequested { id, position: _ } => {
                self.status = format!("Mixer context menu for {id}");
                return None;
            }
            MixerEvent::OpenFilters { id } => {
                // Handled by `handle_mixer_event` (it needs the workspace to
                // open the source editor); plan §17.2.
                self.status = format!("Audio filters channel: {id}");
                return None;
            }
            MixerEvent::OpenAdvanced { id } => {
                self.status = format!("Advanced audio properties: {id}");
                return None;
            }
            MixerEvent::AdvancedConfirmed { id, .. } => {
                self.status = format!("Advanced audio confirmed: {id}");
                return None;
            }
            MixerEvent::OpenMonitoringList { .. } => return None,
            MixerEvent::AdvancedCancelled => {
                self.status = "Advanced audio cancelled".into();
                return None;
            }
        };
        self.status = format!("Backend command: {command:?}");
        self.last_command = Some(command.clone());
        Some(command)
    }

    pub fn route_transition(&mut self, event: TransitionEvent) -> Vec<BackendCommand> {
        if !matches!(event, TransitionEvent::Save(_)) {
            self.close_modal();
        }
        match event {
            TransitionEvent::Apply {
                transition,
                custom,
                profiles,
            } => {
                let mut commands = Vec::new();
                commands.extend(profiles.map(BackendCommand::SetTransitionProfiles));
                commands.push(BackendCommand::SetTransition {
                    kind: transition.kind,
                    duration_ms: transition.duration_ms,
                    params: transition.params,
                    profile: if custom {
                        transition.name
                    } else {
                        String::new()
                    },
                });
                self.last_command = commands.last().cloned();
                commands
            }
            TransitionEvent::Save(profiles) => {
                vec![BackendCommand::SetTransitionProfiles(profiles)]
            }
            TransitionEvent::Close => Vec::new(),
        }
    }

    pub fn route_planner(&mut self, event: PlannerEvent) -> Vec<BackendCommand> {
        match event {
            PlannerEvent::Apply { items, previous } => {
                let commands = transform_commands(items);
                if !commands.is_empty() {
                    self.status = format!("Layout saved ({} sources)", commands.len());
                    self.history.record(crate::history::HistoryEntry {
                        label: "Graphic Planner layout".into(),
                        undo: transform_commands(previous),
                        redo: commands.clone(),
                    });
                }
                self.last_command = commands.last().cloned();
                commands
            }
            PlannerEvent::ToggleVisible(id) => vec![BackendCommand::ToggleSourceVisibility(id)],
            PlannerEvent::ToggleLock(id) => vec![BackendCommand::ToggleSourceLock(id)],
            PlannerEvent::Preview { items } => transform_commands(items),
            PlannerEvent::Select(id) => {
                self.status = format!("Planner selected {id}");
                Vec::new()
            }
            PlannerEvent::Cancel { restore } => {
                self.status = "Planner closed".into();
                transform_commands(restore)
            }
        }
    }
}

/// Handles for the auxiliary windows opened from the Tools panel. Each
/// handle is kept so repeated requests focus the existing window instead of
/// duplicating it; a stale (closed) handle is replaced on the next request.
#[derive(Default)]
pub struct AuxWindows {
    pub preview: Option<WindowHandle<PreviewWindow>>,
    pub debug_console: Option<WindowHandle<DebugConsoleWindow>>,
    pub interact: Option<WindowHandle<InteractWindow>>,
    /// By the monitor each fills.
    projectors: Vec<(usize, WindowHandle<PreviewWindow>)>,
}

/// Measured container bounds shared with the per-frame bounds probes
/// (`gpui::canvas`); sized once per frame so the capture frames can keep a
/// scene-shaped aspect ratio (gpui 0.2.2 has no CSS aspect-ratio).
#[cfg(feature = "obs-backend")]
type MeasuredContainer = std::rc::Rc<std::cell::Cell<Option<gpui::Size<gpui::Pixels>>>>;

/// One measured container per preview surface: the single program band and
/// the two studio columns.
#[cfg(feature = "obs-backend")]
#[derive(Clone)]
struct PreviewContainerSizes {
    program: MeasuredContainer,
    studio_preview: MeasuredContainer,
    studio_program: MeasuredContainer,
}

/// Official product page opened after the brand click is confirmed
/// (plan §24).
pub const OFFICIAL_WEBSITE_URL: &str = "https://github.com/revoproject/revo-stream";

/// Something that went wrong and cannot be missed.
#[derive(Clone, Debug, PartialEq)]
struct OutputError {
    title: &'static str,
    /// The output whose settings are to blame, `true` for the stream.
    stream: Option<bool>,
    reason: String,
    /// Nothing failed; the user only has to know.
    info: bool,
}

impl OutputError {
    /// The reason as a sentence; the title says which output it is about.
    fn text(&self) -> String {
        let reason = ["streaming stopped: ", "recording stopped: "]
            .iter()
            .find_map(|prefix| self.reason.strip_prefix(prefix))
            .unwrap_or(&self.reason);
        let mut letters = reason.chars();
        let mut text = match letters.next() {
            Some(first) => first.to_uppercase().collect::<String>() + letters.as_str(),
            None => "There is no further information.".to_string(),
        };
        if !text.ends_with(['.', '!', '?']) {
            text.push('.');
        }
        text
    }
}

/// See [`Workspace::add_source`].
struct PendingSource {
    /// Ids there were before.
    known: Vec<String>,
    label: String,
    command: BackendCommand,
    edit: bool,
    since: std::time::Instant,
}

pub struct Workspace {
    pub header: Entity<HeaderBar>,
    pub scenes: Entity<ScenesPanel>,
    pub sources: Entity<SourcesPanel>,
    /// Playback controls of the selected media source, under the frame.
    pub media_bar: Entity<MediaBar>,
    pub demo: Entity<DemoMode>,
    pub tools_mixer: Entity<AudioMixerPanel>,
    pub tools_transitions: Entity<TransitionsPanel>,
    pub mixer_menu: Entity<AudioMixerContextMenu>,
    pub mixer_advanced: Entity<AudioMixerAdvancedModal>,
    pub planner: Entity<GraphicPlannerPanel>,
    pub context_menu: Entity<WorkspaceContextMenu>,
    pub color_picker: Entity<ColorPickerPopup>,
    pub font_picker: Entity<FontPickerPopup>,
    pub dropdown_picker: Entity<DropdownPickerPopup>,
    pub settings_modal: Option<Entity<SettingsModal>>,
    /// The setup of a new user, or the news of this version.
    welcome: Option<Entity<WelcomeModal>>,
    migration: Option<Entity<MigrationModal>>,
    pub plugins_modal: Option<Entity<PluginsModal>>,
    pub templates_modal: Option<Entity<TemplatesModal>>,
    /// Files to open once the engine is up.
    waiting_files: Vec<std::path::PathBuf>,
    pub add_scene_modal: Option<Entity<AddSceneModal>>,
    pub add_source_modal: Option<Entity<AddSourceModal>>,
    pub quick_action_modal: Option<Entity<QuickActionModal>>,
    pub source_properties_modal: Option<Entity<SourcePropertiesModal>>,
    /// A source that was added, until a snapshot has it.
    pending_source: Option<PendingSource>,
    /// The interface style already applied from `ui_profile` (Svelte Look
    /// section); `None` until the first snapshot carries the profile.
    applied_theme_style: Option<String>,
    /// Month and day, for the Christmas look.
    today: fn() -> (u32, u32),
    lights_task: Option<gpui::Task<()>>,
    /// Source settings fetched once per source when the first snapshots
    /// arrive and kept warm so the editor and quick actions open with an
    /// instant prefill (every open still revalidates in the background).
    source_settings_cache: std::collections::HashMap<String, revo_core::models::SourceSettingsData>,
    /// Source ids whose settings warm-up has already been requested.
    settings_warmed: std::collections::HashSet<String>,
    /// Draggable panel-band height (px); the preview band takes the rest.
    /// Grabbing the divider above Scenes/Sources/Tools resizes it.
    /// Chosen with the divider.
    panel_band_height: Option<f32>,
    /// The list a narrow window shows.
    narrow_panel: PanelKind,
    /// Y position where the divider drag started; `None` while not dragging.
    divider_drag_start: Option<f32>,
    pub advanced_drafts: HashMap<String, AdvancedDraft>,
    pub aux_windows: AuxWindows,
    pub state: WorkspaceState,
    backend: AnyBackend,
    theme: RevoTheme,
    #[cfg(feature = "obs-backend")]
    preview_frame: Option<std::sync::Arc<RenderImage>>,
    /// Round-robin cursor for the mixer filter-badge poll (§17.3).
    #[cfg(feature = "obs-backend")]
    mixer_filter_cursor: usize,
    /// Studio-mode Preview column frame (the preview scene, not program).
    #[cfg(feature = "obs-backend")]
    studio_preview_frame: Option<std::sync::Arc<RenderImage>>,
    /// Where Settings was left, to open there again.
    settings_place: Option<(
        crate::components::modal::SettingsSection,
        crate::components::modal::OutputTab,
    )>,
    /// Present while closing the window only minimizes it.
    tray: Option<crate::services::tray::Tray>,
    /// Whether the tray was asked for, also when there is none.
    tray_wanted: bool,
    /// Whether the theme has no rounded corners.
    square_corners: bool,
    /// Shown in a dialog until it is closed.
    output_errors: Vec<OutputError>,
    toast: Option<Toast>,
    /// The status `toast` was made from; a new one replaces it.
    toast_status: String,
    toast_timer: Option<gpui::Task<()>>,
    /// About outputs, by their number; each goes away by itself.
    output_toasts: Vec<(usize, Toast)>,
    output_toast_count: usize,
    shortcuts: Vec<crate::services::hotkeys::Binding>,
    /// Counts changes of `shortcuts`; an older watcher ends.
    hotkeys_watch: u64,
    /// The watcher also reports the keys pressed in our own windows.
    hotkeys_see_us: bool,
    /// The push-to-talk keys are held.
    talking: bool,
    /// The last shortcut run, and whether it came from outside the window.
    last_shortcut: Option<(&'static str, bool, Instant)>,
    /// Frames missed in a row, and whether the preview gave up because of them.
    #[cfg(feature = "obs-backend")]
    preview_misses: u32,
    #[cfg(feature = "obs-backend")]
    preview_paused: bool,
    /// Font the interface is set in.
    ui_font: &'static str,
    /// State the backend reported last.
    last_snapshot: BackendSnapshot,
    refresh_in_flight: bool,
    refresh_queued: bool,
    #[cfg(feature = "obs-backend")]
    frame_retirement: crate::components::frame_retirement::FrameRetirement,
    /// Whether GPUI found no usable GPU.
    #[cfg(feature = "obs-backend")]
    software_rendering: bool,
    /// Whether the user was told about it.
    #[cfg(feature = "obs-backend")]
    software_rendering_noted: bool,
    /// Display scale measured on the last render.
    #[cfg(feature = "obs-backend")]
    transition_until: Instant,
    #[cfg(feature = "obs-backend")]
    preview_scale: f32,
    #[cfg(feature = "obs-backend")]
    engine_down: bool,
    /// Measured preview container bounds for the aspect-correct frames.
    #[cfg(feature = "obs-backend")]
    preview_container_sizes: PreviewContainerSizes,
    _subscriptions: Vec<Subscription>,
}

/// Status line for outputs that need the user's attention. Plain activity is
/// already visible in the header.
fn output_status(snapshot: &BackendSnapshot) -> Option<String> {
    use revo_core::service::OutputState;
    let describe = |name: &str, state: &OutputState| match state {
        OutputState::Failed(reason) => Some(format!("Output: {reason}")),
        OutputState::Reconnecting => {
            Some(format!("Output: {name} lost the connection, reconnecting…"))
        }
        OutputState::Starting => Some(format!("Output: {name} is starting…")),
        OutputState::Idle | OutputState::Active => None,
    };
    if snapshot.recording_paused {
        return Some("Output: recording is paused".into());
    }
    describe("stream", &snapshot.stream_state)
        .or_else(|| describe("recording", &snapshot.record_state))
}

/// What the desktop finds the icon of a window by: on Wayland the name of the
/// desktop entry, on X11 its `StartupWMClass`.
fn app_id() -> &'static str {
    #[cfg(target_os = "linux")]
    if gpui::guess_compositor() == "Wayland" {
        return crate::services::hotkeys::APP_ID;
    }
    "RevoStream"
}

/// Gives the windows on X11 their icon, which they would otherwise only have
/// with an installed desktop entry.
#[cfg(target_os = "linux")]
fn set_window_icon() {
    let mut icon = Vec::new();
    for png in [
        include_bytes!("../assets/app-icon/32x32.png").as_slice(),
        include_bytes!("../assets/app-icon/64x64.png"),
        include_bytes!("../assets/app-icon/128x128.png"),
    ] {
        let Ok(image) = image::load_from_memory(png) else {
            continue;
        };
        let image = image.to_rgba8();
        icon.extend([image.width(), image.height()]);
        icon.extend(image.pixels().map(|pixel| {
            let [red, green, blue, alpha] = pixel.0;
            u32::from_be_bytes([alpha, red, green, blue])
        }));
    }
    let _ = gpui::X11_WINDOW_ICON.set(icon);
}

/// Whether the video settings are in use.
fn outputs_active(snapshot: &BackendSnapshot) -> bool {
    snapshot.recording
        || snapshot.streaming
        || snapshot.replay_state.is_running()
        || snapshot.virtual_camera.is_running()
}

/// How long a message stays on screen, and one about a problem.
const TOAST_TIME: Duration = Duration::from_secs(4);
const TOAST_PROBLEM_TIME: Duration = Duration::from_secs(10);
/// More of them at once would cover the window.
const MAX_OUTPUT_TOASTS: usize = 4;

/// A status message shown over the workspace for a moment.
#[derive(Clone, Debug, PartialEq)]
struct Toast {
    text: String,
    problem: bool,
    /// A click shows it in its folder.
    file: Option<std::path::PathBuf>,
}

/// What to tell the user about outputs that began or ended between two
/// snapshots. Failures have a dialog of their own.
fn output_toasts(before: &BackendSnapshot, after: &BackendSnapshot) -> Vec<Toast> {
    use revo_core::service::OutputState::{self, Active, Idle, Reconnecting};
    let delivers = |state: &OutputState| matches!(state, Active | Reconnecting);
    let change = |before: &OutputState, after: &OutputState| match (before, after) {
        (before, after) if !delivers(before) && delivers(after) => Some(true),
        (before, Idle) if before.is_running() => Some(false),
        _ => None,
    };
    let toast = |text: String, file: Option<&String>| Toast {
        text,
        problem: false,
        file: file.map(Into::into),
    };
    let mut toasts = Vec::new();
    match change(&before.stream_state, &after.stream_state) {
        Some(true) => toasts.push(toast("Streaming started".into(), None)),
        Some(false) => toasts.push(toast("Streaming ended".into(), None)),
        None => {}
    }
    match change(&before.record_state, &after.record_state) {
        Some(true) => toasts.push(toast("Recording started".into(), None)),
        Some(false) => toasts.push(match &after.recorded_file {
            Some(file) => toast(format!("Recording saved: {file}"), Some(file)),
            None => toast("Recording ended".into(), None),
        }),
        None => {}
    }
    match change(&before.replay_state, &after.replay_state) {
        Some(true) => toasts.push(toast("Replay buffer started".into(), None)),
        Some(false) => toasts.push(toast("Replay buffer stopped".into(), None)),
        None => {}
    }
    match change(&before.virtual_camera, &after.virtual_camera) {
        Some(true) => toasts.push(toast("Virtual camera started".into(), None)),
        Some(false) => toasts.push(toast("Virtual camera stopped".into(), None)),
        None => {}
    }
    toasts
}

/// A program of the desktop, without the libraries of ours: a file manager that
/// loads those of OBS may not start.
fn desktop_command(program: &str) -> std::process::Command {
    let mut command = std::process::Command::new(program);
    command.env_remove("LD_LIBRARY_PATH");
    command
}

/// Shows a file in the file manager, or its folder where that cannot select it.
fn show_in_folder(file: &std::path::Path) -> std::io::Result<()> {
    let folder = file.parent().unwrap_or(file);
    let mut command = if cfg!(target_os = "windows") {
        let mut command = desktop_command("explorer");
        match file.exists() {
            true => command.arg("/select,").arg(file),
            false => command.arg(folder),
        };
        command
    } else if cfg!(target_os = "macos") {
        let mut command = desktop_command("open");
        match file.exists() {
            true => command.arg("-R").arg(file),
            false => command.arg(folder),
        };
        command
    } else {
        let mut command = desktop_command("xdg-open");
        command.arg(folder);
        command
    };
    command.spawn()?.wait().map(|_| ())
}

/// The toast for a status. Statuses that only repeat what the window shows
/// anyway have none.
fn toast_for(status: &str) -> Option<Toast> {
    const EVIDENT: [&str; 9] = [
        "Backend state synced",
        "Backend command: ",
        "Native libobs",
        "Opening ",
        "Adding ",
        "Preview: ",
        "Program: ",
        "Preview window",
        "Planner ",
    ];
    if status.is_empty()
        || EVIDENT.iter().any(|start| status.starts_with(start))
        || status.ends_with(" opened")
        || status.ends_with(" focused")
    {
        return None;
    }
    let text = ["Backend error: ", "Backend: ", "Output: "]
        .iter()
        .find_map(|prefix| status.strip_prefix(prefix))
        .unwrap_or(status);
    let mut letters = text.chars();
    let text = letters
        .next()
        .map(|first| first.to_uppercase().chain(letters).collect())
        .unwrap_or_default();
    Some(Toast {
        text,
        problem: status.starts_with("Backend") || status.contains("could not"),
        file: None,
    })
}

/// Commands whose effect is seen in a scene but not in the snapshot.
fn changes_picture(command: &BackendCommand) -> bool {
    matches!(
        command,
        BackendCommand::UpdateSource { .. }
            | BackendCommand::SetSourceFilters { .. }
            | BackendCommand::PasteFilters { .. }
            | BackendCommand::MoveSource { .. }
            | BackendCommand::ReorderSource { .. }
            | BackendCommand::SetSourceTransform { .. }
    )
}

/// Commands that must reach the engine even when its queue is full.
fn is_lifecycle_command(command: &BackendCommand) -> bool {
    matches!(
        command,
        BackendCommand::StartObs
            | BackendCommand::StopObs
            | BackendCommand::StartRecording
            | BackendCommand::StopRecording
            | BackendCommand::StartReplay
            | BackendCommand::StopReplay
            | BackendCommand::SaveReplay
            | BackendCommand::StartVirtualCamera
            | BackendCommand::StopVirtualCamera
            | BackendCommand::SetMicrophonesMuted(_)
            | BackendCommand::StartStreaming
            | BackendCommand::StopStreaming
    )
}

impl Workspace {
    /// WindowOptions for one auxiliary window: centered on the active
    /// display at the given size, titled, and focused on open.
    fn auxiliary_window_options(
        title: impl Into<SharedString>,
        width: Pixels,
        height: Pixels,
        cx: &App,
    ) -> WindowOptions {
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(width, height),
                cx,
            ))),
            titlebar: Some(TitlebarOptions {
                title: Some(title.into()),
                ..TitlebarOptions::default()
            }),
            focus: true,
            app_id: Some(app_id().into()),
            ..WindowOptions::default()
        }
    }

    /// Focuses an existing auxiliary window; false when the handle is stale
    /// (the window was closed by the user).
    fn focus_auxiliary<V: 'static + Render>(
        handle: &WindowHandle<V>,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        let app: &mut App = cx;
        handle
            .update(app, |_, window, _| window.activate_window())
            .is_ok()
    }

    /// Fills a monitor with a scene, a source, or what viewers see.
    fn open_projector(
        &mut self,
        source_id: Option<String>,
        monitor: usize,
        cx: &mut Context<'_, Self>,
    ) {
        let monitors = crate::services::monitors::list(cx);
        let place = monitors.get(monitor);
        // A handle whose window was closed fails to update.
        self.aux_windows
            .projectors
            .retain(|(_, handle)| handle.update(cx, |_, _, _| ()).is_ok());
        let there = |(at, _): &&(usize, WindowHandle<PreviewWindow>)| *at == monitor;
        if let Some((_, handle)) = self.aux_windows.projectors.iter().find(there) {
            let _ = handle.update(cx, |projector, window, _| {
                projector.source_id = source_id;
                window.activate_window();
            });
            return;
        }
        let bounds = match place {
            Some(place) => place.bounds,
            None => Bounds::centered(None, size(px(1280.), px(720.)), cx),
        };
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Fullscreen(bounds)),
            display_id: place.and_then(|place| place.display),
            ..Self::auxiliary_window_options("Projector - RevoStream", px(1280.), px(720.), cx)
        };
        let backend = self.backend.clone();
        let opened = cx.open_window(options, |window, cx| {
            cx.new(|cx| PreviewWindow::projector(backend, source_id, window, cx))
        });
        self.state.status = match opened {
            Ok(handle) => {
                self.aux_windows.projectors.push((monitor, handle));
                "Projector opened. Esc or a double click closes it".into()
            }
            Err(error) => format!("The projector did not open: {error}"),
        };
    }

    /// Opens (or focuses) the requested auxiliary window with roots
    /// constructed from the shared backend clone.
    fn open_auxiliary_window(&mut self, kind: AuxiliaryWindowKind, cx: &mut Context<'_, Self>) {
        match kind {
            AuxiliaryWindowKind::Preview { source_id } => {
                let sources = &self.last_snapshot.source_items;
                let name = source_id.as_ref().and_then(|id| {
                    let source = sources.iter().find(|source| source.id == *id)?;
                    Some(source.name.clone())
                });
                let title = crate::windows::preview::window_title(name.as_deref());
                let handle = self.aux_windows.preview.take();
                match handle {
                    Some(handle) if Self::focus_auxiliary(&handle, cx) => {
                        // Its capture loop redraws each frame, so no notify is
                        // needed here.
                        handle
                            .update(cx, |preview, window, _| {
                                preview.source_id = source_id.clone();
                                preview.name = name;
                                window.set_window_title(&title);
                            })
                            .ok();
                        self.aux_windows.preview = Some(handle);
                        self.state.status = match &source_id {
                            Some(id) => format!("Preview window retargeted to {id}"),
                            None => "Preview window focused".into(),
                        };
                    }
                    _ => {
                        let backend = self.backend.clone();
                        let options =
                            Self::auxiliary_window_options(title.clone(), px(1280.), px(720.), cx);
                        self.aux_windows.preview = cx
                            .open_window(options, |_, cx| {
                                cx.new(|cx| {
                                    PreviewWindow::new(backend.clone(), source_id.clone(), name, cx)
                                })
                            })
                            .ok();
                        self.state.status = "Preview window opened".into();
                    }
                }
            }
            AuxiliaryWindowKind::Projector { source_id, monitor } => {
                self.open_projector(source_id, monitor, cx)
            }
            AuxiliaryWindowKind::DebugConsole => {
                let handle = self.aux_windows.debug_console.take();
                match handle {
                    Some(handle) if Self::focus_auxiliary(&handle, cx) => {
                        self.aux_windows.debug_console = Some(handle);
                        self.state.status = "Debug console window focused".into();
                    }
                    _ => {
                        let backend = self.backend.clone();
                        let options = Self::auxiliary_window_options(
                            "Debug Console - RevoStream",
                            px(900.),
                            px(600.),
                            cx,
                        );
                        self.aux_windows.debug_console = cx
                            .open_window(options, |_, cx| {
                                cx.new(|cx| DebugConsoleWindow::new(backend.clone(), cx))
                            })
                            .ok();
                        self.state.status = "Debug console window opened".into();
                    }
                }
            }
            AuxiliaryWindowKind::BrowserInteraction => {
                let handle = self.aux_windows.interact.take();
                match handle {
                    Some(handle) if Self::focus_auxiliary(&handle, cx) => {
                        self.aux_windows.interact = Some(handle);
                        self.state.status = "Browser interaction window focused".into();
                    }
                    _ => {
                        let backend = self.backend.clone();
                        let source_id = self.sources.read(cx).selected_id.clone();
                        let options = Self::auxiliary_window_options(
                            "Browser Interaction - RevoStream",
                            px(1280.),
                            px(720.),
                            cx,
                        );
                        self.aux_windows.interact = cx
                            .open_window(options, |_, cx| {
                                cx.new(|cx| {
                                    InteractWindow::new(backend.clone(), source_id.clone(), cx)
                                })
                            })
                            .ok();
                        self.state.status = "Browser interaction window opened".into();
                    }
                }
            }
        }
        cx.notify();
    }

    pub fn new(cx: &mut Context<'_, Self>) -> Self {
        // A build with the engine uses it: packages start the program without
        // arguments. `--obs` is accepted for the sake of existing launchers.
        let mock = std::env::args().any(|argument| argument == "--mock");
        let use_obs_backend = cfg!(feature = "obs-backend") && !cfg!(test) && !mock;
        Self::with_backend(cx, use_obs_backend)
    }

    pub fn new_mock(cx: &mut Context<'_, Self>) -> Self {
        Self::with_backend(cx, false)
    }

    fn with_backend(cx: &mut Context<'_, Self>, use_obs_backend: bool) -> Self {
        let theme = RevoTheme::future();
        let backend = if use_obs_backend {
            #[cfg(feature = "obs-backend")]
            {
                AnyBackend::obs()
            }
            #[cfg(not(feature = "obs-backend"))]
            {
                let _ = use_obs_backend;
                AnyBackend::mock()
            }
        } else {
            AnyBackend::mock()
        };

        let header = cx.new(|_| HeaderBar {
            state: HeaderBarState {
                demo_mode: !use_obs_backend,
                version: env!("REVO_BUILD_VERSION").into(),
                ..HeaderBarState::default()
            },
            lights: None,
            theme,
        });
        let scenes = cx.new(|_| ScenesPanel {
            scenes: vec![
                SceneItem {
                    name: "Starting Soon".into(),
                    active: false,
                    locked: false,
                },
                SceneItem {
                    name: "Main Camera".into(),
                    active: true,
                    locked: false,
                },
                SceneItem {
                    name: "Be Right Back".into(),
                    active: false,
                    locked: false,
                },
            ],
            preview_scene: None,
            studio_mode: false,
            rename_draft: None,
            thumbnails: Default::default(),
            retirement: Default::default(),
            thumbnail_queue: Default::default(),
            studio_duration_ms: "300".into(),
            studio_duration_field: crate::components::editable_text::CaretField::default(),
            studio_duration_focus: None,
            studio_duration_focused: false,
            theme,
        });
        let media_bar = cx.new(|_| MediaBar::new(theme));
        let sources = cx.new(|_| SourcesPanel {
            sources: vec![
                SourceItem {
                    id: "camera".into(),
                    name: "Camera".into(),
                    source_type: "v4l2_input".into(),
                    visible: true,
                    audio_capable: true,
                    locked: false,
                },
                SourceItem {
                    id: "lower-third".into(),
                    name: "Lower Third".into(),
                    source_type: "text_ft2_source_v2".into(),
                    visible: true,
                    audio_capable: false,
                    locked: false,
                },
                SourceItem {
                    id: "browser-chat".into(),
                    name: "Chat Overlay".into(),
                    source_type: "browser_source".into(),
                    visible: true,
                    audio_capable: false,
                    locked: true,
                },
            ],
            selected_id: Some("lower-third".into()),
            theme,
        });
        let demo = cx.new(|_| DemoMode {
            theme,
            message: "Native GPUI shell running with representative mock scene data.".into(),
        });

        let mixer_channels = vec![
            AudioChannel::new("camera", "Camera"),
            AudioChannel::new("lower-third", "Lower Third"),
            AudioChannel::new("browser-chat", "Chat Overlay"),
        ];
        let advanced_drafts: HashMap<String, AdvancedDraft> = mixer_channels
            .iter()
            .map(|channel| (channel.id.clone(), AdvancedDraft::default()))
            .collect();
        let tools_mixer = cx.new(|_| AudioMixerPanel::new(mixer_channels, theme));
        let tools_transitions = cx.new(|cx| TransitionsPanel::new(theme, cx));
        let mixer_menu = cx.new(|_| AudioMixerContextMenu {
            theme,
            ..AudioMixerContextMenu::default()
        });
        let context_menu = cx.new(|_| WorkspaceContextMenu {
            theme,
            ..WorkspaceContextMenu::default()
        });
        let color_picker = cx.new(|_| ColorPickerPopup {
            theme,
            ..ColorPickerPopup::default()
        });
        let font_picker = cx.new(|cx| FontPickerPopup::new(theme, cx));
        let dropdown_picker = cx.new(|_| DropdownPickerPopup {
            theme,
            ..DropdownPickerPopup::default()
        });
        let mixer_advanced = cx.new(|_| AudioMixerAdvancedModal::new(theme));
        let planner = cx.new(|cx| GraphicPlannerPanel::new(theme, cx));

        let subscriptions = vec![
            cx.subscribe(&header, |this, _, event, cx| {
                this.route_event(event.clone(), cx);
            }),
            cx.subscribe(&scenes, |this, _, event, cx| {
                this.route_event(event.clone(), cx);
            }),
            cx.subscribe(&sources, |this, _, event, cx| {
                this.route_event(event.clone(), cx);
            }),
            cx.subscribe(&media_bar, |this, _, event, cx| {
                this.route_event(event.clone(), cx);
            }),
            cx.subscribe(&tools_mixer, |this, _, event, cx| {
                this.handle_mixer_event(event.clone(), cx);
            }),
            cx.subscribe(
                &tools_transitions,
                |this, _, event: &TransitionEvent, cx| {
                    this.handle_transition_event(event.clone(), cx);
                },
            ),
            cx.subscribe(&tools_transitions, |this, _, event: &ComponentEvent, cx| {
                if matches!(
                    event,
                    ComponentEvent::OpenColorPicker { .. }
                        | ComponentEvent::OpenFontPicker { .. }
                        | ComponentEvent::OpenDropdown { .. }
                ) {
                    this.route_event(event.clone(), cx);
                }
            }),
            cx.subscribe(&mixer_menu, |this, _, event, cx| {
                this.handle_mixer_event(event.clone(), cx);
            }),
            cx.subscribe(&mixer_advanced, |this, _, event, cx| {
                this.handle_mixer_event(event.clone(), cx);
            }),
            cx.subscribe(&planner, |this, _, event, cx| {
                this.handle_planner_event(event.clone(), cx);
            }),
            cx.subscribe(&context_menu, |this, _, event, cx| {
                this.handle_context_menu_event(event.clone(), cx);
            }),
            cx.subscribe(&color_picker, |this, _, event, cx| {
                this.handle_color_picker_event(event.clone(), cx);
            }),
            cx.subscribe(&font_picker, |this, _, event, cx| {
                this.handle_font_picker_event(event.clone(), cx);
            }),
            cx.subscribe(&dropdown_picker, |this, _, event, cx| {
                this.handle_dropdown_picker_event(event.clone(), cx);
            }),
        ];

        let mut state = WorkspaceState::default();
        state.permissions = revo_core::platform::permissions::status();

        let mut workspace = Self {
            header,
            scenes,
            sources,
            media_bar,
            demo,
            tools_mixer,
            tools_transitions,
            mixer_menu,
            mixer_advanced,
            planner,
            context_menu,
            color_picker,
            font_picker,
            dropdown_picker,
            settings_modal: None,
            welcome: None,
            migration: None,
            plugins_modal: None,
            templates_modal: None,
            waiting_files: Vec::new(),
            add_scene_modal: None,
            add_source_modal: None,
            quick_action_modal: None,
            source_properties_modal: None,
            pending_source: None,
            applied_theme_style: None,
            today: crate::festive::today,
            lights_task: None,
            source_settings_cache: std::collections::HashMap::new(),
            settings_warmed: std::collections::HashSet::new(),
            panel_band_height: None,
            narrow_panel: PanelKind::Sources,
            divider_drag_start: None,
            advanced_drafts,
            aux_windows: AuxWindows::default(),
            state,
            backend,
            theme,
            #[cfg(feature = "obs-backend")]
            mixer_filter_cursor: 0,
            #[cfg(feature = "obs-backend")]
            preview_frame: None,
            #[cfg(feature = "obs-backend")]
            studio_preview_frame: None,
            settings_place: None,
            tray: None,
            tray_wanted: false,
            square_corners: false,
            output_errors: Vec::new(),
            toast: None,
            toast_status: String::new(),
            toast_timer: None,
            output_toasts: Vec::new(),
            output_toast_count: 0,
            shortcuts: Vec::new(),
            hotkeys_watch: 0,
            hotkeys_see_us: false,
            talking: false,
            last_shortcut: None,
            #[cfg(feature = "obs-backend")]
            preview_misses: 0,
            #[cfg(feature = "obs-backend")]
            preview_paused: false,
            ui_font: crate::theme::BUNDLED_FONT,
            last_snapshot: BackendSnapshot::default(),
            refresh_in_flight: false,
            refresh_queued: false,
            #[cfg(feature = "obs-backend")]
            frame_retirement: Default::default(),
            #[cfg(feature = "obs-backend")]
            software_rendering: false,
            #[cfg(feature = "obs-backend")]
            software_rendering_noted: false,
            #[cfg(feature = "obs-backend")]
            transition_until: Instant::now(),
            #[cfg(feature = "obs-backend")]
            preview_scale: 1.0,
            #[cfg(feature = "obs-backend")]
            engine_down: false,
            #[cfg(feature = "obs-backend")]
            preview_container_sizes: PreviewContainerSizes {
                program: std::rc::Rc::new(std::cell::Cell::new(None)),
                studio_preview: std::rc::Rc::new(std::cell::Cell::new(None)),
                studio_program: std::rc::Rc::new(std::cell::Cell::new(None)),
            },
            _subscriptions: subscriptions,
        };

        if use_obs_backend {
            workspace.state.status = "Native libobs backend requested (--obs)".into();
        }

        // One initial snapshot refresh on startup so native state (including
        // real-data panels for the obs backend) lands without user input.
        workspace.refresh_snapshot(cx);
        #[cfg(feature = "obs-backend")]
        if use_obs_backend {
            // `--obs` means "run against the real libobs engine": start it at
            // boot so the preview loop and the real scene data come up
            // without a manual Start click. The worker queue is FIFO, so the
            // follow-up snapshot executes after StartObs returns and carries
            // the initialized state (or its startup error) to the panels.
            workspace.dispatch([BackendCommand::StartObs], cx);
        }
        workspace.spawn_splash_spinner(cx);
        #[cfg(feature = "obs-backend")]
        if use_obs_backend {
            workspace.spawn_preview_loop(cx);
        }
        workspace
    }

    /// Animates the boot-splash spinner while the shell is not booted; the
    /// loop exits as soon as the first snapshot marks the state booted.
    fn spawn_splash_spinner(&mut self, cx: &mut Context<'_, Self>) {
        cx.spawn(async move |workspace, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(60))
                .await;
            let alive = workspace.update(cx, |workspace, cx| {
                if workspace.state.booted {
                    return false;
                }
                // Plan §10 "reduce motion": the splash ring holds its angle
                // instead of spinning.
                if !workspace.state.accessibility.reduce_motion {
                    workspace.state.splash_spin = (workspace.state.splash_spin + 15.0) % 360.0;
                }
                cx.notify();
                true
            });
            if !alive.unwrap_or(false) {
                return;
            }
        })
        .detach();
    }

    /// Runs one snapshot request on the GPUI background executor and applies
    /// the result back on the foreground context. The backend service call
    /// blocks only the background thread, never the UI executor.
    fn refresh_snapshot(&mut self, cx: &mut Context<'_, Self>) {
        // Properties and filters change the picture, but not the snapshot.
        if self
            .state
            .last_command
            .as_ref()
            .is_some_and(changes_picture)
        {
            self.scenes.update(cx, |panel, _| panel.mark_thumbnails());
        }
        // One request in flight and at most one queued behind it: a burst of
        // slider steps needs the state after the last one, not after each.
        if self.refresh_in_flight {
            self.refresh_queued = true;
            return;
        }
        self.refresh_in_flight = true;
        let backend = self.backend.clone();
        cx.spawn(async move |workspace, cx| {
            let snapshot = cx
                .background_executor()
                .spawn(async move { backend.snapshot() })
                .await;
            let _ = workspace.update(cx, |workspace, cx| {
                workspace.refresh_in_flight = false;
                match snapshot {
                    Ok(snapshot) => workspace.apply_snapshot(snapshot, cx),
                    Err(error) => workspace.handle_snapshot_error(error, cx),
                }
                if std::mem::take(&mut workspace.refresh_queued) {
                    workspace.refresh_snapshot(cx);
                }
                // The worker is FIFO, so commands dispatched before this
                // snapshot have settled; a later success must not hide them.
                for failed in workspace.backend.take_dispatch_errors() {
                    workspace.report_output_error(&failed.command, &failed.error, cx);
                    workspace.handle_snapshot_error(failed.error, cx);
                }
            });
        })
        .detach();
    }

    /// Applies one backend snapshot to the workspace panels: header
    /// lifecycle flags, scene rows, source rows, mixer levels, and the
    /// status-line backend error state.
    pub fn apply_snapshot(&mut self, snapshot: BackendSnapshot, cx: &mut Context<'_, Self>) {
        let changed = self.last_snapshot.source_transforms != snapshot.source_transforms
            || self.last_snapshot.visible_sources != snapshot.visible_sources
            || self.last_snapshot.source_items != snapshot.source_items;
        self.scenes.update(cx, |panel, cx| {
            // Both the scene left and the one entered, when switching.
            if changed {
                panel.mark_thumbnails();
            }
            panel.scenes = snapshot_scene_items(&snapshot);
            panel.studio_mode = snapshot.studio_mode;
            if changed {
                panel.mark_thumbnails();
            }
            cx.notify();
        });
        self.sources.update(cx, |panel, cx| {
            panel.sources = snapshot_source_items(&snapshot);
            panel.selected_id = snapshot.selected_source.clone();
            cx.notify();
        });
        let selected = snapshot.selected_source.as_ref().map(|id| {
            let slides = snapshot
                .source_items
                .iter()
                .any(|item| &item.id == id && item.source_type.contains("slideshow"));
            (id.clone(), slides)
        });
        self.media_bar.update(cx, |bar, cx| {
            bar.selected = selected;
            bar.set_media(snapshot.media.clone());
            cx.notify();
        });
        let first = !std::mem::replace(&mut self.state.booted, true);
        self.tools_mixer.update(cx, |mixer, cx| {
            mixer.sync_from_snapshot(
                &snapshot.source_items,
                &snapshot.source_volumes,
                &snapshot.muted_sources,
                &snapshot.volume_locked_sources,
                &snapshot.audio_levels,
            );
            cx.notify();
        });
        self.header.update(cx, |header, cx| {
            header.state.recording = snapshot.recording;
            header.state.replay = snapshot.replay_state.is_running();
            header.state.virtual_camera = snapshot.virtual_camera.is_running();
            header.state.mic_muted = snapshot.mic_muted;
            header.state.streaming = snapshot.streaming;
            header.state.studio_mode = snapshot.studio_mode;
            cx.notify();
        });
        self.state.apply_snapshot(&snapshot);
        let notice = &snapshot.notice;
        // The count starts over with a new engine.
        if notice.count > 0 && *notice != self.last_snapshot.notice {
            if notice.important {
                self.output_errors.push(OutputError {
                    title: "Scenes",
                    stream: None,
                    reason: notice.text.clone(),
                    info: true,
                });
            } else if let Some(file) = &notice.file {
                let toast = Toast {
                    text: notice.text.clone(),
                    problem: false,
                    file: Some(file.into()),
                };
                self.show_output_toast(toast, cx);
            } else {
                self.state.status = notice.text.clone();
            }
        }
        // What failed before this window opened is not news.
        if !first {
            for toast in output_toasts(&self.last_snapshot, &snapshot) {
                self.show_output_toast(toast, cx);
            }
            self.notice_output_failures(&snapshot);
        }
        if self.state.active_modal == ActiveModal::GraphicPlanner {
            self.planner.update(cx, |planner, cx| {
                planner.sync(&snapshot);
                cx.notify();
            });
        }
        // Keep an open Settings modal on the live catalog (plan §6–8).
        if let Some(modal) = self.settings_modal.clone() {
            modal.update(cx, |modal, cx| {
                let output_active = outputs_active(&snapshot);
                if modal.output_active != output_active {
                    modal.output_active = output_active;
                    cx.notify();
                }
                modal.set_select_options(snapshot.select_options.clone(), cx);
                if modal.themes != snapshot.themes {
                    modal.themes = snapshot.themes.clone();
                    cx.notify();
                }
            });
        }
        if !first && snapshot.imported_theme.0 > self.last_snapshot.imported_theme.0 {
            self.theme_installed(&snapshot.imported_theme.1, &snapshot, cx);
        }
        if snapshot.imported_template.0 > self.last_snapshot.imported_template.0 {
            if let Some(modal) = &self.templates_modal {
                modal.update(cx, |modal, cx| {
                    modal.imported(snapshot.imported_template.1.clone());
                    cx.notify();
                });
            }
        }
        self.warm_source_settings(&snapshot, cx);
        self.resolve_pending_source(&snapshot, cx);
        self.apply_theme_style(&snapshot, cx);
        self.apply_tray(&snapshot, cx);
        self.apply_shortcuts(&snapshot, cx);
        for (id, options) in &snapshot.audio_options {
            self.advanced_drafts.insert(id.clone(), options.into());
        }
        // Also a microphone that was just added waits for the keys.
        if self.push_to_talk() && !self.talking && snapshot.mic_muted == Some(false) {
            let _ = self
                .backend
                .try_dispatch(BackendCommand::SetMicrophonesMuted(true));
        }
        if let Some(modal) = &self.source_properties_modal {
            modal.update(cx, |modal, cx| {
                let id = &modal.source_id;
                let placed = snapshot
                    .source_transforms
                    .iter()
                    .find(|item| item.id == *id);
                if let Some(placed) = placed {
                    modal.refresh_transform(placed);
                    cx.notify();
                }
            });
        }
        if first && !cfg!(test) {
            match &snapshot.data_migration {
                Some(old) if old.ask => self.open_migration(Some(old.from.clone()), true, cx),
                _ => self.greet(&snapshot, cx),
            }
        }
        self.sync_welcome(&snapshot, cx);
        self.last_snapshot = snapshot;
        // What has to wait longer puts itself back.
        for path in std::mem::take(&mut self.waiting_files) {
            self.open_file(path, cx);
        }
        cx.notify();
    }

    /// Warms the source-settings cache once per source (settings are loaded
    /// at startup instead of paying a cold engine round-trip on first open).
    /// Ids with no settings are dropped from the warmed set so a later
    /// snapshot retries them; history restores invalidate everything.
    fn warm_source_settings(&mut self, snapshot: &BackendSnapshot, cx: &mut Context<'_, Self>) {
        for item in &snapshot.source_items {
            if !self.settings_warmed.insert(item.id.clone()) {
                continue;
            }
            let backend = self.backend.clone();
            let id = item.id.clone();
            cx.spawn(async move |workspace, cx| {
                let fetch_id = id.clone();
                let data = cx
                    .background_executor()
                    .spawn(
                        async move { crate::services::fetch_source_settings(&backend, &fetch_id) },
                    )
                    .await;
                let _ = workspace.update(cx, |this, _| match data {
                    Some(data) => {
                        this.source_settings_cache.insert(id, data);
                    }
                    None => {
                        this.settings_warmed.remove(&id);
                    }
                });
            })
            .detach();
        }
    }

    /// Clicking a history row replays every step up to it in one batch.
    fn restore_history(&mut self, undo: bool, depth: usize, cx: &mut Context<'_, Self>) {
        let result = if undo {
            self.state
                .history
                .restore_to_undo(self.state.history.undo_stack.len() - depth)
        } else {
            self.state
                .history
                .restore_to_redo(self.state.history.redo_stack.len() - depth)
        };
        match result {
            Some((label, commands)) => {
                self.state.status = label;
                // Any source's settings may change; re-warm after the next
                // snapshot lands.
                self.source_settings_cache.clear();
                self.settings_warmed.clear();
                self.dispatch(commands, cx);
            }
            None => {
                self.state.status = "History entry no longer available".into();
                cx.notify();
            }
        }
    }

    /// The General-section OBS status line (Svelte parity).
    fn obs_status_text(&self) -> String {
        if self.state.booted {
            "Running OBS (revo-lib)".into()
        } else {
            "Waiting for Connect".into()
        }
    }

    /// Applies the saved interface style (Svelte Look section) to the shell
    /// and the live panels; theme objects on views are plain fields, so the
    /// switch is a re-seed.
    /// Reads one boolean `ui_profile` flag; missing or unparseable values are
    /// `false` (the settings modal writes "true"/"false").
    fn profile_flag(profile: &serde_json::Value, key: &str) -> bool {
        match profile.get(key) {
            Some(serde_json::Value::Bool(value)) => *value,
            Some(serde_json::Value::String(value)) => value.eq_ignore_ascii_case("true"),
            Some(serde_json::Value::Number(value)) => value.as_i64().is_some_and(|v| v != 0),
            _ => false,
        }
    }

    /// Combinations set in Settings > Shortcuts, in canonical form.
    fn shortcut_bindings(snapshot: &BackendSnapshot) -> Vec<crate::services::hotkeys::Binding> {
        let Some(profile) = snapshot
            .settings
            .as_ref()
            .and_then(|settings| settings.ui_profile.as_ref())
        else {
            return Vec::new();
        };
        crate::components::modal::SHORTCUTS
            .iter()
            .filter_map(|(_, key)| {
                let combo = profile.get(*key)?.as_str()?;
                let combo = crate::components::modal::canonical_combo(combo)?;
                Some((*key, combo))
            })
            .collect()
    }

    /// Keeps the shortcuts as the settings say, and the watcher outside the
    /// window only while there are any.
    fn apply_shortcuts(&mut self, snapshot: &BackendSnapshot, cx: &mut Context<'_, Self>) {
        let bindings = Self::shortcut_bindings(snapshot);
        if bindings == self.shortcuts {
            return;
        }
        // Its keys may be other ones now.
        self.talk(false, cx);
        self.hotkeys_see_us = false;
        self.shortcuts = bindings.clone();
        self.hotkeys_watch += 1;
        let watch = self.hotkeys_watch;
        if bindings.is_empty() || cfg!(test) {
            return;
        }
        cx.spawn(async move |workspace, cx| {
            // The previous watcher gives its combinations back first.
            if watch > 1 {
                cx.background_executor()
                    .timer(Duration::from_millis(300))
                    .await;
            }
            let current = workspace.update(cx, |workspace, _| workspace.hotkeys_watch == watch);
            if !matches!(current, Ok(true)) {
                return;
            }
            let hotkeys = cx
                .background_executor()
                .spawn(crate::services::hotkeys::GlobalHotkeys::watch(bindings))
                .await;
            let hotkeys = match hotkeys {
                Ok(hotkeys) => hotkeys,
                // Not fatal: they still work inside the window.
                Err(error) => {
                    eprintln!("[hotkeys] only inside the window: {error}");
                    // Said when the user sets them, not at every start.
                    if watch > 1 {
                        let _ = workspace.update(cx, |workspace, cx| {
                            workspace.state.status =
                                format!("Shortcuts work only inside the window: {error}");
                            cx.notify();
                        });
                    }
                    return;
                }
            };
            let _ = workspace.update(cx, |workspace, _| {
                if workspace.hotkeys_watch == watch {
                    workspace.hotkeys_see_us = hotkeys.sees_our_windows();
                }
            });
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(40))
                    .await;
                let events = hotkeys.events();
                let current = workspace.update(cx, |workspace, cx| {
                    let active = cx.active_window().is_some();
                    if workspace.hotkeys_watch != watch {
                        return false;
                    }
                    for (action, down) in events {
                        if action == PUSH_TO_TALK {
                            // In the settings they are only being chosen.
                            let chosen =
                                active && workspace.state.active_modal == ActiveModal::Settings;
                            workspace.talk(down && !chosen, cx);
                            continue;
                        }
                        if !down {
                            continue;
                        }
                        // GPUI delivers the keys pressed in our own windows,
                        // unless the desktop keeps them to itself.
                        let ours = active
                            && (!hotkeys.takes_keys()
                                || workspace.state.active_modal == ActiveModal::Settings);
                        if !ours && workspace.first_report(action, true) {
                            workspace.run_shortcut(action, cx);
                        }
                    }
                    true
                });
                if !matches!(current, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    /// Whether the microphones wait for the push-to-talk keys.
    fn push_to_talk(&self) -> bool {
        let mut shortcuts = self.shortcuts.iter();
        shortcuts.any(|(action, _)| *action == PUSH_TO_TALK)
    }

    /// Turns the microphones on while the push-to-talk keys are held.
    fn talk(&mut self, talking: bool, cx: &mut Context<'_, Self>) {
        if self.talking == talking || (talking && !self.push_to_talk()) {
            return;
        }
        self.talking = talking;
        self.dispatch([BackendCommand::SetMicrophonesMuted(!talking)], cx);
    }

    /// A key let go in the main window, for where no watcher reports it. The
    /// modifiers may be up already, so the key alone counts.
    fn key_released(&mut self, keystroke: &gpui::Keystroke, cx: &mut Context<'_, Self>) {
        if !self.talking || self.hotkeys_see_us {
            return;
        }
        let with_shift = gpui::Keystroke {
            modifiers: gpui::Modifiers::shift(),
            ..keystroke.clone()
        };
        let released = crate::components::modal::format_keystroke(&with_shift);
        let released = released.ok().flatten().unwrap_or_default();
        let bound = self
            .shortcuts
            .iter()
            .find(|(action, _)| *action == PUSH_TO_TALK);
        let key = |combo: &str| combo.rsplit('+').next().unwrap_or_default().to_owned();
        if bound.is_none_or(|(_, combo)| key(combo) == key(&released)) {
            self.talk(false, cx);
        }
    }

    /// Whether a shortcut is new. A desktop may report a key press that the
    /// window receives as well.
    fn first_report(&mut self, action: &'static str, outside: bool) -> bool {
        const SAME_PRESS: Duration = Duration::from_millis(300);
        let repeated = self.last_shortcut.is_some_and(|(last, from, at)| {
            last == action && from != outside && at.elapsed() < SAME_PRESS
        });
        if !repeated {
            self.last_shortcut = Some((action, outside, Instant::now()));
        }
        !repeated
    }

    /// A key pressed in one of our windows. Returns whether it was a shortcut.
    fn shortcut_key(&mut self, keystroke: &gpui::Keystroke, cx: &mut Context<'_, Self>) -> bool {
        if !self.output_errors.is_empty() {
            if matches!(keystroke.key.as_str(), "escape" | "enter") {
                self.output_errors.clear();
                cx.notify();
            }
            // Nothing below the dialog may take the key.
            return true;
        }
        if let Some(migration) = self.migration.clone() {
            migration.update(cx, |migration, cx| match keystroke.key.as_str() {
                "enter" => migration.accept(cx),
                "escape" => migration.dismiss(cx),
                _ => {}
            });
            return true;
        }
        if let Some(welcome) = self.welcome.clone() {
            welcome.update(cx, |welcome, cx| match keystroke.key.as_str() {
                "enter" => welcome.advance(cx),
                "escape" => welcome.back(cx),
                _ => {}
            });
            return true;
        }
        // Settings is where combinations are typed to be captured.
        if self.shortcuts.is_empty() || self.state.active_modal == ActiveModal::Settings {
            return false;
        }
        let Ok(Some(combo)) = crate::components::modal::format_keystroke(keystroke) else {
            return false;
        };
        // Shift with a letter is ordinary typing while there is a field.
        let modifiers = keystroke.modifiers;
        let types_text = keystroke.key_char.is_some()
            && !(modifiers.control || modifiers.alt || modifiers.platform);
        let field = self.state.active_modal != ActiveModal::None
            || self.scenes.read(cx).rename_draft.is_some();
        if types_text && field {
            return false;
        }
        let Some((action, _)) = self.shortcuts.iter().find(|(_, bound)| *bound == combo) else {
            return false;
        };
        let action = *action;
        if action == PUSH_TO_TALK {
            if !self.hotkeys_see_us {
                self.talk(true, cx);
            }
            return true;
        }
        if self.first_report(action, false) {
            self.run_shortcut(action, cx);
        }
        true
    }

    /// Keys with a fixed meaning in the main window. The dialogs that have
    /// fields of their own take Escape themselves.
    fn fixed_key(&mut self, keystroke: &gpui::Keystroke, cx: &mut Context<'_, Self>) -> bool {
        let modifiers = keystroke.modifiers;
        let key = keystroke.key.as_str();
        if !modifiers.modified() {
            if key == "escape" && self.close_popup(cx) {
                return true;
            }
            return match (key, &self.state.active_modal) {
                (
                    "escape",
                    ActiveModal::History
                    | ActiveModal::AudioMixer
                    | ActiveModal::AudioMixerAdvanced(_)
                    | ActiveModal::Confirm,
                ) => {
                    self.close_active_modal(cx);
                    true
                }
                ("enter", ActiveModal::Confirm) => {
                    self.accept_pending_confirm(cx);
                    true
                }
                ("space", ActiveModal::Confirm) => {
                    self.toggle_sure(cx);
                    true
                }
                ("f12", ActiveModal::None) => {
                    let Some(id) = self.sources.read(cx).selected_browser() else {
                        return false;
                    };
                    self.route_event(ComponentEvent::OpenDevTools(id), cx);
                    true
                }
                _ => false,
            };
        }
        // Text fields have an undo of their own.
        let free = self.state.active_modal == ActiveModal::None
            && self.scenes.read(cx).rename_draft.is_none();
        if !free || !modifiers.secondary() || modifiers.alt {
            return false;
        }
        let event = match (key, modifiers.shift) {
            ("z", false) => ComponentEvent::Undo,
            ("z", true) | ("y", false) => ComponentEvent::Redo,
            _ => return false,
        };
        self.route_event(event, cx);
        true
    }

    /// Closes the topmost popup. Returns whether there was one.
    fn close_popup(&mut self, cx: &mut Context<'_, Self>) -> bool {
        macro_rules! close {
            ($($popup:ident: $open:expr),*) => {
                $(if $open(self.$popup.read(cx)) {
                    self.$popup.update(cx, |popup, cx| {
                        popup.close();
                        cx.notify();
                    });
                    cx.notify();
                    return true;
                })*
            };
        }
        close!(
            color_picker: |popup: &ColorPickerPopup| popup.open,
            dropdown_picker: |popup: &DropdownPickerPopup| popup.open,
            mixer_menu: |menu: &AudioMixerContextMenu| menu.open,
            context_menu: |menu: &WorkspaceContextMenu| menu.open,
            mixer_advanced: |modal: &AudioMixerAdvancedModal| modal.open_id.is_some()
        );
        false
    }

    /// What one shortcut does now; `None` when it has nothing to do.
    fn shortcut_event(&self, action: &str, cx: &App) -> Option<ComponentEvent> {
        let header = &self.header.read(cx).state;
        let visible = |visible, all_scenes| {
            Some(ComponentEvent::SetSourcesVisible {
                visible,
                all_scenes,
            })
        };
        match action {
            "shortcut_start_stream" => {
                (!header.streaming).then_some(ComponentEvent::StartStreaming)
            }
            "shortcut_stop_stream" => header.streaming.then_some(ComponentEvent::StopStreaming),
            "shortcut_start_record" => {
                (!header.recording).then_some(ComponentEvent::StartRecording)
            }
            "shortcut_stop_record" => header.recording.then_some(ComponentEvent::StopRecording),
            "shortcut_pause_record" => header
                .recording
                .then_some(ComponentEvent::SetRecordingPaused(true)),
            "shortcut_resume_record" => header
                .recording
                .then_some(ComponentEvent::SetRecordingPaused(false)),
            "shortcut_split_record" => header.recording.then_some(ComponentEvent::SplitRecording),
            "shortcut_add_chapter" => header
                .recording
                .then_some(ComponentEvent::AddRecordingChapter),
            "shortcut_start_replay" => (!header.replay).then_some(ComponentEvent::StartReplay),
            "shortcut_stop_replay" => header.replay.then_some(ComponentEvent::StopReplay),
            "shortcut_save_replay" => header.replay.then_some(ComponentEvent::SaveReplay),
            "shortcut_screenshot" => Some(ComponentEvent::TakeScreenshot(None)),
            "shortcut_toggle_camera" => {
                Some(ComponentEvent::SetVirtualCamera(!header.virtual_camera))
            }
            "shortcut_toggle_mic" => header
                .mic_muted
                .map(|muted| ComponentEvent::SetMicrophonesMuted(!muted)),
            "shortcut_show_sources" => visible(true, false),
            "shortcut_hide_sources" => visible(false, false),
            "shortcut_show_scene_items" => visible(true, true),
            "shortcut_hide_scene_items" => visible(false, true),
            "shortcut_next_scene" => self.neighbour_scene(1, cx),
            "shortcut_prev_scene" => self.neighbour_scene(-1, cx),
            _ => None,
        }
    }

    /// The scene before or after the current one, around the ends. In studio
    /// mode it becomes the preview.
    fn neighbour_scene(&self, step: isize, cx: &App) -> Option<ComponentEvent> {
        let panel = self.scenes.read(cx);
        let count = panel.scenes.len();
        if count < 2 {
            return None;
        }
        let studio = panel.studio_mode;
        let preview = panel.preview_scene.as_deref().filter(|_| studio);
        let current = panel
            .scenes
            .iter()
            .position(|scene| match preview {
                Some(preview) => scene.name == preview,
                None => scene.active,
            })
            .unwrap_or(0);
        let next = (current as isize + step).rem_euclid(count as isize) as usize;
        let name = panel.scenes[next].name.clone();
        Some(if studio {
            ComponentEvent::SetScenePreview(name)
        } else {
            ComponentEvent::SelectScene(name)
        })
    }

    fn run_shortcut(&mut self, action: &'static str, cx: &mut Context<'_, Self>) {
        let transform_open = matches!(self.state.active_modal, ActiveModal::SourceProperties(_));
        match action {
            "shortcut_show_transform" => {
                let selected = self.sources.read(cx).selected_id.clone();
                match selected {
                    Some(id) if self.state.active_modal == ActiveModal::None => {
                        self.state.active_modal = ActiveModal::SourceProperties(id.clone());
                        self.open_source_properties_modal(&id, false, cx);
                    }
                    Some(_) => {}
                    None => self.state.status = "Select a source first".into(),
                }
                cx.notify();
                return;
            }
            "shortcut_hide_transform" => {
                if transform_open {
                    self.close_source_properties_modal(cx);
                }
                return;
            }
            _ => {}
        }
        let Some(event) = self.shortcut_event(action, cx) else {
            if action == "shortcut_toggle_mic" {
                self.state.status = "No microphone: choose one in Settings > Audio".into();
                cx.notify();
            }
            return;
        };
        // The question would replace the open dialog and lose what is in it.
        if self.state.active_modal != ActiveModal::None
            && self.state.confirm_request(&event).is_some()
        {
            self.state.status = "Close the open dialog first: this needs confirming".into();
            cx.notify();
            return;
        }
        self.route_event(event, cx);
    }

    /// Minimizes the window instead of closing it if there is a tray icon to
    /// bring it back.
    fn keep_open(&self, window: &Window) -> bool {
        if self.tray.is_some() {
            window.minimize_window();
        }
        self.tray.is_some()
    }

    /// Shows or removes the tray icon as the settings say.
    fn apply_tray(&mut self, snapshot: &BackendSnapshot, cx: &mut Context<'_, Self>) {
        let settings = snapshot.settings.as_ref();
        let wanted = settings.is_some_and(|settings| settings.minimize_to_tray == Some(true));
        if wanted == self.tray_wanted {
            return;
        }
        self.tray_wanted = wanted;
        if !wanted {
            self.tray = None;
            return;
        }
        cx.spawn(async move |workspace, cx| {
            let tray = cx
                .background_executor()
                .spawn(async { crate::services::tray::Tray::show() })
                .await;
            let shown = workspace.update(cx, |workspace, cx| match tray {
                // Switched off meanwhile.
                Ok(_) if !workspace.tray_wanted => false,
                Ok(tray) => {
                    workspace.tray = Some(tray);
                    true
                }
                Err(error) => {
                    workspace.state.status = format!("No system tray: {error}");
                    cx.notify();
                    false
                }
            });
            if !matches!(shown, Ok(true)) {
                return;
            }
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
                let running = workspace.update(cx, |workspace, cx| {
                    let Some(tray) = &workspace.tray else {
                        return false;
                    };
                    for event in tray.events() {
                        match event {
                            crate::services::tray::TrayEvent::Quit => cx.quit(),
                            crate::services::tray::TrayEvent::Show => {
                                cx.activate(true);
                                for window in cx.windows() {
                                    let _ =
                                        window.update(cx, |_, window, _| window.activate_window());
                                }
                            }
                        }
                    }
                    true
                });
                if !matches!(running, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    fn apply_theme_style(&mut self, snapshot: &BackendSnapshot, cx: &mut Context<'_, Self>) {
        let Some(settings) = snapshot.settings.as_ref() else {
            return;
        };
        // Without a chosen style, or any profile, the other options still apply.
        let profile = settings.ui_profile.as_ref();
        let profile = profile.unwrap_or(&serde_json::Value::Null);
        let style = profile
            .get("interface_style")
            .and_then(|v| v.as_str())
            .unwrap_or("future");
        let mut look = crate::themes::look(style, &snapshot.themes);
        let wanted = profile.get(crate::festive::PROFILE_KEY).is_none()
            || Self::profile_flag(profile, crate::festive::PROFILE_KEY);
        if wanted && crate::festive::in_season((self.today)()) {
            look.theme = RevoTheme::christmas();
        }
        // Plan §10: accessibility flags live in the same profile document and
        // must re-apply when only they change, so the cache key includes them.
        let a11y = crate::theme::Accessibility {
            high_contrast: Self::profile_flag(profile, "a11y_high_contrast"),
            reduce_motion: Self::profile_flag(profile, "a11y_reduce_motion"),
            strong_focus: Self::profile_flag(profile, "a11y_strong_focus"),
            font_size: crate::theme::FontSize::from_profile(
                profile.get("a11y_font_size").and_then(|v| v.as_str()),
            ),
            font_family: crate::theme::FontFamily::from_profile(
                profile.get("a11y_font_family").and_then(|v| v.as_str()),
            ),
            color_vision: crate::theme::ColorVisionMode::from_profile(
                profile.get("a11y_color_vision").and_then(|v| v.as_str()),
            ),
            ui_scale: crate::theme::ui_scale_from_profile(
                profile.get("a11y_ui_scale").and_then(|v| v.as_str()),
            ),
        };
        let key = format!("{style}|{look:?}|{a11y:?}");
        if self.applied_theme_style.as_deref() == Some(key.as_str()) {
            return;
        }
        self.applied_theme_style = Some(key);
        self.state.accessibility = a11y;
        crate::theme::set_text_scale(a11y.font_size.scale());
        self.ui_font = a11y.font_family.resolve(&cx.text_system().all_font_names());
        self.square_corners = look.square;
        self.apply_theme_to_views(look.theme.with_accessibility(look.kind, a11y), cx);
        self.animate_lights(cx);
    }

    /// Lets the Christmas lights fade, as long as there are any.
    fn animate_lights(&mut self, cx: &mut Context<'_, Self>) {
        let animated = self.theme.festive && !self.state.accessibility.reduce_motion;
        self.header.update(cx, |header, _| {
            header.lights = animated.then(|| header.lights.unwrap_or(0));
        });
        self.lights_task = animated.then(|| {
            let header = self.header.downgrade();
            cx.spawn(async move |_, cx| loop {
                cx.background_executor().timer(crate::festive::STEP).await;
                let shown = header.update(cx, |header, cx| {
                    header.lights = header.lights.map(|step| step.wrapping_add(1));
                    cx.notify();
                });
                if shown.is_err() {
                    return;
                }
            })
        });
    }

    /// Re-seeds the shared palette on every view that renders with it
    /// (plan §4.1): the workspace `self.theme` is the single source of
    /// truth, so panels, popups and any open modal switch palettes together
    /// instead of keeping the palette they were constructed with.
    fn apply_theme_to_views(&mut self, theme: RevoTheme, cx: &mut Context<'_, Self>) {
        self.theme = theme;
        macro_rules! seed {
            ($entity:expr) => {
                $entity.update(cx, |view, cx| {
                    view.theme = theme;
                    cx.notify();
                });
            };
        }
        seed!(&self.header);
        seed!(&self.scenes);
        seed!(&self.sources);
        seed!(&self.tools_mixer);
        seed!(&self.tools_transitions);
        seed!(&self.mixer_menu);
        seed!(&self.mixer_advanced);
        seed!(&self.planner);
        seed!(&self.context_menu);
        seed!(&self.color_picker);
        seed!(&self.font_picker);
        seed!(&self.dropdown_picker);
        if let Some(modal) = &self.settings_modal {
            seed!(modal);
        }
        if let Some(modal) = &self.welcome {
            seed!(modal);
        }
        if let Some(modal) = &self.plugins_modal {
            seed!(modal);
        }
        if let Some(modal) = &self.templates_modal {
            seed!(modal);
        }
        if let Some(modal) = &self.add_scene_modal {
            seed!(modal);
        }
        if let Some(modal) = &self.add_source_modal {
            seed!(modal);
        }
        if let Some(modal) = &self.quick_action_modal {
            seed!(modal);
        }
        if let Some(modal) = &self.source_properties_modal {
            seed!(modal);
        }
        cx.notify();
    }

    /// Builds the undo/redo entry for one routed component event from the
    /// live snapshot (Svelte parity: the per-action `recordHistory`
    /// closures). Source creation is deferred — its backend id only exists
    /// after the next snapshot, so `apply_snapshot` finalizes it.
    fn history_entry_for(
        &self,
        event: &ComponentEvent,
        cx: &mut Context<'_, Self>,
    ) -> Option<crate::history::HistoryEntry> {
        use crate::history::HistoryEntry;
        use revo_core::service::MoveDirection;
        let entry = |label: String, undo: Vec<BackendCommand>, redo: Vec<BackendCommand>| {
            Some(HistoryEntry { label, undo, redo })
        };
        match event {
            ComponentEvent::RemoveScene(name) => entry(
                format!("Remove scene '{name}'"),
                vec![BackendCommand::RestoreScene(name.clone())],
                vec![BackendCommand::RemoveScene(name.clone())],
            ),
            ComponentEvent::DuplicateScene(from) => {
                let to = crate::components::naming::copy_name(&self.state.scene_names, from);
                entry(
                    format!("Duplicate scene '{from}'"),
                    vec![BackendCommand::RemoveScene(to.clone())],
                    vec![BackendCommand::DuplicateScene {
                        from: from.clone(),
                        to,
                    }],
                )
            }
            ComponentEvent::RenameScene { from, to } => entry(
                format!("Rename scene '{from}' → '{to}'"),
                vec![BackendCommand::RenameScene {
                    from: to.clone(),
                    to: from.clone(),
                }],
                vec![BackendCommand::RenameScene {
                    from: from.clone(),
                    to: to.clone(),
                }],
            ),
            ComponentEvent::ReorderScene { name, to_index } => {
                // The panel shows the new order already.
                let scenes = &self.last_snapshot.scenes;
                let current_index = scenes.iter().position(|scene| scene == name)?;
                entry(
                    format!("Move scene '{name}'"),
                    vec![BackendCommand::ReorderScene {
                        name: name.clone(),
                        to_index: current_index,
                    }],
                    vec![BackendCommand::ReorderScene {
                        name: name.clone(),
                        to_index: *to_index,
                    }],
                )
            }
            ComponentEvent::SetSceneLock { name, locked } => entry(
                format!("Scene lock '{}'", if *locked { "on" } else { "off" }),
                vec![BackendCommand::SetSceneLock {
                    name: name.clone(),
                    locked: !locked,
                }],
                vec![BackendCommand::SetSceneLock {
                    name: name.clone(),
                    locked: *locked,
                }],
            ),
            ComponentEvent::RemoveSource(id) => {
                let item = self
                    .sources
                    .read(cx)
                    .sources
                    .iter()
                    .find(|source| &source.id == id)
                    .cloned()?;
                entry(
                    format!("Remove source '{}'", item.name),
                    vec![match item.source_type == revo_core::models::SCENE_TYPE {
                        true => BackendCommand::AddSceneAsSource(item.name.clone()),
                        false => BackendCommand::AddSource {
                            name: item.name.clone(),
                            source_type: item.source_type.clone(),
                            params: Default::default(),
                        },
                    }],
                    vec![BackendCommand::RemoveSource(id.clone())],
                )
            }
            ComponentEvent::ToggleSourceVisibility(id) => entry(
                format!("Toggle visibility of '{id}'"),
                vec![BackendCommand::ToggleSourceVisibility(id.clone())],
                vec![BackendCommand::ToggleSourceVisibility(id.clone())],
            ),
            // Changes to other scenes are not undoable.
            ComponentEvent::SetSourcesVisible {
                visible,
                all_scenes: false,
            } => {
                let toggles: Vec<BackendCommand> = self
                    .sources
                    .read(cx)
                    .sources
                    .iter()
                    .filter(|source| source.visible != *visible)
                    .map(|source| BackendCommand::ToggleSourceVisibility(source.id.clone()))
                    .collect();
                if toggles.is_empty() {
                    return None;
                }
                let label = if *visible {
                    "Show all sources"
                } else {
                    "Hide all sources"
                };
                entry(label.into(), toggles.clone(), toggles)
            }
            ComponentEvent::ToggleSourceLock(id) => entry(
                format!("Toggle lock of '{id}'"),
                vec![BackendCommand::ToggleSourceLock(id.clone())],
                vec![BackendCommand::ToggleSourceLock(id.clone())],
            ),
            ComponentEvent::MoveSource { id, .. } | ComponentEvent::ReorderSource { id, .. } => {
                let sources = &self.last_snapshot.source_items;
                let from = sources.iter().position(|source| source.id == *id)?;
                let last = sources.len() - 1;
                let to = match event {
                    ComponentEvent::ReorderSource { to_index, .. } => *to_index,
                    ComponentEvent::MoveSource { direction, .. } => match direction {
                        MoveDirection::Up => (from + 1).min(last),
                        MoveDirection::Down => from.saturating_sub(1),
                        MoveDirection::Top => last,
                        MoveDirection::Bottom => 0,
                    },
                    _ => return None,
                };
                if from == to {
                    return None;
                }
                let move_to = |to_index| BackendCommand::ReorderSource {
                    id: id.clone(),
                    to_index,
                };
                entry(
                    format!("Move source '{}'", sources[from].name),
                    vec![move_to(from)],
                    vec![move_to(to)],
                )
            }
            _ => None,
        }
    }

    /// Finishes adding a source once a snapshot has it: records the undo step
    /// and opens the editor of a new one.
    fn resolve_pending_source(&mut self, snapshot: &BackendSnapshot, cx: &mut Context<'_, Self>) {
        let Some(pending) = self.pending_source.take() else {
            return;
        };
        let added = snapshot
            .source_items
            .iter()
            .find(|source| !pending.known.contains(&source.id))
            .map(|source| (source.id.clone(), source.name.clone()));
        let Some((id, name)) = added else {
            // Not there yet; a failed one is given up.
            if pending.since.elapsed() < Duration::from_secs(10) {
                self.pending_source = Some(pending);
            }
            return;
        };
        self.state.history.record(crate::history::HistoryEntry {
            label: pending.label,
            undo: vec![BackendCommand::RemoveSource(id.clone())],
            redo: vec![pending.command],
        });
        self.state.status = format!("Added '{name}'");
        if pending.edit && self.state.active_modal == ActiveModal::None {
            self.state.active_modal = ActiveModal::SourceEditor(id.clone());
            self.open_source_properties_modal(&id, true, cx);
        }
    }

    /// The setup or the news, for whom they are due.
    fn greet(&mut self, snapshot: &BackendSnapshot, cx: &mut Context<'_, Self>) {
        if let Some(page) = snapshot.settings.as_ref().and_then(first_page) {
            self.open_welcome(page, snapshot, cx);
        }
    }

    fn open_migration(
        &mut self,
        from: Option<String>,
        first_start: bool,
        cx: &mut Context<'_, Self>,
    ) {
        let theme = self.theme;
        let entity = cx.new(|_| MigrationModal::new(from, first_start, theme));
        let subscription = cx.subscribe(&entity, |this, _, event, cx| match event {
            MigrationEvent::Move(from) => {
                let command = BackendCommand::MigrateData { from: from.clone() };
                this.finish_migration(command, cx);
            }
            MigrationEvent::New => this.finish_migration(BackendCommand::DeclineMigration, cx),
            MigrationEvent::Close => {
                this.migration = None;
                cx.notify();
            }
        });
        self._subscriptions.push(subscription);
        self.migration = Some(entity);
        cx.notify();
    }

    /// Carries out the answer, which may replace the engine and take a while.
    fn finish_migration(&mut self, command: BackendCommand, cx: &mut Context<'_, Self>) {
        let backend = self.backend.clone();
        cx.spawn(async move |workspace, cx| {
            let done = command.clone();
            let (result, snapshot) = cx
                .background_executor()
                .spawn(async move { (backend.execute(done), backend.snapshot()) })
                .await;
            let _ = workspace.update(cx, |this, cx| {
                let modal = this.migration.take();
                let first = modal.is_some_and(|modal| modal.read(cx).first_start);
                match &result {
                    Ok(()) => this.state.history = Default::default(),
                    Err(error) => this.report_output_error(&command, error, cx),
                }
                match snapshot {
                    Ok(snapshot) => {
                        this.apply_snapshot(snapshot.clone(), cx);
                        if first {
                            this.greet(&snapshot, cx);
                        }
                    }
                    Err(error) => this.handle_snapshot_error(error, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_welcome(&mut self, page: Page, snapshot: &BackendSnapshot, cx: &mut Context<'_, Self>) {
        let settings = snapshot
            .settings
            .clone()
            .unwrap_or_else(revo_core::settings::default_settings);
        let theme = self.theme;
        let entity = cx.new(|_| WelcomeModal::new(page, settings, theme));
        let subscription = cx.subscribe(&entity, |this, _, event, cx| match event {
            WelcomeEvent::Save(settings) => {
                let settings = (**settings).clone();
                this.state.settings = Some(settings.clone());
                this.dispatch([BackendCommand::SaveSettings { settings }], cx);
            }
            WelcomeEvent::Import(kind, path) => this.import_for_welcome(*kind, path, cx),
            WelcomeEvent::Close(then) => {
                this.welcome = None;
                match then {
                    Then::Nothing => {}
                    Then::AddSource => this.route_event(ComponentEvent::AddSource, cx),
                    Then::Templates => this.route_event(ComponentEvent::OpenTemplates, cx),
                }
                cx.notify();
            }
        });
        self._subscriptions.push(subscription);
        self.welcome = Some(entity);
        self.sync_welcome(snapshot, cx);
    }

    fn sync_welcome(&self, snapshot: &BackendSnapshot, cx: &mut Context<'_, Self>) {
        let Some(welcome) = &self.welcome else { return };
        let options = snapshot.select_options.as_ref();
        welcome.update(cx, |welcome, cx| {
            welcome.sync(
                snapshot.settings.as_ref(),
                &snapshot.themes,
                options.map(|options| {
                    let inputs = options.audio_input_devices.as_slice();
                    (inputs, options.audio_output_devices.as_slice())
                }),
            );
            cx.notify();
        });
    }

    fn import_for_welcome(
        &mut self,
        kind: Import,
        path: &std::path::Path,
        cx: &mut Context<'_, Self>,
    ) {
        let file = path.to_string_lossy().into_owned();
        let command = match kind {
            Import::Package => {
                let template = path
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("revotemplate"));
                // The dialog of a template asks what to take from it.
                if template {
                    if let Some(welcome) = self.welcome.clone() {
                        welcome.update(cx, |welcome, cx| welcome.finish(Then::Nothing, cx));
                    }
                }
                return self.open_file(path.to_path_buf(), cx);
            }
            Import::Profile => BackendCommand::ImportProfile { path: file },
            Import::RevoScenes => BackendCommand::ImportRevoSceneCollection { path: file },
            Import::ObsScenes => BackendCommand::ImportObsSceneCollection { path: file },
        };
        self.dispatch([command], cx);
    }

    fn open_templates_modal(&mut self, cx: &mut Context<'_, Self>) {
        let offer = crate::components::modal::Offer {
            scenes: self.last_snapshot.scenes.clone(),
            sources: self
                .last_snapshot
                .source_items
                .iter()
                .rev()
                .map(|item| (item.id.clone(), item.name.clone(), item.source_type.clone()))
                .collect(),
        };
        let (backend, theme) = (self.backend.clone(), self.theme);
        let entity = cx.new(|cx| TemplatesModal::new(backend, offer, theme, cx));
        let subscription = cx.subscribe(&entity, |this, _, event, cx| match event {
            TemplatesEvent::Import(template) => {
                this.dispatch([BackendCommand::ImportTemplate(template.clone())], cx);
            }
            TemplatesEvent::Failed(reason) => {
                this.output_errors.push(OutputError {
                    title: "Template",
                    stream: None,
                    reason: reason.clone(),
                    info: false,
                });
                cx.notify();
            }
            TemplatesEvent::Close => this.close_templates_modal(cx),
        });
        self._subscriptions.push(subscription);
        self.templates_modal = Some(entity);
    }

    fn close_templates_modal(&mut self, cx: &mut Context<'_, Self>) {
        self.templates_modal = None;
        if self.state.active_modal == ActiveModal::Templates {
            self.state.close_modal();
            cx.notify();
        }
    }

    /// Opens a file that was dropped on the window, or opened with RevoStream.
    pub fn open_file(&mut self, path: std::path::PathBuf, cx: &mut Context<'_, Self>) {
        let template = path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("revotemplate"));
        let media = crate::media::source_for(&path);
        if !crate::services::instance::is_ours(&path) && media.is_none() {
            self.output_errors.push(OutputError {
                title: "The file was not opened",
                stream: None,
                reason: "RevoStream opens .revotemplate and .revotheme files, and adds pictures, \
                         video and audio as sources"
                    .into(),
                info: false,
            });
            cx.notify();
            return;
        }
        if let Some((source_type, params)) = media {
            // A source needs a running OBS to be made in, and one that is
            // still arriving keeps the next one waiting.
            if !self.state.booted
                || !self.last_snapshot.obs_running
                || self.pending_source.is_some()
            {
                self.waiting_files.push(path);
                return;
            }
            let taken: Vec<String> = self
                .last_snapshot
                .source_items
                .iter()
                .map(|source| source.name.clone())
                .collect();
            let name = crate::media::source_name(&path, &taken);
            let command = BackendCommand::AddSource {
                name: name.clone(),
                source_type: source_type.to_string(),
                params,
            };
            self.add_source(&name, command, false, cx);
            return;
        }
        // What a template needs is only known once OBS runs.
        if !self.state.booted || (template && !self.last_snapshot.obs_running) {
            self.waiting_files.push(path);
            return;
        }
        if !template {
            let path = path.to_string_lossy().into_owned();
            self.dispatch([BackendCommand::ImportTheme { path }], cx);
            return;
        }
        if !matches!(
            self.state.active_modal,
            ActiveModal::None | ActiveModal::Templates
        ) {
            self.output_errors.push(OutputError {
                title: "The template was not opened",
                stream: None,
                reason: "Close the dialog that is open first".into(),
                info: false,
            });
            cx.notify();
            return;
        }
        self.state.active_modal = ActiveModal::Templates;
        if self.templates_modal.is_none() {
            self.open_templates_modal(cx);
        }
        if let Some(modal) = self.templates_modal.clone() {
            modal.update(cx, |modal, cx| modal.open(path, cx));
        }
        cx.notify();
    }

    /// Selects a theme that was just installed: in Settings where they are
    /// open, otherwise at once.
    fn theme_installed(
        &mut self,
        id: &str,
        snapshot: &BackendSnapshot,
        cx: &mut Context<'_, Self>,
    ) {
        if let Some(modal) = &self.settings_modal {
            modal.update(cx, |modal, cx| {
                modal.theme_installed(id);
                cx.notify();
            });
            return;
        }
        let Some(mut settings) = snapshot.settings.clone() else {
            return;
        };
        let mut profile = settings
            .ui_profile
            .take()
            .filter(|profile| profile.is_object())
            .unwrap_or_else(|| serde_json::json!({}));
        profile["interface_style"] = format!("{}{id}", crate::themes::STYLE_PREFIX).into();
        settings.ui_profile = Some(profile);
        self.dispatch([BackendCommand::SaveSettings { settings }], cx);
    }

    /// Shows why a recording or stream did not start. The button that was
    /// pressed is the reason to look at it, so the status line is not enough.
    fn report_output_error(
        &mut self,
        command: &BackendCommand,
        error: &BackendError,
        cx: &mut Context<'_, Self>,
    ) {
        let title = match command {
            BackendCommand::StartObs => "OBS did not start",
            BackendCommand::StartStreaming => "Streaming failed",
            BackendCommand::StartRecording => "Recording failed",
            BackendCommand::SplitRecording => "The recording was not split",
            BackendCommand::AddRecordingChapter => "The chapter was not added",
            BackendCommand::OpenDevTools(_) => "The developer tools did not open",
            BackendCommand::StartReplay => "The replay buffer did not start",
            BackendCommand::SaveReplay => "The replay was not saved",
            BackendCommand::StartVirtualCamera => "The virtual camera did not start",
            BackendCommand::MigrateData { .. } => "The data was not moved",
            BackendCommand::TakeScreenshot { .. } => "The screenshot was not saved",
            BackendCommand::ImportTheme { .. } => "The theme was not installed",
            BackendCommand::RemoveTheme(_) => "The theme was not removed",
            BackendCommand::ImportTemplate(_) => "The template was not imported",
            BackendCommand::SetTransition { .. } => "The transition was not applied",
            BackendCommand::SaveSettings { .. } => "The settings were not saved",
            BackendCommand::ExportRevoSceneCollection { .. }
            | BackendCommand::ExportObsSceneCollection { .. } => "The scenes were not exported",
            BackendCommand::ImportRevoSceneCollection { .. }
            | BackendCommand::ImportObsSceneCollection { .. } => "The scenes were not imported",
            BackendCommand::ExportProfile { .. } => "The profile was not exported",
            BackendCommand::ImportProfile { .. } => "The profile was not imported",
            BackendCommand::SetTransitionProfiles(_) => "The transitions were not saved",
            _ => return,
        };
        if let (BackendCommand::ImportTemplate(_), Some(modal)) = (command, &self.templates_modal) {
            modal.update(cx, |modal, cx| {
                modal.import_failed();
                cx.notify();
            });
        }
        let reason = match error {
            BackendError::Runtime(message) => message.clone(),
            other => other.to_string(),
        };
        let stream = match command {
            BackendCommand::StartStreaming => Some(true),
            BackendCommand::StartRecording => Some(false),
            _ => None,
        };
        self.output_errors.push(OutputError {
            title,
            stream,
            reason,
            info: false,
        });
        self.header.update(cx, |header, cx| {
            match stream {
                Some(true) => header.state.streaming = false,
                Some(false) => header.state.recording = false,
                None => {}
            }
            cx.notify();
        });
        cx.notify();
    }

    /// Outputs fail on their own as well: some settings only turn out wrong
    /// once the output runs.
    fn notice_output_failures(&mut self, snapshot: &BackendSnapshot) {
        use revo_core::service::OutputState;
        let before = &self.last_snapshot;
        let outputs = [
            (
                true,
                snapshot.stream_failures > before.stream_failures,
                &snapshot.stream_state,
            ),
            (
                false,
                snapshot.record_failures > before.record_failures,
                &snapshot.record_state,
            ),
        ];
        for (stream, failed, state) in outputs {
            if let (true, OutputState::Failed(reason)) = (failed, state) {
                let reason = reason.clone();
                self.output_errors.push(OutputError {
                    title: match stream {
                        true => "Streaming failed",
                        false => "Recording failed",
                    },
                    stream: Some(stream),
                    reason,
                    info: false,
                });
            }
        }
    }

    /// Opens Settings where the failed output is set up.
    fn open_output_settings(&mut self, stream: bool, cx: &mut Context<'_, Self>) {
        use crate::components::modal::{OutputTab, SettingsSection};
        self.output_errors.clear();
        self.settings_place = Some(match stream {
            true => (SettingsSection::Broadcast, OutputTab::Streaming),
            false => (SettingsSection::Output, OutputTab::Recording),
        });
        self.route_event(ComponentEvent::OpenSettings, cx);
    }

    /// Says once, and not at every start, why the preview is slow without a
    /// usable graphics card.
    #[cfg(feature = "obs-backend")]
    fn note_software_rendering(&mut self, cx: &mut Context<'_, Self>) {
        const NOTED: &str = "software_rendering_noted";
        if !self.software_rendering || self.software_rendering_noted || !self.state.booted {
            return;
        }
        let Some(mut settings) = self.state.settings.clone() else {
            return;
        };
        self.software_rendering_noted = true;
        if self.state.ui_flag(NOTED) {
            return;
        }
        self.output_errors.push(OutputError {
            title: "The preview is drawn without the graphics card",
            stream: None,
            reason: format!(
                "{} Recordings and streams are made separately",
                crate::components::modal::SOFTWARE_RENDERING
            ),
            info: true,
        });
        revo_core::settings::set_ui_profile_flag(&mut settings, NOTED, true);
        self.state.settings = Some(settings.clone());
        self.dispatch([BackendCommand::SaveSettings { settings }], cx);
    }

    /// Turns a new status into a toast. What happened before the first
    /// snapshot is shown by the start screen.
    fn update_toast(&mut self, cx: &mut Context<'_, Self>) {
        if self.toast_status == self.state.status {
            return;
        }
        self.toast_status = self.state.status.clone();
        self.toast_timer = None;
        self.toast = toast_for(&self.toast_status).filter(|_| self.state.booted);
        let Some(toast) = &self.toast else { return };
        // A lasting state, such as a paused recording, stays until it ends.
        if self.toast_status.starts_with("Output: ") {
            return;
        }
        let time = match toast.problem {
            true => TOAST_PROBLEM_TIME,
            false => TOAST_TIME,
        };
        self.toast_timer = Some(cx.spawn(async move |workspace, cx| {
            cx.background_executor().timer(time).await;
            let _ = workspace.update(cx, |workspace, cx| {
                workspace.toast = None;
                cx.notify();
            });
        }));
    }

    fn show_output_toast(&mut self, toast: Toast, cx: &mut Context<'_, Self>) {
        // A path takes longer to read, and to reach with the mouse.
        let time = match toast.file {
            Some(_) => TOAST_PROBLEM_TIME,
            None => TOAST_TIME,
        };
        self.output_toast_count += 1;
        let number = self.output_toast_count;
        self.output_toasts.push((number, toast));
        if self.output_toasts.len() > MAX_OUTPUT_TOASTS {
            self.output_toasts.remove(0);
        }
        cx.spawn(async move |workspace, cx| {
            cx.background_executor().timer(time).await;
            let _ = workspace.update(cx, |workspace, cx| {
                workspace
                    .output_toasts
                    .retain(|(other, _)| *other != number);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Closes the toast; one about a file shows the folder it is in.
    fn click_output_toast(&mut self, number: usize, cx: &mut Context<'_, Self>) {
        let Some(at) = self
            .output_toasts
            .iter()
            .position(|(other, _)| *other == number)
        else {
            return;
        };
        let (_, toast) = self.output_toasts.remove(at);
        cx.notify();
        let Some(file) = toast.file else { return };
        cx.spawn(async move |workspace, cx| {
            let shown = cx
                .background_executor()
                .spawn(async move { show_in_folder(&file) })
                .await;
            if let Err(error) = shown {
                let _ = workspace.update(cx, |workspace, cx| {
                    workspace.state.status = format!("The folder could not be opened: {error}");
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn toast_layer(&self, cx: &mut Context<'_, Self>) -> Option<gpui::AnyElement> {
        // A dialog that says the same is enough.
        let status = self
            .toast
            .as_ref()
            .filter(|_| self.output_errors.is_empty());
        if status.is_none() && self.output_toasts.is_empty() {
            return None;
        }
        let outputs = self.output_toasts.iter().map(|(number, toast)| {
            let number = *number;
            self.toast_card(("output-toast", number).into(), toast)
                .on_click(cx.listener(move |this, _, _, cx| this.click_output_toast(number, cx)))
        });
        let status = status.map(|toast| {
            self.toast_card("toast".into(), toast)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toast = None;
                    this.toast_timer = None;
                    cx.notify();
                }))
        });
        let place = div()
            .absolute()
            .bottom(px(20.))
            .left_0()
            .right_0()
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .children(outputs)
            .children(status);
        Some(place.into_any_element())
    }

    fn toast_card(&self, id: gpui::ElementId, toast: &Toast) -> gpui::Stateful<gpui::Div> {
        let color = match toast.problem {
            true => self.theme.danger,
            false => self.theme.accent,
        };
        div()
            .id(id)
            .occlude()
            .cursor_pointer()
            .flex()
            .items_center()
            .gap_2()
            .max_w(px(560.))
            .px_3()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(self.theme.border_strong)
            .bg(self.theme.surface_elevated)
            .text_color(self.theme.text)
            .shadow_lg()
            .child(icon(
                color,
                match (toast.problem, &toast.file) {
                    (true, _) => "error",
                    (_, Some(_)) => "folder",
                    _ => "info",
                },
                16.,
            ))
            .child(
                div()
                    .min_w_0()
                    .child(toast.text.clone())
                    .children(toast.file.is_some().then(|| {
                        div()
                            .text_color(self.theme.text_muted)
                            .text_size(crate::theme::text_px(11.))
                            .child("Click to open the folder")
                    })),
            )
    }

    /// Keeps the header in line with what only the workspace knows.
    fn update_header(&mut self, cx: &mut Context<'_, Self>) {
        let can_undo = !self.state.history.undo_stack.is_empty();
        let can_redo = !self.state.history.redo_stack.is_empty();
        let canvas = self
            .state
            .settings
            .as_ref()
            .and_then(|settings| settings.scene_resolution.as_deref())
            .and_then(revo_core::planner::parse_resolution);
        let state = &self.header.read(cx).state;
        if (state.can_undo, state.can_redo, state.canvas) != (can_undo, can_redo, canvas) {
            self.header.update(cx, |header, cx| {
                header.state.can_undo = can_undo;
                header.state.can_redo = can_redo;
                header.state.canvas = canvas;
                cx.notify();
            });
        }
    }

    /// The error dialog, above everything else that is open.
    fn output_error_layer(&self, cx: &mut Context<'_, Self>) -> Option<gpui::AnyElement> {
        let theme = self.theme;
        let last = self.output_errors.last()?;
        let stream = last.stream;
        let mut body = div().flex().flex_col().gap_3();
        for error in &self.output_errors {
            let title = error.title;
            body = body.child(
                div()
                    .flex()
                    .gap_3()
                    .child(match error.info {
                        true => icon(theme.accent_line(), "info", 24.),
                        false => icon(theme.danger, "error", 24.),
                    })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(div().text_color(theme.text_strong).child(title))
                            .child(
                                div()
                                    .text_size(crate::theme::text_px(13.))
                                    .text_color(theme.text_secondary)
                                    .child(error.text()),
                            ),
                    ),
            );
        }
        // Another dialog may hold unsaved work.
        let settings = stream.filter(|_| self.state.active_modal == ActiveModal::None);
        let close = action_button(
            "output-error-close",
            "Close",
            ButtonKind::Primary,
            true,
            theme,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.output_errors.clear();
            cx.notify();
        }));
        let footer = div()
            .flex()
            .flex_none()
            .justify_end()
            .gap_2()
            .p_3()
            .children(settings.map(|stream| {
                action_button(
                    "output-error-settings",
                    "Open settings",
                    ButtonKind::Plain,
                    true,
                    theme,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_output_settings(stream, cx);
                }))
            }))
            .child(close)
            .into_any_element();
        let config = ModalConfig {
            show_close: false,
            ..ModalConfig::standard(
                match self.output_errors.iter().all(|error| error.info) {
                    true => "Notice",
                    false => "Error",
                },
                ModalSize::Medium,
            )
        };
        let shell = modal_shell_with_body(&config, theme, body, Some(footer), None);
        Some(div().absolute().inset_0().child(shell).into_any_element())
    }

    fn handle_snapshot_error(&mut self, error: BackendError, cx: &mut Context<'_, Self>) {
        self.state.status = format!("Backend error: {error}");
        cx.notify();
    }

    /// Applies one engine heartbeat; `false` while there is no engine.
    #[cfg(feature = "obs-backend")]
    fn apply_engine_events(
        &mut self,
        events: Result<crate::services::obs::EngineEvents, BackendError>,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        match events {
            Ok(events) => {
                self.engine_down = false;
                if let Some(snapshot) = events.snapshot {
                    self.apply_snapshot(snapshot, cx);
                }
                if let Some(media) = events.media {
                    self.media_bar.update(cx, |bar, cx| {
                        bar.set_media(media);
                        cx.notify();
                    });
                }
                if !events.levels.is_empty() {
                    self.tools_mixer.update(cx, |mixer, cx| {
                        for (id, level) in &events.levels {
                            mixer.set_levels(id, level.left as f32, level.right as f32);
                        }
                        cx.notify();
                    });
                }
                if let Some(notice) = events.notice {
                    self.pending_source = None;
                    // The new engine knows nothing the old one had cached.
                    self.source_settings_cache.clear();
                    self.settings_warmed.clear();
                    self.state.status = notice;
                    cx.notify();
                }
                true
            }
            Err(error) => {
                if !self.engine_down {
                    self.engine_down = true;
                    // The splash has no way out; the workspace offers a restart.
                    self.state.booted = true;
                    // Nothing can be live without an engine, and the last
                    // picture must not look like a running preview.
                    self.header.update(cx, |header, cx| {
                        header.state.recording = false;
                        header.state.streaming = false;
                        header.state.replay = false;
                        cx.notify();
                    });
                    self.preview_frame = None;
                    self.studio_preview_frame = None;
                }
                let status = match error {
                    BackendError::Disconnected => {
                        "The engine stopped unexpectedly; restarting…".to_string()
                    }
                    other => format!("Backend error: {other}"),
                };
                if self.state.status != status {
                    self.state.status = status;
                    cx.notify();
                }
                false
            }
        }
    }

    /// Pixels the program preview (and the equally sized studio column) can
    /// show at the configured quality.
    #[cfg(feature = "obs-backend")]
    fn preview_request_size(&self, studio: bool) -> (u32, u32) {
        let sizes = &self.preview_container_sizes;
        let container = if studio {
            &sizes.studio_program
        } else {
            &sizes.program
        };
        let shown = container.get().map_or((960., 540.), |size| {
            (f32::from(size.width), f32::from(size.height))
        });
        crate::services::preview_request_size(shown, self.preview_scale, self.preview_quality())
    }

    /// Records whether a frame was missed; `true` when the preview gave up over
    /// it, which it only does with "Auto-retry preview" switched off.
    #[cfg(feature = "obs-backend")]
    fn count_preview_miss(&mut self, failed: bool) -> bool {
        self.preview_misses = if failed { self.preview_misses + 1 } else { 0 };
        let settings = self.state.settings.as_ref();
        let retry = settings
            .and_then(|settings| settings.auto_retry_preview)
            .unwrap_or(true);
        // A scene change or a busy moment costs a few frames.
        if retry || self.preview_misses < 10 || self.preview_paused {
            return false;
        }
        self.preview_paused = true;
        self.preview_frame = None;
        true
    }

    /// The preview gets faster for as long as a transition can run.
    #[cfg(feature = "obs-backend")]
    fn expect_transition(&mut self, command: &BackendCommand) {
        let length = match command {
            BackendCommand::StudioFade { duration_ms, .. } => *duration_ms,
            BackendCommand::SelectScene(_) | BackendCommand::StudioTransition { .. } => {
                match self.last_snapshot.transition_kind.as_deref() {
                    Some("cut") | None => return,
                    // As long as its video, which only the engine knows.
                    Some("stinger") => 6000,
                    Some(_) => self.last_snapshot.transition_duration_ms,
                }
            }
            _ => return,
        };
        let length = Duration::from_millis(u64::from(length.min(20_000)) + 500);
        self.transition_until = Instant::now() + length;
    }

    #[cfg(feature = "obs-backend")]
    fn preview_interval_ms(&self) -> u32 {
        // The planner shows the picture itself.
        let covered = !matches!(
            self.state.active_modal,
            ActiveModal::None | ActiveModal::GraphicPlanner
        );
        let interval = crate::services::preview_interval_ms(
            self.preview_quality(),
            self.software_rendering,
            covered,
        );
        match Instant::now() < self.transition_until && !covered {
            true => interval.min(if self.software_rendering { 50 } else { 33 }),
            false => interval,
        }
    }

    #[cfg(feature = "obs-backend")]
    fn preview_quality(&self) -> Option<&str> {
        self.state
            .settings
            .as_ref()
            .and_then(|settings| settings.preview_quality.as_deref())
    }

    #[cfg(feature = "obs-backend")]
    /// Bounded preview loop: every 150 ms captures the live scene output on
    /// the backend worker (blocking `service.call` is backgrounded by the
    /// executor) and refreshes the newest PNG frame on the foreground.
    /// Terminates by failing `weak.update` once the Workspace entity drops.
    fn spawn_preview_loop(&mut self, cx: &mut Context<'_, Self>) {
        let _backend = self.backend.clone();
        let mut interval_ms = crate::services::preview_interval_ms(None, false, false);
        let mut next_filters = Instant::now();
        cx.spawn(async move |workspace, cx| loop {
            // In steps: a transition that starts meanwhile ends the wait.
            let due = Instant::now() + Duration::from_millis(interval_ms.into());
            loop {
                let left = due.saturating_duration_since(Instant::now());
                let wait = left.min(Duration::from_millis(40));
                cx.background_executor().timer(wait).await;
                if left <= wait {
                    break;
                }
                match workspace.read_with(cx, |workspace, _| workspace.preview_interval_ms()) {
                    Ok(interval) if interval < interval_ms => break,
                    Ok(_) => {}
                    Err(_) => return,
                }
            }
            // Studio mode adds a second capture: the preview scene alongside
            // the program composite.
            let (backend, preview_scene, size, interval) =
                match workspace.update(cx, |workspace, cx| {
                    let (studio, scene) = {
                        let panel = workspace.scenes.read(cx);
                        (panel.studio_mode, panel.preview_scene.clone())
                    };
                    (
                        workspace.backend.clone(),
                        if studio { scene } else { None },
                        workspace.preview_request_size(studio),
                        workspace.preview_interval_ms(),
                    )
                }) {
                    Ok(value) => value,
                    Err(_) => return,
                };
            interval_ms = interval;
            let events = cx
                .background_executor()
                .spawn({
                    let backend = backend.clone();
                    async move { crate::services::obs::poll_engine(&backend) }
                })
                .await;
            let up = workspace.update(cx, |workspace, cx| {
                workspace.apply_engine_events(events, cx)
            });
            match up {
                Ok(true) => {}
                // No engine: the next tick polls again, nothing to capture.
                Ok(false) => continue,
                Err(_) => return,
            }
            if workspace
                .read_with(cx, |workspace, _| workspace.preview_paused)
                .unwrap_or(true)
            {
                continue;
            }
            let backend_for_program = backend.clone();
            let Ok((shown, studio_shown)) = workspace.read_with(cx, |workspace, _| {
                (
                    workspace.preview_frame.clone(),
                    workspace.studio_preview_frame.clone(),
                )
            }) else {
                return;
            };
            let program = cx
                .background_executor()
                .spawn(async move {
                    let frame = capture_scene_frame(&backend_for_program, size, interval)?;
                    Ok::<_, BackendError>(
                        preview_frame_image(frame)
                            .and_then(|image| unless_shown(image, shown.as_ref())),
                    )
                })
                .await;
            let failed = program.is_err();
            let program = program.ok().flatten();
            let studio_preview = match &preview_scene {
                Some(scene) => {
                    let scene = scene.clone();
                    let backend = backend.clone();
                    let frame = cx
                        .background_executor()
                        .spawn(async move {
                            capture_preview_frame(&backend, Some(&scene), size)
                                .ok()
                                .and_then(preview_frame_image)
                                .and_then(|image| unless_shown(image, studio_shown.as_ref()))
                        })
                        .await;
                    frame
                }
                None => None,
            };
            let changed = program.is_some() || studio_preview.is_some();
            let alive = workspace
                .update(cx, |workspace, cx| {
                    // Plan §16: keep the last good frame when a capture
                    // misses; assigning None on every failed tick produced
                    // the per-refresh blink.
                    if program.is_some() {
                        workspace.preview_frame = program;
                    }
                    if studio_preview.is_some() {
                        workspace.studio_preview_frame = studio_preview;
                    }
                    if workspace.count_preview_miss(failed) {
                        cx.notify();
                    }
                    // Redrawing the whole window for nothing is expensive.
                    if changed {
                        cx.notify();
                    }
                })
                .is_ok();
            if !alive {
                return;
            }
            // At most one scene thumbnail per cycle, so the panel previews
            // never contend with the live preview loop.
            let target = workspace.update(cx, |workspace, cx| {
                let target = workspace
                    .scenes
                    .update(cx, |panel, _| panel.next_thumbnail_target());
                (workspace.backend.clone(), target)
            });
            if let Ok((backend, Some(scene))) = target {
                let scene_name = scene.clone();
                let png = cx
                    .background_executor()
                    .spawn(async move {
                        capture_preview_frame(&backend, Some(&scene_name), SCENE_THUMBNAIL_SIZE)
                            .ok()
                            .and_then(preview_frame_image)
                    })
                    .await;
                let Some(image) = png else {
                    continue;
                };
                let _ = workspace.update(cx, |workspace, cx| {
                    workspace.scenes.update(cx, |panel, cx| {
                        panel.set_thumbnail(&scene, image);
                        cx.notify();
                    });
                });
            }
            // Mixer filter badges (plan §17.3): one channel's filter list per
            // cycle, on its own slow cadence, so the badges stay current
            // without contending with the preview loop.
            if Instant::now() >= next_filters {
                next_filters = Instant::now() + MIXER_FILTER_INTERVAL;
                let (backend, channel) = match workspace.update(cx, |workspace, cx| {
                    let channel = workspace
                        .tools_mixer
                        .read(cx)
                        .channels
                        .get(workspace.mixer_filter_cursor)
                        .map(|channel| channel.id.clone());
                    if channel.is_some() {
                        workspace.mixer_filter_cursor += 1;
                    }
                    (workspace.backend.clone(), channel)
                }) {
                    Ok((backend, Some(channel))) => (backend, channel),
                    _ => continue,
                };
                let channel_id = channel.clone();
                let filters = cx
                    .background_executor()
                    .spawn(
                        async move { crate::services::fetch_source_filters(&backend, &channel_id) },
                    )
                    .await;
                let Some(filters) = filters else { continue };
                let _ = workspace.update(cx, |workspace, cx| {
                    workspace.tools_mixer.update(cx, |mixer, cx| {
                        let kinds: Vec<String> = filters
                            .iter()
                            .filter(|filter| filter.enabled)
                            .map(|filter| filter.kind.clone())
                            .collect();
                        mixer.set_filter_badges(&channel, &kinds);
                        cx.notify();
                    });
                });
            }
        })
        .detach();
    }

    fn dispatch(
        &mut self,
        commands: impl IntoIterator<Item = BackendCommand>,
        cx: &mut Context<'_, Self>,
    ) {
        for command in commands {
            self.state.last_command = Some(command.clone());
            #[cfg(feature = "obs-backend")]
            self.expect_transition(&command);
            if matches!(
                command,
                BackendCommand::StartRecording | BackendCommand::StartStreaming
            ) {
                self.output_errors.clear();
            }
            match self.backend.try_dispatch(command.clone()) {
                Ok(()) => {}
                // A full queue may cost a slider step, never a start or stop.
                Err(BackendError::QueueFull) if is_lifecycle_command(&command) => {
                    let backend = self.backend.clone();
                    cx.spawn(async move |workspace, cx| {
                        let result = cx
                            .background_executor()
                            .spawn({
                                let command = command.clone();
                                async move { backend.execute(command) }
                            })
                            .await;
                        let _ = workspace.update(cx, |workspace, cx| {
                            workspace.refresh_snapshot(cx);
                            if let Err(error) = result {
                                workspace.report_output_error(&command, &error, cx);
                                workspace.handle_snapshot_error(error, cx);
                            }
                        });
                    })
                    .detach();
                }
                Err(error) => {
                    self.report_output_error(&command, &error, cx);
                    self.state.status = format!("Backend error: {error}");
                }
            }
        }
        self.refresh_snapshot(cx);
    }

    /// Adds the copied filters to a source. Its own are read before, for undo.
    fn paste_filters(&mut self, id: String, cx: &mut Context<'_, Self>) {
        let Some(from) = self.state.copied_filters.clone() else {
            return;
        };
        let backend = self.backend.clone();
        cx.spawn(async move |workspace, cx| {
            let source = id.clone();
            let filters = cx
                .background_executor()
                .spawn(async move { crate::services::fetch_source_filters(&backend, &source) })
                .await;
            let _ = workspace.update(cx, |workspace, cx| {
                let paste = BackendCommand::PasteFilters {
                    from: from.clone(),
                    to: id.clone(),
                };
                if let Some(filters) = filters {
                    let entry = crate::history::HistoryEntry {
                        label: format!("Paste filters of '{from}'"),
                        undo: vec![BackendCommand::SetSourceFilters { id, filters }],
                        redo: vec![paste.clone()],
                    };
                    workspace.state.history.record(entry);
                }
                workspace.state.status = format!("Filters of '{from}' pasted");
                workspace.dispatch([paste], cx);
            });
        })
        .detach();
    }

    /// Opens the source editor on its Filters tab for one channel (§17.2).
    fn open_source_filters(&mut self, source_id: &str, cx: &mut Context<'_, Self>) {
        if !self
            .sources
            .read(cx)
            .sources
            .iter()
            .any(|s| s.id == source_id)
        {
            self.state.status = format!("Source '{source_id}' not found for filters");
            cx.notify();
            return;
        }
        // The full editor path, which also fetches the filter list and the
        // settings; without them the Filters tab never leaves loading.
        self.open_source_properties_modal(source_id, true, cx);
        if let Some(entity) = self.source_properties_modal.clone() {
            entity.update(cx, |modal, cx| {
                modal.focus_filters_tab();
                cx.notify();
            });
        }
    }

    fn handle_mixer_event(&mut self, event: MixerEvent, cx: &mut Context<'_, Self>) {
        match event {
            MixerEvent::ContextMenuRequested { id, position } => {
                self.mixer_menu.update(cx, |menu, cx| {
                    menu.open_menu(&id, position);
                    cx.notify();
                });
            }
            // Plan §17.2: the mixer reuses the source editor's Filters tab
            // (add/remove/reorder plus typed filter properties) instead of a
            // second filter editor.
            MixerEvent::OpenFilters { id } => {
                self.open_source_filters(&id, cx);
            }
            MixerEvent::OpenAdvanced { id } => {
                self.mixer_menu.update(cx, |menu, cx| {
                    menu.close();
                    cx.notify();
                });
                let name = self
                    .tools_mixer
                    .read(cx)
                    .channel(&id)
                    .map_or_else(|| id.clone(), |channel| channel.name.clone());
                let draft = self.advanced_drafts.get(&id).cloned().unwrap_or_default();
                self.mixer_advanced.update(cx, |modal, cx| {
                    modal.open(id.clone(), name, draft);
                    cx.notify();
                });
            }
            MixerEvent::AdvancedConfirmed { id, draft } => {
                self.mixer_advanced.update(cx, |modal, cx| {
                    modal.close();
                    cx.notify();
                });
                let previous = self.advanced_drafts.insert(id.clone(), draft.clone());
                if previous.as_ref() != Some(&draft) {
                    let params = std::collections::HashMap::from([
                        (
                            "monitoring".to_string(),
                            draft.monitoring.value().to_string(),
                        ),
                        ("balance_pan".to_string(), draft.balance_pan().to_string()),
                        ("audio_tracks".to_string(), draft.tracks.join(",")),
                        ("sync_ms".to_string(), draft.sync_ms.to_string()),
                    ]);
                    self.dispatch(
                        [BackendCommand::UpdateSource {
                            update: revo_core::models::SourceUpdate {
                                id,
                                name: String::new(),
                                source_type: String::new(),
                                params,
                            },
                        }],
                        cx,
                    );
                }
                self.state.status = "Advanced audio properties applied".into();
            }
            MixerEvent::OpenMonitoringList { current, position } => {
                let options = Monitoring::all()
                    .iter()
                    .map(|choice| (choice.value().to_string(), choice.label().to_string()))
                    .collect();
                self.dropdown_picker.update(cx, |picker, cx| {
                    picker.open(
                        DropdownField::AdvancedMonitoring,
                        options,
                        current,
                        position,
                    );
                    cx.notify();
                });
            }
            MixerEvent::AdvancedCancelled => {
                self.mixer_advanced.update(cx, |modal, cx| {
                    modal.close();
                    cx.notify();
                });
            }
            other => {
                if let Some(command) = self.state.route_mixer(other) {
                    self.dispatch([command], cx);
                }
            }
        }
        cx.notify();
    }

    fn handle_transition_event(&mut self, event: TransitionEvent, cx: &mut Context<'_, Self>) {
        let commands = self.state.route_transition(event);
        self.dispatch(commands, cx);
        cx.notify();
    }

    fn handle_planner_event(&mut self, event: PlannerEvent, cx: &mut Context<'_, Self>) {
        if matches!(
            event,
            PlannerEvent::Cancel { .. } | PlannerEvent::Apply { .. }
        ) {
            self.state.close_modal();
        }
        let commands = self.state.route_planner(event);
        if !commands.is_empty() {
            self.dispatch(commands, cx);
        }
        cx.notify();
    }

    fn route_event(&mut self, event: ComponentEvent, cx: &mut Context<'_, Self>) {
        // Plan §12: gated lifecycle events open the confirmation dialog
        // BEFORE the optimistic header flip — nothing may look "live" while
        // the dialog waits. Accepting dispatches the held command.
        if let Some(mut pending) = self.state.confirm_request(&event) {
            // History must be computed from the pre-dispatch snapshot, like
            // the ungated path does further below.
            pending.history = self.history_entry_for(&event, cx);
            if let ComponentEvent::RemoveSource(id) = &event {
                let mut sources = self.last_snapshot.source_items.iter();
                if let Some(source) = sources.find(|source| source.id == *id) {
                    pending.message =
                        format!("\"{}\" will be removed. You can undo this.", source.name).into();
                }
            }
            self.state.pending_confirm = Some(pending);
            self.state.active_modal = ActiveModal::Confirm;
            cx.notify();
            return;
        }
        match &event {
            ComponentEvent::SetMicrophonesMuted(_) if self.push_to_talk() => {
                self.state.status = "The microphone is on while you hold push to talk".into();
                cx.notify();
                return;
            }
            ComponentEvent::PasteFilters(id) => {
                self.paste_filters(id.clone(), cx);
                return;
            }
            _ => {}
        }
        self.update_header_flags(&event, cx);
        // Plan §19.3: scene context menu. "Set preview" only arms the local
        // preview scene (no backend round-trip), while "Set program" takes the
        // scene live through the configured transition.
        match &event {
            ComponentEvent::SetScenePreview(name) => {
                let name = name.clone();
                self.scenes.update(cx, |panel, cx| {
                    panel.set_preview(&name);
                    cx.notify();
                });
                self.state.status = format!("Preview: {name}");
                cx.notify();
                return;
            }
            ComponentEvent::SetSceneProgram(name) => {
                let name = name.clone();
                self.state.status = format!("Program: {name}");
                self.dispatch([BackendCommand::SelectScene(name)], cx);
                return;
            }
            _ => {}
        }
        // Popup pickers open before the state router: they carry no modal or
        // backend state, and their replies target the host component
        // directly.
        match &event {
            ComponentEvent::OpenColorPicker {
                field,
                current,
                position,
            } => {
                self.color_picker.update(cx, |picker, cx| {
                    picker.open(field.clone(), current.clone(), *position);
                    cx.notify();
                });
                cx.notify();
                return;
            }
            ComponentEvent::OpenFontPicker {
                field,
                current,
                position,
            } => {
                let fonts_loaded = self.font_picker.read(cx).fonts_loaded;
                self.font_picker.update(cx, |picker, cx| {
                    picker.open(field.clone(), current.clone(), *position);
                    cx.notify();
                });
                if !fonts_loaded {
                    self.spawn_font_fetch(cx);
                }
                cx.notify();
                return;
            }
            ComponentEvent::OpenDropdown {
                field,
                options,
                current,
                position,
            } => {
                self.dropdown_picker.update(cx, |picker, cx| {
                    picker.open(field.clone(), options.clone(), current.clone(), *position);
                    cx.notify();
                });
                cx.notify();
                return;
            }
            _ => {}
        }
        if event == ComponentEvent::OpenTransitions {
            let snapshot = &self.last_snapshot;
            let reduce_motion = self.state.accessibility.reduce_motion;
            let plugin_modules = snapshot.enabled_plugin_modules.clone();
            self.tools_transitions.update(cx, |panel, _| {
                panel.reduce_motion = reduce_motion;
                panel.plugin_modules = plugin_modules;
                panel.open(
                    snapshot.transition_kind.as_deref().unwrap_or("cut"),
                    snapshot.transition_duration_ms,
                    &snapshot.transition_params,
                    &snapshot.transition_profile,
                    &snapshot.transition_profiles,
                );
            });
        }
        if event == ComponentEvent::OpenGraphicPlanner {
            let snapshot = &self.last_snapshot;
            self.planner.update(cx, |planner, _| planner.open(snapshot));
            // Sizes of text and media are only known some time after loading.
            self.refresh_snapshot(cx);
        }
        // Undo/redo replay the workspace-side history log (Svelte parity).
        match &event {
            ComponentEvent::Undo => {
                if let Some((label, commands)) = self.state.history.undo() {
                    self.state.status = format!("Undo: {label}");
                    self.dispatch(commands, cx);
                    // Plan §15.3: undo may rename/rebuild sources; drop the
                    // warmed property caches so panels re-seed from fresh
                    // engine state instead of stale drafts.
                    self.source_settings_cache.clear();
                    self.settings_warmed.clear();
                } else {
                    self.state.status = "Nothing to undo".into();
                    cx.notify();
                }
                return;
            }
            ComponentEvent::Redo => {
                if let Some((label, commands)) = self.state.history.redo() {
                    self.state.status = format!("Redo: {label}");
                    self.dispatch(commands, cx);
                    self.source_settings_cache.clear();
                    self.settings_warmed.clear();
                } else {
                    self.state.status = "Nothing to redo".into();
                    cx.notify();
                }
                return;
            }
            _ => {}
        }
        // The history entry is computed from the pre-dispatch snapshot, so
        // the inverse commands see the state the change replaces.
        let history_entry = self.history_entry_for(&event, cx);
        if let Some(command) = self.state.route(event) {
            self.dispatch([command], cx);
        }
        if let Some(entry) = history_entry {
            self.state.history.record(entry);
        }
        if let Some(kind) = self.state.requested_window.take() {
            self.open_auxiliary_window(kind, cx);
        }
        if let Some((target, position)) = self.state.requested_menu.take() {
            let can_paste_filters = self.state.copied_filters.is_some();
            let monitors = crate::services::monitors::list(cx);
            self.context_menu.update(cx, |menu, cx| {
                menu.can_paste_filters = can_paste_filters;
                menu.monitors = monitors.into_iter().map(|monitor| monitor.label).collect();
                menu.open_menu(target, position);
                cx.notify();
            });
        }
        if self.state.active_modal == ActiveModal::Settings && self.settings_modal.is_none() {
            self.open_settings_modal(cx);
        }
        if self.state.active_modal == ActiveModal::Settings {
            if let Some(entity) = &self.settings_modal {
                let status = self.obs_status_text();
                entity.update(cx, |modal, cx| {
                    if modal.obs_status != status {
                        modal.obs_status = status;
                        cx.notify();
                    }
                });
            }
        }
        if self.state.active_modal == ActiveModal::Plugins && self.plugins_modal.is_none() {
            self.open_plugins_modal(cx);
        }
        if self.state.active_modal == ActiveModal::Templates && self.templates_modal.is_none() {
            self.open_templates_modal(cx);
        }
        if self.state.active_modal == ActiveModal::AddScene && self.add_scene_modal.is_none() {
            self.open_add_scene_modal(cx);
        }
        if self.state.active_modal == ActiveModal::AddSource && self.add_source_modal.is_none() {
            self.open_add_source_modal(cx);
        }
        if let ActiveModal::SourceProperties(id) = &self.state.active_modal {
            let id = id.clone();
            if self.source_properties_modal.is_none() {
                self.open_source_properties_modal(&id, false, cx);
            }
        }
        if let ActiveModal::SourceEditor(id) = &self.state.active_modal {
            let id = id.clone();
            if self.source_properties_modal.is_none() {
                // Edit opens the editor-mode properties window (Svelte
                // EditSourceModal parity).
                self.open_source_properties_modal(&id, true, cx);
            }
        }
        if let ActiveModal::QuickAction { source_id, action } = &self.state.active_modal {
            let (source_id, action) = (source_id.clone(), *action);
            if self.quick_action_modal.is_none() {
                self.open_quick_action_modal(&source_id, action, cx);
            }
        }
        cx.notify();
    }

    /// Routes one right-click context-menu choice into the same typed
    /// component-event workflow the panels use. Scene reordering resolves the
    /// visual up/down directions against the panel's current backend order.
    fn handle_context_menu_event(&mut self, event: ContextMenuEvent, cx: &mut Context<'_, Self>) {
        if let ContextMenuEvent::Chosen { target, action } = event {
            let events = self.context_menu_events(target, action, cx);
            for event in events {
                self.route_event(event, cx);
            }
        }
        cx.notify();
    }

    /// Carries a confirmed picker color back to the host component by its
    /// [`ColorField`] key; every host exposes a small typed setter.
    fn handle_color_picker_event(&mut self, event: ColorPickerEvent, cx: &mut Context<'_, Self>) {
        let ColorPickerEvent::Picked { field, color } = event else {
            return;
        };
        match field {
            crate::actions::ColorField::QuickAction { source_id } => {
                if let Some(entity) = &self.quick_action_modal {
                    let matches = entity.read(cx).source_id == source_id;
                    if matches {
                        entity.update(cx, |modal, cx| modal.apply_color(&color, cx));
                    }
                }
            }
            crate::actions::ColorField::SourceParam { source_id, key } => {
                if let Some(entity) = &self.source_properties_modal {
                    if entity.read(cx).source_id == source_id {
                        entity.update(cx, |modal, cx| modal.set_param_value(&key, &color, cx));
                    }
                }
            }
            crate::actions::ColorField::FilterParam {
                source_id,
                filter_name,
                key,
            } => {
                if let Some(entity) = &self.source_properties_modal {
                    if entity.read(cx).source_id == source_id {
                        entity.update(cx, |modal, cx| {
                            modal.set_filter_param(&filter_name, &key, &color, cx)
                        });
                    }
                }
            }
            crate::actions::ColorField::Transition => {
                self.tools_transitions.update(cx, |panel, cx| {
                    panel.set_param("color", color.clone());
                    cx.notify();
                });
            }
        }
        cx.notify();
    }

    /// Carries a picked font family back to the host component by its
    /// [`FontField`] key.
    fn handle_font_picker_event(&mut self, event: FontPickerEvent, cx: &mut Context<'_, Self>) {
        let FontPickerEvent::Picked { field, font } = event else {
            return;
        };
        match field {
            crate::actions::FontField::SourceFont { source_id } => {
                if let Some(entity) = &self.source_properties_modal {
                    if entity.read(cx).source_id == source_id {
                        entity.update(cx, |modal, cx| {
                            modal.set_param_value("font_face", &font, cx)
                        });
                    }
                }
            }
        }
        cx.notify();
    }

    /// Carries a picked dropdown value back to the host component by its
    /// [`DropdownField`] key.
    fn handle_dropdown_picker_event(
        &mut self,
        event: DropdownPickerEvent,
        cx: &mut Context<'_, Self>,
    ) {
        let DropdownPickerEvent::Picked { field, value } = event else {
            return;
        };
        match field {
            DropdownField::SourceParam { source_id, key } => {
                if let Some(entity) = &self.source_properties_modal {
                    if entity.read(cx).source_id == source_id {
                        entity.update(cx, |modal, cx| modal.set_param_value(&key, &value, cx));
                    }
                }
            }
            DropdownField::FilterParam {
                source_id,
                filter_name,
                key,
            } => {
                if let Some(entity) = &self.source_properties_modal {
                    if entity.read(cx).source_id == source_id {
                        entity.update(cx, |modal, cx| {
                            modal.set_filter_param(&filter_name, &key, &value, cx)
                        });
                    }
                }
            }
            DropdownField::AddSourcePlugin => {
                if let Some(entity) = &self.add_source_modal {
                    entity.update(cx, |modal, cx| {
                        modal.set_plugin(&value);
                        cx.notify();
                    });
                }
            }
            DropdownField::AddFilterKind { source_id } => {
                if let Some(entity) = &self.source_properties_modal {
                    if entity.read(cx).source_id == source_id {
                        entity.update(cx, |modal, cx| modal.set_new_filter_kind(&value, cx));
                    }
                }
            }
            DropdownField::AdvancedMonitoring => {
                if let Some(choice) = Monitoring::from_value(&value) {
                    self.mixer_advanced.update(cx, |modal, cx| {
                        modal.set_monitoring(choice);
                        cx.notify();
                    });
                }
            }
            DropdownField::TransitionPattern => {
                self.tools_transitions.update(cx, |panel, cx| {
                    panel.set_param("luma_image", value.clone());
                    cx.notify();
                });
            }
        }
        cx.notify();
    }

    /// One background engine round trip enumerating system fonts; mock
    /// builds resolve the static list immediately. Repeat opens reuse the
    /// cached list, so this runs once per session.
    fn spawn_font_fetch(&mut self, cx: &mut Context<'_, Self>) {
        let backend = self.backend.clone();
        cx.spawn(async move |workspace, cx| {
            let fonts = cx
                .background_executor()
                .spawn(async move { crate::services::fetch_system_fonts(&backend) })
                .await;
            let _ = workspace.update(cx, |this, cx| {
                this.font_picker.update(cx, |picker, cx| {
                    picker.load_fonts(fonts);
                    cx.notify();
                });
            });
        })
        .detach();
    }

    fn context_menu_events(
        &self,
        target: ContextMenuTarget,
        action: ContextMenuAction,
        cx: &mut Context<'_, Self>,
    ) -> Vec<ComponentEvent> {
        match (target, action) {
            (ContextMenuTarget::Scene { name, .. }, ContextMenuAction::Select) => {
                vec![ComponentEvent::SelectScene(name)]
            }
            (ContextMenuTarget::Scene { name, .. }, ContextMenuAction::SetPreview) => {
                vec![ComponentEvent::SetScenePreview(name)]
            }
            (ContextMenuTarget::Scene { name, .. }, ContextMenuAction::SetProgram) => {
                vec![ComponentEvent::SetSceneProgram(name)]
            }
            (ContextMenuTarget::Scene { name, locked }, ContextMenuAction::ToggleLock) => {
                vec![ComponentEvent::SetSceneLock {
                    name,
                    locked: !locked,
                }]
            }
            (ContextMenuTarget::Scene { name, .. }, ContextMenuAction::Move(direction)) => {
                let scenes = self.scenes.read(cx).scenes.clone();
                let Some(index) = scenes.iter().position(|scene| scene.name == name) else {
                    return Vec::new();
                };
                let last = scenes.len().saturating_sub(1);
                let to_index = match direction {
                    MoveDirection::Up => index.saturating_sub(1),
                    MoveDirection::Down => (index + 1).min(last),
                    MoveDirection::Top => 0,
                    MoveDirection::Bottom => last,
                };
                vec![ComponentEvent::ReorderScene { name, to_index }]
            }
            (ContextMenuTarget::Scene { name, .. }, ContextMenuAction::PreviewInWindow) => {
                vec![ComponentEvent::OpenPreviewInWindow {
                    target_id: Some(name),
                }]
            }
            (target, ContextMenuAction::Projector(monitor)) => {
                let target_id = match target {
                    ContextMenuTarget::Scene { name, .. } => Some(name),
                    ContextMenuTarget::Source { id, .. } => Some(id),
                    ContextMenuTarget::Preview => None,
                };
                vec![ComponentEvent::OpenProjector { target_id, monitor }]
            }
            (ContextMenuTarget::Scene { name, .. }, ContextMenuAction::Screenshot) => {
                vec![ComponentEvent::TakeScreenshot(Some(name))]
            }
            (ContextMenuTarget::Preview, ContextMenuAction::Screenshot) => {
                vec![ComponentEvent::TakeScreenshot(None)]
            }
            (ContextMenuTarget::Scene { name, .. }, ContextMenuAction::Duplicate) => {
                vec![ComponentEvent::DuplicateScene(name)]
            }
            (ContextMenuTarget::Source { name, .. }, ContextMenuAction::CopyFilters) => {
                vec![ComponentEvent::CopyFilters(name)]
            }
            (ContextMenuTarget::Source { id, .. }, ContextMenuAction::PasteFilters) => {
                vec![ComponentEvent::PasteFilters(id)]
            }
            (ContextMenuTarget::Scene { name, .. }, ContextMenuAction::Remove) => {
                vec![ComponentEvent::RemoveScene(name)]
            }
            (ContextMenuTarget::Source { id, .. }, ContextMenuAction::Edit) => {
                vec![ComponentEvent::EditSource(id)]
            }
            (ContextMenuTarget::Source { id, .. }, ContextMenuAction::QuickAction) => {
                let Some(action) = self.sources.read(cx).quick_action_for(&id) else {
                    return Vec::new();
                };
                vec![ComponentEvent::QuickSourceAction { id, action }]
            }
            (ContextMenuTarget::Source { id, .. }, ContextMenuAction::DevTools) => {
                vec![ComponentEvent::OpenDevTools(id)]
            }
            (ContextMenuTarget::Source { id, .. }, ContextMenuAction::ToggleVisibility) => {
                vec![ComponentEvent::ToggleSourceVisibility(id)]
            }
            (ContextMenuTarget::Source { id, .. }, ContextMenuAction::ToggleLock) => {
                vec![ComponentEvent::ToggleSourceLock(id)]
            }
            (ContextMenuTarget::Source { id, .. }, ContextMenuAction::Move(direction)) => {
                vec![ComponentEvent::MoveSource { id, direction }]
            }
            (ContextMenuTarget::Source { id, .. }, ContextMenuAction::PreviewInWindow) => {
                vec![ComponentEvent::OpenPreviewInWindow {
                    target_id: Some(id),
                }]
            }
            (ContextMenuTarget::Source { id, .. }, ContextMenuAction::Remove) => {
                vec![ComponentEvent::RemoveSource(id)]
            }
            (ContextMenuTarget::Preview, ContextMenuAction::ForcePreviewResolution) => {
                vec![ComponentEvent::ForcePreviewResolution]
            }
            (ContextMenuTarget::Preview, ContextMenuAction::ToggleStudioMode) => {
                let enabled = !self.header.read(cx).state.studio_mode;
                vec![ComponentEvent::SetStudioMode(enabled)]
            }
            // Entry/action pairs always come from `entries()` per target, so
            // the remaining combinations are unreachable.
            _ => Vec::new(),
        }
    }

    /// Creates the settings modal entity seeded from the last known persisted
    /// settings (or framework defaults) and subscribes to its Save/Cancel
    /// events.
    fn open_settings_modal(&mut self, cx: &mut Context<'_, Self>) {
        let settings = self
            .state
            .settings
            .clone()
            .unwrap_or_else(revo_core::settings::default_settings);
        let obs_status = self.obs_status_text();
        let place = self.settings_place;
        let output_active = outputs_active(&self.last_snapshot);
        let catalog = self.state.select_options.clone();
        let theme = self.theme;
        let entity = cx.new(|cx| {
            let mut modal = SettingsModal::with_status(settings, obs_status, theme, cx);
            // Seed the engine catalog so encoders/devices/resolutions render
            // as real dropdowns from the first frame (plan §6–8).
            modal.set_select_options(catalog, cx);
            if let Some((section, tab)) = place {
                modal.draft.select_section(section);
                modal.draft.select_output_tab(tab);
            }
            modal.output_active = output_active;
            modal
        });
        // Snapshots carry a placeholder; the key is only fetched for editing.
        #[cfg(feature = "obs-backend")]
        if let crate::services::AnyBackend::Obs(service) = &self.backend {
            let (service, modal) = (service.clone(), entity.downgrade());
            cx.spawn(async move |_, cx| {
                let key = cx
                    .background_executor()
                    .spawn(async move { crate::services::obs::stream_key(&service) })
                    .await;
                if let Ok(key) = key {
                    let _ = modal.update(cx, |modal, cx| {
                        modal.draft.reveal_stream_key(key);
                        cx.notify();
                    });
                }
            })
            .detach();
        }
        let subscription = cx.subscribe(&entity, |this, _, event, cx| match event {
            SettingsEvent::Saved(settings) => {
                // The saved settings stay readable without the key.
                let mut kept = settings.clone();
                if !kept.stream_key.is_empty() {
                    kept.stream_key = revo_core::settings::KEPT_SECRET.into();
                }
                this.state.settings = Some(kept);
                if let Err(error) = this.backend.try_dispatch(BackendCommand::SaveSettings {
                    settings: settings.clone(),
                }) {
                    this.state.status = format!("Backend error: {error}");
                }
                // Re-read the live catalogs (modules/settings may have
                // changed) before pulling the next snapshot.
                let _ = this
                    .backend
                    .try_dispatch(BackendCommand::RefreshSelectOptions);
                this.close_settings_modal(cx);
                this.refresh_snapshot(cx);
            }
            SettingsEvent::Cancelled => this.close_settings_modal(cx),
            SettingsEvent::MigrateData => {
                // Its draft would bring the current settings back.
                this.close_settings_modal(cx);
                let old = this.last_snapshot.data_migration.as_ref();
                this.open_migration(old.map(|old| old.from.clone()), false, cx);
            }
            SettingsEvent::ExportRevoSceneCollection { path } => {
                let path = path.clone();
                this.dispatch([BackendCommand::ExportRevoSceneCollection { path }], cx);
            }
            SettingsEvent::ImportRevoSceneCollection { path } => {
                let path = path.clone();
                this.dispatch([BackendCommand::ImportRevoSceneCollection { path }], cx);
            }
            SettingsEvent::ExportObsSceneCollection { path } => {
                let path = path.clone();
                this.dispatch([BackendCommand::ExportObsSceneCollection { path }], cx);
            }
            SettingsEvent::ImportObsSceneCollection { path } => {
                let path = path.clone();
                this.dispatch([BackendCommand::ImportObsSceneCollection { path }], cx);
            }
            SettingsEvent::ImportTheme { path } => {
                let path = path.clone();
                this.dispatch([BackendCommand::ImportTheme { path }], cx);
            }
            SettingsEvent::RemoveTheme(id) => {
                this.dispatch([BackendCommand::RemoveTheme(id.clone())], cx);
            }
            SettingsEvent::ExportProfile {
                path,
                include_stream_key,
            } => {
                let command = BackendCommand::ExportProfile {
                    path: path.clone(),
                    include_stream_key: *include_stream_key,
                };
                this.dispatch([command], cx);
            }
            SettingsEvent::ImportProfile { path } => {
                let path = path.clone();
                this.dispatch([BackendCommand::ImportProfile { path }], cx);
            }
        });
        self._subscriptions.push(subscription);
        let themes = self.last_snapshot.themes.clone();
        entity.update(cx, |modal, _| modal.themes = themes);
        #[cfg(feature = "obs-backend")]
        entity.update(cx, |modal, _| {
            modal.software_rendering = self.software_rendering;
        });
        self.settings_modal = Some(entity);
    }

    /// Drops the settings entity and closes the modal when it is active.
    fn close_settings_modal(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(modal) = &self.settings_modal {
            let draft = &modal.read(cx).draft;
            self.settings_place = Some((draft.active_section, draft.output_tab));
        }
        self.settings_modal = None;
        if self.state.active_modal == ActiveModal::Settings {
            self.state.close_modal();
            cx.notify();
        }
    }

    /// Creates the plugins modal entity seeded from the last known backend
    /// plugin data (discovered modules, saved profile states, applied
    /// profile) and subscribes to its Save/Cancel events.
    fn open_plugins_modal(&mut self, cx: &mut Context<'_, Self>) {
        let draft = crate::components::modal::PluginsDraft::load(
            self.state.plugins.clone(),
            self.state.plugin_profiles.clone(),
            self.state
                .plugin_profile_states
                .iter()
                .map(|state| (state.profile_name.clone(), state.enabled_modules.clone()))
                .collect(),
            self.state.active_plugin_profile.clone(),
            self.state.enabled_plugin_modules.clone(),
        );
        let theme = self.theme;
        let entity = cx.new(|cx| PluginsModal::new(draft, theme, cx));
        let subscription = cx.subscribe(&entity, |this, _, event, cx| match event {
            PluginsEvent::Saved {
                profile_name,
                modules,
            } => {
                this.state.status = format!("Plugin profile '{profile_name}' saved");
                if let Err(error) = this.backend.try_dispatch(BackendCommand::SetPluginProfile {
                    profile_name: profile_name.clone(),
                    modules: modules.clone(),
                }) {
                    this.state.status = format!("Backend error: {error}");
                }
                this.close_plugins_modal(cx);
                this.refresh_snapshot(cx);
            }
            PluginsEvent::Cancelled => this.close_plugins_modal(cx),
        });
        self._subscriptions.push(subscription);
        self.plugins_modal = Some(entity);
    }

    /// Drops the plugins entity and closes the modal when it is active.
    fn close_plugins_modal(&mut self, cx: &mut Context<'_, Self>) {
        self.plugins_modal = None;
        if self.state.active_modal == ActiveModal::Plugins {
            self.state.close_modal();
            cx.notify();
        }
    }

    /// Creates the add-scene modal entity and subscribes to its Create and
    /// Cancel events; creation dispatches the AddScene backend command. The
    /// existing scene names seed the `scene-{nr}` default placeholder.
    fn open_add_scene_modal(&mut self, cx: &mut Context<'_, Self>) {
        let existing_names = self
            .scenes
            .read(cx)
            .scenes
            .iter()
            .map(|scene| scene.name.clone())
            .collect();
        let theme = self.theme;
        let entity = cx.new(|cx| AddSceneModal::new(existing_names, theme, cx));
        let subscription = cx.subscribe(&entity, |this, _, event, cx| match event {
            AddSceneEvent::Created { name } => {
                this.state.status = format!("Scene '{name}' created");
                if let Err(error) = this
                    .backend
                    .try_dispatch(BackendCommand::AddScene(name.clone()))
                {
                    this.state.status = format!("Backend error: {error}");
                }
                this.state.history.record(crate::history::HistoryEntry {
                    label: format!("Add scene '{name}'"),
                    undo: vec![BackendCommand::RemoveScene(name.clone())],
                    redo: vec![BackendCommand::AddScene(name.clone())],
                });
                this.close_add_scene_modal(cx);
                this.refresh_snapshot(cx);
            }
            AddSceneEvent::Cancelled => this.close_add_scene_modal(cx),
        });
        self._subscriptions.push(subscription);
        self.add_scene_modal = Some(entity);
    }

    /// Drops the add-scene entity and closes the modal when it is active.
    fn close_add_scene_modal(&mut self, cx: &mut Context<'_, Self>) {
        self.add_scene_modal = None;
        if self.state.active_modal == ActiveModal::AddScene {
            self.state.close_modal();
            cx.notify();
        }
    }

    /// Creates the add-source modal entity seeded from the backend's
    /// available source types and the existing source names (for the
    /// `source-{type}-{nr}` default placeholder); creation dispatches the
    /// AddSource command and then opens the new source's properties modal.
    fn open_add_source_modal(&mut self, cx: &mut Context<'_, Self>) {
        let existing_names = self
            .sources
            .read(cx)
            .sources
            .iter()
            .map(|source| source.name.clone())
            .collect();
        let theme = self.theme;
        let entity = cx.new(|cx| {
            AddSourceModal::new(
                self.state.available_source_types.clone(),
                existing_names,
                theme,
                cx,
            )
        });
        let subscription = cx.subscribe(&entity, |this, _, event, cx| match event {
            AddSourceEvent::KindChosen(kind) => this.spawn_existing_sources(kind.clone(), cx),
            AddSourceEvent::Created { name, source_type } => {
                let command = BackendCommand::AddSource {
                    name: name.clone(),
                    source_type: source_type.clone(),
                    params: Default::default(),
                };
                this.add_source(name, command, true, cx);
            }
            AddSourceEvent::Existing { name, source_type } => {
                let command = match source_type == revo_core::models::SCENE_TYPE {
                    true => BackendCommand::AddSceneAsSource(name.clone()),
                    false => BackendCommand::AddExistingSource(name.clone()),
                };
                this.add_source(name, command, false, cx);
            }
            AddSourceEvent::Cancelled => this.close_add_source_modal(cx),
        });
        self._subscriptions.push(subscription);
        // The modal also emits shared ComponentEvents (color/font picker
        // opens); route them through the workspace router.
        let picker_subscription = cx.subscribe(&entity, |this, _, event, cx| {
            if matches!(
                event,
                ComponentEvent::OpenColorPicker { .. }
                    | ComponentEvent::OpenFontPicker { .. }
                    | ComponentEvent::OpenDropdown { .. }
            ) {
                this.route_event(event.clone(), cx);
            }
        });
        self._subscriptions.push(picker_subscription);
        self.add_source_modal = Some(entity);
    }

    /// Adds a source to the current scene. Its id, which undo and the editor
    /// need, comes with a later snapshot.
    fn add_source(
        &mut self,
        name: &str,
        command: BackendCommand,
        edit: bool,
        cx: &mut Context<'_, Self>,
    ) {
        self.state.status = format!("Adding '{name}'…");
        self.pending_source = Some(PendingSource {
            known: self
                .last_snapshot
                .source_items
                .iter()
                .map(|source| source.id.clone())
                .collect(),
            label: format!("Add source '{name}'"),
            command: command.clone(),
            edit,
            since: std::time::Instant::now(),
        });
        self.close_add_source_modal(cx);
        self.dispatch([command], cx);
    }

    /// Lists what exists of a kind for the add-source modal, and keeps pictures
    /// of it coming for as long as the modal shows them.
    fn spawn_existing_sources(&mut self, kind: String, cx: &mut Context<'_, Self>) {
        let Some(modal) = self.add_source_modal.as_ref().map(Entity::downgrade) else {
            return;
        };
        let backend = self.backend.clone();
        cx.spawn(async move |_, cx| {
            let sources = cx
                .background_executor()
                .spawn({
                    let (backend, kind) = (backend.clone(), kind.clone());
                    async move { crate::services::fetch_existing_sources(&backend, &kind) }
                })
                .await;
            let names: Vec<String> = sources.iter().map(|source| source.name.clone()).collect();
            let shown = modal.update(cx, |modal, cx| {
                cx.notify();
                modal.set_existing(&kind, sources)
            });
            if !matches!(shown, Ok(true)) {
                return;
            }
            #[cfg(feature = "obs-backend")]
            while !names.is_empty() {
                for name in &names {
                    let id = match kind == revo_core::models::SCENE_TYPE {
                        true => name.clone(),
                        false => revo_core::ipc::existing_source_id(name),
                    };
                    let image = cx
                        .background_executor()
                        .spawn({
                            let backend = backend.clone();
                            async move {
                                capture_preview_frame(&backend, Some(&id), (320, 180))
                                    .ok()
                                    .and_then(preview_frame_image)
                            }
                        })
                        .await;
                    let shown = modal.update(cx, |modal, cx| {
                        if modal.kind() != Some(kind.as_str()) {
                            return false;
                        }
                        if let Some(image) = image {
                            modal.set_preview(name, image);
                            cx.notify();
                        }
                        true
                    });
                    if !matches!(shown, Ok(true)) {
                        return;
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(150))
                        .await;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(1500))
                    .await;
            }
            #[cfg(not(feature = "obs-backend"))]
            let _ = names;
        })
        .detach();
    }

    /// Creates the source properties modal entity seeded from the snapshot's
    /// source item and placed transform, subscribing to Apply / OpenEditor /
    /// Cancel events.
    fn open_source_properties_modal(
        &mut self,
        source_id: &str,
        editor: bool,
        cx: &mut Context<'_, Self>,
    ) {
        self.open_source_properties_modal_inner(source_id, editor, cx);
        if editor {
            self.spawn_source_preview(source_id, cx);
            self.refresh_snapshot(cx);
            // A warmed cache (fetched at startup) fills the editor instantly;
            // the background fetch below revalidates it.
            if let Some(cached) = self.source_settings_cache.get(source_id).cloned() {
                if let Some(entity) = self.source_properties_modal.clone() {
                    entity.update(cx, |modal, cx| modal.load_settings(cached, cx));
                }
            }
            // Fetch the filter list too for the Filters tab.
            let filter_backend = self.backend.clone();
            let filter_source = source_id.to_owned();
            cx.spawn(async move |workspace, cx| {
                let filters = cx
                    .background_executor()
                    .spawn(async move {
                        crate::services::fetch_source_filters(&filter_backend, &filter_source)
                    })
                    .await;
                let _ = workspace.update(cx, |this, cx| {
                    let Some(filters) = filters else {
                        this.state.status = "Source filters could not be read".into();
                        cx.notify();
                        return;
                    };
                    if let Some(entity) = this.source_properties_modal.clone() {
                        entity.update(cx, |modal, cx| modal.load_filters(filters, cx));
                    }
                });
            })
            .detach();
            // Fetch the engine's full settings (typed property specs) and
            // seed the editor; mock builds keep the transform-only view.
            let backend = self.backend.clone();
            let source_id = source_id.to_owned();
            let cache_id = source_id.clone();
            cx.spawn(async move |workspace, cx| {
                let settings = cx
                    .background_executor()
                    .spawn(
                        async move { crate::services::fetch_source_settings(&backend, &source_id) },
                    )
                    .await;
                let _ = workspace.update(cx, |this, cx| {
                    if let Some(data) = &settings {
                        this.source_settings_cache.insert(cache_id, data.clone());
                    }
                    if let Some(entity) = this.source_properties_modal.clone() {
                        entity.update(cx, |modal, cx| modal.refresh_settings(settings, cx));
                    }
                });
            })
            .detach();
        }
    }

    /// Keeps the picture in the source editor current while it is open.
    fn spawn_source_preview(&mut self, source_id: &str, cx: &mut Context<'_, Self>) {
        #[cfg(feature = "obs-backend")]
        if let Some(modal) = self.source_properties_modal.as_ref().map(Entity::downgrade) {
            let backend = self.backend.clone();
            let id = source_id.to_owned();
            // A software renderer draws the whole window for each picture.
            let pause = match self.software_rendering {
                true => Duration::from_millis(1000),
                false => Duration::from_millis(300),
            };
            cx.spawn(async move |_, cx| loop {
                let Ok(shown) = modal.read_with(cx, |modal, _| modal.preview().cloned()) else {
                    return;
                };
                let image = cx
                    .background_executor()
                    .spawn({
                        let (backend, id) = (backend.clone(), id.clone());
                        async move {
                            capture_preview_frame(&backend, Some(&id), (600, 338))
                                .ok()
                                .and_then(preview_frame_image)
                                .and_then(|image| unless_shown(image, shown.as_ref()))
                        }
                    })
                    .await;
                let open = modal.update(cx, |modal, cx| {
                    if let Some(image) = image {
                        modal.set_preview(image);
                        cx.notify();
                    }
                });
                if open.is_err() {
                    return;
                }
                cx.background_executor().timer(pause).await;
            })
            .detach();
        }
        #[cfg(not(feature = "obs-backend"))]
        let _ = (source_id, cx);
    }

    fn open_source_properties_modal_inner(
        &mut self,
        source_id: &str,
        editor: bool,
        cx: &mut Context<'_, Self>,
    ) {
        let item = self
            .sources
            .read(cx)
            .sources
            .iter()
            .find(|source| source.id == source_id)
            .cloned();
        let Some(item) = item else {
            self.state.status = format!("Source '{source_id}' not found for properties");
            cx.notify();
            return;
        };
        let transform = self
            .state
            .source_transforms
            .iter()
            .find(|placed| placed.id == source_id)
            .cloned();
        let canvas = self
            .state
            .settings
            .as_ref()
            .and_then(|settings| settings.scene_resolution.clone());
        let theme = self.theme;
        let entity = cx.new(|cx| {
            if editor {
                SourcePropertiesModal::new_editor(
                    item.id.clone(),
                    item.name.clone(),
                    item.source_type.clone(),
                    transform,
                    canvas,
                    theme,
                    cx,
                )
            } else {
                SourcePropertiesModal::new(
                    item.id.clone(),
                    item.name.clone(),
                    item.source_type.clone(),
                    transform,
                    canvas,
                    theme,
                    cx,
                )
            }
        });
        let subscription = cx.subscribe(&entity, |this, _, event: &SourcePropertiesEvent, cx| {
            let event = event.clone();
            match event {
                SourcePropertiesEvent::Applied {
                    id,
                    x,
                    y,
                    width,
                    height,
                    rotation,
                } => {
                    // Undo restores the transform from the pre-apply snapshot.
                    if let Some(previous) = this
                        .state
                        .source_transforms
                        .iter()
                        .find(|placed| placed.id == id)
                        .cloned()
                    {
                        this.state.history.record(crate::history::HistoryEntry {
                            label: format!("Transform '{}'", id),
                            undo: vec![BackendCommand::SetSourceTransform {
                                id: id.clone(),
                                x: previous.x,
                                y: previous.y,
                                width: previous.width,
                                height: previous.height,
                                rotation: previous.rotation,
                                crop: None,
                            }],
                            redo: vec![BackendCommand::SetSourceTransform {
                                id: id.clone(),
                                x,
                                y,
                                width,
                                height,
                                rotation,
                                crop: None,
                            }],
                        });
                    }
                    this.state.status = "Source transform applied".into();
                    this.dispatch(
                        [BackendCommand::SetSourceTransform {
                            id,
                            x,
                            y,
                            width,
                            height,
                            rotation,
                            crop: None,
                        }],
                        cx,
                    );
                }
                SourcePropertiesEvent::AppliedFull {
                    id,
                    name,
                    params,
                    previous_params,
                    transform,
                    previous_transform,
                } => {
                    if let Some((previous, transform)) = previous_transform.zip(transform) {
                        this.state.history.record(crate::history::HistoryEntry {
                            label: format!("Transform '{id}'"),
                            undo: vec![BackendCommand::SetSourceTransform {
                                id: id.clone(),
                                x: previous[0],
                                y: previous[1],
                                width: previous[2],
                                height: previous[3],
                                rotation: previous[4],
                                crop: None,
                            }],
                            redo: vec![BackendCommand::SetSourceTransform {
                                id: id.clone(),
                                x: transform[0],
                                y: transform[1],
                                width: transform[2],
                                height: transform[3],
                                rotation: transform[4],
                                crop: None,
                            }],
                        });
                    }
                    if !previous_params.is_empty() && previous_params != params {
                        let to_map = |entries: &[(String, String)]| {
                            entries
                                .iter()
                                .cloned()
                                .collect::<std::collections::HashMap<_, _>>()
                        };
                        this.state.history.record(crate::history::HistoryEntry {
                            label: format!("Edit properties of '{id}'"),
                            undo: vec![BackendCommand::UpdateSource {
                                update: revo_core::models::SourceUpdate {
                                    id: id.clone(),
                                    name: String::new(),
                                    source_type: String::new(),
                                    params: to_map(&previous_params),
                                },
                            }],
                            redo: vec![BackendCommand::UpdateSource {
                                update: revo_core::models::SourceUpdate {
                                    id: id.clone(),
                                    name: String::new(),
                                    source_type: String::new(),
                                    params: to_map(&params),
                                },
                            }],
                        });
                    }
                    this.state.status = format!("Source '{name}' updated");
                    this.source_settings_cache.remove(&id);
                    let mut commands = vec![BackendCommand::UpdateSource {
                        update: revo_core::models::SourceUpdate {
                            id: id.clone(),
                            name,
                            source_type: String::new(),
                            params: params.iter().cloned().collect(),
                        },
                    }];
                    if let Some([x, y, width, height, rotation]) = transform {
                        commands.push(BackendCommand::SetSourceTransform {
                            id,
                            x,
                            y,
                            width,
                            height,
                            rotation,
                            crop: None,
                        });
                    }
                    this.dispatch(commands, cx);
                }
                SourcePropertiesEvent::AppliedFilters {
                    id,
                    filters,
                    previous,
                } => {
                    if !previous.is_empty() {
                        this.state.history.record(crate::history::HistoryEntry {
                            label: format!("Edit filters of '{id}'"),
                            undo: vec![BackendCommand::SetSourceFilters {
                                id: id.clone(),
                                filters: previous.clone(),
                            }],
                            redo: vec![BackendCommand::SetSourceFilters {
                                id: id.clone(),
                                filters: filters.clone(),
                            }],
                        });
                    }
                    this.state.status = format!("Filters updated ({})", filters.len());
                    this.dispatch([BackendCommand::SetSourceFilters { id, filters }], cx);
                }
                SourcePropertiesEvent::OpenEditor { id } => {
                    // Route first: the editor replaces the properties entity,
                    // so nothing is dropped while its own event is emitting.
                    this.route_event(ComponentEvent::EditSource(id), cx);
                }
                SourcePropertiesEvent::ReviseProperties {
                    filter,
                    draft,
                    revision,
                } => {
                    let Some(modal) = this.source_properties_modal.clone() else {
                        return;
                    };
                    let id = modal.read(cx).source_id.clone();
                    let backend = this.backend.clone();
                    cx.spawn(async move |_, cx| {
                        let name = filter.as_ref().map(|(name, _)| name.clone());
                        let settings = cx.background_executor().spawn(async move {
                            use crate::services::{draft_source_settings, fetch_filter_settings};
                            match filter {
                                Some((name, kind)) => {
                                    fetch_filter_settings(&backend, &id, &name, &kind, draft)
                                }
                                None => draft_source_settings(&backend, &id, draft),
                            }
                        });
                        if let Some(settings) = settings.await {
                            let specs = settings.source_properties;
                            let _ = modal.update(cx, |modal, cx| {
                                modal.properties_revised(revision, name.as_deref(), specs, cx)
                            });
                        }
                    })
                    .detach();
                }
                SourcePropertiesEvent::FetchFilterSettings { filter_name, kind } => {
                    // One background round trip for the expanded filter's
                    // typed settings; mock builds resolve to None and the
                    // accordion reports them unavailable.
                    let fetch_source = this
                        .source_properties_modal
                        .as_ref()
                        .map(|entity| entity.read(cx).source_id.clone())
                        .unwrap_or_default();
                    let (name, kind) = (filter_name.clone(), kind);
                    let fetch_name = name.clone();
                    let backend = this.backend.clone();
                    cx.spawn(async move |workspace, cx| {
                        let settings = cx
                            .background_executor()
                            .spawn(async move {
                                crate::services::fetch_filter_settings(
                                    &backend,
                                    &fetch_source,
                                    &fetch_name,
                                    &kind,
                                    Default::default(),
                                )
                            })
                            .await;
                        let _ = workspace.update(cx, |this, cx| {
                            if let Some(entity) = this.source_properties_modal.clone() {
                                entity.update(cx, |modal, cx| {
                                    modal.load_filter_settings(name, settings, cx)
                                });
                            }
                        });
                    })
                    .detach();
                }
                SourcePropertiesEvent::Cancelled => this.close_source_properties_modal(cx),
            }
        });
        self._subscriptions.push(subscription);
        // The modal also emits shared ComponentEvents (color/font picker
        // opens); route them through the workspace router.
        let picker_subscription = cx.subscribe(&entity, |this, _, event, cx| {
            if matches!(
                event,
                ComponentEvent::OpenColorPicker { .. }
                    | ComponentEvent::OpenFontPicker { .. }
                    | ComponentEvent::OpenDropdown { .. }
            ) {
                this.route_event(event.clone(), cx);
            }
        });
        self._subscriptions.push(picker_subscription);
        self.state.active_modal = ActiveModal::SourceProperties(source_id.to_owned());
        self.source_properties_modal = Some(entity);
        cx.notify();
    }

    /// Drops the source properties entity and closes the modal when active.
    fn close_source_properties_modal(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(modal) = self.source_properties_modal.take() {
            if let Some(image) = modal.update(cx, |modal, _| modal.take_preview()) {
                cx.drop_image(image, None);
            }
        }
        if matches!(
            self.state.active_modal,
            ActiveModal::SourceProperties(_) | ActiveModal::SourceEditor(_)
        ) {
            self.state.close_modal();
            cx.notify();
        }
    }

    /// Creates the quick-action modal entity for one source and action; the
    /// Apply event maps to `UpdateSource` (Svelte `obs_update_source`).
    fn open_quick_action_modal(
        &mut self,
        source_id: &str,
        action: QuickSourceAction,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(item) = self
            .sources
            .read(cx)
            .sources
            .iter()
            .find(|source| source.id == source_id)
            .cloned()
        else {
            self.state.status = format!("Source '{source_id}' not found for quick action");
            cx.notify();
            return;
        };
        let theme = self.theme;
        let entity = cx
            .new(|cx| QuickActionModal::new(item.id.clone(), item.name.clone(), action, theme, cx));
        if action == QuickSourceAction::SelectDevice {
            // Device drafts start from the backend catalog plus the source's
            // current selection (Svelte openQuickDeviceModal parity).
            if let Some(current) = self.source_settings_cache.get(&item.id).and_then(|data| {
                crate::services::device_param_keys(&item.source_type)
                    .iter()
                    .find_map(|key| data.params.get(*key).cloned())
            }) {
                if let Some(entity) = self.quick_action_modal.clone() {
                    entity.update(cx, |modal, cx| {
                        modal.prefill_devices(current, Vec::new(), cx)
                    });
                }
            }
            let backend = self.backend.clone();
            let fetch_id = item.id.clone();
            let fetch_type = item.source_type.clone();
            cx.spawn(async move |workspace, cx| {
                let (current, options) = cx
                    .background_executor()
                    .spawn(async move {
                        let keys = crate::services::device_param_keys(&fetch_type);
                        let current = crate::services::fetch_source_settings(&backend, &fetch_id)
                            .and_then(|data| {
                                keys.iter().find_map(|key| data.params.get(*key).cloned())
                            })
                            .unwrap_or_default();
                        let options =
                            crate::services::fetch_source_devices(&backend, &fetch_type, &fetch_id);
                        (current, options)
                    })
                    .await;
                let _ = workspace.update(cx, |this, cx| {
                    if let Some(entity) = this.quick_action_modal.clone() {
                        entity.update(cx, |modal, cx| {
                            modal.prefill_devices(current, options, cx);
                        });
                    }
                });
            })
            .detach();
        } else if let Some(key) = crate::components::quick_modal::param_key(action) {
            // Preload the current value so edits start from what the source
            // already shows — instantly from the warm cache, then revalidated.
            if let Some(current) = self
                .source_settings_cache
                .get(&item.id)
                .and_then(|data| data.params.get(key).cloned())
            {
                if let Some(entity) = self.quick_action_modal.clone() {
                    entity.update(cx, |modal, cx| modal.prefill(current, cx));
                }
            }
            let backend = self.backend.clone();
            let fetch_id = item.id.clone();
            let fetch_key = key.to_string();
            cx.spawn(async move |workspace, cx| {
                let current = cx
                    .background_executor()
                    .spawn(async move {
                        crate::services::fetch_source_settings(&backend, &fetch_id)
                            .and_then(|data| data.params.get(&fetch_key).cloned())
                    })
                    .await;
                let _ = workspace.update(cx, |this, cx| {
                    if let Some(entity) = this.quick_action_modal.clone() {
                        entity.update(cx, |modal, cx| {
                            modal.prefill(current.unwrap_or_default(), cx)
                        });
                    }
                });
            })
            .detach();
        }
        let subscription = cx.subscribe(&entity, |this, _, event: &QuickActionEvent, cx| {
            let event = event.clone();
            match event {
                QuickActionEvent::Applied { id, action, value } => {
                    let keys: Vec<String> = if action == QuickSourceAction::SelectDevice {
                        let source_type = this
                            .sources
                            .read(cx)
                            .sources
                            .iter()
                            .find(|source| source.id == id)
                            .map(|source| source.source_type.clone())
                            .unwrap_or_default();
                        crate::services::device_param_keys(&source_type)
                            .iter()
                            .map(|key| key.to_string())
                            .collect()
                    } else if let Some(key) = crate::components::quick_modal::param_key(action) {
                        vec![key.to_string()]
                    } else {
                        this.state.status = "Quick action has no settings key".into();
                        cx.notify();
                        return;
                    };
                    // Fetch the current settings first so the undo entry can
                    // restore the previous values (Svelte
                    // recordSourceSettingsHistory parity). Mock builds fetch
                    // nothing and apply without a history entry.
                    let (id, value) = (id.clone(), value.clone());
                    let backend = this.backend.clone();
                    cx.spawn(async move |workspace, cx| {
                        let (fetch_id, fetch_keys) = (id.clone(), keys.clone());
                        let previous = cx
                            .background_executor()
                            .spawn(async move {
                                crate::services::fetch_source_settings(&backend, &fetch_id)
                                    .map(|data| {
                                        fetch_keys
                                            .iter()
                                            .filter_map(|key| {
                                                data.params
                                                    .get(key.as_str())
                                                    .map(|value| (key.clone(), value.clone()))
                                            })
                                            .collect::<Vec<(String, String)>>()
                                    })
                                    .unwrap_or_default()
                            })
                            .await;
                        let _ = workspace.update(cx, |this, cx| {
                            this.apply_quick_action_params(id, keys, value, previous, cx);
                        });
                    })
                    .detach();
                }
                QuickActionEvent::Interact { id: _ } => {
                    this.close_quick_action_modal(cx);
                    this.state.requested_window = Some(AuxiliaryWindowKind::BrowserInteraction);
                }
                QuickActionEvent::Cancelled => this.close_quick_action_modal(cx),
            }
        });
        self._subscriptions.push(subscription);
        // The modal also emits shared ComponentEvents (color-picker opens);
        // route them through the workspace router.
        let picker_subscription = cx.subscribe(&entity, |this, _, event, cx| {
            if matches!(
                event,
                ComponentEvent::OpenColorPicker { .. }
                    | ComponentEvent::OpenFontPicker { .. }
                    | ComponentEvent::OpenDropdown { .. }
            ) {
                this.route_event(event.clone(), cx);
            }
        });
        self._subscriptions.push(picker_subscription);
        self.quick_action_modal = Some(entity);
        cx.notify();
    }

    /// Applies one quick-action settings edit across all target keys (device
    /// picks mirror `device`/`device_id` for audio sources) and records the
    /// undo entry when the previous values are known.
    fn apply_quick_action_params(
        &mut self,
        id: String,
        keys: Vec<String>,
        value: String,
        previous: Vec<(String, String)>,
        cx: &mut Context<'_, Self>,
    ) {
        self.source_settings_cache.remove(&id);
        let mut params = std::collections::HashMap::new();
        for key in &keys {
            params.insert(key.clone(), value.clone());
        }
        if !previous.is_empty() {
            let mut undo_params = std::collections::HashMap::new();
            for (key, value) in previous {
                undo_params.insert(key, value);
            }
            self.state.history.record(crate::history::HistoryEntry {
                label: format!("Edit {} of '{id}'", keys.join("/")),
                undo: vec![BackendCommand::UpdateSource {
                    update: revo_core::models::SourceUpdate {
                        id: id.clone(),
                        name: String::new(),
                        source_type: String::new(),
                        params: undo_params,
                    },
                }],
                redo: vec![BackendCommand::UpdateSource {
                    update: revo_core::models::SourceUpdate {
                        id: id.clone(),
                        name: String::new(),
                        source_type: String::new(),
                        params: params.clone(),
                    },
                }],
            });
        }
        self.state.status = format!("Quick action applied ({})", keys.join("/"));
        self.dispatch(
            [BackendCommand::UpdateSource {
                update: revo_core::models::SourceUpdate {
                    id,
                    name: String::new(),
                    source_type: String::new(),
                    params,
                },
            }],
            cx,
        );
        self.close_quick_action_modal(cx);
    }

    /// Drops the quick-action modal entity and closes its modal state.
    fn close_quick_action_modal(&mut self, cx: &mut Context<'_, Self>) {
        self.quick_action_modal = None;
        if matches!(self.state.active_modal, ActiveModal::QuickAction { .. }) {
            self.state.close_modal();
            cx.notify();
        }
    }

    /// Drops the add-source entity and closes the modal when it is active.
    fn close_add_source_modal(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(modal) = self.add_source_modal.take() {
            for image in modal.update(cx, |modal, _| modal.take_previews()) {
                cx.drop_image(image, None);
            }
        }
        if self.state.active_modal == ActiveModal::AddSource {
            self.state.close_modal();
            cx.notify();
        }
    }

    /// Closes whichever modal is currently active, cleaning up the matching
    /// entity state.
    fn close_active_modal(&mut self, cx: &mut Context<'_, Self>) {
        match &self.state.active_modal {
            ActiveModal::Settings => self.close_settings_modal(cx),
            ActiveModal::Plugins => self.close_plugins_modal(cx),
            ActiveModal::AddScene => self.close_add_scene_modal(cx),
            ActiveModal::AddSource => self.close_add_source_modal(cx),
            ActiveModal::SourceProperties(_) => self.close_source_properties_modal(cx),
            ActiveModal::Confirm => {
                // Dismissal = cancel: drop the held command.
                self.state.pending_confirm = None;
                self.state.close_modal();
                cx.notify();
            }
            ActiveModal::QuickAction { .. } => self.close_quick_action_modal(cx),
            ActiveModal::AudioMixer | ActiveModal::Transitions => {
                // The panel entities persist; the modal overlay just closes.
                self.state.close_modal();
                cx.notify();
            }
            ActiveModal::AudioMixerAdvanced(_)
            | ActiveModal::GraphicPlanner
            | ActiveModal::None => {
                // Entity-hosted overlays keep their own lifecycle; the modal
                // state just reverts to none.
                self.state.close_modal();
                cx.notify();
            }
            ActiveModal::Templates => self.close_templates_modal(cx),
            ActiveModal::History | ActiveModal::SourceEditor(_) => {
                self.state.close_modal();
                cx.notify();
            }
        }
    }

    /// Accept on the confirmation dialog: dispatch the held command and run
    /// the same optimistic header flip the ungated path performs (plan §12).
    /// Opens a URL in the user's browser without ever waiting on the
    /// child process (foreground-executor rule, plan §24).
    fn open_external(&mut self, url: &str) {
        let spawned = if cfg!(target_os = "windows") {
            std::process::Command::new("cmd")
                .args(["/C", "start", "", url])
                .spawn()
        } else if cfg!(target_os = "macos") {
            std::process::Command::new("open").arg(url).spawn()
        } else {
            desktop_command("xdg-open").arg(url).spawn()
        };
        self.state.status = match spawned {
            Ok(_) => format!("Opened {url} in the browser"),
            Err(_) => "No browser launcher is available on this system".into(),
        };
    }

    fn toggle_sure(&mut self, cx: &mut Context<'_, Self>) {
        let pending = self.state.pending_confirm.as_mut();
        if let Some(sure) = pending.and_then(|pending| pending.sure.as_mut()) {
            *sure = !*sure;
            cx.notify();
        }
    }

    fn accept_pending_confirm(&mut self, cx: &mut Context<'_, Self>) {
        let pending = &mut self.state.pending_confirm;
        let Some(pending) = pending.take_if(|pending| pending.sure != Some(false)) else {
            return;
        };
        self.state.close_modal();
        let event = pending.event.clone();
        if let Some(command) = pending.command.clone() {
            self.dispatch([command], cx);
        }
        if matches!(event, ComponentEvent::OpenOfficialWebsite) {
            self.open_external(OFFICIAL_WEBSITE_URL);
        }
        if let Some(entry) = pending.history {
            self.state.history.record(entry);
        }
        self.update_header_flags(&event, cx);
        cx.notify();
    }

    /// Immediate local header feedback for lifecycle events; the following
    /// backend snapshot refresh reconciles this with authoritative state.
    fn update_header_flags(&self, event: &ComponentEvent, cx: &mut Context<'_, Self>) {
        self.header.update(cx, |header, cx| {
            match event {
                ComponentEvent::StartRecording => header.state.recording = true,
                ComponentEvent::StopRecording => header.state.recording = false,
                ComponentEvent::StartReplay => header.state.replay = true,
                ComponentEvent::StopReplay => header.state.replay = false,
                ComponentEvent::SetVirtualCamera(on) => header.state.virtual_camera = *on,
                ComponentEvent::StartStreaming => header.state.streaming = true,
                ComponentEvent::StopStreaming => header.state.streaming = false,
                ComponentEvent::SetStudioMode(enabled) => header.state.studio_mode = *enabled,
                _ => return,
            }
            cx.notify();
        });
    }

    /// The tools as tiles: `columns` beside each other, with a line of
    /// explanation where there is room and as a tooltip otherwise.
    fn tools(&self, cx: &Context<'_, Self>, columns: usize, explained: bool) -> gpui::Div {
        let camera = self.header.read(cx).state.virtual_camera;
        let tools = [
            (
                "tool-mixer",
                "Audio Mixer",
                "Volume, mute and devices",
                ComponentEvent::OpenMixer,
            ),
            (
                "layers",
                "Graphic Planner",
                "Arrange sources on the canvas",
                ComponentEvent::OpenGraphicPlanner,
            ),
            (
                "tool-transitions",
                "Transitions",
                "Scene change effects",
                ComponentEvent::OpenTransitions,
            ),
            (
                "tool-plugins",
                "Plugins",
                "Extend your control room",
                ComponentEvent::OpenPlugins,
            ),
            (
                "tool-templates",
                "Templates",
                "Ready-made scene layouts",
                ComponentEvent::OpenTemplates,
            ),
            (
                "camera",
                "Virtual camera",
                match camera {
                    true => "On: click to stop it",
                    false => "Your scene in Discord or Zoom",
                },
                ComponentEvent::SetVirtualCamera(!camera),
            ),
        ];
        let mut rows = div().flex().flex_col().gap_2().w_full();
        for row in tools.chunks(columns) {
            rows = rows.child(div().flex().gap_2().children(row.iter().map(
                |(icon, label, about, event)| {
                    self.tool_tile(cx, icon, label, about, event.clone(), explained)
                        .when(*event == ComponentEvent::SetVirtualCamera(false), |tile| {
                            tile.bg(self.theme.surface_selected)
                                .border_color(self.theme.accent_line())
                        })
                },
            )));
        }
        rows
    }

    fn tool_tile(
        &self,
        cx: &Context<'_, Self>,
        icon: &'static str,
        label: &'static str,
        about: &'static str,
        event: ComponentEvent,
        explained: bool,
    ) -> gpui::Stateful<gpui::Div> {
        let theme = self.theme;
        div()
            .id(SharedString::from(format!("tool-{label}")))
            .cursor_pointer()
            .flex()
            .flex_1()
            // Equal shares, whatever the label.
            .w_0()
            .min_w_0()
            .items_center()
            .gap(px(if explained { 8. } else { 6. }))
            .px(px(if explained { 8. } else { 6. }))
            .min_h(px(if explained { 50. } else { 36. }))
            .rounded_lg()
            .bg(theme.surface)
            .border_1()
            .border_color(theme.border)
            .text_color(theme.text)
            .hover(|style| {
                style
                    .bg(theme.surface_active)
                    .border_color(theme.border_strong)
            })
            .when(!explained, |tile| {
                tile.tooltip(crate::components::tooltip::tip(about, theme))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.route_event(event.clone(), cx);
                cx.stop_propagation();
            }))
            .child(crate::components::icon::icon(
                theme.accent_line(),
                icon,
                14.,
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_size(crate::theme::text_px(11.6))
                            .font_weight(gpui::FontWeight(500.))
                            .child(label),
                    )
                    .children(explained.then(|| {
                        div()
                            .truncate()
                            .text_color(theme.text_muted)
                            .text_size(crate::theme::text_px(9.6))
                            .child(about)
                    })),
            )
    }

    /// One 16:9-shaped capture frame on a black stage: the black frame hugs
    /// the scene instead of stretching to the window, so the whole scene
    /// stays visible inside the frame (Svelte `.preview-frame` parity).
    /// gpui 0.2.2 has no CSS aspect-ratio, so the frame size is computed
    /// from the container bounds measured by [`Self::container_probe`] on
    /// the previous frame; until the first measurement lands the frame
    /// falls back to filling the container.
    #[cfg(feature = "obs-backend")]
    fn capture_frame(
        &self,
        id: impl Into<SharedString>,
        frame: Option<&std::sync::Arc<RenderImage>>,
        waiting_label: &str,
        container: &MeasuredContainer,
        ratio: f32,
        reserve: (f32, f32),
    ) -> gpui::Stateful<gpui::Div> {
        let mut stage = div()
            .id(id.into())
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb(0x000000))
            .border_1()
            .border_color(self.theme.border)
            .rounded_lg()
            .overflow_hidden();
        stage = match Self::aspect_frame_size(container, ratio, reserve) {
            Some((width, height)) => stage.w(width).h(height),
            None => stage.h_full().max_w_full(),
        };
        stage.child(match frame {
            // Also larger than it was captured: the preview quality limits
            // the picture, not the room it gets.
            Some(frame) => gpui::img(std::sync::Arc::clone(frame))
                .size_full()
                .object_fit(gpui::ObjectFit::Contain)
                .into_any_element(),
            None => div()
                .flex()
                .items_center()
                .justify_center()
                .text_color(self.theme.text_muted)
                .text_size(crate::theme::text_px(11.))
                .child(waiting_label.to_string())
                .into_any_element(),
        })
    }

    /// Largest `ratio`-shaped rectangle fitting inside the measured
    /// container bounds.
    #[cfg(feature = "obs-backend")]
    fn aspect_frame_size(
        container: &MeasuredContainer,
        ratio: f32,
        reserve: (f32, f32),
    ) -> Option<(gpui::Pixels, gpui::Pixels)> {
        let size = container.get()?;
        // `reserve` is the padding, and room for a caption above the frame so
        // that the label stays within 10px of it (§19.1) instead of floating
        // over centred empty space.
        let (width, height) = (
            (f32::from(size.width) - reserve.0).max(1.0),
            (f32::from(size.height) - reserve.1).max(1.0),
        );
        if width <= 0.0 || height <= 0.0 || ratio <= 0.0 {
            return None;
        }
        Some(if width / height > ratio {
            (px(height * ratio), px(height))
        } else {
            (px(width), px(width / ratio))
        })
    }

    /// Invisible bounds probe recording its container's size once per frame
    /// so the capture frames can keep a scene-shaped aspect ratio.
    #[cfg(feature = "obs-backend")]
    fn container_probe(cell: &MeasuredContainer) -> gpui::AnyElement {
        let cell = cell.clone();
        gpui::canvas(
            move |bounds, _, _| cell.set(Some(bounds.size)),
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
        .into_any_element()
    }

    /// One labeled preview column for studio mode; renders its frame or a
    /// bounded placeholder so the layout never jumps between frames.
    #[cfg(feature = "obs-backend")]
    fn preview_column(
        &self,
        label: &'static str,
        frame: Option<&std::sync::Arc<RenderImage>>,
        waiting: bool,
        container: &MeasuredContainer,
        ratio: f32,
    ) -> gpui::Div {
        let waiting_label = if waiting {
            "waiting for frame…"
        } else {
            "Click a scene to preview it"
        };
        // The probe measures the whole column (absolute overlay), so the
        // caption and its frame centre as one group and the caption stays a
        // 4px gap above the frame instead of at the top of a tall column.
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .items_center()
            .justify_center()
            .gap_1()
            .child(Self::container_probe(container))
            .child(
                div()
                    .text_color(self.theme.text_secondary)
                    .text_size(crate::theme::text_px(11.))
                    .child(label),
            )
            .child(self.capture_frame(
                format!("preview-column-{label}"),
                frame,
                waiting_label,
                container,
                ratio,
                (0., PREVIEW_COLUMN_LABEL_RESERVE_PX),
            ))
    }

    /// The demo/preview surface. With the `obs-backend` feature the newest
    /// PNG preview frame from the real libobs scene output is rendered as a
    /// GPUI image; until the first frame lands (or for the mock backend) the
    /// demo placeholder is shown, including its "dims" status line.
    /// The `.render` band from the Svelte layout: fills the space above the
    /// panel section and centers the largest frame that fits.
    fn preview_surface(&self, cx: &mut Context<'_, Self>) -> gpui::Stateful<gpui::Div> {
        let band = div()
            .id("preview-surface")
            .flex_1()
            .min_h(px(120.))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .px(px(PREVIEW_PAD.0))
            .pt(px(PREVIEW_TOP))
            .pb(px(PREVIEW_PAD.1))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    let position = (f32::from(event.position.x), f32::from(event.position.y));
                    this.route_event(
                        ComponentEvent::OpenContextMenu {
                            target: ContextMenuTarget::Preview,
                            position,
                        },
                        cx,
                    );
                }),
            );
        #[cfg(feature = "obs-backend")]
        if self.engine_down {
            return band
                .gap_2()
                .text_color(self.theme.text_muted)
                .child(SharedString::from(self.state.status.clone()))
                .child(
                    div()
                        .id("restart-engine")
                        .cursor_pointer()
                        .px_3()
                        .py_2()
                        .rounded_md()
                        .bg(self.theme.surface_active)
                        .text_color(self.theme.text)
                        .child("Restart engine")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.dispatch([BackendCommand::StartObs], cx);
                        })),
                );
        }
        #[cfg(feature = "obs-backend")]
        if self.preview_paused {
            return band
                .gap_2()
                .text_color(self.theme.text_muted)
                .child("The preview stopped.")
                .child(
                    crate::components::modal_shell::action_button(
                        "retry-preview",
                        "Retry preview",
                        crate::components::modal_shell::ButtonKind::Plain,
                        true,
                        self.theme,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.preview_paused = false;
                        this.preview_misses = 0;
                        cx.notify();
                    })),
                );
        }
        #[cfg(feature = "obs-backend")]
        {
            // Scene aspect ratio for the capture frames: the configured
            // canvas resolution when known, otherwise the 16:9 default.
            let ratio = self
                .state
                .settings
                .as_ref()
                .and_then(|settings| settings.scene_resolution.as_deref())
                .and_then(revo_core::planner::parse_resolution)
                .map_or(
                    revo_core::planner::DEFAULT_SCENE_RESOLUTION_RATIO,
                    |(width, height)| width as f32 / height as f32,
                );
            let studio = self.scenes.read(cx).studio_mode;
            // The playback bar of the selected media source sits under the
            // frame, which leaves room for it.
            let bar = self.media_bar.read(cx).active().is_some() && !studio;
            let bar_height = if bar {
                crate::components::home::media_bar::BAR_HEIGHT_PX
            } else {
                0.
            };
            let reserve = (PREVIEW_PAD.0 * 2., PREVIEW_TOP + PREVIEW_PAD.1 + bar_height);
            let preview_scene = self.scenes.read(cx).preview_scene.clone();
            if studio {
                // OBS-style studio split: the preview scene beside the live
                // program composite, each with its own label. `flex_1` gives
                // the split the full band height so both frames size like
                // the single-program view.
                let columns = div()
                    .flex()
                    .flex_row()
                    .gap_3()
                    .w_full()
                    .flex_1()
                    // The frames follow the height, not the other way round.
                    .min_h_0()
                    .child(self.preview_column(
                        "Preview",
                        self.studio_preview_frame.as_ref(),
                        preview_scene.is_some(),
                        &self.preview_container_sizes.studio_preview,
                        ratio,
                    ))
                    .child(self.preview_column(
                        "Studio (Program)",
                        self.preview_frame.as_ref(),
                        true,
                        &self.preview_container_sizes.studio_program,
                        ratio,
                    ));
                return band.child(columns);
            }
            return match &self.preview_frame {
                // A live frame replaces the placeholder entirely so the band
                // layout stays stable between captures. The frame keeps a
                // black stage and hugs the scene at its natural aspect ratio
                // instead of stretching across the band.
                Some(frame) => band
                    .child(Self::container_probe(&self.preview_container_sizes.program))
                    .child(self.capture_frame(
                        "preview-frame",
                        Some(frame),
                        "",
                        &self.preview_container_sizes.program,
                        ratio,
                        reserve,
                    ))
                    .children(bar.then(|| self.media_bar.clone())),
                // Documented placeholder: gpui 0.2.2 `img()` accepts
                // `Arc<Image>` bytes directly, so this surfaces the libobs
                // capture state instead of a blank surface while the stream
                // of frames warms up.
                None => band
                    .child(Self::container_probe(&self.preview_container_sizes.program))
                    .child(self.capture_frame(
                        "preview-frame",
                        None,
                        "OBS preview: waiting for first frame (150ms capture loop)",
                        &self.preview_container_sizes.program,
                        ratio,
                        reserve,
                    ))
                    .children(bar.then(|| self.media_bar.clone())),
            };
        }
        #[cfg(not(feature = "obs-backend"))]
        {
            let bar = self.media_bar.read(cx).active().is_some();
            band.child(self.demo.clone())
                .children(bar.then(|| self.media_bar.clone()))
        }
    }

    /// The drag handle above the Scenes/Sources/Tools band: dragging it
    /// resizes the band and the preview takes the remaining space.
    fn panel_divider(&self, cx: &mut Context<'_, Self>) -> gpui::Stateful<gpui::Div> {
        div()
            .id("panel-divider")
            .cursor_row_resize()
            .h(px(6.))
            .mx_6()
            .rounded_sm()
            .hover(|style| style.bg(self.theme.border_selected))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.divider_drag_start = Some(f32::from(event.position.y));
                    cx.notify();
                }),
            )
    }

    /// Scenes, sources, and tools. Every list scrolls by itself, so that nothing
    /// has to be looked for: side by side in a wide window, with the tools as a
    /// row below the lists in a smaller one, and with tabs in a narrow one.
    fn lower_panels(
        &self,
        cx: &mut Context<'_, Self>,
        mode: LayoutMode,
        height: f32,
        window_width: f32,
    ) -> gpui::Div {
        let tools_width = (window_width * 0.21).clamp(TOOLS_WIDTH.0, TOOLS_WIDTH.1);
        let list = |panel: gpui::AnyView| div().flex_1().w_0().min_w_0().h_full().child(panel);
        let scenes = || list(self.scenes.clone().into());
        let sources = || list(self.sources.clone().into());
        let lists = div().flex().flex_1().min_h_0().gap_4();
        let cells = match mode {
            LayoutMode::Wide => lists.child(scenes()).child(sources()).child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .w(px(tools_width))
                    .h_full()
                    .gap_2()
                    .child(
                        // As high as the headings with a button beside them.
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .h(px(28.))
                            .text_color(self.theme.text_strong)
                            .child("Tools"),
                    )
                    .child(ScrollArea::new(
                        "tool-list",
                        self.theme,
                        self.tools(cx, 2, tools_width >= TOOLS_WIDTH.1),
                    )),
            ),
            LayoutMode::Medium => div()
                .flex()
                .flex_col()
                .size_full()
                .gap_2()
                .child(lists.child(scenes()).child(sources()))
                .child(self.tools(cx, 6, false).flex_none().pt_2()),
            LayoutMode::Compact => div()
                .flex()
                .flex_col()
                .size_full()
                .gap_2()
                .child(self.panel_tabs(cx))
                .child(lists.child(match self.narrow_panel {
                    PanelKind::Scenes => scenes(),
                    PanelKind::Sources => sources(),
                }))
                .child(self.tools(cx, 6, false).flex_none().pt_2()),
        };
        div()
            .flex()
            .flex_col()
            // Gives way in a low window instead of reaching out of it.
            .flex_shrink()
            .min_h(px(120.))
            .h(px(height))
            .border_1()
            .border_color(self.theme.border)
            .rounded_lg()
            .px_4()
            .pt_4()
            .pb_3()
            .mx_6()
            .mb_4()
            .overflow_hidden()
            .child(cells)
    }

    fn panel_tabs(&self, cx: &Context<'_, Self>) -> gpui::Div {
        let theme = self.theme;
        let tab = |panel: PanelKind, label: &'static str| {
            let shown = self.narrow_panel == panel;
            div()
                .id(label)
                .cursor_pointer()
                .flex_1()
                .flex()
                .justify_center()
                .py_1()
                .border_b_2()
                .border_color(match shown {
                    true => theme.accent_line(),
                    false => theme.border,
                })
                .text_color(match shown {
                    true => theme.text_strong,
                    false => theme.text_muted,
                })
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.narrow_panel = panel;
                    cx.notify();
                }))
        };
        div()
            .flex()
            .flex_none()
            .child(tab(PanelKind::Scenes, "Scenes"))
            .child(tab(PanelKind::Sources, "Sources"))
    }

    fn modal_content(
        &self,
        cx: &mut Context<'_, Self>,
    ) -> Option<(ModalConfig, Vec<gpui::AnyElement>, Option<gpui::AnyElement>)> {
        match &self.state.active_modal {
            ActiveModal::None => None,
            ActiveModal::Settings => None,
            ActiveModal::Plugins => None,
            // The confirmation dialog owns a dedicated layer (custom
            // Accept/Cancel footer), not the generic content modal.
            ActiveModal::Confirm => None,
            ActiveModal::History => {
                // Interactive undo/redo history: one readable row per entry
                // with a divider between the stacks; clicking an entry
                // restores the state up to it.
                let mut rows = div().flex().flex_col().gap_1().min_w(px(420.));
                if self.state.history.undo_stack.is_empty()
                    && self.state.history.redo_stack.is_empty()
                {
                    rows = rows.child(
                        div()
                            .py_3()
                            .text_color(self.theme.text_muted)
                            .child("Nothing to undo yet."),
                    );
                }
                let undo_len = self.state.history.undo_stack.len();
                for (index, entry) in self.state.history.undo_stack.iter().enumerate().rev() {
                    let depth = undo_len - index;
                    rows = rows.child(
                        div()
                            .id(SharedString::from(format!("history-undo-{index}")))
                            .cursor_pointer()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .px_2()
                            .py_2()
                            .rounded_md()
                            .bg(self.theme.surface_elevated)
                            .border_1()
                            .border_color(self.theme.border)
                            .hover(|style| style.bg(self.theme.surface_selected))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.restore_history(true, depth, cx);
                            }))
                            .child(
                                div()
                                    .px_1()
                                    .text_color(self.theme.text_muted)
                                    .text_size(crate::theme::text_px(11.))
                                    .child(format!("-{}", depth)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .truncate()
                                    .text_color(self.theme.text)
                                    .child(SharedString::from(entry.label.clone())),
                            ),
                    );
                }
                if !self.state.history.redo_stack.is_empty() {
                    rows = rows.child(div().my_1().h(px(1.)).w_full().bg(self.theme.border_strong));
                    let redo_len = self.state.history.redo_stack.len();
                    for (index, entry) in self.state.history.redo_stack.iter().enumerate().rev() {
                        let depth = redo_len - index;
                        rows = rows.child(
                            div()
                                .id(SharedString::from(format!("history-redo-{index}")))
                                .cursor_pointer()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .px_2()
                                .py_2()
                                .rounded_md()
                                .bg(self.theme.surface_elevated)
                                .border_1()
                                .border_color(self.theme.border)
                                .hover(|style| style.bg(self.theme.surface_selected))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.restore_history(false, depth, cx);
                                }))
                                .child(
                                    div()
                                        .px_1()
                                        .text_color(self.theme.text_muted)
                                        .text_size(crate::theme::text_px(11.))
                                        .child(format!("+{}", depth)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .truncate()
                                        .text_color(self.theme.text_muted)
                                        .child(SharedString::from(entry.label.clone())),
                                ),
                        );
                    }
                }
                let footer = self.modal_cancel_footer(cx);
                Some((
                    ModalConfig {
                        show_close: false,
                        ..ModalConfig::standard("Action History", ModalSize::Medium)
                    },
                    vec![rows.into_any_element()],
                    Some(footer),
                ))
            }
            ActiveModal::Templates => {
                // Hosted by its own entity.
                None
            }
            ActiveModal::AddScene => None,
            ActiveModal::AddSource => None,
            // The properties window is an entity-hosted modal rendered in
            // the overlay tree, so the card content stays empty here.
            ActiveModal::SourceProperties(_) => None,
            ActiveModal::AudioMixer => None,
            ActiveModal::Transitions => None,
            ActiveModal::SourceEditor(_) => None,
            ActiveModal::AudioMixerAdvanced(_) | ActiveModal::GraphicPlanner => None,
            ActiveModal::QuickAction { .. } => None,
        }
    }

    /// Working Cancel footer shared by the workspace-rendered modals; the
    /// structural header Close stays hidden wherever a footer Cancel exists.
    fn modal_cancel_footer(&self, cx: &mut Context<'_, Self>) -> gpui::AnyElement {
        div()
            .flex()
            .flex_row()
            .justify_end()
            .p_3()
            .child(
                div()
                    .id("workspace-modal-cancel")
                    .cursor_pointer()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .bg(self.theme.surface_active)
                    .text_color(self.theme.text)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_active_modal(cx);
                    }))
                    // What these dialogs change is changed at once.
                    .child("Close"),
            )
            .into_any_element()
    }

    /// One filled/neutral action button used by the permission overlay.
    fn permission_action(
        &self,
        id: &'static str,
        label: &'static str,
        primary: bool,
        cx: &Context<'_, Self>,
        on_click: impl Fn(&mut Workspace, &gpui::ClickEvent, &mut Window, &mut gpui::Context<'_, Workspace>)
            + 'static,
    ) -> gpui::Stateful<gpui::Div> {
        let background = if primary {
            self.theme.accent
        } else {
            self.theme.surface_active
        };
        let text = if primary {
            self.theme.on_accent
        } else {
            self.theme.text
        };
        let hover = if primary {
            self.theme.accent_hover
        } else {
            self.theme.surface
        };
        div()
            .id(SharedString::from(id))
            .cursor_pointer()
            .px_3()
            .py_2()
            .rounded_md()
            .bg(background)
            .text_color(text)
            .hover(move |style| style.bg(hover))
            .on_click(cx.listener(on_click))
            .child(label)
    }

    /// One permission row: title/description on the left, status badge and
    /// optional action on the right.
    fn permission_row(
        &self,
        title: &'static str,
        desc: &'static str,
        granted: Option<bool>,
        action: Option<gpui::AnyElement>,
    ) -> gpui::Div {
        let mut actions = div().flex().flex_row().items_center().gap_2().flex_none();
        if let Some(granted) = granted {
            let (label, color) = if granted {
                ("Granted", self.theme.success)
            } else {
                ("Required", self.theme.warning)
            };
            actions = actions.child(
                div()
                    .px_2()
                    .py_0p5()
                    .rounded_full()
                    .border_1()
                    .border_color(color)
                    .text_color(color)
                    .text_size(crate::theme::text_px(10.))
                    .child(label),
            );
        }
        if let Some(action) = action {
            actions = actions.child(action);
        }
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_3()
            .pt_3()
            .border_t_1()
            .border_color(self.theme.border_subtle)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(crate::theme::text_px(12.8))
                            .font_weight(gpui::FontWeight(600.))
                            .text_color(self.theme.text_strong)
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(crate::theme::text_px(11.2))
                            .text_color(self.theme.text_muted)
                            .child(desc),
                    ),
            )
            .child(actions)
    }

    /// Posts the macOS Screen Recording consent dialog without blocking the
    /// GPUI foreground executor, then folds the result back into the overlay.
    fn request_screen_capture_permission(&mut self, cx: &mut Context<'_, Self>) {
        if self.state.permissions_requesting {
            return;
        }
        self.state.permissions_requesting = true;
        cx.notify();
        cx.spawn(async move |workspace, cx| {
            let status = cx
                .background_executor()
                .spawn(async { revo_core::platform::permissions::request_screen_capture() })
                .await;
            let _ = workspace.update(cx, |this, cx| {
                let previously_granted = this.state.permissions.screen_capture;
                this.state.permissions = status;
                this.state.permissions_requesting = false;
                if !previously_granted && status.screen_capture {
                    this.state.permissions_just_granted = true;
                    this.state.status =
                        "Screen Recording access granted; restart RevoStream to apply it".into();
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_privacy_pane(
        &mut self,
        pane: revo_core::platform::permissions::PrivacyPane,
        cx: &mut Context<'_, Self>,
    ) {
        match revo_core::platform::permissions::open_privacy_pane(pane) {
            Ok(()) => {
                self.state.status = format!("Opened {} privacy settings", pane.as_str());
            }
            Err(error) => {
                self.state.status = error;
            }
        }
        cx.notify();
    }

    /// Re-reads TCC state after the user returns from System Settings.
    fn recheck_permissions(&mut self, cx: &mut Context<'_, Self>) {
        let previously_granted = self.state.permissions.screen_capture;
        let status = revo_core::platform::permissions::status();
        self.state.permissions = status;
        if !previously_granted && status.screen_capture {
            self.state.permissions_just_granted = true;
            self.state.status =
                "Screen Recording access granted; restart RevoStream to apply it".into();
        } else if status.screen_capture {
            self.state.status = "Screen Recording access is granted".into();
        } else {
            self.state.status = "Screen Recording access is still required".into();
        }
        cx.notify();
    }

    /// Persists the dismissal through the settings pipeline so the overlay
    /// does not return on the next launch.
    fn dismiss_permissions_onboarding(&mut self, cx: &mut Context<'_, Self>) {
        let mut settings = self
            .state
            .settings
            .clone()
            .unwrap_or_else(revo_core::settings::default_settings);
        revo_core::settings::set_ui_profile_flag(
            &mut settings,
            revo_core::platform::permissions::ONBOARDING_DISMISSED_FLAG,
            true,
        );
        self.state.settings = Some(settings.clone());
        if let Err(error) = self
            .backend
            .try_dispatch(BackendCommand::SaveSettings { settings })
        {
            self.state.status = format!("Backend error: {error}");
        } else {
            self.state.status = "macOS permission onboarding dismissed".into();
            self.refresh_snapshot(cx);
        }
        cx.notify();
    }

    /// First-run macOS permission overlay. The card never blocks preview
    /// startup and can be dismissed without granting access.
    fn permissions_overlay(&self, cx: &mut Context<'_, Self>) -> Option<gpui::AnyElement> {
        use revo_core::platform::permissions::{PrivacyPane, ONBOARDING_DISMISSED_FLAG};

        let status = self.state.permissions;
        let dismissed = self.state.ui_flag(ONBOARDING_DISMISSED_FLAG);
        if !status.onboarding_visible(dismissed, self.state.permissions_just_granted) {
            return None;
        }

        let screen_action = (!status.screen_capture).then(|| {
            let label = if self.state.permissions_requesting {
                "Requesting..."
            } else {
                "Grant access"
            };
            self.permission_action(
                "permissions-grant-screen",
                label,
                true,
                cx,
                |this, _, _, cx| this.request_screen_capture_permission(cx),
            )
            .into_any_element()
        });
        let microphone_action = self
            .permission_action(
                "permissions-open-microphone",
                "Open System Settings",
                false,
                cx,
                |this, _, _, cx| this.open_privacy_pane(PrivacyPane::Microphone, cx),
            )
            .into_any_element();
        let camera_action = self
            .permission_action(
                "permissions-open-camera",
                "Open System Settings",
                false,
                cx,
                |this, _, _, cx| this.open_privacy_pane(PrivacyPane::Camera, cx),
            )
            .into_any_element();
        let accessibility_action = (!status.accessibility).then(|| {
            self.permission_action(
                "permissions-open-accessibility",
                "Open System Settings",
                false,
                cx,
                |this, _, _, cx| this.open_privacy_pane(PrivacyPane::Accessibility, cx),
            )
            .into_any_element()
        });

        let note = if self.state.permissions_just_granted && status.screen_capture {
            div()
                .text_size(crate::theme::text_px(11.2))
                .text_color(self.theme.success)
                .child("Access granted. Restart RevoStream so the change takes effect.")
        } else {
            div()
                .text_size(crate::theme::text_px(11.2))
                .text_color(self.theme.text_muted)
                .child(
                    "After granting a permission, macOS may require restarting RevoStream \
                     before it takes effect.",
                )
        };
        let dismiss_label = if self.state.permissions_just_granted && status.screen_capture {
            "Done"
        } else {
            "Skip for now"
        };

        let card = div()
            .id("permissions-onboarding-card")
            .w(px(560.))
            .max_w_full()
            .flex()
            .flex_col()
            .gap_2()
            .bg(self.theme.surface)
            .border_1()
            .border_color(self.theme.border_strong)
            .rounded_lg()
            .p_5()
            .text_color(self.theme.text)
            .child(
                div()
                    .text_size(crate::theme::text_px(18.))
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(self.theme.text_strong)
                    .child("macOS permissions"),
            )
            .child(
                div()
                    .text_size(crate::theme::text_px(11.5))
                    .text_color(self.theme.text_secondary)
                    .child(
                        "RevoStream needs a one-time system permission to capture your \
                         screen. Grant access below, then restart RevoStream if the preview \
                         stays black.",
                    ),
            )
            .child(self.permission_row(
                "Screen Recording",
                "Required for Display/Screen and Window capture sources.",
                Some(status.screen_capture),
                screen_action,
            ))
            .child(self.permission_row(
                "Microphone",
                "macOS asks automatically the first time you add a microphone source.",
                None,
                Some(microphone_action),
            ))
            .child(self.permission_row(
                "Camera",
                "macOS asks automatically the first time you add a camera source.",
                None,
                Some(camera_action),
            ))
            .child(self.permission_row(
                "Global hotkeys",
                "Optional - Accessibility access enables system-wide shortcuts.",
                Some(status.accessibility),
                accessibility_action,
            ))
            .child(note)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap_2()
                    .pt_2()
                    .child(self.permission_action(
                        "permissions-recheck",
                        "Check again",
                        false,
                        cx,
                        |this, _, _, cx| this.recheck_permissions(cx),
                    ))
                    .child(self.permission_action(
                        "permissions-skip",
                        dismiss_label,
                        false,
                        cx,
                        |this, _, _, cx| this.dismiss_permissions_onboarding(cx),
                    )),
            );

        Some(
            div()
                .id("permissions-onboarding-backdrop")
                .absolute()
                .top_0()
                .right_0()
                .bottom_0()
                .left_0()
                .flex()
                .items_center()
                .justify_center()
                .p_6()
                .bg(self.theme.overlay)
                .occlude()
                .child(card)
                .into_any_element(),
        )
    }
}

/// Scene thumbnails refresh one panel preview per 16 preview ticks
/// (~2.4 s round-robin) — deliberately slower than the live loop.
/// Pixels requested for the 72x40 scene thumbnails, sharp up to 2x displays.
#[cfg(feature = "obs-backend")]
const SCENE_THUMBNAIL_SIZE: (u32, u32) = (160, 90);

/// Base UI text size the accessibility font-size multiplier scales (plan §10).
const BASE_TEXT_PX: f32 = 13.;

/// Mixer filter badges refresh one channel per 32 preview ticks, well behind
/// the live preview loop (plan §17.3).
#[cfg(feature = "obs-backend")]
const MIXER_FILTER_INTERVAL: Duration = Duration::from_millis(4800);

/// Vertical space a studio column reserves for its caption so the caption sits
/// within 10px of the frame instead of over centred empty band space (§19.1).
#[cfg(feature = "obs-backend")]
const PREVIEW_COLUMN_LABEL_RESERVE_PX: f32 = 20.;

/// Decoding of `data:image/png;base64,...` frames lives in
/// `services::obs::decode_png_data_uri` so the auxiliary preview and
/// interact windows share it with the workspace loop.

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let workspace = cx.weak_entity();
        let close = move |window: &mut Window, cx: &mut App| {
            let keep = workspace.read_with(cx, |workspace, _| workspace.keep_open(window));
            if !keep.unwrap_or(false) {
                window.remove_window();
            }
        };
        // The keys may go up where nobody reports it.
        if self.talking && !self.hotkeys_see_us && !window.is_window_active() {
            let workspace = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = workspace.update(cx, |workspace, cx| workspace.talk(false, cx));
            });
        }
        let ui_scale = self.state.accessibility.ui_scale;
        let square = self.square_corners;
        if window.ui_scale() != ui_scale || window.square_corners() != square {
            // Not while drawing; also for the other windows.
            cx.defer(move |cx| {
                for handle in cx.windows() {
                    let _ = handle.update(cx, |_, window, cx| {
                        window.set_square_corners(square);
                        window.set_ui_scale(ui_scale, cx);
                    });
                }
            });
        }
        self.update_toast(cx);
        self.update_header(cx);
        let viewport = window.viewport_size();
        let mode = LayoutMode::for_width(f32::from(viewport.width));
        let band_height = mode.band_height(self.panel_band_height, f32::from(viewport.height));
        #[cfg(feature = "obs-backend")]
        {
            self.preview_scale = window.scale_factor();
            if !self.software_rendering {
                let specs = window.gpu_specs();
                if let Some(specs) = specs.filter(|specs| specs.is_software_emulated) {
                    eprintln!(
                        "[ui] rendering on the CPU ({}): no GPU with VK_KHR_dynamic_rendering",
                        specs.device_name
                    );
                    self.software_rendering = true;
                }
            }
            self.note_software_rendering(cx);
            let shown = self.preview_frame.iter().chain(&self.studio_preview_frame);
            self.frame_retirement.rendered(shown, window);
        }

        if !self.state.booted {
            // Boot splash: port of the Svelte startup screen — brand mark in
            // the accent color, status line, animated spinner ring.
            let spin =
                gpui::Transformation::rotate(gpui::radians(self.state.splash_spin.to_radians()));
            let content = div()
                .flex()
                .items_center()
                .justify_center()
                .size_full()
                .bg(rgb(0x080c12))
                .font_family("Space Grotesk")
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap_2p5()
                        .child(
                            svg()
                                .path("brand/mark.svg")
                                .w(px(64.))
                                .h(px(64.))
                                .text_color(self.theme.accent_line()),
                        )
                        .child(
                            div()
                                .text_color(self.theme.text_strong)
                                .text_size(crate::theme::text_px(21.6))
                                .font_weight(gpui::FontWeight::BOLD)
                                .child("RevoStream"),
                        )
                        .child(
                            div()
                                .text_color(self.theme.text_muted)
                                .text_size(crate::theme::text_px(14.4))
                                .child(SharedString::from(self.state.status.clone())),
                        )
                        .child(
                            svg()
                                .path("icons/spinner.svg")
                                .w(px(16.))
                                .h(px(16.))
                                .mt_1p5()
                                .text_color(self.theme.accent_line())
                                .with_transformation(spin),
                        ),
                );
            return framed("RevoStream", self.theme, content, window, cx, close);
        }

        let mut root = div()
            .capture_any_mouse_down(|_, _, _| crate::components::tooltip::clicked())
            .relative()
            .flex()
            .flex_col()
            .gap_2()
            .size_full()
            .bg(self.theme.background)
            .text_color(self.theme.text)
            // Plan §10: font family and text size come from the accessibility
            // profile; explicit sizes go through `text_px`.
            .font_family(self.ui_font)
            .text_size(crate::theme::text_px(BASE_TEXT_PX))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                if let Some(start) = this.divider_drag_start {
                    // Incremental deltas keep the drag stable at fast moves.
                    let delta = f32::from(event.position.y) - start;
                    let window_height = f32::from(window.viewport_size().height);
                    let max = (window_height - 280.0).max(160.0);
                    // What the wide layout has; the others add to it.
                    let height =
                        LayoutMode::Wide.band_height(this.panel_band_height, window_height);
                    this.panel_band_height = Some((height - delta).clamp(120.0, max));
                    this.divider_drag_start = Some(f32::from(event.position.y));
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.divider_drag_start.is_some() {
                        this.divider_drag_start = None;
                        cx.notify();
                    }
                }),
            )
            .capture_key_up(cx.listener(|this, event: &gpui::KeyUpEvent, _, cx| {
                this.key_released(&event.keystroke, cx);
            }))
            .child(self.header.clone())
            .child(self.preview_surface(cx))
            .child(self.panel_divider(cx))
            .child(self.lower_panels(cx, mode, band_height, f32::from(viewport.width)));

        if let Some((config, lines, footer)) = self.modal_content(cx) {
            // Backdrop closes on click; the card above it keeps its own clicks.
            root = root
                .child(
                    div()
                        .id("workspace-modal-backdrop")
                        .absolute()
                        .top_0()
                        .right_0()
                        .bottom_0()
                        .left_0()
                        .bg(self.theme.overlay)
                        .cursor_pointer()
                        // Occlusion keeps the modal exclusive: without it the
                        // panels underneath stay hoverable, so closing the
                        // overlay on mouse-down lets the mouse-up click land
                        // on a panel row (for example the Tools Transitions
                        // button appearing to open after Add Source).
                        .occlude()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.close_active_modal(cx);
                            }),
                        ),
                )
                .child(
                    div()
                        .id("workspace-modal-layer")
                        .absolute()
                        .top_0()
                        .right_0()
                        .bottom_0()
                        .left_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            modal_card(
                                &config,
                                self.theme,
                                div().flex().flex_col().gap_2().children(lines),
                                footer,
                                None,
                            )
                            .occlude(),
                        ),
                );
            if config.show_close {
                root = root.child(
                    div()
                        .id("workspace-modal-close")
                        .absolute()
                        .top_4()
                        .right_4()
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .w(px(30.))
                        .h(px(30.))
                        .rounded_md()
                        .bg(self.theme.surface_active)
                        // Icon close (plan §2.3): hover turns the control
                        // danger-red so it reads as dismissal.
                        .hover(|style| style.bg(self.theme.danger))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.close_active_modal(cx);
                        }))
                        .child(crate::components::icon::icon(self.theme.text, "close", 14.)),
                );
            }
        }

        if self.state.active_modal == ActiveModal::Plugins {
            if let Some(entity) = self.plugins_modal.clone() {
                root = root.child(
                    div()
                        .absolute()
                        .top_0()
                        .right_0()
                        .bottom_0()
                        .left_0()
                        .bg(self.theme.overlay)
                        .occlude()
                        .child(entity),
                );
            }
        }
        if self.state.active_modal == ActiveModal::AddScene {
            if let Some(entity) = self.add_scene_modal.clone() {
                root = root.child(
                    div()
                        .absolute()
                        .top_0()
                        .right_0()
                        .bottom_0()
                        .left_0()
                        .bg(self.theme.overlay)
                        .occlude()
                        .child(entity),
                );
            }
        }
        if self.state.active_modal == ActiveModal::AddSource {
            if let Some(entity) = self.add_source_modal.clone() {
                root = root.child(
                    div()
                        .absolute()
                        .top_0()
                        .right_0()
                        .bottom_0()
                        .left_0()
                        .bg(self.theme.overlay)
                        .occlude()
                        .child(entity),
                );
            }
        }
        if self.state.active_modal == ActiveModal::AudioMixer {
            // The footer Cancel is the dismissal path; the header Close is
            // dropped as a duplicate.
            root = root.child(
                div()
                    .absolute()
                    .top_0()
                    .right_0()
                    .bottom_0()
                    .left_0()
                    .bg(self.theme.overlay)
                    .occlude()
                    .flex()
                    .items_center()
                    .justify_center()
                    .p_6()
                    .child(modal_card(
                        &ModalConfig {
                            show_close: false,
                            ..ModalConfig::standard("Audio Mixer", ModalSize::Large)
                        },
                        self.theme,
                        self.tools_mixer.clone(),
                        Some(self.modal_cancel_footer(cx)),
                        None,
                    )),
            );
        }
        if let Some(entity) = self.templates_modal.clone() {
            if self.state.active_modal == ActiveModal::Templates {
                root = root.child(div().absolute().inset_0().occlude().child(entity));
            }
        }
        if self.state.active_modal == ActiveModal::Transitions {
            root = root.child(
                div()
                    .absolute()
                    .top_0()
                    .right_0()
                    .bottom_0()
                    .left_0()
                    .occlude()
                    .child(self.tools_transitions.clone()),
            );
        }

        if self.mixer_menu.read(cx).open {
            root = root.child(
                div()
                    .absolute()
                    .top_0()
                    .right_0()
                    .bottom_0()
                    .left_0()
                    .occlude()
                    .child(self.mixer_menu.clone()),
            );
        }

        if self.context_menu.read(cx).open {
            root = root.child(
                div()
                    .absolute()
                    .top_0()
                    .right_0()
                    .bottom_0()
                    .left_0()
                    .occlude()
                    .child(self.context_menu.clone()),
            );
        }

        if self.mixer_advanced.read(cx).open_id.as_deref().is_some() {
            root = root.child(
                div()
                    .absolute()
                    .top_0()
                    .right_0()
                    .bottom_0()
                    .left_0()
                    .bg(self.theme.overlay)
                    .occlude()
                    .child(self.mixer_advanced.clone()),
            );
        }
        match &self.state.active_modal {
            ActiveModal::SourceProperties(_) => {
                if let Some(entity) = self.source_properties_modal.clone() {
                    root = root.child(
                        div()
                            .absolute()
                            .top_0()
                            .right_0()
                            .bottom_0()
                            .left_0()
                            .bg(self.theme.overlay)
                            .occlude()
                            .child(entity),
                    );
                }
            }
            ActiveModal::QuickAction { .. } => {
                if let Some(entity) = self.quick_action_modal.clone() {
                    root = root.child(
                        div()
                            .absolute()
                            .top_0()
                            .right_0()
                            .bottom_0()
                            .left_0()
                            .bg(self.theme.overlay)
                            .occlude()
                            .child(entity),
                    );
                }
            }
            ActiveModal::GraphicPlanner => {
                #[cfg(feature = "obs-backend")]
                {
                    let frame = self.preview_frame.clone();
                    self.planner.update(cx, |planner, _| planner.frame = frame);
                }
                root = root.child(
                    div()
                        .absolute()
                        .top_0()
                        .right_0()
                        .bottom_0()
                        .left_0()
                        .occlude()
                        .child(self.planner.clone()),
                );
            }
            ActiveModal::Settings => {
                if let Some(entity) = self.settings_modal.clone() {
                    root = root.child(
                        div()
                            .absolute()
                            .top_0()
                            .right_0()
                            .bottom_0()
                            .left_0()
                            .bg(self.theme.overlay)
                            // Same exclusivity as the other modal layers: the
                            // panels behind an open Settings modal must never
                            // receive clicks.
                            .occlude()
                            .child(entity),
                    );
                }
            }
            ActiveModal::Confirm => {
                // Plan §12: hold the lifecycle command until an explicit
                // Accept; backdrop/Cancel/Esc all drop it.
                if let Some(pending) = self.state.pending_confirm.clone() {
                    let theme = self.theme;
                    let footer = div()
                        .flex()
                        .flex_row()
                        .justify_end()
                        .gap_2()
                        .p_3()
                        .child(
                            div()
                                .id("confirm-modal-cancel")
                                .cursor_pointer()
                                .px_3()
                                .py_2()
                                .rounded_md()
                                .bg(theme.surface_active)
                                .text_color(theme.text)
                                .hover(|style| style.bg(theme.surface_selected))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.close_active_modal(cx);
                                }))
                                .child(
                                    pending
                                        .cancel_label
                                        .clone()
                                        .unwrap_or_else(|| "Cancel".into()),
                                ),
                        )
                        .child(
                            div()
                                .id("confirm-modal-accept")
                                .px_3()
                                .py_2()
                                .rounded_md()
                                .map(|button| match pending.sure {
                                    // Nothing happens before the box is checked.
                                    Some(false) => button
                                        .bg(theme.surface_active)
                                        .text_color(theme.text_disabled),
                                    Some(true) => button
                                        .cursor_pointer()
                                        .bg(theme.danger)
                                        .text_color(theme.text_on(theme.danger)),
                                    None => button
                                        .cursor_pointer()
                                        .bg(theme.accent)
                                        .text_color(theme.on_accent)
                                        .hover(|style| style.bg(theme.accent_hover)),
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.accept_pending_confirm(cx);
                                }))
                                .child(pending.accept_label.clone()),
                        )
                        .into_any_element();
                    let card = modal_card(
                        &ModalConfig {
                            show_close: false,
                            ..ModalConfig::confirmation(
                                pending.title.clone(),
                                pending.accept_label.clone(),
                            )
                        },
                        theme,
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(pending.message.clone())
                            .children(pending.sure.map(|sure| {
                                div()
                                    .id("confirm-modal-sure")
                                    .debug_selector(|| "confirm-modal-sure".into())
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .py_1()
                                    .child(
                                        div()
                                            .flex()
                                            .flex_none()
                                            .items_center()
                                            .justify_center()
                                            .size(px(18.))
                                            .rounded_sm()
                                            .border_1()
                                            .border_color(theme.danger)
                                            .when(sure, |check| {
                                                check.bg(theme.danger).child(
                                                    crate::components::icon::icon(
                                                        theme.text_on(theme.danger),
                                                        "check",
                                                        12.,
                                                    ),
                                                )
                                            }),
                                    )
                                    .child("Yes, I want to remove it")
                                    .on_click(cx.listener(|this, _, _, cx| this.toggle_sure(cx)))
                            })),
                        Some(footer),
                        None,
                    )
                    .when(pending.sure.is_some(), |card| {
                        card.border_2().border_color(theme.danger)
                    });
                    root = root
                        .child(
                            div()
                                .id("confirm-modal-backdrop")
                                .absolute()
                                .top_0()
                                .right_0()
                                .bottom_0()
                                .left_0()
                                .bg(self.theme.overlay)
                                .occlude()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        this.close_active_modal(cx);
                                    }),
                                ),
                        )
                        .child(
                            div()
                                .id("confirm-modal-layer")
                                .absolute()
                                .top_0()
                                .right_0()
                                .bottom_0()
                                .left_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                // A press on it must not close it.
                                .child(card.occlude()),
                        );
                }
            }
            _ => {}
        }

        // The pickers are the topmost layers: they open over whichever
        // surface requested them (panels and full-window modals alike), so
        // they must paint after every modal layer above.
        if self.color_picker.read(cx).open {
            root = root.child(
                div()
                    .absolute()
                    .top_0()
                    .right_0()
                    .bottom_0()
                    .left_0()
                    .occlude()
                    .child(self.color_picker.clone()),
            );
        }

        if self.font_picker.read(cx).open {
            root = root.child(
                div()
                    .absolute()
                    .top_0()
                    .right_0()
                    .bottom_0()
                    .left_0()
                    .occlude()
                    .child(self.font_picker.clone()),
            );
        }

        if self.dropdown_picker.read(cx).open {
            root = root.child(
                div()
                    .absolute()
                    .top_0()
                    .right_0()
                    .bottom_0()
                    .left_0()
                    .occlude()
                    .child(self.dropdown_picker.clone()),
            );
        }

        root = root.on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, _, cx| {
            for path in paths.paths() {
                this.open_file(path.clone(), cx);
            }
        }));
        if let Some(welcome) = &self.welcome {
            root = root.child(
                div()
                    .id("welcome-layer")
                    .absolute()
                    .top_0()
                    .right_0()
                    .bottom_0()
                    .left_0()
                    .occlude()
                    .child(welcome.clone()),
            );
        }
        if let Some(migration) = &self.migration {
            root = root.child(
                div()
                    .id("migration-layer")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .child(migration.clone()),
            );
        }
        root = root.children(self.output_error_layer(cx));
        root = root.children(self.toast_layer(cx));

        // First-run macOS permission onboarding is the final, topmost layer:
        // it explains a missing TCC grant and never blocks preview startup.
        if let Some(overlay) = self.permissions_overlay(cx) {
            root = root.child(overlay);
        }

        framed("RevoStream", self.theme, root, window, cx, close)
    }
}

/// Registers the bundled UI font (Space Grotesk) with the text system so
/// the shell can set `font_family` like the Svelte build did.
fn register_ui_fonts(cx: &mut App) {
    let fonts: Vec<std::borrow::Cow<'static, [u8]>> = crate::assets::EmbeddedAssets
        .list("fonts")
        .unwrap_or_default()
        .into_iter()
        .filter_map(|path| crate::assets::EmbeddedAssets.load(&path).ok().flatten())
        .collect();
    if !fonts.is_empty() {
        if let Err(error) = cx.text_system().add_fonts(fonts) {
            eprintln!("failed to register bundled fonts: {error}");
        }
    }
}

pub fn run_native_app() {
    use crate::services::instance;
    let files = instance::files(std::env::args_os().skip(1));
    if !files.is_empty() && instance::hand_over(&files) {
        return;
    }
    let inbox = instance::Inbox::listen();
    let opened = inbox.sender.clone();
    crate::services::hotkeys::introduce();
    let application = Application::new().with_assets(crate::assets::EmbeddedAssets);
    application.on_open_urls(move |urls| {
        let _ = opened.send(urls.iter().map(|url| instance::from_url(url)).collect());
    });
    #[cfg(target_os = "linux")]
    set_window_icon();
    application.run(move |cx: &mut App| {
        register_ui_fonts(cx);
        let bounds = Bounds::centered(None, size(px(1280.), px(720.)), cx);
        let window = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(1080.), px(600.))),
                    // Name the window like the Svelte build did; gpui 0.2.2
                    // has no window-icon API, so the mark.svg brand lives in
                    // the header and the desktop entry supplies the icon.
                    titlebar: Some(TitlebarOptions {
                        title: Some("RevoStream".into()),
                        ..TitlebarOptions::default()
                    }),
                    app_id: Some(app_id().into()),
                    focus: true,
                    ..WindowOptions::default()
                },
                |window, cx| {
                    let workspace = cx.new(Workspace::new);
                    let weak = workspace.downgrade();
                    let keys = weak.clone();
                    let main = window.window_handle();
                    cx.intercept_keystrokes(move |event, window, cx| {
                        let in_main = window.window_handle() == main;
                        let taken = keys.update(cx, |workspace, cx| {
                            workspace.shortcut_key(&event.keystroke, cx)
                                || (in_main && workspace.fixed_key(&event.keystroke, cx))
                        });
                        if matches!(taken, Ok(true)) {
                            cx.stop_propagation();
                        }
                    })
                    .detach();
                    window.on_window_should_close(cx, move |window, cx| {
                        let keep = weak
                            .read_with(cx, |workspace, _| workspace.keep_open(window))
                            .unwrap_or(false);
                        !keep
                    });
                    workspace.update(cx, |workspace, cx| {
                        for file in files {
                            workspace.open_file(file, cx);
                        }
                    });
                    workspace
                },
            )
            .expect("failed to open RevoStream native window");
        cx.spawn(async move |cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(200))
                .await;
            let requests = inbox.requests();
            if requests.is_empty() {
                continue;
            }
            let updated = window.update(cx, |workspace, window, cx| {
                for file in requests.into_iter().flatten() {
                    workspace.open_file(file, cx);
                }
                window.activate_window();
            });
            if updated.is_err() {
                return;
            }
        })
        .detach();
        cx.activate(true);
    });
}

#[cfg(test)]
mod tests;
