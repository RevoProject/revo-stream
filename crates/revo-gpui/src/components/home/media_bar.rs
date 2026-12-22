//! The playback bar of the selected media source, under the scene frame:
//! play/pause, restart, stop (and previous/next for a slideshow), a seek bar
//! and the time. It is there only while that source has playback.

use std::time::{Duration, Instant};

use gpui::{div, prelude::*, px, Context, EventEmitter, IntoElement, Render, SharedString, Window};
use revo_core::service::{MediaAction, MediaState, MediaStatus};

use crate::{actions::ComponentEvent, components::slider::Slider, theme::RevoTheme};

/// Height the bar takes under the frame, which the frame leaves room for.
pub const BAR_HEIGHT_PX: f32 = 30.;

/// How long a seek bar stays where it was put while the engine catches up.
const SCRUB_HOLD: Duration = Duration::from_millis(1500);

/// `3:05`, or `1:02:03` from an hour on.
pub fn clock(ms: u64) -> String {
    let seconds = ms / 1000;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    match hours {
        0 => format!("{minutes}:{seconds:02}"),
        hours => format!("{hours}:{minutes:02}:{seconds:02}"),
    }
}

pub struct MediaBar {
    /// Playback of the sources that have any, as the engine last said.
    pub media: Vec<MediaStatus>,
    /// The selected source, and whether it is a slideshow.
    pub selected: Option<(String, bool)>,
    /// Where the seek bar is being dragged to, or was left until the engine
    /// has caught up: source id, milliseconds, and when it was set.
    pub scrub: Option<(String, u64, Instant)>,
    pub theme: RevoTheme,
}

impl EventEmitter<ComponentEvent> for MediaBar {}

impl MediaBar {
    pub fn new(theme: RevoTheme) -> Self {
        Self {
            media: Vec::new(),
            selected: None,
            scrub: None,
            theme,
        }
    }

    pub fn set_media(&mut self, media: Vec<MediaStatus>) {
        self.media = media;
        if let Some((id, target, since)) = &self.scrub {
            let reached = self
                .media
                .iter()
                .find(|status| &status.id == id)
                .is_none_or(|status| status.time_ms.abs_diff(*target) < 1000);
            if reached || since.elapsed() > SCRUB_HOLD {
                self.scrub = None;
            }
        }
    }

    /// The playback of the selected source, if it has any.
    pub fn active(&self) -> Option<&MediaStatus> {
        let (id, _) = self.selected.as_ref()?;
        self.media.iter().find(|status| &status.id == id)
    }
}

impl Render for MediaBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let Some(status) = self.active().cloned() else {
            return div();
        };
        let slides = self.selected.as_ref().is_some_and(|(_, slides)| *slides);
        let theme = self.theme;
        let id = status.id.clone();
        let playing = status.state == MediaState::Playing;
        let known = status.duration_ms > 0;
        let shown = match &self.scrub {
            Some((scrub_id, target, _)) if scrub_id == &id => *target,
            _ => status.time_ms,
        };
        let button = |name: &'static str, icon: &'static str, action: MediaAction| {
            let id = id.clone();
            div()
                .id(SharedString::from(format!("media-{name}-{id}")))
                .cursor_pointer()
                .px_1p5()
                .py_1()
                .rounded_md()
                .flex()
                .items_center()
                .justify_center()
                .bg(theme.surface_active)
                .child(crate::components::icon::icon(theme.text, icon, 12.))
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.emit(ComponentEvent::ControlMedia {
                        id: id.clone(),
                        action,
                    });
                }))
        };
        let previous = slides.then(|| button("previous", "chevron-left", MediaAction::Previous));
        let next = slides.then(|| button("next", "chevron-right", MediaAction::Next));
        let play = button(
            "play",
            if playing { "pause" } else { "play" },
            if playing {
                MediaAction::Pause
            } else {
                MediaAction::Play
            },
        );
        let restart = button("restart", "restart", MediaAction::Restart);
        let stop = button("stop", "stop", MediaAction::Stop);
        let seek_id = id.clone();
        let this = cx.entity().downgrade();
        let slider = Slider::new(
            format!("media-seek-{id}"),
            shown as f64,
            (0., status.duration_ms.max(1) as f64),
            0.,
            theme,
        )
        .enabled(known)
        .render(window, cx, move |next, done, _, cx| {
            let target = next as u64;
            this.update(cx, |bar, cx| {
                bar.scrub = Some((seek_id.clone(), target, Instant::now()));
                if done {
                    cx.emit(ComponentEvent::ControlMedia {
                        id: seek_id.clone(),
                        action: MediaAction::Seek(target),
                    });
                }
                cx.notify();
            })
            .ok();
        });
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap_1p5()
            .w_full()
            .max_w(px(960.))
            .h(px(BAR_HEIGHT_PX))
            .flex_none()
            .text_size(crate::theme::text_px(11.))
            .text_color(theme.text_secondary)
            .children(previous)
            .child(play)
            .children(next)
            .child(restart)
            .child(stop)
            .child(slider)
            .child(div().flex_none().child(SharedString::from(if known {
                format!("{} / {}", clock(shown), clock(status.duration_ms))
            } else {
                clock(shown)
            })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(time_ms: u64) -> MediaStatus {
        MediaStatus {
            id: "clip".into(),
            state: MediaState::Playing,
            time_ms,
            duration_ms: 60_000,
        }
    }

    #[test]
    fn the_clock_runs_to_hours() {
        assert_eq!(clock(0), "0:00");
        assert_eq!(clock(5_999), "0:05");
        assert_eq!(clock(185_000), "3:05");
        assert_eq!(clock(3_723_000), "1:02:03");
    }

    #[test]
    fn a_seek_bar_holds_its_place_until_the_engine_arrives() {
        let mut bar = MediaBar::new(RevoTheme::future());
        bar.scrub = Some(("clip".into(), 30_000, Instant::now()));
        bar.set_media(vec![status(2_000)]);
        assert!(bar.scrub.is_some(), "still where it was dragged to");
        bar.set_media(vec![status(30_400)]);
        assert!(bar.scrub.is_none(), "the engine is there");
    }

    #[test]
    fn only_the_selected_source_shows_a_bar() {
        let mut bar = MediaBar::new(RevoTheme::future());
        bar.set_media(vec![status(0)]);
        assert!(bar.active().is_none(), "nothing selected");
        bar.selected = Some(("camera".into(), false));
        assert!(bar.active().is_none(), "no playback on it");
        bar.selected = Some(("clip".into(), false));
        assert!(bar.active().is_some());
    }
}
