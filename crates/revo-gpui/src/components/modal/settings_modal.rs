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
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::{
    components::editable_text::{
        caret_index_at_x, render_caret_value, CaretSession, EditModifiers,
    },
    components::modal::settings_state::{
        OutputTab, SettingsDraft, SettingsEvent, SettingsSection, TextField,
    },
    components::modal::shortcut_capture_modal::{
        ShortcutCaptureEvent, ShortcutCaptureModal, SHORTCUTS,
    },
    components::modal_shell::{modal_shell_with_body, ModalConfig, ModalSize},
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

pub struct SettingsModal {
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
    /// Nested shortcut-capture dialog (plan §9); rendered above this card.
    shortcut_modal: Option<Entity<ShortcutCaptureModal>>,
    shortcut_subscription: Option<Subscription>,
    /// Dismissal asks before losing a dirty draft (plan §13.2).
    discard_confirm: bool,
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
            shortcut_modal: None,
            shortcut_subscription: None,
            discard_confirm: false,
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
        self.field_order.push(field);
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
            .border_color(if focused {
                self.theme.accent
            } else {
                self.theme.border_strong
            })
            .bg(self.theme.surface_elevated)
            .text_size(px(FIELD_FONT_PX))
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
                FIELD_PAD_PX,
                self.theme.text,
                self.theme.accent,
                selection_bg,
            ))
        } else if field == TextField::StreamKey && !self.key_visible {
            // Masked display only: the editing session always holds the real
            // key value.
            value_box.child(SharedString::from("••••••••••••"))
        } else {
            value_box.child(if value.is_empty() {
                SharedString::from("…")
            } else {
                SharedString::from(value.to_owned())
            })
        };
        div()
            .relative()
            .flex()
            .flex_col()
            .gap_1()
            .min_h(px(50.))
            .child(
                div()
                    .text_color(self.theme.text_secondary)
                    .text_size(px(13.))
                    .child(label.to_string()),
            )
            .child(
                value_box.child(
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
        id: &'static str,
        toggle: impl Fn(&mut SettingsDraft) + Copy + 'static,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        div()
            .flex()
            .flex_row()
            .justify_between()
            .items_center()
            .min_h(px(30.))
            .child(
                div()
                    .text_color(self.theme.text)
                    .text_size(px(14.))
                    .child(SharedString::from(label.to_string())),
            )
            .child(
                div()
                    .id(id)
                    .cursor_pointer()
                    .px_3()
                    .py_1()
                    .rounded_md()
                    .bg(if enabled {
                        self.theme.accent
                    } else {
                        self.theme.surface_active
                    })
                    .text_color(if enabled {
                        self.theme.text_strong
                    } else {
                        self.theme.text_muted
                    })
                    .text_size(px(13.))
                    .child(if enabled { "On" } else { "Off" })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        toggle(&mut this.draft);
                        cx.notify();
                    })),
            )
    }

    /// `ui_profile`-backed boolean row.
    fn profile_toggle_row(
        &self,
        label: &str,
        key: &'static str,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let enabled = self.draft.profile_value(key).eq_ignore_ascii_case("true");
        self.toggle_row(
            label,
            enabled,
            boxed_id(format!("ptoggle-{key}")),
            |draft| {
                draft.toggle_profile(key);
            },
            cx,
        )
    }

    fn cycle_row(
        &self,
        label: &str,
        value: &str,
        id: &'static str,
        cycle: impl Fn(&mut SettingsDraft) + Copy + 'static,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        div()
            .flex()
            .flex_row()
            .justify_between()
            .items_center()
            .min_h(px(32.))
            .child(
                div()
                    .text_color(self.theme.text)
                    .text_size(px(14.))
                    .child(SharedString::from(label.to_string())),
            )
            .child(
                div()
                    .id(id)
                    .cursor_pointer()
                    .px_3()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(self.theme.border_strong)
                    .bg(self.theme.surface_active)
                    .text_color(self.theme.text)
                    .text_size(px(13.))
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(SharedString::from(value.to_string()))
                    .child(crate::components::icon::icon(
                        self.theme.text_muted,
                        "chevron-down",
                        12.,
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cycle(&mut this.draft);
                        cx.notify();
                    })),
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
        div()
            .flex()
            .flex_row()
            .justify_between()
            .items_center()
            .min_h(px(32.))
            .child(
                div()
                    .text_color(self.theme.text)
                    .text_size(px(14.))
                    .child(SharedString::from(label.to_string())),
            )
            .child(
                div()
                    .id(boxed_id(id_key.to_string()))
                    .cursor_pointer()
                    .max_w(gpui::relative(0.5))
                    .px_3()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(self.theme.border_strong)
                    .bg(self.theme.surface_active)
                    .text_color(self.theme.text)
                    .text_size(px(13.))
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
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
                                .position(|(value, _)| *value == current)
                                .unwrap_or(0);
                            let mut scroll = ScrollHandle::new();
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
            DropdownTarget::Profile(key) => self.draft.profile_value(key),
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

    /// Select row backed by a `ui_profile` key with a static value list.
    fn dropdown_row(
        &self,
        label: &str,
        key: &'static str,
        options: &'static [&'static str],
        cx: &mut Context<Self>,
    ) -> gpui::Div {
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
        let current = self.draft.profile_value(key);
        let display = pairs
            .iter()
            .find(|(value, _)| *value == current)
            .map(|(_, label)| label.clone())
            .unwrap_or_else(|| {
                if current.is_empty() {
                    pairs
                        .first()
                        .map(|(_, label)| label.clone())
                        .unwrap_or_default()
                } else {
                    current.clone()
                }
            });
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
            .absolute()
            .flex()
            .flex_col()
            .w(px(220.))
            .p_1()
            .gap_y(px(1.0))
            // Long option lists (profiles, encoders, services) stay
            // reachable with a visible scrollbar instead of overflowing.
            .max_h(px(260.))
            .overflow_y_scroll()
            .scrollbar_width(px(8.))
            .track_scroll(&state.scroll)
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
            let selected_row = *value == selected;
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
                    .text_size(px(13.))
                    .child(SharedString::from(label.clone()))
                    .when(selected_row, |row| {
                        row.child(
                            div()
                                .text_color(self.theme.text_muted)
                                .text_size(px(11.))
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
                .child(
                    div()
                        .absolute()
                        .left(px(state.x - 40.0))
                        .top(px(state.y + 24.0))
                        .child(popup),
                )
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
        let pairs = self.catalog_options(pick);
        if pairs.is_empty() {
            self.dropdown_row(label, key, fallback, cx)
        } else {
            self.dropdown_row_owned(label, key, pairs, cx)
        }
    }

    /// Catalog dropdown that also keeps the static list AND the free-text
    /// value reachable: when a catalog exists, its pairs are merged over the
    /// fallback values and a trailing "Custom (typed)" entry preserves the
    /// current non-catalog text (plan §6–8, devices/encoders).
    fn option_field_row(
        &mut self,
        window: &mut Window,
        label: &str,
        key: &'static str,
        pick: impl Fn(
            &revo_core::service::SnapshotSelectOptions,
        ) -> &[revo_core::service::SnapshotOption],
        fallback: &'static [&'static str],
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let current = self.draft.profile_value(key);
        let catalog = self.catalog_options(pick);
        if catalog.is_empty() {
            if fallback.is_empty() {
                return self.profile_field_row(window, label, key, cx);
            }
            return self.dropdown_row(label, key, fallback, cx);
        }
        let mut pairs = catalog;
        for value in fallback {
            if !pairs.iter().any(|(existing, _)| existing == value) {
                pairs.push((value.to_string(), value.to_string()));
            }
        }
        if !current.is_empty() && !pairs.iter().any(|(value, _)| *value == current) {
            pairs.push((current.clone(), format!("Custom ({current})")));
        }
        self.dropdown_row_owned(label, key, pairs, cx)
    }

    /// Base/output resolution dropdown from the catalog (or the shared
    /// planner presets), always keeping the current custom value visible
    /// (plan §8.1). `field` is the write target for the typed base row; the
    /// output row passes `None` and writes the profile key.
    fn resolution_row(
        &mut self,
        window: &mut Window,
        label: &str,
        field: Option<TextField>,
        key: &'static str,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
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
                    .text_size(px(14.))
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
                            .text_size(px(12.))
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
                            .text_size(px(12.))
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
                            .text_size(px(13.))
                            .child("×")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.draft.set_profile_value(key, String::new());
                                cx.notify();
                            })),
                    ),
            )
    }

    /// Section heading inside the content area.
    fn group_label(&self, label: &str) -> gpui::Div {
        div()
            .text_color(self.theme.text_strong)
            .text_size(px(14.))
            .child(label.to_string())
    }

    /// Emits the chosen scene-transfer event for a concrete path.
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
            self.emit_transfer(intent, typed, cx);
            cx.notify();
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
                    this.emit_transfer(intent, this.draft.import_export_path.clone(), cx);
                    cx.notify();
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
                    this.emit_transfer(intent, this.draft.import_export_path.clone(), cx);
                    cx.notify();
                });
            })
        };
        result.detach();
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
    fn section_body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let settings = self.draft.settings().clone();
        self.field_order.clear();
        let mut body = div().flex().flex_col().gap_2();
        match self.draft.active_section {
            SettingsSection::General => {
                // Not rendered through `field_row`: the path box has a
                // browse button beside it, but it still joins the Tab order.
                self.field_order.push(TextField::ImportExportPath);
                body = body
                    .child(self.group_label("Import / Export"))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .text_color(self.theme.text_secondary)
                                    .text_size(px(12.))
                                    .child("Ścieżka pliku kolekcji scen:"),
                            )
                            .child(
                                div()
                                    .id("settings-import-export-path")
                                    .cursor_pointer()
                                    .w_full()
                                    .px_2()
                                    .py_1()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(
                                        if self.focused_field == Some(TextField::ImportExportPath) {
                                            self.theme.accent
                                        } else {
                                            self.theme.border_strong
                                        },
                                    )
                                    .bg(self.theme.surface_elevated)
                                    .text_color(if self.draft.import_export_path.is_empty() {
                                        self.theme.text_muted
                                    } else {
                                        self.theme.text
                                    })
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, window, cx| {
                                            this.focused_field = Some(TextField::ImportExportPath);
                                            this.field_focus.focus(window);
                                            cx.notify();
                                        }),
                                    )
                                    .child(if self.draft.import_export_path.is_empty() {
                                        SharedString::from("/path/to/collection.json")
                                    } else {
                                        SharedString::from(self.draft.import_export_path.clone())
                                    }),
                            )
                            .child(
                                // Native file dialog (plan §3.1): fills the
                                // path box from the platform picker.
                                div()
                                    .id("general-browse-collection")
                                    .cursor_pointer()
                                    .px_3()
                                    .py_1()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(self.theme.border)
                                    .bg(self.theme.surface_active)
                                    .text_color(self.theme.text)
                                    .text_size(px(11.))
                                    .child("Browse…")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.browse_collection_path(cx);
                                    })),
                            ),
                    )
                    .child(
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
                                    .text_size(px(11.))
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
                                    .text_size(px(11.))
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
                                    .text_size(px(11.))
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
                                    .text_size(px(11.))
                                    .child("OBS Studio — Import scenes")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.run_transfer(TransferIntent::ImportObs, cx);
                                    })),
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
                        "Minimize to system tray",
                        self.draft.bool_value(|s| s.minimize_to_tray),
                        "toggle-minimize-tray",
                        SettingsDraft::toggle_minimize_to_tray,
                        cx,
                    ))
                    .child(self.profile_toggle_row(
                        "Automatically record when start streaming",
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
                    .child(
                        div()
                            .text_color(self.theme.text_muted)
                            .text_size(px(11.))
                            .child(SharedString::from(format!("OBS: {}", self.obs_status))),
                    );
            }
            SettingsSection::Output => match self.draft.output_tab {
                OutputTab::Streaming => {
                    body = body
                        .child(self.group_label("Basic settings"))
                        .child(self.option_field_row(
                            window,
                            "Audio encoder",
                            "streaming_audio_encoder",
                            |options| &options.streaming_audio_encoders,
                            &["aac", "opus"],
                            cx,
                        ))
                        .child(self.option_field_row(
                            window,
                            "Video encoder",
                            "streaming_video_encoder",
                            |options| &options.streaming_video_encoders,
                            &["x264", "h264_nvenc"],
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
                        ))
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
                OutputTab::Recording => {
                    body = body
                        .child(self.profile_toggle_row(
                            "Record to filename without spaces",
                            "record_no_spaces",
                            cx,
                        ))
                        .child(self.field_row(
                            window,
                            "Recording path",
                            &settings.record_path,
                            TextField::RecordPath,
                            cx,
                        ))
                        .child(self.option_row(
                            "Recording format",
                            "record_format",
                            |options| &options.recording_formats,
                            &RECORD_FORMATS,
                            cx,
                        ))
                        .child(self.profile_toggle_row("Advanced", "record_advanced", cx))
                        .child(self.profile_toggle_row("Custom Output", "record_custom_output", cx))
                        .child(self.group_label("Advanced encoder settings"))
                        .child(self.option_field_row(
                            window,
                            "Video Encoder",
                            "record_video_encoder",
                            |options| &options.recording_video_encoders,
                            &["x264", "h264_nvenc"],
                            cx,
                        ))
                        .child(self.option_field_row(
                            window,
                            "Audio Encoder",
                            "record_audio_encoder",
                            |options| &options.recording_audio_encoders,
                            &["aac", "mp4_aac"],
                            cx,
                        ))
                        .child(self.profile_field_row(
                            window,
                            "Custom muxer Settings",
                            "record_muxer_settings",
                            cx,
                        ))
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
                            "Video bitrate (kbps)",
                            "record_custom_video_bitrate",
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
                            "Audio bitrate (kbps)",
                            "record_custom_audio_bitrate",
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
                OutputTab::Audio => {
                    for channel in 1..=5u8 {
                        body = body
                            .child(self.group_label(&format!("Channel {channel}")))
                            .child(self.dropdown_row(
                                "Audio bitrate",
                                boxed_key(format!("audio_channel_{channel}_bitrate")),
                                &AUDIO_BITRATES,
                                cx,
                            ))
                            .child(self.profile_field_row(
                                window,
                                "Name",
                                boxed_key(format!("audio_channel_{channel}_name")),
                                cx,
                            ));
                    }
                }
            },
            SettingsSection::Broadcast => {
                body = body.child(self.group_label("Autocomplete services")).child(
                    div().flex().flex_row().flex_wrap().gap_2().children(
                        BROADCAST_SERVICES
                            .iter()
                            .map(|(name, url)| {
                                let (name, url) = (*name, (*url).to_string());
                                div()
                                    .id(SharedString::from(format!("broadcast-service-{name}")))
                                    .cursor_pointer()
                                    .px_3()
                                    .py_2()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(self.theme.border)
                                    .bg(self.theme.surface_active)
                                    .text_color(self.theme.text)
                                    .text_size(px(11.))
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
                );
                body = body
                    .child(
                        div()
                            .text_color(self.theme.text_muted)
                            .text_size(px(10.))
                            .child(
                                "Protocols: RTMP · RTMPS · SRT · RIST · WHIP · WebRTC".to_string(),
                            ),
                    )
                    .child(self.field_row(
                        window,
                        "URL",
                        &settings.stream_url,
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
                        "Key",
                        settings.stream_key.as_str(),
                        TextField::StreamKey,
                        cx,
                    )));
                body = body.child(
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
                                .text_size(px(11.))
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
                );
            }
            SettingsSection::Audio => {
                body = body
                    .child(self.group_label("Basic"))
                    .child(self.option_row(
                        "Sample Rate",
                        "audio_sample_rate",
                        |options| &options.audio_sample_rates,
                        &SAMPLE_RATES,
                        cx,
                    ))
                    .child(self.option_row(
                        "Channels",
                        "audio_channels",
                        |options| &options.audio_channels,
                        &CHANNEL_LAYOUTS,
                        cx,
                    ))
                    .child(self.group_label("Global Audio Devices"))
                    .child(self.option_field_row(
                        window,
                        "Desktop Audio",
                        "audio_desktop_device",
                        |options| &options.audio_output_devices,
                        &[],
                        cx,
                    ))
                    .child(self.option_field_row(
                        window,
                        "Mic Audio",
                        "audio_mic_device",
                        |options| &options.audio_input_devices,
                        &[],
                        cx,
                    ))
                    .child(self.group_label("Monitoring device"))
                    .child(self.option_field_row(
                        window,
                        "Monitor device",
                        "audio_monitor_device",
                        |options| &options.audio_output_devices,
                        &[],
                        cx,
                    ))
                    .child(self.profile_toggle_row(
                        "Low latency mode (for NDI outputs)",
                        "audio_low_latency",
                        cx,
                    ));
            }
            SettingsSection::Video => {
                body = body
                    .child(self.group_label("Basic"))
                    .child(self.resolution_row(
                        window,
                        "Base (Canvas) Resolution",
                        Some(TextField::SceneResolution),
                        "video_base_resolution",
                        cx,
                    ))
                    .child(self.resolution_row(
                        window,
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
                body = body
                    .child(self.group_label("Interface style"))
                    .child(
                        div().flex().flex_row().gap_2().children(
                            [("RevoClassic", "classic"), ("RevoFuture", "future")]
                                .iter()
                                .map(|(label, value)| {
                                    let value = (*value).to_string();
                                    let active = self
                                        .draft
                                        .profile_value("interface_style")
                                        .eq_ignore_ascii_case(&value);
                                    div()
                                        .id(SharedString::from(format!("look-style-{label}")))
                                        .cursor_pointer()
                                        .px_3()
                                        .py_2()
                                        .rounded_md()
                                        .border_1()
                                        .border_color(if active {
                                            self.theme.accent
                                        } else {
                                            self.theme.border
                                        })
                                        .bg(if active {
                                            self.theme.surface_active
                                        } else {
                                            self.theme.surface
                                        })
                                        .text_color(if active {
                                            self.theme.text_strong
                                        } else {
                                            self.theme.text_muted
                                        })
                                        .text_size(px(11.))
                                        .child(*label)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.draft.set_profile_value(
                                                "interface_style",
                                                value.clone(),
                                            );
                                            this.draft.notice = Some(
                                                "Style applies when the settings are saved".into(),
                                            );
                                            cx.notify();
                                        }))
                                })
                                .collect::<Vec<_>>(),
                        ),
                    )
                    .child(self.group_label("Theme extraction"))
                    .child(
                        div()
                            .id("look-extract-theme")
                            .cursor_pointer()
                            .px_3()
                            .py_2()
                            .rounded_md()
                            .border_1()
                            .border_color(self.theme.border)
                            .bg(self.theme.surface_active)
                            .text_color(self.theme.text)
                            .text_size(px(11.))
                            .child("Extract default theme…")
                            .on_click(cx.listener(|_, _, _, cx| {
                                // Plan §4.2: pick the root directory (themes/ will be
                                // created inside it) via the native folder dialog.
                                let receiver = cx.prompt_for_paths(PathPromptOptions {
                                    files: false,
                                    directories: true,
                                    multiple: false,
                                    prompt: Some("Select theme root directory".into()),
                                });
                                cx.spawn(async move |modal, cx| {
                                    let picked = receiver
                                        .await
                                        .ok()
                                        .and_then(|r| r.ok().flatten())
                                        .and_then(|paths| paths.into_iter().next());
                                    let Some(root_dir) = picked else { return };
                                    let root_dir = root_dir.to_string_lossy().into_owned();
                                    let _ = modal.update(cx, move |_, cx| {
                                        cx.emit(SettingsEvent::ExtractDefaultTheme { root_dir });
                                    });
                                })
                                .detach();
                            })),
                    );
            }
            SettingsSection::Shortcuts => {
                body = body.child(
                    div()
                        .text_color(self.theme.text_muted)
                        .text_size(px(10.))
                        .child(
                            "Choose a row or … to capture a key combination. × clears it; "
                                .to_string()
                                + "combinations are saved with the profile.",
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
                                    .text_size(px(11.))
                                    .child("OBS Studio profile — Export profile")
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        let starting_dir = std::env::current_dir()
                                            .unwrap_or_else(|_| std::path::PathBuf::from("/"));
                                        let receiver = cx.prompt_for_new_path(
                                            &starting_dir,
                                            Some("revo-profile.json"),
                                        );
                                        cx.spawn(async move |modal, cx| {
                                            let path =
                                                receiver.await.ok().and_then(|r| r.ok().flatten());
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
                                    .text_size(px(11.))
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
                    )
                    .child(self.group_label("Profiles"))
                    .child(self.field_row(
                        window,
                        "Active profile",
                        settings.active_profile.as_deref().unwrap_or("default"),
                        TextField::ActiveProfile,
                        cx,
                    ))
                    .child(
                        div()
                            .text_color(self.theme.text_muted)
                            .text_size(px(11.))
                            .child("Profiles persist in data/profiles."),
                    )
                    .child(self.group_label("Paths and OBS integration"))
                    .child(self.field_row(
                        window,
                        "Project root (optional)",
                        settings.root_dir.as_deref().unwrap_or(""),
                        TextField::RootDir,
                        cx,
                    ))
                    .child(self.field_row(
                        window,
                        "OBS Plugins path (optional)",
                        settings.obs_plugins_path.as_deref().unwrap_or(""),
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
                    .child(self.group_label("Preview and encoding"))
                    .child(self.cycle_row(
                        "Preview quality",
                        settings.preview_quality.as_deref().unwrap_or("medium"),
                        "cycle-quality",
                        SettingsDraft::cycle_preview_quality,
                        cx,
                    ))
                    .child(self.cycle_row(
                        "Video encoder",
                        settings.encoder_preference.as_deref().unwrap_or("hardware"),
                        "cycle-encoder",
                        SettingsDraft::cycle_encoder_preference,
                        cx,
                    ))
                    .child(
                        div()
                            .text_color(self.theme.text_muted)
                            .text_size(px(10.))
                            .child(
                                "nvenc_legacy uses the legacy H.264 NVENC path (Maxwell/Optimus); "
                                    .to_string()
                                    + "falls back to x264 when unavailable.",
                            ),
                    )
                    .child(
                        self.toggle_row(
                            "DEMO mode",
                            self.draft
                                .profile_value("demo_mode")
                                .eq_ignore_ascii_case("true"),
                            boxed_id("other-demo-mode".into()),
                            |draft| draft.toggle_profile("demo_mode"),
                            cx,
                        ),
                    )
                    .child(self.toggle_row(
                        "Autorescale inputs on change scene resolution",
                        self.draft.bool_value(|s| s.autorescale_inputs),
                        "toggle-autorescale",
                        SettingsDraft::toggle_autorescale_inputs,
                        cx,
                    ))
                    .child(self.toggle_row(
                        "Auto-retry preview",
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
        match self.draft.commit() {
            Ok(settings) => cx.emit(SettingsEvent::Saved(settings)),
            Err(_) => cx.notify(),
        }
    }

    /// Drops the unsaved edits the prompt asked about.
    fn discard_edits(&mut self, cx: &mut Context<Self>) {
        self.discard_confirm = false;
        self.draft.cancel();
        cx.emit(SettingsEvent::Cancelled);
    }

    /// Asks before unsaved edits are dropped. Covers the form, so nothing below
    /// can be changed meanwhile.
    fn discard_prompt(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let theme = self.theme;
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .cursor_pointer()
                .px_3()
                .py_2()
                .rounded_md()
                .child(label)
        };
        div()
            .id("settings-discard-layer")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::rgba(0x00000099))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .p_4()
                    .max_w(px(360.))
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border_strong)
                    .bg(theme.surface)
                    .text_color(theme.text)
                    .child(div().text_size(px(14.)).child("Discard unsaved changes?"))
                    .child(
                        div()
                            .text_color(theme.text_muted)
                            .text_size(px(12.))
                            .child("Your edits in Settings have not been saved."),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                button("settings-keep-editing", "Keep editing")
                                    .bg(theme.surface_active)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.discard_confirm = false;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                button("settings-discard", "Discard")
                                    .bg(theme.danger)
                                    .text_color(theme.text_strong)
                                    .on_click(cx.listener(|this, _, _, cx| this.discard_edits(cx))),
                            ),
                    ),
            )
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

/// Heap-leaked stable element id for `profile`-backed rows.
fn boxed_id(id: String) -> &'static str {
    Box::leak(id.into_boxed_str())
}

/// Heap-leaked stable profile key for channel rows (the loop needs &'static).
fn boxed_key(key: String) -> &'static str {
    Box::leak(key.into_boxed_str())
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
        let mut rail = div()
            .flex()
            .flex_col()
            .gap_1()
            .w(gpui::px(176.))
            .flex_none();
        for (section, label, icon) in SECTION_LABELS {
            let active = self.draft.active_section == section;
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
                    .items_center()
                    .gap_2()
                    .rounded_md()
                    .bg(if active {
                        self.theme.surface_active
                    } else {
                        self.theme.surface
                    })
                    .text_color(if active {
                        self.theme.text_strong
                    } else {
                        self.theme.text_muted
                    })
                    .child(crate::components::icon::icon(
                        if active {
                            self.theme.accent
                        } else {
                            self.theme.text_muted
                        },
                        icon,
                        13.,
                    ))
                    .child(SharedString::from(label))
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
                        this.draft.select_section(section);
                        this.focused_field = None;
                        cx.notify();
                    })),
            );
        }

        // Output sub-tabs sit at the top of the content area (Svelte keeps
        // them beside the section names, not at the bottom).
        let mut content = div().flex().flex_col().gap_2().flex_1().min_w_0().min_h_0();
        if self.draft.active_section == SettingsSection::Output {
            let mut tabs = div().flex().flex_row().gap_1();
            for (tab, label) in [
                (OutputTab::Streaming, "Streaming"),
                (OutputTab::Recording, "Recording"),
                (OutputTab::Audio, "Audio"),
            ] {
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
                            self.theme.text_strong
                        } else {
                            self.theme.text_muted
                        })
                        .text_size(px(11.))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.draft.select_output_tab(tab);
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
                    .text_size(px(11.))
                    .child(SharedString::from(notice)),
            );
        }
        content = content.child(self.section_body(window, cx));

        let dirty_note = if self.draft.is_dirty() {
            SharedString::from("Unsaved changes")
        } else {
            SharedString::from("Saved")
        };
        let validation = self.draft.validation_errors();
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

        let config = ModalConfig::standard("Settings", ModalSize::Workspace);
        let theme = self.theme;
        // Clicking the validation summary jumps to the section that owns the
        // first error (plan §13.1).
        let error_line = div()
            .id("settings-validation-error")
            .text_color(theme.danger)
            .child(SharedString::from(error_note));
        let error_line = match first_issue {
            Some(issue) => {
                let section = issue.section;
                error_line
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.draft.select_section(section);
                        this.focused_field = None;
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
            .p_3()
            .child(
                div()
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
                    .justify_end()
                    .gap_2()
                    .child(
                        div()
                            .id("settings-reset")
                            .cursor_pointer()
                            .px_3()
                            .py_2()
                            .rounded_md()
                            .bg(theme.surface_active)
                            .text_color(theme.text_muted)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.draft.reset_defaults();
                                this.focused_field = None;
                                cx.notify();
                            }))
                            .child("Reset defaults"),
                    )
                    .child(
                        div()
                            .id("settings-cancel")
                            .cursor_pointer()
                            .px_3()
                            .py_2()
                            .rounded_md()
                            .bg(theme.surface_active)
                            .text_color(theme.text)
                            .on_click(cx.listener(|this, _, _, cx| this.request_cancel(cx)))
                            .child("Cancel"),
                    )
                    .child(
                        div()
                            .id("settings-save")
                            .cursor_pointer()
                            .px_3()
                            .py_2()
                            .rounded_md()
                            .bg(theme.accent)
                            .text_color(theme.text_strong)
                            .on_click(cx.listener(|this, _, _, cx| this.confirm(cx)))
                            .child("Save"),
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
                if this.discard_confirm {
                    this.discard_confirm = false;
                    cx.notify();
                } else {
                    this.request_cancel(cx);
                }
                return;
            }
            // The prompt owns the keyboard: typing must not reach the form.
            if this.discard_confirm {
                return;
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
                .w_full()
                .min_h_0()
                .track_focus(&self.field_focus)
                .child(rail)
                .child(content)
                .on_key_down(on_key),
            Some(footer),
            None,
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
        if self.discard_confirm {
            root = root.child(self.discard_prompt(cx));
        }
        root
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
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[gpui::test]
    fn settings_modal_field_keystrokes_update_draft(cx: &mut TestAppContext) {
        let (entity, cx) = cx.add_window_view(|window, cx| {
            let _ = window;
            SettingsModal::new(
                revo_core::settings::default_settings(),
                RevoTheme::future(),
                cx,
            )
        });
        // Focus the field exactly the way the field_row click handler does.
        cx.update(|window, cx| {
            entity.update(cx, |modal, cx| {
                modal.focused_field = Some(TextField::StreamUrl);
                modal.field_focus.focus(window);
                cx.notify();
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            entity.update(cx, |modal, cx| {
                let _ = cx;
                assert!(
                    modal.field_focus.is_focused(window),
                    "field focus should be set on the window"
                );
            });
        });
        cx.simulate_keystrokes("a b c");
        cx.run_until_parked();
        entity.update(cx, |modal, cx| {
            assert_eq!(
                modal.draft.settings().stream_url,
                "abc",
                "typed text should reach the draft"
            );
            cx.notify();
        });
    }

    #[gpui::test]
    fn cancelling_asks_before_dropping_edits(cx: &mut TestAppContext) {
        let (entity, cx) = cx.add_window_view(|_, cx| {
            SettingsModal::new(
                revo_core::settings::default_settings(),
                RevoTheme::future(),
                cx,
            )
        });
        let mut events = cx.events(&entity);
        cx.update(|window, cx| {
            entity.update(cx, |modal, cx| {
                modal
                    .draft
                    .set_field_text(TextField::StreamUrl, "rtmp://host/app".into());
                modal.focused_field = Some(TextField::StreamUrl);
                modal.field_focus.focus(window);
                cx.notify();
            });
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("escape");
        entity.update(cx, |modal, _| assert!(modal.discard_confirm));
        // Nothing typed under the prompt reaches the form, and Escape returns.
        cx.simulate_keystrokes("x escape");
        entity.update(cx, |modal, _| {
            assert!(!modal.discard_confirm);
            assert_eq!(modal.draft.settings().stream_url, "rtmp://host/app");
        });
        assert!(events.try_recv().is_err(), "nothing was closed");
        entity.update(cx, |modal, cx| {
            modal.request_cancel(cx);
            modal.discard_edits(cx);
            assert!(!modal.draft.is_dirty());
        });
        assert!(matches!(events.try_recv(), Ok(SettingsEvent::Cancelled)));
        // A clean draft closes without asking.
        entity.update(cx, |modal, cx| modal.request_cancel(cx));
        assert!(matches!(events.try_recv(), Ok(SettingsEvent::Cancelled)));
    }

    #[gpui::test]
    fn run_transfer_with_typed_path_emits_without_dialog(cx: &mut TestAppContext) {
        // Plan §3.1: a typed path transfers directly; the native dialog is
        // only the fallback, and the events are the workspace's existing
        // BackendCommand bridge.
        let (entity, cx) = cx.add_window_view(|window, cx| {
            let _ = window;
            SettingsModal::new(
                revo_core::settings::default_settings(),
                RevoTheme::future(),
                cx,
            )
        });
        let mut events = cx.events(&entity);
        entity.update(cx, |modal, cx| {
            modal.draft.import_export_path = "/tmp/coll.json".into();
            modal.run_transfer(TransferIntent::ExportRevo, cx);
        });
        cx.run_until_parked();
        let first = events
            .try_next()
            .expect("event")
            .expect("transfer event emitted");
        assert_eq!(
            first,
            SettingsEvent::ExportRevoSceneCollection {
                path: "/tmp/coll.json".into()
            }
        );
    }

    #[gpui::test]
    fn dropdown_targets_write_profile_and_typed_fields(cx: &mut TestAppContext) {
        let (entity, cx) = cx.add_window_view(|window, cx| {
            let _ = window;
            SettingsModal::new(
                revo_core::settings::default_settings(),
                RevoTheme::future(),
                cx,
            )
        });
        entity.update(cx, |modal, cx| {
            modal.write_target(
                DropdownTarget::Profile("record_video_encoder"),
                "h264_nvenc".into(),
            );
            modal.write_target(
                DropdownTarget::Text(TextField::SceneResolution),
                "1280x720".into(),
            );
            assert_eq!(
                modal.draft.profile_value("record_video_encoder"),
                "h264_nvenc"
            );
            assert_eq!(
                modal.draft.field_text(TextField::SceneResolution),
                "1280x720"
            );
            assert_eq!(
                modal.target_value(DropdownTarget::Profile("record_video_encoder")),
                "h264_nvenc"
            );
        });
    }

    #[gpui::test]
    fn catalog_options_map_engine_pairs(cx: &mut TestAppContext) {
        let (entity, cx) = cx.add_window_view(|window, cx| {
            let _ = window;
            SettingsModal::new(
                revo_core::settings::default_settings(),
                RevoTheme::future(),
                cx,
            )
        });
        // Without a catalog the picker yields nothing and rows fall back.
        entity.update(cx, |modal, _| {
            assert!(modal
                .catalog_options(|options| &options.recording_video_encoders)
                .is_empty());
        });
        entity.update(cx, |modal, cx| {
            modal.set_select_options(
                Some(revo_core::service::SnapshotSelectOptions {
                    recording_video_encoders: vec![revo_core::service::SnapshotOption {
                        value: "x264".into(),
                        label: "x264 (very fast)".into(),
                    }],
                    ..Default::default()
                }),
                cx,
            );
            assert_eq!(
                modal.catalog_options(|options| &options.recording_video_encoders),
                vec![("x264".to_string(), "x264 (very fast)".to_string())]
            );
        });
    }

    #[gpui::test]
    fn settings_modal_edits_at_the_caret_after_navigation(cx: &mut TestAppContext) {
        let (entity, cx) = cx.add_window_view(|window, cx| {
            let _ = window;
            SettingsModal::new(
                revo_core::settings::default_settings(),
                RevoTheme::future(),
                cx,
            )
        });
        cx.update(|window, cx| {
            entity.update(cx, |modal, cx| {
                modal.focused_field = Some(TextField::StreamUrl);
                modal.field_focus.focus(window);
                cx.notify();
            });
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("a b c");
        cx.simulate_keystrokes("left left");
        cx.simulate_keystrokes("x");
        cx.run_until_parked();
        entity.update(cx, |modal, _| {
            assert_eq!(
                modal.draft.settings().stream_url,
                "axbc",
                "navigation then insert must edit inside the value, not append"
            );
        });
    }

    #[gpui::test]
    fn settings_modal_tab_cycles_text_fields(cx: &mut TestAppContext) {
        let (entity, cx) = cx.add_window_view(|window, cx| {
            let _ = window;
            SettingsModal::new(
                revo_core::settings::default_settings(),
                RevoTheme::future(),
                cx,
            )
        });
        // Broadcast is the densest two-field section; switching sections
        // rebuilds the visible Tab order on the next frame.
        entity.update(cx, |modal, cx| {
            modal.draft.select_section(SettingsSection::Broadcast);
            cx.notify();
        });
        cx.run_until_parked();

        // First render focuses the form, so Tab enters at the first field.
        cx.simulate_keystrokes("tab");
        cx.run_until_parked();
        entity.update(cx, |modal, _| {
            assert_eq!(
                modal.field_order,
                vec![TextField::StreamUrl, TextField::StreamKey],
                "only the fields of the active section join the Tab order"
            );
            assert_eq!(modal.focused_field, Some(TextField::StreamUrl));
        });

        cx.simulate_keystrokes("tab");
        cx.run_until_parked();
        entity.update(cx, |modal, _| {
            assert_eq!(modal.focused_field, Some(TextField::StreamKey));
        });

        // Shift+Tab walks backward and wraps from the first field to the last.
        cx.simulate_keystrokes("shift-tab");
        cx.run_until_parked();
        entity.update(cx, |modal, _| {
            assert_eq!(modal.focused_field, Some(TextField::StreamUrl));
        });
        cx.simulate_keystrokes("shift-tab");
        cx.run_until_parked();
        entity.update(cx, |modal, _| {
            assert_eq!(modal.focused_field, Some(TextField::StreamKey));
        });
    }

    #[gpui::test]
    fn settings_modal_shift_selection_replaces_range(cx: &mut TestAppContext) {
        let (entity, cx) = cx.add_window_view(|window, cx| {
            let _ = window;
            SettingsModal::new(
                revo_core::settings::default_settings(),
                RevoTheme::future(),
                cx,
            )
        });
        cx.update(|window, cx| {
            entity.update(cx, |modal, cx| {
                modal.focused_field = Some(TextField::StreamUrl);
                modal.field_focus.focus(window);
                cx.notify();
            });
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("a b c d");
        cx.simulate_keystrokes("home");
        cx.simulate_keystrokes("shift-right shift-right");
        cx.simulate_keystrokes("z");
        cx.run_until_parked();
        entity.update(cx, |modal, _| {
            assert_eq!(
                modal.draft.settings().stream_url,
                "zcd",
                "typing over a selection must replace the selected range"
            );
        });
    }

    #[gpui::test]
    fn shortcut_capture_writes_into_the_settings_draft(cx: &mut TestAppContext) {
        // Plan §9: the capture dialog is nested in Settings and its Accept
        // lands in the draft, so the normal Save pipeline persists it.
        let (entity, cx) = cx.add_window_view(|window, cx| {
            let _ = window;
            SettingsModal::new(
                revo_core::settings::default_settings(),
                RevoTheme::future(),
                cx,
            )
        });
        cx.update(|_, cx| {
            entity.update(cx, |modal, cx| {
                modal.draft.select_section(SettingsSection::Shortcuts);
                modal.open_shortcut_capture("shortcut_start_stream", cx);
                assert!(modal.shortcut_modal.is_some(), "capture dialog opened");
            });
        });
        cx.run_until_parked();

        let capture = entity.update(cx, |modal, _| {
            modal.shortcut_modal.clone().expect("capture dialog entity")
        });
        capture.update(cx, |modal, cx| {
            assert_eq!(
                modal.apply_keystroke(&gpui::Keystroke {
                    modifiers: gpui::Modifiers {
                        control: true,
                        shift: true,
                        ..Default::default()
                    },
                    key: "s".into(),
                    key_char: Some("s".into()),
                }),
                crate::components::modal::shortcut_capture_modal::CaptureStep::Captured
            );
            assert!(modal.accept(cx));
        });
        cx.run_until_parked();

        entity.update(cx, |modal, _| {
            assert!(
                modal.shortcut_modal.is_none(),
                "accept closes the capture dialog"
            );
            assert_eq!(
                modal.draft.profile_value("shortcut_start_stream"),
                "Ctrl+Shift+S"
            );
            assert!(modal.draft.is_dirty(), "accepted shortcut awaits Save");
        });
    }

    fn font_size_dropdown(active: usize) -> DropdownState {
        DropdownState {
            target: DropdownTarget::Profile("a11y_font_size"),
            x: 0.,
            y: 0.,
            options: FONT_SIZES
                .iter()
                .map(|value| (value.to_string(), value.to_string()))
                .collect(),
            active,
            scroll: ScrollHandle::new(),
        }
    }

    #[test]
    fn dropdown_active_wraps_at_both_ends() {
        let mut state = font_size_dropdown(0);
        state.move_active(-1);
        assert_eq!(state.active, FONT_SIZES.len() - 1);
        state.move_active(1);
        assert_eq!(state.active, 0);
        assert_eq!(state.active_value().as_deref(), Some("Small"));
    }

    #[gpui::test]
    fn dropdown_arrows_and_enter_pick_a_value(cx: &mut TestAppContext) {
        // Plan §13.3: arrows move the highlight from the stored value, Enter
        // writes it, and the popup closes.
        let (entity, cx) = cx.add_window_view(|window, cx| {
            let _ = window;
            SettingsModal::new(
                revo_core::settings::default_settings(),
                RevoTheme::future(),
                cx,
            )
        });
        cx.update(|window, cx| {
            entity.update(cx, |modal, cx| {
                modal
                    .draft
                    .set_profile_value("a11y_font_size", "Default".into());
                // Rebase so "not dirty" means the popup changed nothing.
                let _ = modal.draft.commit();
                // "Default" is the second option; Down previews "Large".
                modal.open_dropdown = Some(font_size_dropdown(1));
                modal.field_focus.focus(window);
                cx.notify();
            });
        });
        cx.run_until_parked();

        cx.simulate_keystrokes("down");
        cx.run_until_parked();
        entity.update(cx, |modal, _| {
            assert_eq!(modal.open_dropdown.as_ref().map(|s| s.active), Some(2));
            assert_eq!(
                modal.draft.profile_value("a11y_font_size"),
                "Default",
                "moving the highlight must not write the draft"
            );
        });

        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        entity.update(cx, |modal, _| {
            assert!(modal.open_dropdown.is_none(), "Enter closes the popup");
            assert_eq!(modal.draft.profile_value("a11y_font_size"), "Large");
            assert!(modal.draft.is_dirty(), "the picked value awaits Save");
        });
    }

    #[gpui::test]
    fn dropdown_escape_closes_without_changing_the_value(cx: &mut TestAppContext) {
        let (entity, cx) = cx.add_window_view(|window, cx| {
            let _ = window;
            SettingsModal::new(
                revo_core::settings::default_settings(),
                RevoTheme::future(),
                cx,
            )
        });
        cx.update(|window, cx| {
            entity.update(cx, |modal, cx| {
                modal
                    .draft
                    .set_profile_value("a11y_font_size", "Default".into());
                // Rebase so dirty tracking ignores the test setup write.
                let _ = modal.draft.commit();
                modal.open_dropdown = Some(font_size_dropdown(1));
                modal.field_focus.focus(window);
                cx.notify();
            });
        });
        cx.run_until_parked();

        cx.simulate_keystrokes("up up escape");
        cx.run_until_parked();
        entity.update(cx, |modal, _| {
            assert!(modal.open_dropdown.is_none(), "Escape closes the popup");
            assert_eq!(
                modal.draft.profile_value("a11y_font_size"),
                "Default",
                "Escape keeps the stored selection"
            );
            assert!(!modal.draft.is_dirty());
        });
    }
}
