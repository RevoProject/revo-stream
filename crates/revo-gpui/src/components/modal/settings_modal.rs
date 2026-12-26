//! Functional native Settings modal (Svelte SettingsModal parity, GPUI
//! layout): a vertical section rail with icons on the left, section content
//! on the right, and the Output sub-tabs (Streaming / Recording / Audio) at
//! the top of the content area. Fields are backed by the flat `AppSettings`
//! keys where they exist and by the `ui_profile` document (string map) for
//! the streaming/recording/audio/accessibility options, so everything
//! persists through the existing Save pipeline.

use gpui::{
    div, prelude::*, px, Bounds, ClipboardItem, Context, Entity, EventEmitter, FocusHandle,
    Focusable, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, PathPromptOptions, Pixels,
    Render, ScrollHandle, SharedString, Subscription, Window,
};
use revo_core::settings::BROWSER_ACCELERATION_KEY;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use crate::{
    components::editable_text::{
        caret_index_at_x, render_caret_value, CaretSession, EditModifiers,
    },
    components::modal::settings_state::{
        default_choice, is_inactive, OutputTab, SettingsDraft, SettingsEvent, SettingsSection,
        TextField, ValidationIssue, ENCODER_PREFERENCES, PREVIEW_QUALITIES,
    },
    components::modal::shortcut_capture_modal::{
        ShortcutCaptureEvent, ShortcutCaptureModal, SHORTCUTS,
    },
    components::modal_shell::{
        action_button, close_x_button, modal_shell_with_body, prompt_layer, switch, ButtonKind,
        ModalConfig, ModalSize,
    },
    components::popup,
    components::scroll_area::{ScrollArea, ScrollBar},
    theme::RevoTheme,
};

/// Sections with their rail icons (Svelte settings parity: icons next to the
/// section names).
const SECTION_LABELS: [(SettingsSection, &str, &str); 9] = [
    (SettingsSection::General, "General", "settings"),
    (SettingsSection::Look, "Look", "layers"),
    (SettingsSection::Broadcast, "Broadcast", "media"),
    (SettingsSection::Output, "Output", "record"),
    (SettingsSection::Audio, "Audio", "volume"),
    (SettingsSection::Video, "Video", "video"),
    (SettingsSection::Shortcuts, "Shortcuts", "sliders"),
    (SettingsSection::Accessibility, "Accessibility", "user"),
    (SettingsSection::Other, "Other", "file-text"),
];

/// Rail label for one section, also used by the validation summary.
fn section_label(section: SettingsSection) -> &'static str {
    SECTION_LABELS
        .iter()
        .find(|(candidate, _, _)| *candidate == section)
        .map(|(_, label, _)| *label)
        .unwrap_or("Settings")
}

/// Streaming encoder profiles (Svelte parity).
const H264_PROFILES: [&str; 3] = ["baseline", "main", "high"];
/// Rate control options (CBR/VBR/CQP).
const RATE_CONTROLS: [&str; 3] = ["CBR", "VBR", "CQP"];
/// x264 CPU presets, fastest first (higher preset = lower CPU load).
const CPU_PRESETS: [&str; 6] = [
    "ultrafast",
    "superfast",
    "veryfast",
    "faster",
    "fast",
    "medium",
];
/// x264 tuning profiles.
const TUNES: [&str; 3] = ["none", "zerolatency", "film"];
/// Recording container formats (libobs-provided set, common values).
const RECORD_FORMATS: [&str; 4] = ["mp4", "mkv", "mov", "flv"];
/// Per-channel audio bitrates (kbps).
const AUDIO_BITRATES: [&str; 5] = ["128", "160", "192", "256", "320"];
/// Sample rates.
const SAMPLE_RATES: [&str; 2] = ["44100", "48000"];
/// Channel layouts.
const CHANNEL_LAYOUTS: [&str; 2] = ["Mono", "Stereo"];
/// Common FPS values (Svelte parity).
const COMMON_FPS: [&str; 8] = ["10", "20", "24", "29.97", "30", "48", "59.94", "60"];
/// FPS type modes.
const FPS_TYPES: [&str; 3] = ["Common", "Integer", "Fractional"];
/// Downscale filters.
const DOWNSCALE_FILTERS: [&str; 3] = ["Bilinear", "Area", "Lanczos"];
/// UI scale percentages.
const UI_SCALES: [&str; 5] = ["90", "100", "110", "125", "150"];
/// Font size options.
const FONT_SIZES: [&str; 4] = ["Small", "Default", "Large", "Extra large"];
/// Font families.
const FONT_FAMILIES: [&str; 4] = ["Default", "Sans-serif", "Serif", "Monospace"];
/// Color vision modes.
const COLOR_VISION_MODES: [&str; 4] = ["None", "Protanopia", "Deuteranopia", "Tritanopia"];
/// Planner undo/redo limits (1..=50 per the Svelte spec).
const PLANNER_UNDO_LIMITS: [&str; 5] = ["1", "5", "10", "25", "50"];
/// Broadcast service presets (services.json supplies the full list in the
/// Svelte build; the native shell ships the common ones).
const BROADCAST_SERVICES: [(&str, &str); 4] = [
    ("Twitch", "rtmp://live.twitch.tv/live"),
    ("YouTube", "rtmp://a.rtmp.youtube.com/live2"),
    ("Facebook", "rtmps://live-api-s.facebook.com:441/rtmp"),
    ("Custom", ""),
];

/// Icon of a broadcast service in the color of its brand, if it has one.
fn service_icon(service: &str) -> (&'static str, Option<u32>) {
    match service {
        "Twitch" => ("twitch", Some(0x9146ff)),
        "YouTube" => ("youtube", Some(0xff0000)),
        "Facebook" => ("facebook", Some(0x1877f2)),
        _ => ("settings", None),
    }
}

/// The service an address belongs to; an unknown one is "Custom".
fn service_of(url: &str) -> &'static str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let host = rest.split(['/', ':']).next().unwrap_or_default().trim();
    let below = |domain: &str| {
        host.strip_suffix(domain)
            .is_some_and(|left| left.is_empty() || left.ends_with('.'))
    };
    [
        ("Twitch", "twitch.tv"),
        ("YouTube", "youtube.com"),
        ("Facebook", "facebook.com"),
    ]
    .into_iter()
    .find(|(_, domain)| below(domain))
    .map_or("Custom", |(name, _)| name)
}

/// Bitrate and name keys of the recorded audio channels.
const AUDIO_CHANNEL_KEYS: [(&str, &str); 5] = [
    ("audio_channel_1_bitrate", "audio_channel_1_name"),
    ("audio_channel_2_bitrate", "audio_channel_2_name"),
    ("audio_channel_3_bitrate", "audio_channel_3_name"),
    ("audio_channel_4_bitrate", "audio_channel_4_name"),
    ("audio_channel_5_bitrate", "audio_channel_5_name"),
];

const OUTPUT_TABS: [(OutputTab, &str); 3] = [
    (OutputTab::Streaming, "Streaming"),
    (OutputTab::Recording, "Recording"),
    (OutputTab::Audio, "Audio"),
];

/// Languages with their translation completion (plan §11.1): only English
/// ships strings for now, so the rest advertise `(0%)` until i18n lands.
const LANGUAGE_VALUES: [&str; 4] = ["English", "Polski", "Deutsch", "Español"];
const LANGUAGE_LABELS: [&str; 4] = [
    "English (100%)",
    "Polski (0%)",
    "Deutsch (0%)",
    "Español (0%)",
];

/// Where a popup writes its choice: an `ui_profile` key or a typed draft
/// field (e.g. the base-resolution `TextField`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DropdownTarget {
    Profile(&'static str),
    Text(TextField),
}

/// An open select popup: the write target, the anchor position (window
/// coordinates) and the (stored value, displayed label) pairs. Static rows
/// use value == label; engine catalogs and language rows provide their own
/// labels (plan §6–8, §11.1).
#[derive(Clone, Debug)]
struct DropdownState {
    target: DropdownTarget,
    x: f32,
    y: f32,
    options: Vec<(String, String)>,
    /// Keyboard highlight (plan §13.3); separate from the stored value so
    /// Escape leaves the selection untouched.
    active: usize,
    /// Scroll handle for the option list so arrow keys keep the highlighted
    /// row visible.
    scroll: ScrollHandle,
}

impl DropdownState {
    /// Moves the keyboard highlight by `delta` rows, wrapping at both ends the
    /// same way Tab traverses the form.
    fn move_active(&mut self, delta: isize) {
        if self.options.is_empty() {
            self.active = 0;
            return;
        }
        let len = self.options.len() as isize;
        self.active = (self.active as isize + delta).rem_euclid(len) as usize;
        self.scroll.scroll_to_item(self.active);
    }

    fn active_value(&self) -> Option<String> {
        self.options
            .get(self.active)
            .map(|(value, _)| value.clone())
    }
}

/// What it means that GPUI found no usable GPU.
pub const SOFTWARE_RENDERING: &str = "Your graphics card or its driver lacks Vulkan features \
    this window needs, so the processor draws it and the preview shows fewer frames.";

pub struct SettingsModal {
    /// Explained next to the preview quality.
    pub software_rendering: bool,
    pub draft: SettingsDraft,
    pub theme: RevoTheme,
    /// The currently expanded select popup (Svelte `<select>` parity).
    open_dropdown: Option<DropdownState>,
    /// Live OBS status line for the General section (Svelte parity:
    /// Waiting for Connect / Running OBS / OBS stopped).
    pub obs_status: String,
    field_focus: FocusHandle,
    focused_field: Option<TextField>,
    /// Text fields in the order the active section rendered them; Tab and
    /// Shift+Tab walk this list so the order always matches what is visible.
    field_order: Vec<TextField>,
    /// Focuses the form once on first render so keyboard users can start
    /// tabbing without clicking a field first.
    did_initial_focus: bool,
    /// Whether the stream key is revealed (Svelte shows it for 5 s; the
    /// native shell keeps an explicit toggle).
    key_visible: bool,
    /// Engine-published Settings catalog (plan §6–8); `None` falls back to
    /// the static lists/fields.
    pub select_options: Option<revo_core::service::SnapshotSelectOptions>,
    /// Caret/selection session per focused field key (plan §5.1).
    sessions: HashMap<String, CaretSession>,
    /// Per-field bounds probes used for click-to-caret mapping.
    field_bounds: HashMap<String, Rc<RefCell<Option<Bounds<Pixels>>>>>,
    pub themes: Vec<revo_core::models::ThemePackage>,
    /// Nested shortcut-capture dialog (plan §9); rendered above this card.
    shortcut_modal: Option<Entity<ShortcutCaptureModal>>,
    shortcut_subscription: Option<Subscription>,
    /// Whether restoring all defaults waits for confirmation.
    reset_confirm: bool,
    /// Words to search for, and the problems of the draft; both are the same for
    /// every row of a frame.
    filter: Vec<String>,
    issues: Vec<ValidationIssue>,
    /// Looks at the paths before they are saved.
    path_check: Option<gpui::Task<()>>,
    /// Rows the search has left over in the section being built.
    hits: Cell<usize>,
    content_scroll: ScrollHandle,
    /// Whether recording or streaming runs; video settings are fixed then.
    pub output_active: bool,
    /// Dismissal asks before losing a dirty draft (plan §13.2).
    discard_confirm: bool,
    /// An import waiting for the user to agree that it replaces all scenes.
    import_confirm: Option<(TransferIntent, String)>,
}

/// Font size and left padding the settings value boxes render at; caret
/// geometry must be measured with the same numbers.
const FIELD_FONT_PX: f32 = 13.;
const FIELD_PAD_PX: f32 = 8.;

impl EventEmitter<SettingsEvent> for SettingsModal {}

impl Focusable for SettingsModal {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.field_focus.clone()
    }
}

impl SettingsModal {
    pub fn new(
        settings: revo_core::models::AppSettings,
        theme: RevoTheme,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::with_status(settings, "Waiting for Connect".into(), theme, cx)
    }

