//! Keyboard-shortcut capture dialog for Settings > Shortcuts (plan §9).
//!
//! The settings list stores combinations as strings in `ui_profile`. This
//! small nested modal captures one key combination, displays it in a stable
//! `Ctrl+Shift+F9` form, warns about collisions with the other shortcut
//! actions, and emits the accepted value so the settings draft can persist it
//! through the existing Save pipeline.
//!
//! `Workspace::run_shortcut` carries the bindings out.

use gpui::{
    div, prelude::*, px, Context, EventEmitter, FocusHandle, Focusable, IntoElement, KeyDownEvent,
    Modifiers, MouseButton, Render, SharedString, Window,
};

use crate::{
    components::modal_shell::{modal_shell_with_body, ModalConfig, ModalSize},
    theme::RevoTheme,
};

/// The microphone is on only while these keys are held.
pub const PUSH_TO_TALK: &str = "shortcut_push_to_talk";

/// Every shortcut row the Settings modal renders, in display order. The
/// second element is the `ui_profile` key; keys are `'static` because they are
/// also used as row identifiers and event payloads.
pub const SHORTCUTS: [(&str, &'static str); 23] = [
    ("Start streaming", "shortcut_start_stream"),
    ("Stop streaming", "shortcut_stop_stream"),
    ("Start recording", "shortcut_start_record"),
    ("Stop recording", "shortcut_stop_record"),
    ("Pause recording", "shortcut_pause_record"),
    ("Resume recording", "shortcut_resume_record"),
    ("Split recording into a new file", "shortcut_split_record"),
    ("Add chapter to recording", "shortcut_add_chapter"),
    ("Start replay buffer", "shortcut_start_replay"),
    ("Stop replay buffer", "shortcut_stop_replay"),
    ("Save replay", "shortcut_save_replay"),
    ("Save a screenshot", "shortcut_screenshot"),
    ("Start or stop the virtual camera", "shortcut_toggle_camera"),
    ("Mute or unmute the microphone", "shortcut_toggle_mic"),
    ("Push to talk (hold)", PUSH_TO_TALK),
    ("Show all sources", "shortcut_show_sources"),
    ("Hide all sources", "shortcut_hide_sources"),
    ("Show source transform window", "shortcut_show_transform"),
    ("Hide source transform window", "shortcut_hide_transform"),
    ("Next scene", "shortcut_next_scene"),
    ("Previous scene", "shortcut_prev_scene"),
    ("Show all scene items", "shortcut_show_scene_items"),
    ("Hide all scene items", "shortcut_hide_scene_items"),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShortcutCaptureEvent {
    Accepted { key: &'static str, combo: String },
    Cancelled,
}

/// Result of feeding one key-down event to the capture state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureStep {
    /// A modifier-only press; nothing changed.
    Ignored,
    /// A valid combination replaced the pending value.
    Captured,
    /// The combination was rejected (for example no modifier).
    Invalid,
    /// Escape asked to dismiss the dialog.
    Cancelled,
    /// Unmodified Enter asked to accept the pending value.
    Accepted,
}

pub struct ShortcutCaptureModal {
    pub theme: RevoTheme,
    action_key: &'static str,
    action_label: &'static str,
    /// Current shortcut values for every action: (label, key, combo).
    existing: Vec<(&'static str, &'static str, String)>,
    combo: String,
    error: Option<String>,
    focus: FocusHandle,
    did_initial_focus: bool,
}

impl EventEmitter<ShortcutCaptureEvent> for ShortcutCaptureModal {}

impl Focusable for ShortcutCaptureModal {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ShortcutCaptureModal {
    pub fn new(
        action_key: &'static str,
        theme: RevoTheme,
        existing: Vec<(&'static str, &'static str, String)>,
        cx: &mut Context<Self>,
    ) -> Self {
        let action_label = SHORTCUTS
            .iter()
            .find(|(_, key)| *key == action_key)
            .map(|(label, _)| *label)
            .unwrap_or("Shortcut");
        let current = existing
            .iter()
            .find(|(_, key, _)| *key == action_key)
            .map(|(_, _, value)| value.clone())
            .unwrap_or_default();
        let combo = canonical_combo(&current).unwrap_or_else(|| current.trim().to_owned());
        Self {
            theme,
            action_key,
            action_label,
            existing,
            combo,
            error: None,
            focus: cx.focus_handle(),
            did_initial_focus: false,
        }
    }

    pub fn action_label(&self) -> &'static str {
        self.action_label
    }

    pub fn combo(&self) -> &str {
        &self.combo
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Clears the pending combination (Accept then stores an empty binding).
    pub fn clear(&mut self) {
        self.combo.clear();
        self.error = None;
    }

    /// Feeds one key-down to the capture state. Modifier-only presses are
    /// ignored; Escape cancels; unmodified Enter accepts.
    pub fn apply_keystroke(&mut self, keystroke: &gpui::Keystroke) -> CaptureStep {
        if keystroke.key.eq_ignore_ascii_case("escape") {
            return CaptureStep::Cancelled;
        }
        if keystroke.key.eq_ignore_ascii_case("enter") && !keystroke.modifiers.modified() {
            return CaptureStep::Accepted;
        }
        match format_keystroke(keystroke) {
            Ok(None) => CaptureStep::Ignored,
            Ok(Some(combo)) => {
                self.combo = combo;
                self.error = None;
                CaptureStep::Captured
            }
            Err(message) => {
                self.error = Some(message);
                CaptureStep::Invalid
            }
        }
    }

    /// Emits the pending value. Rejected while an invalid capture is shown so
    /// Accept cannot silently store the previous combination.
    pub fn accept(&mut self, cx: &mut Context<Self>) -> bool {
        if self.error.is_some() {
            return false;
        }
        cx.emit(ShortcutCaptureEvent::Accepted {
            key: self.action_key,
            combo: self.combo.clone(),
        });
        true
    }

    /// Warning text when another action already uses the pending combination.
    pub fn collision(&self) -> Option<String> {
        collision_label(&self.existing, self.action_key, &self.combo)
    }

    fn combo_panel(&self) -> gpui::Div {
        let empty = self.combo.is_empty();
        div()
            .w_full()
            .min_h(px(64.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_md()
            .border_1()
            .border_color(if self.error.is_some() {
                self.theme.danger
            } else if empty {
                self.theme.border_strong
            } else {
                self.theme.accent_line()
            })
            .bg(self.theme.surface_elevated)
            .text_size(crate::theme::text_px(19.))
            .text_color(if empty {
                self.theme.text_muted
            } else {
                self.theme.text_strong
            })
            .child(if empty {
                SharedString::from("Press a key combination…")
            } else {
                SharedString::from(self.combo.clone())
            })
    }
}

impl Render for ShortcutCaptureModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        if !self.did_initial_focus {
            self.did_initial_focus = true;
            self.focus.focus(window);
        }

        let theme = self.theme;
        let error = self.error.clone();
        let collision = if self.combo.is_empty() {
            None
        } else {
            self.collision()
        };
        let warning = error
            .as_ref()
            .map(|message| (message.clone(), theme.danger))
            .or_else(|| collision.map(|message| (message, theme.warning)));

        let footer = div()
            .flex()
            .flex_row()
            .justify_between()
            .items_center()
            .gap_3()
            .p_3()
            .child(
                // The text wraps; the buttons keep their size.
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .text_size(crate::theme::text_px(11.))
                    .child(match warning {
                        Some((message, color)) => div().text_color(color).child(message),
                        None => div()
                            .text_color(theme.text_muted)
                            .child("Accept stores the binding in the settings draft."),
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_none()
                    .justify_end()
                    .gap_2()
                    .child(
                        div()
                            .id("shortcut-capture-cancel")
                            .cursor_pointer()
                            .px_3()
                            .py_2()
                            .rounded_md()
                            .bg(theme.surface_active)
                            .text_color(theme.text)
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(ShortcutCaptureEvent::Cancelled);
                            }))
                            .child("Cancel"),
                    )
                    .child(
                        div()
                            .id("shortcut-capture-accept")
                            .cursor_pointer()
                            .px_3()
                            .py_2()
                            .rounded_md()
                            .bg(theme.accent)
                            .text_color(theme.on_accent)
                            // Invalid captures stay visible instead of silently
                            // accepting the previous value; Clear recovers.
                            .opacity(if error.is_some() { 0.5 } else { 1. })
                            .on_click(cx.listener(|this, _, _, cx| {
                                // A successful Accept closes the dialog via the
                                // settings subscription; only rejected captures
                                // need a repaint here.
                                if !this.accept(cx) {
                                    cx.notify();
                                }
                            }))
                            .child("Accept"),
                    ),
            )
            .into_any_element();

        let on_key = cx.listener(|this, event: &KeyDownEvent, _, cx| {
            match this.apply_keystroke(&event.keystroke) {
                CaptureStep::Ignored => {}
                CaptureStep::Captured | CaptureStep::Invalid => cx.notify(),
                CaptureStep::Cancelled => cx.emit(ShortcutCaptureEvent::Cancelled),
                CaptureStep::Accepted => {
                    this.accept(cx);
                }
            }
        });

        let close = crate::components::modal_shell::close_x_button("shortcut-capture-close", theme)
            .on_click(cx.listener(|_, _, _, cx| {
                cx.emit(ShortcutCaptureEvent::Cancelled);
            }))
            .into_any_element();

        let config = ModalConfig::standard(
            format!("Shortcut — {}", self.action_label),
            ModalSize::Medium,
        );
        modal_shell_with_body(
            &config,
            theme,
            div()
                .flex()
                .flex_col()
                .gap_3()
                .w_full()
                .track_focus(&self.focus)
                .child(
                    div()
                        .text_color(theme.text_secondary)
                        .text_size(crate::theme::text_px(12.))
                        .child(
                            "Press Ctrl, Alt, Shift, or Super with another key. F1–F24 work alone.",
                        ),
                )
                .child(self.combo_panel())
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .text_color(theme.text_muted)
                                .text_size(crate::theme::text_px(11.))
                                .child("Escape cancels. Enter accepts."),
                        )
                        .child(
                            div()
                                .id("shortcut-capture-clear")
                                .cursor_pointer()
                                .px_2()
                                .py_1()
                                .rounded_md()
                                .border_1()
                                .border_color(theme.border)
                                .bg(theme.surface_active)
                                .text_color(theme.text)
                                .text_size(crate::theme::text_px(11.))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.clear();
                                    cx.notify();
                                }))
                                .child("× Clear"),
                        ),
                )
                .on_key_down(on_key)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
            Some(footer),
            Some(close),
        )
    }
}

