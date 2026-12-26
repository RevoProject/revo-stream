use gpui::{
    div, prelude::*, px, svg, Context, Div, IntoElement, Render, Rgba, SharedString, Window,
};

use crate::{
    actions::ComponentEvent,
    components::{icon::icon, panel},
    theme::RevoTheme,
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HeaderBarState {
    pub demo_mode: bool,
    pub recording: bool,
    pub streaming: bool,
    /// The replay buffer is running.
    pub replay: bool,
    /// Shown as a tool, not in the header itself.
    pub virtual_camera: bool,
    /// Whether the microphones are muted; `None` without one.
    pub mic_muted: Option<bool>,
    pub busy: bool,
    pub studio_mode: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    /// Size of the scenes, once known.
    pub canvas: Option<(u32, u32)>,
    pub version: String,
}

pub struct HeaderBar {
    pub state: HeaderBarState,
    pub theme: RevoTheme,
    /// Changes of the Christmas lights so far; `None` while they stay still.
    pub lights: Option<u32>,
}

impl gpui::EventEmitter<ComponentEvent> for HeaderBar {}

/// Icon-only utility button: no frame at rest, text hidden, subtle hover.
/// The caller attaches the click listener (entity-scoped `cx.listener`).
fn ghost_button(
    theme: RevoTheme,
    icon_name: &'static str,
    enabled: bool,
    id: &'static str,
    name: &'static str,
) -> gpui::Stateful<gpui::Div> {
    let color = if enabled {
        theme.text_muted
    } else {
        theme.text_disabled
    };
    div()
        .id(SharedString::from(id))
        .tooltip(crate::components::tooltip::tip(name, theme))
        .when(enabled, |button| button.cursor_pointer())
        .flex()
        .items_center()
        .justify_center()
        .px_2()
        .py_2()
        .rounded_md()
        .text_color(color)
        .hover(|style| style.bg(theme.surface_active))
        .child(icon(color, icon_name, 15.))
}

fn button(
    theme: RevoTheme,
    label: impl Into<SharedString>,
    enabled: bool,
    icon_name: Option<&'static str>,
    filled: Option<Rgba>,
) -> Div {
    let color = if enabled {
        filled.map_or(theme.text, |background| theme.text_on(background))
    } else {
        theme.text_disabled
    };
    let mut row = div()
        .flex()
        .flex_row()
        .items_center()
        .gap_1p5()
        .px_3()
        .py_2()
        .rounded_md()
        .bg(if enabled {
            filled.unwrap_or(theme.surface_active)
        } else {
            theme.surface_elevated
        })
        .text_color(color)
        .when(enabled, |button| button.cursor_pointer());
    if let Some(icon_name) = icon_name {
        row = row.child(icon(color, icon_name, 13.));
    }
    let label = label.into();
    // Without a label only the icon is left.
    if !label.is_empty() {
        row = row.child(label);
    }
    match enabled {
        true => crate::festive::snowy(row, theme),
        false => row,
    }
}

impl Render for HeaderBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        // Labels give way to icons, least needed first, so that recording and
        // streaming stay in reach. The widths fit the longest labels.
        let width = window.viewport_size().width / crate::theme::text_px(1.);
        let replay = self.state.replay;
        let short_history = width < 1160.;
        // The running buffer has a wider button; the history has room for it.
        let width = if replay { width - 60. } else { width };
        let short_view = width < 960.;
        let short_brand = width < 800.;
        let theme = self.theme;
        let tip = move |name: &'static str| crate::components::tooltip::tip(name, theme);
        let label = |short: bool, label: String| if short { String::new() } else { label };
        let busy = self.state.busy;
        let can_undo = self.state.can_undo && !busy;
        let can_redo = self.state.can_redo && !busy;
        let recording = self.state.recording;
        let streaming = self.state.streaming;
        let undo = button(
            self.theme,
            label(short_history, "Undo".into()),
            can_undo,
            Some("undo"),
            None,
        )
        .id("header-undo")
        .when(short_history, |button| button.tooltip(tip("Undo")))
        .when(can_undo, |button| {
            button.on_click(cx.listener(|_, _, _, cx| cx.emit(ComponentEvent::Undo)))
        });
        let redo = button(
            self.theme,
            label(short_history, "Redo".into()),
            can_redo,
            Some("redo"),
            None,
        )
        .id("header-redo")
        .when(short_history, |button| button.tooltip(tip("Redo")))
        .when(can_redo, |button| {
            button.on_click(cx.listener(|_, _, _, cx| cx.emit(ComponentEvent::Redo)))
        });
        let history = ghost_button(self.theme, "history", true, "header-history", "History")
            .on_click(cx.listener(|_, _, _, cx| cx.emit(ComponentEvent::OpenHistory)));
        let info = ghost_button(self.theme, "info", true, "header-info", "Debug console")
            .on_click(cx.listener(|_, _, _, cx| cx.emit(ComponentEvent::OpenDebugConsoleWindow)));
        let settings = ghost_button(self.theme, "settings", true, "header-settings", "Settings")
            .on_click(cx.listener(|_, _, _, cx| cx.emit(ComponentEvent::OpenSettings)));
        // The resolution button opens the floating preview window (the
        // resolution label describes what the window shows).
        let preview = button(
            self.theme,
            label(
                short_view,
                match self.state.canvas {
                    Some((width, height)) => format!("{width}x{height} Preview"),
                    None => "Preview".to_string(),
                },
            ),
            !busy,
            Some("monitor"),
            None,
        )
        .id("header-open-preview")
        .when(short_view, |button| button.tooltip(tip("Preview window")))
        .when(!busy, |button| {
            button.on_click(cx.listener(|_, _, _, cx| {
                cx.emit(ComponentEvent::OpenPreviewInWindow { target_id: None })
            }))
        });
        let studio = button(
            self.theme,
            label(short_view, "Studio".into()),
            !busy,
            Some("layers"),
            self.state.studio_mode.then_some(self.theme.accent_pressed),
        )
        .id("header-studio-toggle")
        .when(short_view, |button| button.tooltip(tip("Studio mode")))
        .when(!busy, |button| {
            button.on_click(cx.listener(|this, _, _, cx| {
                this.state.studio_mode = !this.state.studio_mode;
                cx.emit(ComponentEvent::SetStudioMode(this.state.studio_mode));
                cx.notify();
            }))
        });
        let microphone =
            self.state.mic_muted.map(|muted| {
                let mut theme = self.theme;
                let (icon, tip) = match muted {
                    true => {
                        theme.text_muted = theme.danger;
                        ("mic-off", "Unmute the microphone")
                    }
                    false => ("mic", "Mute the microphone"),
                };
                ghost_button(theme, icon, true, "header-microphone", tip).on_click(cx.listener(
                    move |_, _, _, cx| cx.emit(ComponentEvent::SetMicrophonesMuted(!muted)),
                ))
            });
        let start_replay = ghost_button(
            self.theme,
            "replay",
            !busy,
            "header-replay-start",
            "Start the replay buffer",
        )
        .when(!busy, |button| {
            button.on_click(cx.listener(|_, _, _, cx| cx.emit(ComponentEvent::StartReplay)))
        });
        let save_replay = button(
            self.theme,
            label(short_view, "Save replay".into()),
            !busy,
            Some("replay"),
            Some(self.theme.accent_pressed),
        )
        .id("header-replay-save")
        .when(short_view, |button| button.tooltip(tip("Save replay")))
        .when(!busy, |button| {
            button.on_click(cx.listener(|_, _, _, cx| cx.emit(ComponentEvent::SaveReplay)))
        });
        let stop_replay = ghost_button(
            self.theme,
            "stop",
            !busy,
            "header-replay-stop",
            "Stop the replay buffer",
        )
        .when(!busy, |button| {
            button.on_click(cx.listener(|_, _, _, cx| cx.emit(ComponentEvent::StopReplay)))
        });
        let record = button(
            self.theme,
            if recording {
                "Stop recording"
            } else {
                "Record"
            },
            !busy,
            Some("record"),
            recording.then_some(self.theme.danger),
        )
        .id("header-record-toggle")
        .when(!busy, |button| {
            button.on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(if recording {
                    ComponentEvent::StopRecording
                } else {
                    ComponentEvent::StartRecording
                });
            }))
        });
        let stream = button(
            self.theme,
            if streaming {
                "Stop streaming"
            } else {
                "Go live"
            },
            !busy,
            Some("video"),
            // While live the button drops to a calmer, darker green instead
            // of the bright success accent.
            Some(match streaming {
                true => self.theme.success_active,
                false => self.theme.accent,
            }),
        )
        .id("header-stream-toggle")
        .when(!busy, |button| {
            button.on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(if streaming {
                    ComponentEvent::StopStreaming
                } else {
                    ComponentEvent::StartStreaming
                });
            }))
        });

        let mut actions = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .child(preview)
            .child(studio)
            .children(microphone)
            .child(settings);
        actions = match replay {
            true => actions.child(save_replay).child(stop_replay),
            false => actions.child(start_replay),
        };
        let stream = stream.when(self.theme.festive, |button| {
            button.child(crate::festive::hat(false).right(px(-6.)).top(px(-9.)))
        });
        actions = actions.child(record).child(stream);

        panel(self.theme)
            .flex_row()
            .justify_between()
            .items_center()
            .bg(self.theme.header)
            .when(self.theme.festive, |header| {
                header.relative().child(crate::festive::lights(self.lights))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        // Plan §24: the brand (mark + wordmark) is clickable
                        // and asks before opening the official website.
                        div()
                            .id("header-brand")
                            .flex()
                            .items_center()
                            .gap_2()
                            .cursor_pointer()
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(ComponentEvent::OpenOfficialWebsite);
                            }))
                            .child(
                                // Brand mark (same asset as the boot splash),
                                // tinted like the Svelte header brand.
                                svg()
                                    .path("brand/mark.svg")
                                    .w(px(20.))
                                    .h(px(20.))
                                    .flex_none()
                                    .text_color(self.theme.accent_line()),
                            )
                            .when(self.theme.festive, |brand| {
                                let hat = crate::festive::hat(false);
                                brand.relative().child(hat.left(px(4.)).top(px(-8.)))
                            })
                            .when(!short_brand, |brand| {
                                brand.child(
                                    div().text_color(self.theme.text_strong).child("RevoStream"),
                                )
                            }),
                    )
                    .when(!short_history, |row| row.child(self.state.version.clone()))
                    .child(undo)
                    .child(redo)
                    .child(history)
                    .child(info),
            )
            .child(actions)
    }
}