    pub fn with_status(
        settings: revo_core::models::AppSettings,
        obs_status: String,
        theme: RevoTheme,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            draft: SettingsDraft::load(settings),
            software_rendering: false,
            theme,
            open_dropdown: None,
            obs_status,
            field_focus: cx.focus_handle(),
            focused_field: None,
            field_order: Vec::new(),
            did_initial_focus: false,
            key_visible: false,
            select_options: None,
            sessions: HashMap::new(),
            field_bounds: HashMap::new(),
            themes: Vec::new(),
            shortcut_modal: None,
            shortcut_subscription: None,
            reset_confirm: false,
            filter: Vec::new(),
            issues: Vec::new(),
            path_check: None,
            hits: Cell::new(0),
            content_scroll: ScrollHandle::new(),
            output_active: false,
            discard_confirm: false,
            import_confirm: None,
        }
    }

    /// Pushes the engine catalog (or clears it). The workspace calls this on
    /// open and on every snapshot apply so an open modal upgrades its
    /// dropdowns the moment OBS reports its modules (plan §6–8).
    pub fn set_select_options(
        &mut self,
        options: Option<revo_core::service::SnapshotSelectOptions>,
        cx: &mut Context<Self>,
    ) {
        if self.select_options != options {
            self.select_options = options;
            cx.notify();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn field_row(
        &mut self,
        window: &mut Window,
        label: &str,
        value: &str,
        field: TextField,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        self.field_row_with(window, label, value, field, None, cx)
    }

    /// A field for a path, with a button beside it that asks for one.
    fn path_row(
        &mut self,
        window: &mut Window,
        label: &str,
        value: &str,
        field: TextField,
        browse: fn(&mut Self, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let id = SharedString::from(format!("settings-browse-{}", self.field_id(field)));
        let button = action_button(id, "Browse…", ButtonKind::Plain, true, self.theme)
            .on_click(cx.listener(move |this, _, _, cx| browse(this, cx)))
            .into_any_element();
        self.field_row_with(window, label, value, field, Some(button), cx)
    }

    fn field_row_with(
        &mut self,
        window: &mut Window,
        label: &str,
        value: &str,
        field: TextField,
        button: Option<gpui::AnyElement>,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        if field != TextField::Search {
            if self.hides(label) {
                return div().hidden();
            }
            self.field_order.push(field);
        }
        let issue = self
            .issues
            .iter()
            .find(|issue| issue.field == Some(field))
            .map(|issue| issue.message.clone());
        let inactive = matches!(field, TextField::ProfileKey(key) if is_inactive(key));
        let focused = self.focused_field == Some(field);
        let id = self.field_id(field);
        if focused {
            // Keep the live draft value in the session (external edits such
            // as Reset defaults win; the caret is clamped, never dropped).
            let mut session = self
                .sessions
                .remove(&id)
                .unwrap_or_else(|| CaretSession::new(value.to_owned()));
            session.sync_value(value.to_owned());
            self.sessions.insert(id.clone(), session);
        }
        let bounds_cell = self
            .field_bounds
            .entry(id.clone())
            .or_insert_with(|| Rc::new(RefCell::new(None)))
            .clone();
        let value_box = div()
            .id(SharedString::from(format!(
                "settings-field-{}",
                self.field_id(field)
            )))
            .cursor_text()
            .w_full()
            .px_2()
            .py_1()
            .rounded_md()
            .relative()
            .track_focus(&self.field_focus)
            .border_1()
            .border_color(if issue.is_some() {
                self.theme.danger
            } else if focused {
                self.theme.accent_line()
            } else {
                self.theme.border_strong
            })
            .bg(self.theme.surface_elevated)
            .text_size(crate::theme::text_px(FIELD_FONT_PX))
            .text_color(if value.is_empty() {
                self.theme.text_muted
            } else {
                self.theme.text
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    let was_focused = this.focused_field == Some(field);
                    this.focused_field = Some(field);
                    this.field_focus.focus(window);
                    let id = this.field_id(field);
                    let draft_value = this.draft.field_text(field);
                    let mut session = this
                        .sessions
                        .remove(&id)
                        .unwrap_or_else(|| CaretSession::new(draft_value.clone()));
                    session.sync_value(draft_value.clone());
                    if !was_focused && session.cursor > session.len() {
                        session.cursor = session.len();
                    }
                    // Browser-like click: 1 = caret/drag, 2 = word, 3 = all; Shift extends.
                    let bounds = this.field_bounds.get(&id).and_then(|c| *c.borrow());
                    let origin_x = bounds
                        .map(|b| f32::from(b.origin.x))
                        .unwrap_or(f32::MIN / 4.);
                    let local_x = f32::from(event.position.x) - origin_x - FIELD_PAD_PX;
                    let index =
                        caret_index_at_x(window, &session.value, local_x.max(0.), FIELD_FONT_PX);
                    let clicks = event.click_count;
                    let shift = event.modifiers.shift;
                    if shift && clicks <= 1 {
                        let anchor = session.anchor.unwrap_or(session.cursor);
                        session.anchor = Some(anchor);
                        session.cursor = index;
                    } else {
                        match clicks {
                            2 => {
                                let (s, e) = crate::components::editable_text::word_bounds(
                                    &session.value,
                                    index,
                                );
                                session.anchor = Some(s);
                                session.cursor = e;
                            }
                            3.. => {
                                session.anchor = Some(0);
                                session.cursor = session.len();
                            }
                            _ => {
                                session.anchor = None;
                                session.cursor = index;
                            }
                        }
                    }
                    this.sessions.insert(id, session);
                    cx.notify();
                }),
            )
            .on_mouse_move(
                cx.listener(move |this, event: &gpui::MouseMoveEvent, window, cx| {
                    if !event.pressed_button.is_some_and(|b| b == MouseButton::Left) {
                        return;
                    }
                    if this.focused_field != Some(field) {
                        return;
                    }
                    let id = this.field_id(field);
                    let bounds = this.field_bounds.get(&id).and_then(|c| *c.borrow());
                    let Some(bounds) = bounds else { return };
                    let local_x =
                        f32::from(event.position.x) - f32::from(bounds.origin.x) - FIELD_PAD_PX;
                    let mut session = match this.sessions.remove(&id) {
                        Some(s) => s,
                        None => return,
                    };
                    let index =
                        caret_index_at_x(window, &session.value, local_x.max(0.), FIELD_FONT_PX);
                    if session.anchor.is_none() {
                        session.anchor = Some(session.cursor);
                    }
                    session.cursor = index;
                    this.sessions.insert(id, session);
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    let id = this.field_id(field);
                    if let Some(session) = this.sessions.get_mut(&id) {
                        if session.selection_chars().is_none() {
                            session.anchor = None;
                        }
                    }
                    cx.notify();
                }),
            );
        let value_box = if focused {
            let session = self.sessions.get(&id).cloned().unwrap_or_default();
            let selection_bg = gpui::Rgba {
                a: 0.3,
                ..self.theme.accent
            };
            value_box.child(render_caret_value(
                window,
                &session,
                FIELD_FONT_PX,
                self.theme.text,
                self.theme.accent,
                selection_bg,
            ))
        } else if field == TextField::StreamKey && !self.key_visible {
            // Masked display only: the editing session always holds the real
            // key value.
            value_box.child(SharedString::from(if value.is_empty() {
                "Not set"
            } else {
                "••••••••••••"
            }))
        } else {
            value_box.child(if value.is_empty() {
                SharedString::from(match field {
                    TextField::Search => "Search settings (Ctrl+F)",
                    TextField::ImportExportPath => "/path/to/collection.json",
                    _ => "…",
                })
            } else {
                SharedString::from(value.to_owned())
            })
        };
        div()
            .relative()
            .flex()
            .flex_col()
            .gap_1()
            .when(!label.is_empty(), |row| {
                row.min_h(px(50.)).child(self.row_label(
                    label,
                    inactive,
                    self.theme.text_secondary,
                    13.,
                ))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        value_box.flex_1().min_w_0().child(
                            // Bounds probe: records where the value box actually painted
                            // so the next click can map pointer-x to a caret index.
                            gpui::canvas(
                                move |bounds, _, _| *bounds_cell.borrow_mut() = Some(bounds),
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .inset_0(),
                        ),
                    )
                    .children(button),
            )
            .children(issue.map(|message| {
                div()
                    .text_color(self.theme.danger)
                    .text_size(crate::theme::text_px(11.))
                    .child(message)
            }))
    }

    /// Whether the search leaves this row out. Counts the ones it keeps.
    fn hides(&self, words: &str) -> bool {
        if self.filter.is_empty() {
            return false;
        }
        let words = words.to_lowercase();
        let hidden = !self.filter.iter().all(|part| words.contains(part.as_str()));
        if !hidden {
            self.hits.set(self.hits.get() + 1);
        }
        hidden
    }

    /// As [`Self::hides`], without counting: spares building what stays hidden.
    fn filtered_out(&self, label: &str) -> bool {
        if self.filter.is_empty() {
            return false;
        }
        let label = label.to_lowercase();
        !self.filter.iter().all(|part| label.contains(part.as_str()))
    }

    fn searching(&self) -> bool {
        !self.filter.is_empty()
    }

    /// Content that is no plain row; the words are what the search looks at.
    fn extra(&self, words: &str, content: impl IntoElement) -> gpui::Div {
        // Without words it only explains other rows.
        if self.searching() && (words.is_empty() || self.hides(words)) {
            return div().hidden();
        }
        div().child(content)
    }

    fn row_label(&self, label: &str, inactive: bool, color: gpui::Rgba, size: f32) -> gpui::Div {
        div()
            .flex()
            .items_center()
            .gap_2()
            .text_color(if inactive {
                self.theme.text_muted
            } else {
                color
            })
            .text_size(crate::theme::text_px(size))
            .child(label.to_string())
            .when(inactive, |row| {
                row.child(
                    div()
                        .px_1()
                        .rounded_sm()
                        .border_1()
                        .border_color(self.theme.border)
                        .text_size(crate::theme::text_px(10.))
                        .child("no effect yet"),
                )
            })
    }

    /// Stable element id for one field slot.
    fn field_id(&self, field: TextField) -> String {
        match field {
            TextField::StreamUrl => "stream-url".into(),
            TextField::StreamKey => "stream-key".into(),
            TextField::RecordPath => "record-path".into(),
            TextField::SceneResolution => "scene-resolution".into(),
            TextField::ObsPluginsPath => "obs-plugins-path".into(),
            TextField::ObsWebsocketPassword => "obs-websocket-password".into(),
            TextField::ActiveProfile => "active-profile".into(),
            TextField::RootDir => "root-dir".into(),
            TextField::ImportExportPath => "import-export-path".into(),
            TextField::Search => "search".into(),
            TextField::PreviewQuality => "preview-quality".into(),
            TextField::EncoderPreference => "encoder-preference".into(),
            TextField::ProfileKey(key) => format!("profile-{key}"),
        }
    }

    /// Moves text-field focus one step forward (Tab) or backward (Shift+Tab)
    /// through the fields of the active section. The visible order comes from
    /// `field_order`, which `section_body` rebuilds every render.
    fn cycle_field_focus(&mut self, backwards: bool) {
        let current = self.focused_field.and_then(|field| {
            self.field_order
                .iter()
                .position(|candidate| *candidate == field)
        });
        let Some(index) =
            crate::components::focus_nav::cycle_index(self.field_order.len(), current, backwards)
        else {
            self.focused_field = None;
            return;
        };
        let field = self.field_order[index];
        self.focused_field = Some(field);
        // Seed a caret session from the draft so the first keystroke after
        // tabbing edits the live value instead of an empty buffer.
        let id = self.field_id(field);
        let value = self.draft.field_text(field);
        let mut session = self
            .sessions
            .remove(&id)
            .unwrap_or_else(|| CaretSession::new(value.clone()));
        session.sync_value(value);
        self.sessions.insert(id, session);
    }

    fn toggle_row(
        &self,
        label: &str,
        enabled: bool,
        id: impl Into<SharedString>,
        toggle: impl Fn(&mut SettingsDraft) + Copy + 'static,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let id = id.into();
        if self.hides(label) {
            return div().id(id).hidden();
        }
        let inactive = is_inactive(id.strip_prefix("ptoggle-").unwrap_or(&id));
        // The whole row is the target, not just the small switch.
        div()
            .id(id)
            .cursor_pointer()
            .flex()
            .flex_row()
            .justify_between()
            .items_center()
            .min_h(px(30.))
            .rounded_md()
            .hover(|row| row.bg(self.theme.surface_elevated))
            .child(self.row_label(label, inactive, self.theme.text, 14.))
            .child(switch(enabled, self.theme))
            .on_click(cx.listener(move |this, _, _, cx| {
                toggle(&mut this.draft);
                cx.notify();
            }))
    }

    /// `ui_profile`-backed boolean row.
    fn profile_toggle_row(
        &self,
        label: &str,
        key: &'static str,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let enabled = revo_core::settings::ui_profile_flag(self.draft.settings(), key);
        self.toggle_row(
            label,
            enabled,
            format!("ptoggle-{key}"),
            move |draft| draft.toggle_profile(key),
            cx,
        )
    }

    /// The shared value box + popup opener used by every select row. The
    /// popup opens only from the box itself (the label is not a click trap,
    /// plan §3.2) and carries the full (value, label) option list.
    fn dropdown_box(
        &self,
        label: &str,
        id_key: &str,
        display: String,
        target: DropdownTarget,
        options: Vec<(String, String)>,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        if self.hides(label) {
            return div().hidden();
        }
        div()
            .flex()
            .flex_row()
            .justify_between()
            .items_center()
            .min_h(px(32.))
            .child(self.row_label(
                label,
                matches!(target, DropdownTarget::Profile(key) if is_inactive(key)),
                self.theme.text,
                14.,
            ))
            .child(
                div()
                    .id(SharedString::from(id_key.to_string()))
                    .cursor_pointer()
                    .flex_none()
                    .max_w(px(380.))
                    .px_3()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(self.theme.border_strong)
                    .bg(self.theme.surface_active)
                    .text_color(self.theme.text)
                    .text_size(crate::theme::text_px(13.))
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .min_w_0()
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(SharedString::from(display)),
                    )
                    .child(crate::components::icon::icon(
                        self.theme.text_muted,
                        "chevron-down",
                        12.,
                    ))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            // Keys go to the form focus handle; take it on
                            // open so Escape/arrows reach the popup handler.
                            this.field_focus.focus(window);
                            let current = this.target_value(target);
                            let active = options
                                .iter()
                                .position(|(value, _)| value.eq_ignore_ascii_case(&current))
                                .unwrap_or(0);
                            let scroll = ScrollHandle::new();
                            scroll.scroll_to_item(active);
                            this.open_dropdown = Some(DropdownState {
                                target,
                                x: f32::from(event.position.x),
                                y: f32::from(event.position.y),
                                options: options.clone(),
                                active,
                                scroll,
                            });
                            cx.notify();
                        }),
                    ),
            )
    }

    fn target_value(&self, target: DropdownTarget) -> String {
        match target {
            DropdownTarget::Profile(key) => {
                let value = self.draft.profile_value(key);
                if value.is_empty() {
                    default_choice(key).to_string()
                } else {
                    value
                }
            }
            DropdownTarget::Text(field) => self.draft.field_text(field),
        }
    }

    fn write_target(&mut self, target: DropdownTarget, value: String) {
        match target {
            DropdownTarget::Profile(key) => self.draft.set_profile_value(key, value),
            DropdownTarget::Text(field) => self.draft.set_field_text(field, value),
        }
    }

    /// Routes one key-down to the open select popup (plan §13.3). Returns
    /// `true` when the popup consumed the key; Tab closes the popup but falls
    /// through to normal form traversal.
    fn handle_dropdown_key(&mut self, keystroke: &gpui::Keystroke, cx: &mut Context<Self>) -> bool {
        if self.open_dropdown.is_none() {
            return false;
        }
        // Leave modified chords to the rest of the form.
        if keystroke.modifiers.control || keystroke.modifiers.alt || keystroke.modifiers.platform {
            return false;
        }
        match keystroke.key.as_str() {
            "escape" => {
                self.open_dropdown = None;
                cx.notify();
                true
            }
            "tab" => {
                // Closing is enough; the caller then performs the usual
                // Tab/Shift+Tab field traversal.
                self.open_dropdown = None;
                cx.notify();
                false
            }
            "up" | "down" | "home" | "end" => {
                let Some(state) = self.open_dropdown.as_mut() else {
                    return false;
                };
                match keystroke.key.as_str() {
                    "up" => state.move_active(-1),
                    "down" => state.move_active(1),
                    "home" => {
                        state.active = 0;
                        state.scroll.scroll_to_item(0);
                    }
                    _ => {
                        let last = state.options.len().saturating_sub(1);
                        state.active = last;
                        state.scroll.scroll_to_item(last);
                    }
                }
                cx.notify();
                true
            }
            "enter" => {
                let picked = self
                    .open_dropdown
                    .as_ref()
                    .and_then(|state| state.active_value().map(|value| (state.target, value)));
                self.open_dropdown = None;
                if let Some((target, value)) = picked {
                    self.write_target(target, value);
                }
                cx.notify();
                true
            }
            _ => false,
        }
    }

    /// Select row for a typed setting.
    fn choice_row(
        &self,
        label: &str,
        field: TextField,
        choices: &[(&str, &str)],
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        if self.filtered_out(label) {
            return div().hidden();
        }
        let current = self.draft.field_text(field);
        let pairs: Vec<(String, String)> = choices
            .iter()
            .map(|(value, label)| (value.to_string(), label.to_string()))
            .collect();
        let display = pairs
            .iter()
            .find(|(value, _)| *value == current)
            .map_or_else(|| current.clone(), |(_, label)| label.clone());
        let id = format!("choice-{}", self.field_id(field));
        self.dropdown_box(label, &id, display, DropdownTarget::Text(field), pairs, cx)
    }

    /// Select row backed by a `ui_profile` key with a static value list.
    fn dropdown_row(
        &self,
        label: &str,
        key: &'static str,
        options: &'static [&'static str],
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        if self.filtered_out(label) {
            return div().hidden();
        }
        let pairs: Vec<(String, String)> = options
            .iter()
            .map(|value| (value.to_string(), value.to_string()))
            .collect();
        self.dropdown_row_owned(label, key, pairs, cx)
    }

    /// Select row backed by a `ui_profile` key with (value, label) pairs
    /// from the engine catalog (plan §6–8) or language completion labels.
    fn dropdown_row_owned(
        &self,
        label: &str,
        key: &'static str,
        pairs: Vec<(String, String)>,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let current = self.target_value(DropdownTarget::Profile(key));
        let display = pairs
            .iter()
            .find(|(value, _)| value.eq_ignore_ascii_case(&current))
            .map(|(_, label)| label.clone())
            .or_else(|| (!current.is_empty()).then(|| current.clone()))
            .or_else(|| pairs.first().map(|(_, label)| label.clone()))
            .unwrap_or_default();
        self.dropdown_box(
            label,
            &format!("pdropdown-{key}"),
            display,
            DropdownTarget::Profile(key),
            pairs,
            cx,
        )
    }

    /// The expanded select popup; rendered inside the modal shell so window
    /// coordinates line up.
    fn dropdown_popup(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let state = self.open_dropdown.clone()?;
        let selected = {
            let current = self.target_value(state.target);
            if current.is_empty() {
                state
                    .options
                    .first()
                    .map(|(value, _)| value.clone())
                    .unwrap_or_default()
            } else {
                current
            }
        };
        let mut popup = div()
            .id("settings-dropdown-popup")
            .flex()
            .flex_col()
            .w(px(240.))
            .p_1()
            .gap_y(px(1.0))
            // Long option lists (profiles, encoders, services) stay
            // reachable with a visible scrollbar instead of overflowing.
            .max_h(px(260.))
            .overflow_y_scroll()
            .track_scroll(&state.scroll)
            .pr(px(14.))
            .bg(self.theme.surface_elevated)
            .border_1()
            .border_color(self.theme.border_strong)
            .rounded_md()
            .shadow_md()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.stop_propagation()),
            );
        for (index, (value, label)) in state.options.iter().enumerate() {
            let selected_row = value.eq_ignore_ascii_case(&selected);
            let active_row = index == state.active;
            let click_value = value.clone();
            let click_target = state.target;
            popup = popup.child(
                div()
                    .id(SharedString::from(format!(
                        "settings-dropdown-option-{index}"
                    )))
                    .cursor_pointer()
                    .h(px(28.))
                    .flex_none()
                    .px_2()
                    .flex()
                    .items_center()
                    .justify_between()
                    .rounded_sm()
                    // The keyboard highlight uses the same accent surface as
                    // the saved value; the check mark still distinguishes the
                    // current choice while arrows preview another row.
                    .bg(if active_row {
                        self.theme.surface_selected
                    } else {
                        self.theme.surface_elevated
                    })
                    .hover(|style| style.bg(self.theme.surface_active))
                    .text_color(if active_row || selected_row {
                        self.theme.text_strong
                    } else {
                        self.theme.text
                    })
                    .text_size(crate::theme::text_px(13.))
                    .child(SharedString::from(label.clone()))
                    .when(selected_row, |row| {
                        row.child(
                            div()
                                .text_color(self.theme.text_muted)
                                .text_size(crate::theme::text_px(11.))
                                .child("✓"),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.write_target(click_target, click_value.clone());
                        this.open_dropdown = None;
                        cx.notify();
                    })),
            );
        }
        Some(
            div()
                .absolute()
                .size_full()
                .top_0()
                .left_0()
                .child(
                    div()
                        .id("settings-dropdown-backdrop")
                        .absolute()
                        .size_full()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.open_dropdown = None;
                                cx.notify();
                            }),
                        ),
                )
                .child(popup::menu_at(
                    (state.x - 40., state.y + 16.),
                    div().relative().child(popup).child(ScrollBar::new(
                        "settings-dropdown-bar",
                        self.theme,
                        &state.scroll,
                    )),
                ))
                .into_any_element(),
        )
    }

    /// Select row whose stored value differs from the displayed label
    /// (languages show their translation completion next to the name).
    fn dropdown_row_pairs(
        &self,
        label: &str,
        key: &'static str,
        options: &'static [&'static str],
        labels: &'static [&'static str],
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        if self.filtered_out(label) {
            return div().hidden();
        }
        let pairs: Vec<(String, String)> = options
            .iter()
            .zip(labels.iter())
            .map(|(value, label)| (value.to_string(), label.to_string()))
            .collect();
        self.dropdown_row_owned(label, key, pairs, cx)
    }

    /// Engine-catalog pairs for one option list; empty when the engine has
    /// not published `select_options` yet.
    fn catalog_options(
        &self,
        pick: impl Fn(
            &revo_core::service::SnapshotSelectOptions,
        ) -> &[revo_core::service::SnapshotOption],
    ) -> Vec<(String, String)> {
        let Some(options) = self.select_options.as_ref() else {
            return Vec::new();
        };
        pick(options)
            .iter()
            .map(|option| (option.value.clone(), option.label.clone()))
            .collect()
    }

    /// List of devices with a first entry for "none" or "default". A stored
    /// device that is not plugged in stays selectable.
    fn device_row(
        &self,
        label: &str,
        key: &'static str,
        pick: impl Fn(
            &revo_core::service::SnapshotSelectOptions,
        ) -> &[revo_core::service::SnapshotOption],
        first: (&str, &str),
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        if self.filtered_out(label) {
            return div().hidden();
        }
        let mut pairs = vec![(first.0.to_string(), first.1.to_string())];
        pairs.extend(self.catalog_options(pick));
        let current = self.target_value(DropdownTarget::Profile(key));
        if !pairs
            .iter()
            .any(|(value, _)| value.eq_ignore_ascii_case(&current))
        {
            pairs.push((current.clone(), format!("{current} (not found)")));
        }
        self.dropdown_row_owned(label, key, pairs, cx)
    }

    /// Catalog dropdown; falls back to the static list when the engine has
    /// not published this catalog yet.
    fn option_row(
        &mut self,
        label: &str,
        key: &'static str,
        pick: impl Fn(
            &revo_core::service::SnapshotSelectOptions,
        ) -> &[revo_core::service::SnapshotOption],
        fallback: &'static [&'static str],
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        if self.filtered_out(label) {
            return div().hidden();
        }
        let pairs = self.catalog_options(pick);
        if pairs.is_empty() {
            self.dropdown_row(label, key, fallback, cx)
        } else {
            self.dropdown_row_owned(label, key, pairs, cx)
        }
    }

    /// Base/output resolution dropdown from the catalog (or the shared
    /// planner presets), always keeping the current custom value visible
    /// (plan §8.1). `field` is the write target for the typed base row; the
    /// output row passes `None` and writes the profile key.
    fn resolution_row(
        &mut self,
        label: &str,
        field: Option<TextField>,
        key: &'static str,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        if self.filtered_out(label) {
            return div().hidden();
        }
        let mut pairs = self.catalog_options(|options| &options.video_resolutions);
        if pairs.is_empty() {
            pairs = revo_core::planner::resolution_preset_options();
        }
        if let Some(field) = field {
            let current = self.draft.field_text(field);
            if !current.is_empty() && !pairs.iter().any(|(value, _)| *value == current) {
                pairs.insert(0, (current.clone(), format!("Custom ({current})")));
            }
            let display = pairs
                .iter()
                .find(|(value, _)| *value == current)
                .map(|(_, label)| label.clone())
                .unwrap_or_else(|| current.clone());
            let id_key = format!("fdropdown-{}", self.field_id(field));
            return self.dropdown_box(
                label,
                &id_key,
                display,
                DropdownTarget::Text(field),
                pairs,
                cx,
            );
        }
        let current = self.draft.profile_value(key);
        if !current.is_empty() && !pairs.iter().any(|(value, _)| *value == current) {
            pairs.insert(0, (current.clone(), format!("Custom ({current})")));
        }
        self.dropdown_row_owned(label, key, pairs, cx)
    }

    /// `ui_profile`-backed text row.
    fn profile_field_row(
        &mut self,
        window: &mut Window,
        label: &str,
        key: &'static str,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        if self.filtered_out(label) {
            return div().hidden();
        }
        let value = self.draft.profile_value(key);
        self.field_row(window, label, &value, TextField::ProfileKey(key), cx)
    }

    /// Opens the nested key-capture dialog for one shortcut row (plan §9).
    /// Accept writes the pending combination into the draft; the normal
    /// Settings Save then persists it through `SaveSettings`.
    fn open_shortcut_capture(&mut self, action_key: &'static str, cx: &mut Context<Self>) {
        let existing = SHORTCUTS
            .iter()
            .map(|(label, key)| (*label, *key, self.draft.profile_value(key)))
            .collect();
        let theme = self.theme;
        self.open_dropdown = None;
        // Replacing the handle detaches the previous dialog's subscription.
        self.shortcut_subscription = None;
        let entity = cx.new(|cx| ShortcutCaptureModal::new(action_key, theme, existing, cx));
        self.shortcut_subscription =
            Some(cx.subscribe(&entity, |this, _, event, cx| match event {
                ShortcutCaptureEvent::Accepted { key, combo } => {
                    let cleared = combo.is_empty();
                    this.draft.set_profile_value(key, combo.clone());
                    this.draft.notice = Some(if cleared {
                        "Shortcut cleared — Save to persist.".into()
                    } else {
                        format!("Shortcut {combo} captured — Save to persist.")
                    });
                    this.shortcut_modal = None;
                    cx.notify();
                }
                ShortcutCaptureEvent::Cancelled => {
                    this.shortcut_modal = None;
                    cx.notify();
                }
            }));
        self.shortcut_modal = Some(entity);
        cx.notify();
    }

    /// One shortcut row: action label, current combination, capture (`…`) and
    /// clear (`×`) controls. The combination is not directly editable; it can
    /// only come from the capture dialog.
    fn shortcut_row(
        &mut self,
        label: &'static str,
        key: &'static str,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        if self.hides(label) {
            return div().hidden();
        }
        let value = self.draft.profile_value(key);
        let is_set = !value.trim().is_empty();
        let display = if is_set {
            SharedString::from(value)
        } else {
            SharedString::from("Not set")
        };
        div()
            .flex()
            .flex_row()
            .justify_between()
            .items_center()
            .gap_2()
            .min_h(px(34.))
            .child(
                div()
                    .text_color(self.theme.text)
                    .text_size(crate::theme::text_px(14.))
                    .child(label),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .id(SharedString::from(format!("shortcut-value-{key}")))
                            .cursor_pointer()
                            .min_w(px(126.))
                            .px_3()
                            .py_1()
                            .rounded_md()
                            .border_1()
                            .border_color(self.theme.border_strong)
                            .bg(self.theme.surface_elevated)
                            .text_color(if is_set {
                                self.theme.text
                            } else {
                                self.theme.text_muted
                            })
                            .text_size(crate::theme::text_px(12.))
                            .child(display)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_shortcut_capture(key, cx);
                            })),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("shortcut-capture-{key}")))
                            .cursor_pointer()
                            .px_3()
                            .py_1()
                            .rounded_md()
                            .border_1()
                            .border_color(self.theme.border)
                            .bg(self.theme.surface_active)
                            .text_color(self.theme.text)
                            .text_size(crate::theme::text_px(12.))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_shortcut_capture(key, cx);
                            }))
                            .child("…"),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("shortcut-clear-{key}")))
                            .cursor_pointer()
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .text_color(if is_set {
                                self.theme.text_muted
                            } else {
                                self.theme.border_strong
                            })
                            .text_size(crate::theme::text_px(13.))
                            .child("×")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.draft.set_profile_value(key, String::new());
                                cx.notify();
                            })),
                    ),
            )
    }

    /// Every style there is, with its colors, and the way to install more.
    fn theme_gallery(&self, cx: &mut Context<Self>) -> gpui::Div {
        use crate::themes::{look, BUILT_IN, STYLE_PREFIX};
        let mut styles = vec![
            ("future".to_string(), "RevoFuture".to_string(), None),
            ("classic".to_string(), "RevoClassic".to_string(), None),
        ];
        for (id, name, _) in BUILT_IN {
            if !self.themes.iter().any(|theme| theme.id == id) {
                styles.push((format!("{STYLE_PREFIX}{id}"), name.to_string(), None));
            }
        }
        for theme in &self.themes {
            styles.push((
                format!("{STYLE_PREFIX}{}", theme.id),
                theme.name.clone(),
                Some(theme.id.clone()),
            ));
        }
        let chosen = self.draft.profile_value("interface_style");
        let known = styles.iter().any(|(style, _, _)| *style == chosen);
        let chosen = if known { chosen.as_str() } else { "future" };
        let mut gallery = div().flex().flex_wrap().gap_2();
        for (style, name, installed) in styles {
            let active = style == chosen;
            let colors = look(&style, &self.themes);
            let palette = colors.theme;
            let swatch = |color| div().h_full().flex_1().bg(color);
            let mut card = div()
                .id(SharedString::from(format!("look-style-{style}")))
                .relative()
                .flex()
                .flex_col()
                .w(px(146.))
                .cursor_pointer()
                .rounded_md()
                .overflow_hidden()
                .border_2()
                .border_color(if active {
                    self.theme.chosen_mark()
                } else {
                    self.theme.border
                })
                .child(
                    div()
                        .flex()
                        .h(px(40.))
                        .bg(palette.background)
                        .child(swatch(palette.background))
                        .child(swatch(palette.surface_elevated))
                        .child(swatch(palette.accent))
                        .child(swatch(palette.success))
                        .child(swatch(palette.danger)),
                )
                .child(
                    div()
                        .px_2()
                        .py_1()
                        .bg(palette.surface)
                        .text_color(palette.text)
                        .text_size(crate::theme::text_px(11.5))
                        .truncate()
                        .child(name),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.draft
                        .set_profile_value("interface_style", style.clone());
                    this.draft.notice = Some("Style applies when the settings are saved".into());
                    cx.notify();
                }));
            if let Some(id) = installed {
                let danger = palette.danger;
                card = card.child(
                    div()
                        .id(SharedString::from(format!("look-remove-{id}")))
                        .absolute()
                        .top_1()
                        .right_1()
                        .px_1()
                        .rounded_sm()
                        .bg(palette.surface)
                        .text_color(palette.text_muted)
                        .text_size(crate::theme::text_px(11.))
                        .hover(move |style| style.text_color(danger))
                        .child("✕")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.themes.retain(|theme| theme.id != id);
                            cx.emit(SettingsEvent::RemoveTheme(id.clone()));
                            cx.notify();
                        })),
                );
            }
            gallery = gallery.child(card);
        }
        div().flex().flex_col().gap_2().child(gallery).child(
            div().flex().child(
                action_button(
                    "look-import-theme",
                    "Install .revotheme…",
                    ButtonKind::Plain,
                    true,
                    self.theme,
                )
                .on_click(cx.listener(|_, _, _, cx| {
                    let receiver = cx.prompt_for_paths(PathPromptOptions {
                        files: true,
                        directories: false,
                        multiple: false,
                        prompt: Some("Theme file (.revotheme)".into()),
                    });
                    cx.spawn(async move |modal, cx| {
                        let picked = receiver.await.ok().and_then(|result| result.ok().flatten());
                        let Some(path) = picked.and_then(|paths| paths.into_iter().next()) else {
                            return;
                        };
                        let path = path.to_string_lossy().into_owned();
                        let _ = modal.update(cx, |_, cx| {
                            cx.emit(SettingsEvent::ImportTheme { path });
                        });
                    })
                    .detach();
                })),
            ),
        )
    }

    /// Saves the selected theme to a file, to be changed or given away.
    fn extract_theme(&mut self, cx: &mut Context<Self>) {
        let style = self.draft.profile_value("interface_style");
        let (name, css) = crate::themes::source(&style, &self.themes);
        let folder = std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_default();
        let file = format!("{}.revotheme", name.to_lowercase().replace(' ', "-"));
        let receiver = cx.prompt_for_new_path(&folder, Some(&file));
        cx.spawn(async move |modal, cx| {
            let notice = match receiver.await {
                Ok(Ok(Some(path))) => {
                    let path = path.with_extension("revotheme");
                    let target = path.clone();
                    let written = cx
                        .background_executor()
                        .spawn(async move { crate::themes::write(&target, &name, &css) })
                        .await;
                    match written {
                        Ok(()) => format!("Theme saved as {}", path.display()),
                        Err(error) => error,
                    }
                }
                Ok(Err(error)) => format!("No file dialog is available: {error}"),
                // Cancelled.
                _ => return,
            };
            let _ = modal.update(cx, |modal, cx| {
                modal.draft.notice = Some(notice);
                cx.notify();
            });
        })
        .detach();
    }

    /// A theme was installed while this is open.
    pub fn theme_installed(&mut self, id: &str) {
        let style = format!("{}{id}", crate::themes::STYLE_PREFIX);
        self.draft.set_profile_value("interface_style", style);
        self.draft.notice = Some("Theme installed; it applies when the settings are saved".into());
    }

    /// Section heading inside the content area.
    fn group_label(&self, label: &str) -> gpui::Div {
        // Results are listed by section; a group may have none.
        if self.searching() {
            return div().hidden();
        }
        div()
            .pt_2()
            .text_color(self.theme.text_strong)
            .text_size(crate::theme::text_px(14.))
            .child(label.to_string())
    }

    /// Starts a scene transfer for a concrete path. Imports ask first.
    fn begin_transfer(&mut self, intent: TransferIntent, path: String, cx: &mut Context<Self>) {
        match intent {
            TransferIntent::ImportRevo | TransferIntent::ImportObs => {
                self.import_confirm = Some((intent, path));
            }
            TransferIntent::ExportRevo | TransferIntent::ExportObs => {
                self.emit_transfer(intent, path, cx);
            }
        }
        cx.notify();
    }

    fn emit_transfer(&mut self, intent: TransferIntent, path: String, cx: &mut Context<Self>) {
        let event = match intent {
            TransferIntent::ExportRevo => SettingsEvent::ExportRevoSceneCollection { path },
            TransferIntent::ImportRevo => SettingsEvent::ImportRevoSceneCollection { path },
            TransferIntent::ExportObs => SettingsEvent::ExportObsSceneCollection { path },
            TransferIntent::ImportObs => SettingsEvent::ImportObsSceneCollection { path },
        };
        cx.emit(event);
    }

    /// Transfer button press: typed path wins; otherwise the native file
    /// dialog opens ("Save as…" for exports, picker for imports), exactly
    /// the browser-download behavior of plan §3.1. The picked path also
    /// lands in the path box so the next press reuses it.
    fn run_transfer(&mut self, intent: TransferIntent, cx: &mut Context<Self>) {
        let typed = self.draft.import_export_path.trim().to_owned();
        if !typed.is_empty() {
            self.begin_transfer(intent, typed, cx);
            return;
        }
        let suggested: &'static str = match intent {
            TransferIntent::ExportRevo | TransferIntent::ImportRevo => "revo-scenes.json",
            TransferIntent::ExportObs | TransferIntent::ImportObs => "obs-scenes.json",
        };
        let starting_dir =
            std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("/"));
        let result = if matches!(
            intent,
            TransferIntent::ExportRevo | TransferIntent::ExportObs
        ) {
            let receiver = cx.prompt_for_new_path(&starting_dir, Some(suggested));
            cx.spawn(async move |modal, cx| {
                let path = receiver.await.ok().and_then(|r| r.ok().flatten());
                let Some(path) = path else { return };
                let _ = modal.update(cx, move |this, cx| {
                    this.draft.import_export_path = path.to_string_lossy().into_owned();
                    this.begin_transfer(intent, this.draft.import_export_path.clone(), cx);
                });
            })
        } else {
            let receiver = cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("Scene collection file".into()),
            });
            cx.spawn(async move |modal, cx| {
                let picked = receiver
                    .await
                    .ok()
                    .and_then(|r| r.ok().flatten())
                    .and_then(|paths| paths.into_iter().next());
                let Some(path) = picked else { return };
                let _ = modal.update(cx, move |this, cx| {
                    this.draft.import_export_path = path.to_string_lossy().into_owned();
                    this.begin_transfer(intent, this.draft.import_export_path.clone(), cx);
                });
            })
        };
        result.detach();
    }

    /// Chooses the folder recordings go to, keeping the file name.
    fn browse_record_path(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Recording folder".into()),
        });
        cx.spawn(async move |modal, cx| {
            let picked = receiver
                .await
                .ok()
                .and_then(|r| r.ok().flatten())
                .and_then(|paths| paths.into_iter().next());
            let Some(folder) = picked else { return };
            let _ = modal.update(cx, move |this, cx| {
                let current = this.draft.settings().record_path.clone();
                let name = std::path::Path::new(current.trim())
                    .file_name()
                    .filter(|_| !current.trim().ends_with(['/', '\\']))
                    .map(|name| name.to_owned())
                    .unwrap_or_else(|| "record.mkv".into());
                let path = folder.join(name).to_string_lossy().into_owned();
                this.draft.set_field_text(TextField::RecordPath, path);
                cx.notify();
            });
        })
        .detach();
    }

    /// Plain "pick an existing collection file" for the path box.
    fn browse_collection_path(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Scene collection file".into()),
        });
        cx.spawn(async move |modal, cx| {
            let picked = receiver
                .await
                .ok()
                .and_then(|r| r.ok().flatten())
                .and_then(|paths| paths.into_iter().next());
            let Some(path) = picked else { return };
            let _ = modal.update(cx, move |this, cx| {
                this.draft.import_export_path = path.to_string_lossy().into_owned();
                cx.notify();
            });
        })
        .detach();
    }
    fn section_body(
        &mut self,
        section: SettingsSection,
        tab: OutputTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let searching = self.searching();
        let mut body = div().flex().flex_col().gap_2();
        match section {
            SettingsSection::General => {
                body = body
                    .child(self.group_label("Import / Export"))
                    .child(self.path_row(
                        window,
                        "Scene collection file",
                        &self.draft.import_export_path.clone(),
                        TextField::ImportExportPath,
                        Self::browse_collection_path,
                        cx,
                    ))
                    .child(
                        self.extra(
                            "RevoStream OBS import export scenes",
                            div()
                                .flex()
                                .flex_row()
                                .gap_2()
                                .child(
                                    div()
                                        .id("general-export-revo")
                                        .cursor_pointer()
                                        .px_3()
                                        .py_2()
                                        .rounded_md()
                                        .border_1()
                                        .border_color(self.theme.border)
                                        .bg(self.theme.surface_active)
                                        .text_color(self.theme.text)
                                        .text_size(crate::theme::text_px(11.))
                                        .child("RevoStream — Export scenes")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.run_transfer(TransferIntent::ExportRevo, cx);
                                        })),
                                )
                                .child(
                                    div()
                                        .id("general-import-revo")
                                        .cursor_pointer()
                                        .px_3()
                                        .py_2()
                                        .rounded_md()
                                        .border_1()
                                        .border_color(self.theme.border)
                                        .bg(self.theme.surface_active)
                                        .text_color(self.theme.text)
                                        .text_size(crate::theme::text_px(11.))
                                        .child("RevoStream — Import scenes")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.run_transfer(TransferIntent::ImportRevo, cx);
                                        })),
                                )
                                .child(
                                    div()
                                        .id("general-export-obs")
                                        .cursor_pointer()
                                        .px_3()
                                        .py_2()
                                        .rounded_md()
                                        .border_1()
                                        .border_color(self.theme.border)
                                        .bg(self.theme.surface_active)
                                        .text_color(self.theme.text)
                                        .text_size(crate::theme::text_px(11.))
                                        .child("OBS Studio — Export as OBS scenes")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.run_transfer(TransferIntent::ExportObs, cx);
                                        })),
                                )
                                .child(
                                    div()
                                        .id("general-import-obs")
                                        .cursor_pointer()
                                        .px_3()
                                        .py_2()
                                        .rounded_md()
                                        .border_1()
                                        .border_color(self.theme.border)
                                        .bg(self.theme.surface_active)
                                        .text_color(self.theme.text)
                                        .text_size(crate::theme::text_px(11.))
                                        .child("OBS Studio — Import scenes")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.run_transfer(TransferIntent::ImportObs, cx);
                                        })),
                                ),
                        ),
                    )
                    .child(self.group_label("Confirmation alerts"))
                    .child(self.profile_toggle_row(
                        "Show dialog when starting stream",
                        "confirm_start_stream",
                        cx,
                    ))
                    .child(self.profile_toggle_row(
                        "Show dialog when stopping stream",
                        "confirm_stop_stream",
                        cx,
                    ))
                    .child(self.profile_toggle_row(
                        "Show dialog when starting recording",
                        "confirm_start_record",
                        cx,
                    ))
                    .child(self.profile_toggle_row(
                        "Show dialog when stopping recording",
                        "confirm_stop_record",
                        cx,
                    ))
                    .child(self.group_label("Other functions"))
                    .child(self.toggle_row(
                        "Keep running in the system tray when closed",
                        self.draft.bool_value(|s| s.minimize_to_tray),
                        "toggle-minimize-tray",
                        SettingsDraft::toggle_minimize_to_tray,
                        cx,
                    ))
                    .child(self.profile_toggle_row(
                        "Record automatically while streaming",
                        "auto_record_on_stream",
                        cx,
                    ))
                    .child(self.profile_toggle_row(
                        // Plan §15.4: workspace gates RemoveScene/RemoveSource.
                        "Confirm before deleting scenes and sources",
                        "confirm_delete",
                        cx,
                    ))
                    .child(self.dropdown_row(
                        "Graphic planner undo/redo actions",
                        "planner_undo_limit",
                        &PLANNER_UNDO_LIMITS,
                        cx,
                    ))
                    .child(self.group_label("Older version"))
                    .child(
                        self.extra(
                            "Migrate data from an older version",
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_3()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(crate::theme::text_px(12.))
                                        .child("Load its settings, scenes, and passwords"),
                                )
                                .child(
                                    action_button(
                                        "general-migrate",
                                        "Migrate data…",
                                        ButtonKind::Plain,
                                        true,
                                        self.theme,
                                    )
                                    .on_click(cx.listener(
                                        |_, _, _, cx| cx.emit(SettingsEvent::MigrateData),
                                    )),
                                ),
                        ),
                    )
                    .child(
                        self.extra(
                            "",
                            div()
                                .text_color(self.theme.text_muted)
                                .text_size(crate::theme::text_px(11.))
                                .child(SharedString::from(format!("OBS: {}", self.obs_status))),
                        ),
                    );
            }
            SettingsSection::Output => match tab {
                OutputTab::Streaming => {
                    body = body
                        .child(self.group_label("Basic settings"))
                        .child(self.device_row(
                            "Audio encoder",
                            "streaming_audio_encoder",
                            |options| &options.streaming_audio_encoders,
                            ("auto", "Automatic (AAC)"),
                            cx,
                        ))
                        .child(self.device_row(
                            "Video encoder",
                            "streaming_video_encoder",
                            |options| &options.streaming_video_encoders,
                            ("auto", "Automatic (see Other)"),
                            cx,
                        ))
                        .child(self.profile_field_row(
                            window,
                            "Bitrate (kbps)",
                            "streaming_bitrate",
                            cx,
                        ))
                        .child(self.profile_field_row(
                            window,
                            "Keyframe interval (s)",
                            "streaming_keyframe_interval",
                            cx,
                        ))
                        .child(self.dropdown_row(
                            "Profile",
                            "streaming_profile",
                            &H264_PROFILES,
                            cx,
                        ))
                        .child(self.profile_toggle_row(
                            "Advanced options",
                            "streaming_advanced",
                            cx,
                        ));
                    if searching
                        || self
                            .draft
                            .profile_value("streaming_advanced")
                            .eq_ignore_ascii_case("true")
                    {
                        body = body
                            .child(self.group_label("Advanced encoder settings"))
                            .child(self.dropdown_row(
                                "Rate Control",
                                "streaming_rate_control",
                                &RATE_CONTROLS,
                                cx,
                            ))
                            .child(self.dropdown_row(
                                "CPU Usage Preset",
                                "streaming_cpu_preset",
                                &CPU_PRESETS,
                                cx,
                            ))
                            .child(self.dropdown_row("Tune", "streaming_tune", &TUNES, cx))
                            .child(self.profile_field_row(
                                window,
                                "Extra Options",
                                "streaming_extra_options",
                                cx,
                            ));
                    }
                }
                OutputTab::Recording => {
                    body = body
                        .child(self.profile_toggle_row(
                            "Record to filename without spaces",
                            "record_no_spaces",
                            cx,
                        ))
                        .child(self.path_row(
                            window,
                            "Recording path",
                            &self.draft.settings().record_path.clone(),
                            TextField::RecordPath,
                            Self::browse_record_path,
                            cx,
                        ))
                        .child(self.device_row(
                            "Recording format",
                            "record_format",
                            |options| &options.recording_formats,
                            ("auto", "As in the path"),
                            cx,
                        ))
                        .child(self.profile_field_row(
                            window,
                            "Video bitrate (kbps, empty: as the stream)",
                            "record_custom_video_bitrate",
                            cx,
                        ))
                        .child(self.profile_field_row(
                            window,
                            "Audio bitrate (kbps, empty: as the stream)",
                            "record_custom_audio_bitrate",
                            cx,
                        ))
                        .child(self.profile_toggle_row("Split into files", "record_split", cx));
                    if searching
                        || self
                            .draft
                            .profile_value("record_split")
                            .eq_ignore_ascii_case("true")
                    {
                        body = body
                            .child(self.profile_field_row(
                                window,
                                "Split every (minutes, empty: no limit)",
                                "record_split_minutes",
                                cx,
                            ))
                            .child(self.profile_field_row(
                                window,
                                "Split at size (MB, empty: no limit)",
                                "record_split_mb",
                                cx,
                            ));
                    }
                    body = body
                        .child(self.group_label("Replay buffer"))
                        .child(self.profile_field_row(
                            window,
                            "Replay length (seconds, empty: 30)",
                            "replay_seconds",
                            cx,
                        ))
                        .child(self.profile_field_row(
                            window,
                            "Replay memory limit (MB, empty: 512)",
                            "replay_max_mb",
                            cx,
                        ))
                        .child(self.profile_toggle_row(
                            "Keep replays automatically while streaming",
                            "replay_on_stream",
                            cx,
                        ))
                        .child(self.profile_toggle_row("Advanced", "record_advanced", cx));
                    if searching
                        || self
                            .draft
                            .profile_value("record_advanced")
                            .eq_ignore_ascii_case("true")
                    {
                        body = body
                            .child(self.group_label("Advanced encoder settings"))
                            .child(self.device_row(
                                "Video Encoder",
                                "record_video_encoder",
                                |options| &options.recording_video_encoders,
                                ("auto", "As the stream"),
                                cx,
                            ))
                            .child(self.device_row(
                                "Audio Encoder",
                                "record_audio_encoder",
                                |options| &options.recording_audio_encoders,
                                ("auto", "As the stream"),
                                cx,
                            ))
                            .child(self.profile_field_row(
                                window,
                                "Custom muxer Settings",
                                "record_muxer_settings",
                                cx,
                            ));
                    }
                    body = body.child(self.profile_toggle_row(
                        "Custom Output",
                        "record_custom_output",
                        cx,
                    ));
                    if searching
                        || self
                            .draft
                            .profile_value("record_custom_output")
                            .eq_ignore_ascii_case("true")
                    {
                        body = body
                            .child(self.group_label("Custom Output"))
                            .child(self.dropdown_row(
                                "Type Output",
                                "record_custom_type",
                                &["file", "url"],
                                cx,
                            ))
                            .child(self.profile_field_row(window, "Path", "record_custom_path", cx))
                            .child(self.dropdown_row(
                                "Container",
                                "record_custom_container",
                                &RECORD_FORMATS,
                                cx,
                            ))
                            .child(self.profile_field_row(
                                window,
                                "Video encoder",
                                "record_custom_video_encoder",
                                cx,
                            ))
                            .child(self.profile_field_row(
                                window,
                                "Video encoder settings",
                                "record_custom_video_settings",
                                cx,
                            ))
                            .child(self.profile_field_row(
                                window,
                                "Audio encoder",
                                "record_custom_audio_encoder",
                                cx,
                            ))
                            .child(self.profile_field_row(
                                window,
                                "Audio encoder settings",
                                "record_custom_audio_settings",
                                cx,
                            ));
                    }
                }
                OutputTab::Audio => {
                    body = body.child(self.extra("", div().text_color(self.theme.text_muted).text_size(crate::theme::text_px(11.)).child("Track 1 is streamed and always recorded. Tracks 2 to 5 are recorded when they have a name.")));
                    for (channel, (bitrate, name)) in (1..).zip(AUDIO_CHANNEL_KEYS) {
                        body = body
                            .child(self.group_label(&format!("Channel {channel}")))
                            .child(self.dropdown_row(
                                &format!("Channel {channel} audio bitrate"),
                                bitrate,
                                &AUDIO_BITRATES,
                                cx,
                            ))
                            .child(self.profile_field_row(
                                window,
                                &format!("Channel {channel} name"),
                                name,
                                cx,
                            ));
                    }
                }
            },
            SettingsSection::Broadcast => {
                let chosen = service_of(&self.draft.settings().stream_url);
                body = body.child(self.group_label("Autocomplete services")).child(
                    self.extra(
                        "service twitch youtube facebook custom",
                        div().flex().flex_row().flex_wrap().gap_2().children(
                            BROADCAST_SERVICES
                                .iter()
                                .map(|(name, url)| {
                                    let (name, url) = (*name, (*url).to_string());
                                    let (icon, brand) = service_icon(name);
                                    let color = brand.map_or(self.theme.text, gpui::rgb);
                                    div()
                                        .id(SharedString::from(format!("broadcast-service-{name}")))
                                        .cursor_pointer()
                                        .px_3()
                                        .py_2()
                                        .rounded_md()
                                        .border_1()
                                        .border_color(match name == chosen {
                                            true => self.theme.text_strong,
                                            false => self.theme.border,
                                        })
                                        .bg(self.theme.surface_active)
                                        .text_color(self.theme.text)
                                        .text_size(crate::theme::text_px(11.))
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(crate::components::icon::icon(color, icon, 14.))
                                        .child(name)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.draft
                                                .set_field_text(TextField::StreamUrl, url.clone());
                                            this.draft.notice =
                                                Some("Service URL set — review the key".into());
                                            cx.notify();
                                        }))
                                })
                                .collect::<Vec<_>>(),
                        ),
                    ),
                );
                body = body
                    .child(
                        self.extra(
                            "",
                            div()
                                .text_color(self.theme.text_muted)
                                .text_size(crate::theme::text_px(10.))
                                .child("Protocols: RTMP · RTMPS · SRT · WHIP".to_string()),
                        ),
                    )
                    .child(self.field_row(
                        window,
                        "Stream URL",
                        &self.draft.settings().stream_url.clone(),
                        TextField::StreamUrl,
                        cx,
                    ));
                let key_row = div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .flex_1()
                    .min_w_0()
                    // The key box stretches to touch the visibility button
                    // (plan §5.2): flex column around the field row.
                    .child(div().flex_1().min_w_0().child(self.field_row(
                        window,
                        "Stream key",
                        &self.draft.settings().stream_key.clone(),
                        TextField::StreamKey,
                        cx,
                    )));
                body = body.child(
                    self.extra(
                        "key show hide stream",
                        div()
                            .flex()
                            .flex_row()
                            .items_end()
                            // 15px between the field and the Hide/Show button.
                            .gap(px(15.))
                            .child(key_row)
                            .child(
                                div()
                                    .id("broadcast-show-key")
                                    .cursor_pointer()
                                    .px_3()
                                    .py_2()
                                    .rounded_md()
                                    .bg(self.theme.surface_active)
                                    .text_color(self.theme.text)
                                    .text_size(crate::theme::text_px(11.))
                                    .child(if self.key_visible {
                                        "Hide key"
                                    } else {
                                        "Show key"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.key_visible = !this.key_visible;
                                        cx.notify();
                                    })),
                            ),
                    ),
                );
            }
            SettingsSection::Audio => {
                body = body
                    .child(self.group_label("Basic"))
                    .child(self.option_row(
                        "Sample Rate (after restart)",
                        "audio_sample_rate",
                        |options| &options.audio_sample_rates,
                        &SAMPLE_RATES,
                        cx,
                    ))
                    .child(self.option_row(
                        "Channels (after restart)",
                        "audio_channels",
                        |options| &options.audio_channels,
                        &CHANNEL_LAYOUTS,
                        cx,
                    ))
                    .child(self.group_label("Global Audio Devices"))
.child(self.extra("", div().text_color(self.theme.text_muted).text_size(crate::theme::text_px(11.)).child("Recorded and streamed in every scene. Nothing is captured while a device is disabled.")))
                    .child(self.device_row("Desktop Audio", "audio_desktop_device", |options| &options.audio_output_devices, ("disabled", "Disabled"), cx))
                    .child(self.device_row("Mic Audio", "audio_mic_device", |options| &options.audio_input_devices, ("disabled", "Disabled"), cx))
                    .child(self.group_label("Monitoring device"))
                    .child(self.device_row("Monitor device", "audio_monitor_device", |options| &options.audio_output_devices, ("default", "Default"), cx))
                    .child(self.profile_toggle_row(
                        "Low latency mode, for NDI outputs (after restart)",
                        "audio_low_latency",
                        cx,
                    ));
            }
            SettingsSection::Video => {
                if self.output_active {
                    body = body.child(
                        self.extra(
                            "",
                            div()
                                .text_color(self.theme.warning)
                                .text_size(crate::theme::text_px(12.))
                                .child(
                                "Recording or streaming is running. Video changes are saved, but \
 take effect the next time you save with nothing running.",
                            ),
                        ),
                    );
                }
                body = body
                    .child(self.group_label("Basic"))
                    .child(self.resolution_row(
                        "Base (Canvas) Resolution",
                        Some(TextField::SceneResolution),
                        "video_base_resolution",
                        cx,
                    ))
                    .child(self.resolution_row(
                        "Output (Scaled) Resolution",
                        None,
                        "video_output_resolution",
                        cx,
                    ))
                    .child(self.option_row(
                        "Downscale Filter",
                        "video_downscale_filter",
                        |options| &options.video_downscale_filters,
                        &DOWNSCALE_FILTERS,
                        cx,
                    ));
                // Plan §8.2: only the fields belonging to the selected FPS
                // type are shown (Svelte `v-if` parity).
                let fps_type = self.draft.profile_value("video_fps_type");
                body = body.child(self.group_label("FPS")).child(self.dropdown_row(
                    "FPS Type",
                    "video_fps_type",
                    &FPS_TYPES,
                    cx,
                ));
                match fps_type.as_str() {
                    "Integer" => {
                        body = body.child(self.profile_field_row(
                            window,
                            "Integer FPS value",
                            "video_fps_integer",
                            cx,
                        ));
                    }
                    "Fractional" => {
                        body = body
                            .child(self.profile_field_row(
                                window,
                                "Fractional numerator",
                                "video_fps_fraction_numerator",
                                cx,
                            ))
                            .child(self.profile_field_row(
                                window,
                                "Fractional denominator",
                                "video_fps_fraction_denominator",
                                cx,
                            ));
                    }
                    _ => {
                        body = body
                            .child(self.option_row(
                                "Common FPS Values",
                                "video_fps_common",
                                |options| &options.video_common_fps,
                                &COMMON_FPS,
                                cx,
                            ))
                            .child(self.profile_field_row(
                                window,
                                "Custom FPS value",
                                "video_fps_custom",
                                cx,
                            ));
                    }
                }
            }
            SettingsSection::Look => {
                let festive = !self
                    .draft
                    .profile_value(crate::festive::PROFILE_KEY)
                    .eq_ignore_ascii_case("false");
                body = body
                    .child(self.group_label("Interface style"))
                    .child(self.toggle_row(
                        "Christmas look from 24 December to 6 January, over the style below",
                        festive,
                        "toggle-festive-look",
                        move |draft| {
                            let next = (!festive).to_string();
                            draft.set_profile_value(crate::festive::PROFILE_KEY, next);
                        },
                        cx,
                    ))
                    .child(self.extra(
                        "style theme revoclassic revofuture look revotheme color palette",
                        self.theme_gallery(cx),
                    ))
                    .child(self.group_label("Theme extraction"))
                    .child(
                        self.extra(
                            "extract export theme revotheme",
                            div()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(
                                    div().flex().child(
                                        action_button(
                                            "look-extract-theme",
                                            "Extract the selected theme…",
                                            ButtonKind::Plain,
                                            true,
                                            self.theme,
                                        )
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.extract_theme(cx);
                                            }),
                                        ),
                                    ),
                                )
                                .child(
                                    div()
                                        .text_color(self.theme.text_muted)
                                        .text_size(crate::theme::text_px(11.))
                                        .child(
                                            "Saves a .revotheme file. It is a ZIP archive: edit \
                                             the colors in theme.css and install it again.",
                                        ),
                                ),
                        ),
                    );
            }
            SettingsSection::Shortcuts => {
                body = body.child(
                    self.extra(
                        "",
                        div()
                            .text_color(self.theme.text_muted)
                            .text_size(crate::theme::text_px(10.))
                            .child(if cfg!(target_os = "linux") {
                                "Choose a row to set its keys. They also work while RevoStream is \
                                     in the background. On Wayland the desktop asks for \
                                     permission first, and may keep keys of its own choice."
                            } else {
                                "Choose a row to set its keys. They work while RevoStream \
                                     is in front."
                            }),
                    ),
                );
                body = body.child(
                    self.extra(
                        "push to talk microphone hold",
                        div()
                            .text_color(self.theme.text_muted)
                            .text_size(crate::theme::text_px(10.))
                            .child(
                                "With keys for push to talk, every microphone stays muted \
                                 until you hold them.",
                            ),
                    ),
                );
                for (label, key) in SHORTCUTS {
                    body = body.child(self.shortcut_row(label, key, cx));
                }
            }
            SettingsSection::Accessibility => {
                body = body
                    .child(self.group_label("Visual accessibility"))
                    .child(self.profile_toggle_row(
                        "High contrast mode (WCAG support)",
                        "a11y_high_contrast",
                        cx,
                    ))
                    .child(self.profile_toggle_row(
                        "Reduce motion and transitions",
                        "a11y_reduce_motion",
                        cx,
                    ))
                    .child(self.profile_toggle_row(
                        "Stronger keyboard focus indicators",
                        "a11y_strong_focus",
                        cx,
                    ))
                    .child(self.group_label("Text and interface size"))
                    .child(self.dropdown_row("UI scale (%)", "a11y_ui_scale", &UI_SCALES, cx))
                    .child(self.dropdown_row("Font size", "a11y_font_size", &FONT_SIZES, cx))
                    .child(self.dropdown_row("Font family", "a11y_font_family", &FONT_FAMILIES, cx))
                    .child(self.dropdown_row(
                        "Color vision mode",
                        "a11y_color_vision",
                        &COLOR_VISION_MODES,
                        cx,
                    ));
            }
            SettingsSection::Other => {
                let browser_accelerated = !self
                    .draft
                    .profile_value(BROWSER_ACCELERATION_KEY)
                    .eq_ignore_ascii_case("false");
                body = body
                    .child(self.group_label("Language"))
                    .child(self.dropdown_row_pairs(
                        "Select language",
                        "language",
                        &LANGUAGE_VALUES,
                        &LANGUAGE_LABELS,
                        cx,
                    ))
                    .child(self.group_label("Profile Import / Export"))
                    .child(self.toggle_row(
                        "Include the stream key in exported profiles",
                        self.draft.export_stream_key,
                        "toggle-export-stream-key",
                        SettingsDraft::toggle_export_stream_key,
                        cx,
                    ))
                    .child(
                        self.extra(
                            "profile import export obs",
                            div()
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .gap_2()
                                .child(
                                    div()
                                        .id("other-export-profile")
                                        .cursor_pointer()
                                        .px_3()
                                        .py_2()
                                        .rounded_md()
                                        .border_1()
                                        .border_color(self.theme.border)
                                        .bg(self.theme.surface_active)
                                        .text_color(self.theme.text)
                                        .text_size(crate::theme::text_px(11.))
                                        .child("OBS Studio profile — Export profile")
                                        .on_click(cx.listener(|_, _, _, cx| {
                                            let starting_dir = std::env::current_dir()
                                                .unwrap_or_else(|_| std::path::PathBuf::from("/"));
                                            let receiver = cx.prompt_for_new_path(
                                                &starting_dir,
                                                Some("revo-profile.json"),
                                            );
                                            cx.spawn(async move |modal, cx| {
                                                let path = receiver
                                                    .await
                                                    .ok()
                                                    .and_then(|r| r.ok().flatten());
                                                let Some(path) = path else { return };
                                                let path = path.to_string_lossy().into_owned();
                                                let _ = modal.update(cx, move |modal, cx| {
                                                    let include_stream_key =
                                                        modal.draft.export_stream_key;
                                                    cx.emit(SettingsEvent::ExportProfile {
                                                        path,
                                                        include_stream_key,
                                                    });
                                                });
                                            })
                                            .detach();
                                        })),
                                )
                                .child(
                                    div()
                                        .id("other-import-profile")
                                        .cursor_pointer()
                                        .px_3()
                                        .py_2()
                                        .rounded_md()
                                        .border_1()
                                        .border_color(self.theme.border)
                                        .bg(self.theme.surface_active)
                                        .text_color(self.theme.text)
                                        .text_size(crate::theme::text_px(11.))
                                        .child("Import profile")
                                        .on_click(cx.listener(|_, _, _, cx| {
                                            let receiver = cx.prompt_for_paths(PathPromptOptions {
                                                files: true,
                                                directories: false,
                                                multiple: false,
                                                prompt: Some("OBS profile JSON".into()),
                                            });
                                            cx.spawn(async move |modal, cx| {
                                                let picked = receiver
                                                    .await
                                                    .ok()
                                                    .and_then(|r| r.ok().flatten())
                                                    .and_then(|paths| paths.into_iter().next());
                                                let Some(path) = picked else { return };
                                                let path = path.to_string_lossy().into_owned();
                                                let _ = modal.update(cx, move |_, cx| {
                                                    cx.emit(SettingsEvent::ImportProfile { path });
                                                });
                                            })
                                            .detach();
                                        })),
                                ),
                        ),
                    )
                    .child(self.group_label("Profiles"))
                    .child(self.field_row(
                        window,
                        "Active profile",
                        &self.draft.field_text(TextField::ActiveProfile),
                        TextField::ActiveProfile,
                        cx,
                    ))
                    .child(
                        self.extra(
                            "",
                            div()
                                .text_color(self.theme.text_muted)
                                .text_size(crate::theme::text_px(11.))
                                .child("Profiles persist in data/profiles."),
                        ),
                    )
                    .child(self.group_label("Paths and OBS integration"))
                    .child(self.field_row(
                        window,
                        "Project root (optional)",
                        &self.draft.field_text(TextField::RootDir),
                        TextField::RootDir,
                        cx,
                    ))
                    .child(self.field_row(
                        window,
                        "OBS Plugins path (optional)",
                        &self.draft.field_text(TextField::ObsPluginsPath),
                        TextField::ObsPluginsPath,
                        cx,
                    ))
                    .child(self.toggle_row(
                        "Load obs-vst module (VST 2.x audio filter)",
                        self.draft.bool_value(|s| s.obs_vst_enabled),
                        "toggle-vst",
                        SettingsDraft::toggle_obs_vst,
                        cx,
                    ))
                    .child(self.group_label("Browser sources"))
                    .child(self.toggle_row(
                        "Render pages on the graphics card (after restart)",
                        browser_accelerated,
                        "toggle-browser-acceleration",
                        move |draft| {
                            let next = (!browser_accelerated).to_string();
                            draft.set_profile_value(BROWSER_ACCELERATION_KEY, next);
                        },
                        cx,
                    ))
                    .child(self.group_label("Preview and encoding"))
                    .child(self.choice_row(
                        "Preview quality",
                        TextField::PreviewQuality,
                        &PREVIEW_QUALITIES,
                        cx,
                    ))
                    .when(self.software_rendering, |body| {
                        body.child(
                            self.extra(
                                "",
                                div()
                                    .text_color(self.theme.warning)
                                    .text_size(crate::theme::text_px(11.))
                                    .child(SOFTWARE_RENDERING),
                            ),
                        )
                    })
                    .child(self.choice_row(
                        "Video encoder",
                        TextField::EncoderPreference,
                        &ENCODER_PREFERENCES,
                        cx,
                    ))
                    .child(
                        self.extra(
                            "",
                            div()
                                .text_color(self.theme.text_muted)
                                .text_size(crate::theme::text_px(10.))
                                .child(
                                "nvenc_legacy uses the legacy H.264 NVENC path (Maxwell/Optimus); "
                                    .to_string()
                                    + "falls back to x264 when unavailable.",
                            ),
                        ),
                    )
                    .child(self.toggle_row(
                        "Rescale sources when the canvas resolution changes",
                        self.draft.bool_value(|s| s.autorescale_inputs),
                        "toggle-autorescale",
                        SettingsDraft::toggle_autorescale_inputs,
                        cx,
                    ))
                    .child(self.toggle_row(
                        "Retry the preview automatically",
                        self.draft.bool_value(|s| s.auto_retry_preview),
                        "toggle-auto-retry",
                        SettingsDraft::toggle_auto_retry_preview,
                        cx,
                    ));
            }
        }
        body
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        if !self.draft.is_dirty() || self.path_check.is_some() {
            return;
        }
        // What was wrong with the paths may have been put right outside.
        self.draft.path_issues = None;
        cx.notify();
        if !self.draft.validation_errors().is_empty() {
            return;
        }
        let (settings, saved) = (self.draft.settings().clone(), self.draft.saved().clone());
        self.path_check = Some(cx.spawn(async move |modal, cx| {
            let checked = settings.clone();
            let issues = cx
                .background_executor()
                .spawn(async move { super::settings_state::check_paths(&settings, &saved) })
                .await;
            let _ = modal.update(cx, |this, cx| {
                this.path_check = None;
                this.paths_checked(checked, issues, cx);
            });
        }));
    }

    /// Saves the settings, or goes to the first path that cannot be used.
    fn paths_checked(
        &mut self,
        checked: revo_core::models::AppSettings,
        issues: Vec<ValidationIssue>,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        if *self.draft.settings() != checked {
            // Edited meanwhile.
            return self.confirm(cx);
        }
        let Some(first) = issues.first() else {
            if let Ok(settings) = self.draft.commit() {
                cx.emit(SettingsEvent::Saved(settings));
            }
            return;
        };
        let (section, field) = (first.section, first.field);
        if section == SettingsSection::Output {
            self.draft.output_tab = OutputTab::Recording;
        }
        self.draft.path_issues = Some((checked, issues));
        self.show_section(section, cx);
        self.focused_field = field;
    }

    /// Drops the unsaved edits the prompt asked about.
    fn discard_edits(&mut self, cx: &mut Context<Self>) {
        self.discard_confirm = false;
        self.draft.cancel();
        cx.emit(SettingsEvent::Cancelled);
    }

    fn prompt(&self, cx: &mut Context<Self>) -> Option<gpui::Stateful<gpui::Div>> {
        let theme = self.theme;
        let button = |id: &'static str, label: &'static str, kind| {
            action_button(id, label, kind, true, theme)
        };
        if self.discard_confirm {
            return Some(prompt_layer(
                "settings-discard-layer",
                "Discard unsaved changes?",
                "Your edits in Settings have not been saved.",
                theme,
                [
                    button("settings-keep-editing", "Keep editing", ButtonKind::Plain).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.discard_confirm = false;
                            this.import_confirm = None;
                            cx.notify();
                        }),
                    ),
                    button("settings-discard", "Discard", ButtonKind::Danger)
                        .on_click(cx.listener(|this, _, _, cx| this.discard_edits(cx))),
                ],
            ));
        }
        if self.import_confirm.is_some() {
            return Some(prompt_layer(
                "settings-import-layer",
                "Replace all scenes?",
                "The import takes the place of every scene and source there is now. A copy of \
                 them is kept next to the scene collection as collection.before-import.",
                theme,
                [
                    button("settings-import-cancel", "Cancel", ButtonKind::Plain).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.import_confirm = None;
                            cx.notify();
                        }),
                    ),
                    button("settings-import-confirm", "Replace", ButtonKind::Danger).on_click(
                        cx.listener(|this, _, _, cx| {
                            if let Some((intent, path)) = this.import_confirm.take() {
                                this.emit_transfer(intent, path, cx);
                            }
                            cx.notify();
                        }),
                    ),
                ],
            ));
        }
        self.reset_confirm.then(|| {
            prompt_layer(
                "settings-reset-layer",
                "Reset all settings?",
                "Every section goes back to its defaults, including the stream key and the \
                 paths. Nothing is stored until you save.",
                theme,
                [
                    button("settings-reset-keep", "Cancel", ButtonKind::Plain).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.reset_confirm = false;
                            cx.notify();
                        }),
                    ),
                    button("settings-reset-confirm", "Reset", ButtonKind::Danger).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.reset_confirm = false;
                            this.draft.reset_defaults();
                            this.focused_field = None;
                            cx.notify();
                        }),
                    ),
                ],
            )
        })
    }

    /// Shows a section from its top; ends a search.
    fn show_section(&mut self, section: SettingsSection, cx: &mut Context<Self>) {
        self.draft.select_section(section);
        self.draft.search.clear();
        self.focused_field = None;
        self.open_dropdown = None;
        self.content_scroll.set_offset(Default::default());
        cx.notify();
    }

    fn show_next_section(&mut self, backwards: bool, cx: &mut Context<Self>) {
        let current = SECTION_LABELS
            .iter()
            .position(|(section, _, _)| *section == self.draft.active_section);
        let next =
            crate::components::focus_nav::cycle_index(SECTION_LABELS.len(), current, backwards);
        self.show_section(SECTION_LABELS[next.unwrap_or(0)].0, cx);
    }

    /// Every row that matches the search, under the name of its section.
    fn search_results(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let mut results = div().flex().flex_col().gap_3();
        let mut found = false;
        for (section, label, _) in SECTION_LABELS {
            let tabs: &[(OutputTab, &str)] = if section == SettingsSection::Output {
                &OUTPUT_TABS
            } else {
                &[(OutputTab::Streaming, "")]
            };
            for (tab, tab_label) in tabs {
                self.hits.set(0);
                let body = self.section_body(section, *tab, window, cx);
                if self.hits.get() == 0 {
                    continue;
                }
                found = true;
                let title = match *tab_label {
                    "" => label.to_string(),
                    tab_label => format!("{label} › {tab_label}"),
                };
                results = results
                    .child(
                        div()
                            .text_color(self.theme.text_strong)
                            .text_size(crate::theme::text_px(14.))
                            .child(title),
                    )
                    .child(body);
            }
        }
        if !found {
            results = results.child(
                div()
                    .text_color(self.theme.text_muted)
                    .child(format!("Nothing matches “{}”.", self.draft.search.trim())),
            );
        }
        results
    }

    /// Shared Cancel/Escape path (plan §13.2): a dirty draft asks before its
    /// edits are dropped, a clean one closes immediately.
    fn request_cancel(&mut self, cx: &mut Context<Self>) {
        if self.draft.is_dirty() {
            self.discard_confirm = true;
            cx.notify();
        } else {
            cx.emit(SettingsEvent::Cancelled);
        }
    }
}