/// Formats one keystroke as `Ctrl+Alt+Shift+Super+Key`, or `Ok(None)` for a
/// modifier-only press. A non-function key needs at least one real modifier so
/// a stray letter cannot overwrite an existing binding.
pub fn format_keystroke(keystroke: &gpui::Keystroke) -> Result<Option<String>, String> {
    let key = keystroke.key.as_str();
    if is_modifier_key(key) {
        return Ok(None);
    }
    let modifiers = keystroke.modifiers;
    let has_modifier = modifiers.control || modifiers.alt || modifiers.shift || modifiers.platform;
    if !has_modifier && !is_function_key(key) {
        return Err("Include Ctrl, Alt, Shift, or Super (F1–F24 can be used on their own).".into());
    }
    Ok(Some(format_combo(&modifiers, &display_key(key))))
}

/// Canonicalises a stored value so case/spacing differences still compare as
/// the same combination. Returns `None` for an empty binding.
pub fn canonical_combo(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut control = false;
    let mut alt = false;
    let mut shift = false;
    let mut platform = false;
    let mut key: Option<&str> = None;
    for part in trimmed.split('+') {
        let part = part.trim();
        if part.is_empty() {
            return None;
        }
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => control = true,
            "alt" | "option" => alt = true,
            "shift" => shift = true,
            "super" | "meta" | "cmd" | "command" | "win" | "platform" => platform = true,
            "fn" | "function" => {}
            _ => key = Some(part),
        }
    }
    let key = display_key(&key?.to_ascii_lowercase());
    Some(format_combo(
        &Modifiers {
            control,
            alt,
            shift,
            platform,
            ..Default::default()
        },
        &key,
    ))
}

