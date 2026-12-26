//! Functional native Add Scene modal: a name field with live validation and
//! a Create/Cancel footer. Creating dispatches `BackendCommand::AddScene`,
//! which both creates the scene and switches to it.

use gpui::{
    div, prelude::*, Context, EventEmitter, FocusHandle, Focusable, IntoElement, KeyDownEvent,
    MouseButton, Render, SharedString, Window,
};

use crate::{
    components::editable_text::CaretField,
    components::modal_shell::{modal_shell_with_body, ModalConfig, ModalSize},
    components::naming::default_scene_name,
    theme::RevoTheme,
};

/// Font size and left padding the name box renders at; caret geometry must
/// match the painted glyphs (plan §5.1).
const FIELD_FONT_PX: f32 = 13.;
const FIELD_PAD_PX: f32 = 8.;

#[derive(Clone, Debug, PartialEq)]
pub enum AddSceneEvent {
    /// The typed scene name, trimmed and validated.
    Created {
        name: String,
    },
    Cancelled,
}

pub struct AddSceneModal {
    pub theme: RevoTheme,
    /// Existing scene names; seeds the `scene-{nr}` default.
    pub existing_names: Vec<String>,
    pub name: String,
    field_focus: FocusHandle,
    field_focused: bool,
    /// Focuses the name field once on first render so the modal is ready to
    /// type into without a click first.
    did_initial_focus: bool,
    error: Option<String>,
    caret: CaretField,
}

impl EventEmitter<AddSceneEvent> for AddSceneModal {}

impl Focusable for AddSceneModal {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.field_focus.clone()
    }
}

impl AddSceneModal {
    pub fn new(existing_names: Vec<String>, theme: RevoTheme, cx: &mut Context<Self>) -> Self {
        Self {
            theme,
            existing_names,
            name: String::new(),
            field_focus: cx.focus_handle(),
            field_focused: false,
            did_initial_focus: false,
            error: None,
            caret: CaretField::default(),
        }
    }

    /// Default scene name: `scene-{nr}` with the first free `{nr}`.
    pub fn default_name(&self) -> String {
        default_scene_name(&self.existing_names)
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        // An empty name falls back to the `scene-{nr}` placeholder shown in
        // the field, so creating never blocks on naming.
        let name = match self.name.trim().is_empty() {
            true => self.default_name(),
            false => self.name.trim().to_owned(),
        };
        cx.emit(AddSceneEvent::Created { name });
    }

    fn name_field(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let focused = self.field_focused;
        self.caret.set_value(self.name.clone());
        let value_box = div()
            .id("add-scene-field")
            .relative()
            .cursor_text()
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(if focused {
                self.theme.accent_line()
            } else {
                self.theme.border_strong
            })
            .bg(self.theme.surface_elevated)
            .text_color(if self.name.is_empty() {
                self.theme.text_muted
            } else {
                self.theme.text
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                    this.field_focused = true;
                    this.caret.place_caret_with_clicks(
                        window,
                        event.position.x,
                        &this.name,
                        FIELD_FONT_PX,
                        FIELD_PAD_PX,
                        event.click_count,
                        event.modifiers.shift,
                    );
                    this.field_focus.focus(window);
                    cx.notify();
                }),
            )
            .on_mouse_move(
                cx.listener(|this, event: &gpui::MouseMoveEvent, window, cx| {
                    if !event.pressed_button.is_some_and(|b| b == MouseButton::Left) {
                        return;
                    }
                    if this.field_focused {
                        this.caret.drag_to(
                            window,
                            event.position.x,
                            &this.name,
                            FIELD_FONT_PX,
                            FIELD_PAD_PX,
                        );
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.caret.end_drag();
                    cx.notify();
                }),
            );
        let value_box = if focused {
            value_box.child(self.caret.display(
                window,
                FIELD_FONT_PX,
                FIELD_PAD_PX,
                self.theme.text,
                self.theme.accent,
            ))
        } else {
            value_box.child(if self.name.is_empty() {
                SharedString::from(self.default_name())
            } else {
                SharedString::from(self.name.clone())
            })
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_color(self.theme.text_secondary)
                    .text_size(crate::theme::text_px(12.))
                    .child("Scene name"),
            )
            .child(value_box.child(self.caret.bounds_probe()))
    }
}

impl Render for AddSceneModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        if !self.did_initial_focus {
            self.did_initial_focus = true;
            self.field_focused = true;
            self.field_focus.focus(window);
        }
        let error_note = self.error.clone().unwrap_or_default();

        let config = ModalConfig::standard("Add Scene", ModalSize::Small);
        let theme = self.theme;
        let footer = div()
            .flex()
            .flex_row()
            .justify_between()
            .items_center()
            .p_3()
            .child(
                div()
                    .text_color(theme.danger)
                    .child(SharedString::from(error_note)),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap_2()
                    .child(
                        div()
                            .id("add-scene-cancel")
                            .cursor_pointer()
                            .px_3()
                            .py_2()
                            .rounded_md()
                            .bg(theme.surface_active)
                            .text_color(theme.text)
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(AddSceneEvent::Cancelled);
                            }))
                            .child("Cancel"),
                    )
                    .child(
                        div()
                            .id("add-scene-create")
                            .cursor_pointer()
                            .px_3()
                            .py_2()
                            .rounded_md()
                            .bg(theme.accent)
                            .text_color(theme.on_accent)
                            .on_click(cx.listener(|this, _, _, cx| this.confirm(cx)))
                            .child("Create"),
                    ),
            )
            .into_any_element();

        let on_key = cx.listener(|this, event: &KeyDownEvent, _, cx| {
            if this.field_focused {
                if let Some(next) = this.caret.keystroke(event, &this.name, cx) {
                    this.name = next;
                    this.error = None;
                }
                cx.notify();
            }
        });

        let close = crate::components::modal_shell::close_x_button("add-scene-close", self.theme)
            .on_click(cx.listener(|_, _, _, cx| cx.emit(AddSceneEvent::Cancelled)))
            .into_any_element();
        modal_shell_with_body(
            &config,
            self.theme,
            div()
                .flex()
                .flex_col()
                .gap_2()
                .w_full()
                .min_h_0()
                .track_focus(&self.field_focus)
                .child(self.name_field(window, cx))
                .on_key_down(on_key),
            Some(footer),
            Some(close),
        )
    }
}

#[cfg(test)]
mod focus_tests {
    use super::*;
    use gpui::TestAppContext;

    #[gpui::test]
    fn opening_modal_focuses_the_name_field(cx: &mut TestAppContext) {
        let (entity, cx) = cx.add_window_view(|window, cx| {
            let _ = window;
            AddSceneModal::new(Vec::new(), RevoTheme::future(), cx)
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            entity.update(cx, |modal, _| {
                assert!(modal.field_focused, "name field accepts keystrokes");
                assert!(
                    modal.field_focus.is_focused(window),
                    "name field owns window focus on open"
                );
            });
        });
    }
}
