//! What to do with the data of a version that kept it in another place.

use gpui::{div, prelude::*, px, Context, EventEmitter, PathPromptOptions, SharedString, Window};

use crate::components::modal_shell::{action_button, ButtonKind};
use crate::theme::{text_px, RevoTheme};

#[derive(Clone, Debug, PartialEq)]
pub enum MigrationEvent {
    Move(String),
    /// Begin anew, only offered at the first start.
    New,
    Close,
}

pub struct MigrationModal {
    theme: RevoTheme,
    /// The folder of the older version.
    pub from: Option<String>,
    /// Asked at the start, not opened from the settings.
    pub first_start: bool,
    /// The engine is being replaced.
    pub moving: bool,
}

impl EventEmitter<MigrationEvent> for MigrationModal {}

impl MigrationModal {
    pub fn new(from: Option<String>, first_start: bool, theme: RevoTheme) -> Self {
        Self {
            theme,
            from,
            first_start,
            moving: false,
        }
    }

    pub fn accept(&mut self, cx: &mut Context<Self>) {
        let Some(from) = self.from.clone().filter(|_| !self.moving) else {
            return;
        };
        self.moving = true;
        cx.emit(MigrationEvent::Move(from));
        cx.notify();
    }

    /// Escape. The first question needs an answer.
    pub fn dismiss(&mut self, cx: &mut Context<Self>) {
        if !self.first_start && !self.moving {
            cx.emit(MigrationEvent::Close);
        }
    }

    fn browse(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Folder of the older version".into()),
        });
        cx.spawn(async move |modal, cx| {
            let picked = receiver.await.ok().and_then(|result| result.ok().flatten());
            let Some(path) = picked.and_then(|paths| paths.into_iter().next()) else {
                return;
            };
            let _ = modal.update(cx, |modal, cx| {
                modal.from = Some(path.to_string_lossy().into_owned());
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for MigrationModal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = self.theme;
        let text = match self.first_start {
            true => {
                "Since version 0.6.2, RevoStream keeps its data in a different folder. \
                 Choose what to do with your settings and scenes."
            }
            false => {
                "Loads the settings, scenes, and passwords of an older version. They replace \
                 the current ones."
            }
        };
        let kept = match self.first_start {
            true => "The old folder stays as a backup.",
            false => "The old folder stays, and a copy of the current data is kept beside it.",
        };
        let from = self
            .from
            .clone()
            .unwrap_or_else(|| "No folder chosen".into());
        let small = |text: SharedString| {
            div()
                .w_full()
                .text_color(theme.text_muted)
                .text_size(text_px(12.))
                .child(text)
        };
        let idle = !self.moving;
        let mut buttons = div().flex().justify_end().gap_2();
        if self.first_start {
            buttons = buttons.child(
                action_button(
                    "migration-new",
                    "New configuration",
                    ButtonKind::Plain,
                    idle,
                    theme,
                )
                .when(idle, |button| {
                    button.on_click(cx.listener(|_, _, _, cx| cx.emit(MigrationEvent::New)))
                }),
            );
        } else {
            buttons = buttons
                .child(
                    action_button(
                        "migration-browse",
                        "Choose folder…",
                        ButtonKind::Plain,
                        idle,
                        theme,
                    )
                    .when(idle, |button| {
                        button.on_click(cx.listener(|this, _, _, cx| this.browse(cx)))
                    }),
                )
                .child(
                    action_button("migration-cancel", "Cancel", ButtonKind::Plain, idle, theme)
                        .when(idle, |button| {
                            button.on_click(cx.listener(|this, _, _, cx| this.dismiss(cx)))
                        }),
                );
        }
        let ready = idle && self.from.is_some();
        let label = if self.moving {
            "Moving…"
        } else {
            "Move data"
        };
        buttons = buttons.child(
            action_button("migration-move", label, ButtonKind::Primary, ready, theme)
                .when(ready, |button| {
                    button.on_click(cx.listener(|this, _, _, cx| this.accept(cx)))
                }),
        );
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme.overlay)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .p_5()
                    // A fixed width: text that wraps is measured too low without.
                    .w(px(480.))
                    .rounded_lg()
                    .border_1()
                    .border_color(theme.border_strong)
                    .bg(theme.surface)
                    .text_color(theme.text)
                    .child(
                        div()
                            .text_size(text_px(16.))
                            .text_color(theme.text_strong)
                            .child("Migration data"),
                    )
                    .child(div().w_full().text_size(text_px(13.)).child(text))
                    .child(
                        small(from.into())
                            .px_3()
                            .py_2()
                            .rounded_md()
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.background),
                    )
                    .child(small(kept.into()))
                    .child(buttons),
            )
    }
}