/// Returns a warning naming the action(s) that already use `combo`.
pub fn collision_label(
    existing: &[(&'static str, &'static str, String)],
    action_key: &'static str,
    combo: &str,
) -> Option<String> {
    let combo = canonical_combo(combo)?;
    let labels: Vec<&'static str> = existing
        .iter()
        .filter(|(_, key, _)| *key != action_key)
        .filter(|(_, _, value)| canonical_combo(value).as_deref() == Some(combo.as_str()))
        .map(|(label, _, _)| *label)
        .collect();
    match labels.is_empty() {
        true => None,
        false => Some(format!("Already used by {}.", labels.join(", "))),
    }
}

fn format_combo(modifiers: &Modifiers, key: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    if modifiers.control {
        parts.push("Ctrl");
    }
    if modifiers.alt {
        parts.push("Alt");
    }
    if modifiers.shift {
        parts.push("Shift");
    }
    if modifiers.platform {
        parts.push("Super");
    }
    parts.push(key);
    parts.join("+")
}

fn is_modifier_key(key: &str) -> bool {
    matches!(
        key.to_ascii_lowercase().as_str(),
        "" | "control"
            | "ctrl"
            | "alt"
            | "option"
            | "shift"
            | "platform"
            | "super"
            | "meta"
            | "cmd"
            | "command"
            | "win"
            | "function"
            | "fn"
    )
}