impl Render for SettingsModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        // First render takes focus so keyboard users can Tab into the form
        // immediately; later renders leave focus where the user put it.
        if !self.did_initial_focus {
            self.did_initial_focus = true;
            self.field_focus.focus(window);
        }
        // Vertical section rail (Svelte parity: icons above the labels, list
        // runs top to bottom).
        let mut rail = div().flex().flex_col().gap_1().w_full();
        self.field_order.clear();
        // One letter matches nearly everything and says nothing.
        let typed = self.draft.search.trim().to_lowercase();
        self.filter = if typed.chars().count() < 2 {
            Vec::new()
        } else {
            typed.split_whitespace().map(str::to_owned).collect()
        };
        self.issues = self.draft.validation_errors();
        let search = self.draft.search.clone();
        rail = rail.child(div().flex_none().pb_2().child(self.field_row(
            window,
            "",
            &search,
            TextField::Search,
            cx,
        )));
        let issues = self.issues.clone();
        for (section, label, icon) in SECTION_LABELS {
            let active = self.draft.active_section == section && !self.searching();
            let invalid = issues.iter().any(|issue| issue.section == section);
            // Unsaved edits paint a dot next to the section that owns them
            // (plan §13.2).
            let dirty = self.draft.section_dirty(section);
            rail = rail.child(
                div()
                    .id(SharedString::from(format!("settings-section-{label}")))
                    .cursor_pointer()
                    .px_2()
                    .py_1()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .rounded_md()
                    .bg(if active {
                        self.theme.chosen()
                    } else {
                        self.theme.surface
                    })
                    .hover(|row| row.bg(self.theme.surface_elevated))
                    .text_color(if active {
                        self.theme.text_strong
                    } else {
                        self.theme.text_muted
                    })
                    .child(crate::components::icon::icon(
                        if active {
                            self.theme.chosen_mark()
                        } else {
                            self.theme.text_muted
                        },
                        icon,
                        13.,
                    ))
                    .child(SharedString::from(label))
                    .when(invalid, |row| {
                        row.child(div().text_color(self.theme.danger).child("!"))
                    })
                    .when(dirty, |row| {
                        row.child(
                            div()
                                .id(SharedString::from(format!(
                                    "settings-section-dirty-{label}"
                                )))
                                .text_color(self.theme.warning)
                                .child("•"),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.show_section(section, cx);
                    })),
            );
        }

        // Output sub-tabs sit at the top of the content area (Svelte keeps
        // them beside the section names, not at the bottom).
        let mut content = div().flex().flex_col().gap_2().flex_1().min_w_0().h_full();
        if self.draft.active_section == SettingsSection::Output && !self.searching() {
            let mut tabs = div().flex().flex_row().gap_1();
            for (tab, label) in OUTPUT_TABS {
                let active = self.draft.output_tab == tab;
                tabs = tabs.child(
                    div()
                        .id(SharedString::from(format!(
                            "output-tab-{}",
                            label.to_ascii_lowercase()
                        )))
                        .cursor_pointer()
                        .px_3()
                        .py_1()
                        .rounded_md()
                        .bg(if active {
                            self.theme.accent
                        } else {
                            self.theme.surface_active
                        })
                        .text_color(if active {
                            self.theme.on_accent
                        } else {
                            self.theme.text_muted
                        })
                        .text_size(crate::theme::text_px(11.))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.draft.select_output_tab(tab);
                            this.content_scroll.set_offset(Default::default());
                            this.focused_field = None;
                            cx.notify();
                        }))
                        .child(label),
                );
            }
            content = content.child(tabs);
        }
        if let Some(notice) = self.draft.notice.clone() {
            content = content.child(
                div()
                    .text_color(self.theme.warning)
                    .text_size(crate::theme::text_px(11.))
                    .child(SharedString::from(notice)),
            );
        }
        let rows = if self.searching() {
            self.search_results(window, cx)
        } else {
            let (section, tab) = (self.draft.active_section, self.draft.output_tab);
            self.section_body(section, tab, window, cx)
        };
        // Only the rows scroll: sections and tabs stay in reach.
        content = content.child(
            ScrollArea::new("settings-content", self.theme, rows).track(&self.content_scroll),
        );

        let dirty_note = if self.draft.is_dirty() {
            SharedString::from("Unsaved changes")
        } else {
            SharedString::from("No unsaved changes")
        };
        let validation = self.issues.clone();
        let error_count = validation.len();
        let first_issue = validation.first().cloned();
        let error_note = match &first_issue {
            Some(issue) => format!(
                "{} error{} — {}: {}",
                error_count,
                if error_count == 1 { "" } else { "s" },
                section_label(issue.section),
                issue.message
            ),
            None => String::new(),
        };

        let config = ModalConfig::standard("Settings", ModalSize::Workspace).filling();
        let theme = self.theme;
        // Clicking the validation summary jumps to the section that owns the
        // first error (plan §13.1).
        let error_line = div()
            .id("settings-validation-error")
            .text_color(theme.danger)
            .child(SharedString::from(error_note));
        let error_line = match first_issue {
            Some(issue) => {
                let (section, field) = (issue.section, issue.field);
                error_line
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.show_section(section, cx);
                        this.focused_field = field;
                        cx.notify();
                    }))
            }
            None => error_line,
        };
        let footer = div()
            .flex()
            .flex_row()
            .justify_between()
            .items_center()
            .gap_3()
            .p_3()
            .child(
                // A long message must not push the buttons out.
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_color(if self.draft.is_dirty() {
                                theme.warning
                            } else {
                                theme.text_muted
                            })
                            .child(dirty_note),
                    )
                    .child(error_line),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_none()
                    .justify_end()
                    .gap_2()
                    .child(
                        action_button(
                            "settings-reset",
                            "Reset defaults",
                            ButtonKind::Plain,
                            true,
                            theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.reset_confirm = true;
                            cx.notify();
                        })),
                    )
                    .child(
                        action_button("settings-cancel", "Cancel", ButtonKind::Plain, true, theme)
                            .on_click(cx.listener(|this, _, _, cx| this.request_cancel(cx))),
                    )
                    .child(
                        action_button(
                            "settings-save",
                            match self.path_check {
                                Some(_) => "Checking…",
                                None => "Save",
                            },
                            ButtonKind::Primary,
                            self.draft.is_dirty()
                                && self.path_check.is_none()
                                && (error_count == 0 || self.draft.only_path_issues()),
                            theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.confirm(cx))),
                    ),
            )
            .into_any_element();

        // Caret-aware editing (plan §5.1): the session owns insertion and
        // selection; the draft mirrors every value change.
        let on_key = cx.listener(|this, event: &KeyDownEvent, _, cx| {
            // The nested shortcut dialog owns the keyboard while it is open.
            if this.shortcut_modal.is_some() {
                return;
            }
            // An open select popup takes arrows/Enter/Escape before the form.
            if this.handle_dropdown_key(&event.keystroke, cx) {
                return;
            }
            let keystroke = &event.keystroke;
            // Escape asks before discarding unsaved edits; while the prompt is
            // open it means "keep editing" (plan §13.2).
            if keystroke.key == "escape"
                && !keystroke.modifiers.control
                && !keystroke.modifiers.alt
                && !keystroke.modifiers.platform
            {
                if this.discard_confirm || this.reset_confirm || this.import_confirm.is_some() {
                    this.discard_confirm = false;
                    this.import_confirm = None;
                    this.reset_confirm = false;
                    cx.notify();
                } else if !this.draft.search.is_empty() {
                    this.draft.search.clear();
                    cx.notify();
                } else {
                    this.request_cancel(cx);
                }
                return;
            }
            // The prompt owns the keyboard: typing must not reach the form.
            if this.discard_confirm || this.reset_confirm || this.import_confirm.is_some() {
                return;
            }
            if keystroke.modifiers.control && !keystroke.modifiers.alt {
                match keystroke.key.as_str() {
                    "s" => return this.confirm(cx),
                    "f" => {
                        this.focused_field = Some(TextField::Search);
                        cx.notify();
                        return;
                    }
                    "tab" => return this.show_next_section(keystroke.modifiers.shift, cx),
                    _ => {}
                }
            }
            if keystroke.key == "tab"
                && !keystroke.modifiers.control
                && !keystroke.modifiers.alt
                && !keystroke.modifiers.platform
            {
                this.cycle_field_focus(keystroke.modifiers.shift);
                cx.notify();
                return;
            }
            if let Some(field) = this.focused_field {
                let mods = EditModifiers {
                    control: keystroke.modifiers.control,
                    alt: keystroke.modifiers.alt,
                    platform: keystroke.modifiers.platform,
                    shift: keystroke.modifiers.shift,
                };
                let id = this.field_id(field);
                let draft_value = this.draft.field_text(field);
                let mut session = this
                    .sessions
                    .remove(&id)
                    .unwrap_or_else(|| CaretSession::new(draft_value.clone()));
                session.sync_value(draft_value);
                let outcome = session.apply_keystroke_with_clipboard(
                    &keystroke.key,
                    keystroke.key_char.as_deref(),
                    mods,
                    || cx.read_from_clipboard().and_then(|item| item.text()),
                );
                if let Some(text) = outcome.clipboard {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
                if outcome.changed {
                    this.draft.set_field_text(field, session.value.clone());
                }
                this.sessions.insert(id, session);
                cx.notify();
            }
        });

        let shell = modal_shell_with_body(
            &config,
            self.theme,
            div()
                .flex()
                .flex_row()
                .gap_3()
                // Natural height lets the modal-card body own scrolling when
                // sections exceed the viewport; min_h_0 keeps flex children
                // shrinkable so overflow is not clipped.
                .size_full()
                .min_h_0()
                .track_focus(&self.field_focus)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .w(px(190.))
                        .flex_none()
                        .h_full()
                        .child(ScrollArea::new("settings-rail", self.theme, rail)),
                )
                .child(content)
                .on_key_down(on_key),
            Some(footer),
            Some(
                close_x_button("settings-close", theme)
                    .on_click(cx.listener(|this, _, _, cx| this.request_cancel(cx)))
                    .into_any_element(),
            ),
        );
        let mut root = div().relative().size_full().child(shell);
        if let Some(popup) = self.dropdown_popup(cx) {
            root = root.child(popup);
        }
        // The capture dialog sits above the settings card and owns its own
        // focus/backdrop, so it cannot leak keys or clicks to the form below.
        if let Some(modal) = self.shortcut_modal.clone() {
            root = root.child(
                div()
                    .id("settings-shortcut-capture-layer")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .child(modal),
            );
        }
        root.children(self.prompt(cx))
    }
}

/// Which scene-collection transfer a button press stands for (plan §3.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferIntent {
    ExportRevo,
    ImportRevo,
    ExportObs,
    ImportObs,
}

#[cfg(test)]
mod tests;