fn is_function_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    lower.len() > 1 && lower.as_bytes()[0] == b'f' && lower[1..].chars().all(|c| c.is_ascii_digit())
}

/// Human-readable key label; GPUI reports lowercase platform key names.
fn display_key(key: &str) -> String {
    match key {
        "space" => "Space".into(),
        "enter" | "return" => "Enter".into(),
        "escape" => "Esc".into(),
        "tab" => "Tab".into(),
        "backspace" => "Backspace".into(),
        "delete" => "Delete".into(),
        "insert" => "Insert".into(),
        "home" => "Home".into(),
        "end" => "End".into(),
        "pageup" => "PageUp".into(),
        "pagedown" => "PageDown".into(),
        "up" => "Up".into(),
        "down" => "Down".into(),
        "left" => "Left".into(),
        "right" => "Right".into(),
        "minus" => "Minus".into(),
        "equal" => "Equal".into(),
        "comma" => "Comma".into(),
        "period" => "Period".into(),
        "slash" => "Slash".into(),
        "backslash" => "Backslash".into(),
        "semicolon" => "Semicolon".into(),
        "quote" => "Quote".into(),
        "grave" => "Grave".into(),
        "bracketleft" => "BracketLeft".into(),
        "bracketright" => "BracketRight".into(),
        other if other.chars().count() == 1 => other.to_uppercase(),
        other if is_function_key(other) => other.to_uppercase(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    fn keystroke(
        key: &str,
        control: bool,
        alt: bool,
        shift: bool,
        platform: bool,
    ) -> gpui::Keystroke {
        gpui::Keystroke {
            modifiers: Modifiers {
                control,
                alt,
                shift,
                platform,
                ..Default::default()
            },
            key: key.to_owned(),
            key_char: Some(key.to_uppercase()),
        }
    }

    #[test]
    fn combinations_use_stable_display_order() {
        let combo = format_keystroke(&keystroke("s", true, false, true, false))
            .expect("valid")
            .expect("captured");
        assert_eq!(combo, "Ctrl+Shift+S");

        let combo = format_keystroke(&keystroke("f9", false, true, false, true))
            .expect("valid")
            .expect("captured");
        assert_eq!(combo, "Alt+Super+F9");
    }

    #[test]
    fn modifier_only_and_unmodified_letters_are_rejected() {
        assert_eq!(
            format_keystroke(&keystroke("control", false, false, false, false)),
            Ok(None)
        );
        assert!(format_keystroke(&keystroke("s", false, false, false, false)).is_err());
        // Function keys may be used without modifiers.
        assert_eq!(
            format_keystroke(&keystroke("f9", false, false, false, false)),
            Ok(Some("F9".into()))
        );
    }

    #[test]
    fn canonicalisation_ignores_case_and_spacing() {
        assert_eq!(
            canonical_combo(" ctrl + shift + s ").as_deref(),
            Some("Ctrl+Shift+S")
        );
        assert_eq!(canonical_combo("Super+F9").as_deref(), Some("Super+F9"));
        assert_eq!(canonical_combo("   "), None);
    }

    #[test]
    fn collision_names_the_other_action() {
        let existing = vec![
            (
                "Start streaming",
                "shortcut_start_stream",
                "Ctrl+Shift+S".into(),
            ),
            (
                "Stop streaming",
                "shortcut_stop_stream",
                "ctrl + shift + s".into(),
            ),
            ("Next scene", "shortcut_next_scene", String::new()),
        ];
        assert_eq!(
            collision_label(&existing, "shortcut_next_scene", "Ctrl+Shift+S"),
            Some("Already used by Start streaming, Stop streaming.".into())
        );
        assert_eq!(
            collision_label(&existing, "shortcut_start_stream", "Ctrl+Shift+S"),
            Some("Already used by Stop streaming.".into())
        );
        assert_eq!(
            collision_label(&existing, "shortcut_next_scene", "Alt+F9"),
            None
        );
        // An empty pending binding never collides.
        assert_eq!(collision_label(&existing, "shortcut_next_scene", ""), None);
    }

    #[gpui::test]
    fn capture_accepts_escape_and_clear_steps(cx: &mut TestAppContext) {
        let existing = vec![("Start streaming", "shortcut_start_stream", String::new())];
        let (entity, cx) = cx.add_window_view(|window, cx| {
            let _ = window;
            ShortcutCaptureModal::new("shortcut_start_stream", RevoTheme::future(), existing, cx)
        });
        let mut events = cx.events(&entity);
        cx.run_until_parked();
        cx.update(|window, cx| {
            entity.update(cx, |modal, cx| {
                assert!(modal.focus.is_focused(window), "capture panel takes focus");
                assert_eq!(
                    modal.apply_keystroke(&keystroke("s", true, false, true, false)),
                    CaptureStep::Captured
                );
                assert_eq!(modal.combo(), "Ctrl+Shift+S");

                assert_eq!(
                    modal.apply_keystroke(&keystroke("s", false, false, false, false)),
                    CaptureStep::Invalid
                );
                assert!(modal.error().is_some());
                assert!(!modal.accept(cx), "invalid capture cannot be accepted");

                modal.clear();
                assert_eq!(modal.combo(), "");
                assert!(modal.error().is_none());
                assert!(modal.accept(cx));
            });
        });
        cx.run_until_parked();
        let event = events.try_recv().expect("accepted event emitted");
        assert_eq!(
            event,
            ShortcutCaptureEvent::Accepted {
                key: "shortcut_start_stream",
                combo: String::new(),
            }
        );

        cx.update(|_, cx| {
            entity.update(cx, |modal, _| {
                assert_eq!(
                    modal.apply_keystroke(&keystroke("escape", false, false, false, false)),
                    CaptureStep::Cancelled
                );
            });
        });
    }
}
