//! Native port of the Tauri preview auxiliary window
//! (`src/routes/preview/+page.svelte`): a self-contained window polling the
//! libobs preview (or one source's output) as raw RGBA frames on the
//! background executor.
//!
//! Mock mode placeholder: the mock backend has no libobs surface to capture,
//! so the poll loop is not started and the surface shows the documented
//! placeholder text instead of frames.

use std::sync::Arc;
#[cfg(feature = "obs-backend")]
use std::time::Duration;

use gpui::{
    div, prelude::*, Context, FocusHandle, IntoElement, Render, RenderImage, SharedString, Task,
    Window,
};

#[cfg(feature = "obs-backend")]
use crate::services::{capture_preview_frame, preview_frame_image, unless_shown};
use crate::services::{AnyBackend, BackendError};
use crate::theme::RevoTheme;
use crate::windows::frame::framed;

/// Frame poll cadence matching the Svelte loop's `scheduleFrame(66)`.
pub const PREVIEW_POLL_INTERVAL_MS: u64 = 66;

/// Documented mock-mode surface: no libobs means no frames to poll.
pub const MOCK_PLACEHOLDER: &str =
    "Mock backend: live preview frames unavailable (placeholder surface)";

/// Typed frame-pipeline state: `Waiting` until the first capture lands,
/// `Ready` once the newest frame is on screen, `Failed` while the capture
/// path errors (mirrors the Svelte error line under the preview image).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreviewFrameState {
    Waiting,
    Ready,
    Failed(String),
}

/// Pure capture-result transition for [`PreviewFrameState`].
pub fn advance_frame_state(captured: Result<(), String>) -> PreviewFrameState {
    match captured {
        Ok(()) => PreviewFrameState::Ready,
        Err(error) => PreviewFrameState::Failed(error),
    }
}

/// Status line for the current backend: mock builds surface a documented
/// placeholder instead of a live capture status.
pub fn initial_status(backend: &AnyBackend) -> String {
    match backend {
        #[cfg(feature = "obs-backend")]
        AnyBackend::Obs(_) => "Preview: polling libobs frames (66ms loop)".into(),
        #[cfg(feature = "obs-backend")]
        AnyBackend::Mock(_) => MOCK_PLACEHOLDER.into(),
        #[cfg(not(feature = "obs-backend"))]
        AnyBackend::Mock(_) => MOCK_PLACEHOLDER.into(),
    }
}

/// Of a projector, which is watched rather than glanced at.
pub const PROJECTOR_POLL_INTERVAL_MS: u64 = 33;

pub struct PreviewWindow {
    /// Fills a monitor, with nothing but the picture; the focus is for Esc.
    projector: Option<FocusHandle>,
    pub source_id: Option<String>,
    /// Of the source, for the title.
    pub name: Option<String>,
    pub frame_image: Option<Arc<RenderImage>>,
    retirement: crate::components::frame_retirement::FrameRetirement,
    /// Pixels the frame area can show, measured on the last render.
    frame_size: (u32, u32),
    pub frame_state: PreviewFrameState,
    pub status: String,
    pub theme: RevoTheme,
    /// Owned poll-loop task. Dropping the view drops the handle, which
    /// cancels the loop immediately.
    poll_task: Option<Task<()>>,
}

impl PreviewWindow {
    pub fn new(
        backend: AnyBackend,
        source_id: Option<String>,
        name: Option<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let theme = RevoTheme::future();
        let mut window = Self {
            projector: None,
            source_id,
            name,
            frame_image: None,
            retirement: Default::default(),
            frame_size: (1280, 720),
            frame_state: PreviewFrameState::Waiting,
            status: initial_status(&backend),
            theme,
            poll_task: None,
        };
        window.poll_task = Some(window.spawn_poll(backend, cx));
        window
    }

    pub fn projector(
        backend: AnyBackend,
        source_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut projector = Self::new(backend, source_id, None, cx);
        let focus = cx.focus_handle();
        focus.focus(window);
        projector.projector = Some(focus);
        projector
    }

    /// Starts the bounded frame-poll loop only when a libobs backend is
    /// linked; the loop captures on the background executor and lands the
    /// newest frame on the foreground context. Cancels on view drop.
    fn spawn_poll(&self, backend: AnyBackend, cx: &mut Context<Self>) -> Task<()> {
        #[cfg(feature = "obs-backend")]
        if matches!(backend, AnyBackend::Obs(_)) {
            return cx.spawn(async move |window, cx| loop {
                let begun = std::time::Instant::now();
                // Another source may have been chosen meanwhile.
                let wanted = window.read_with(cx, |window, _| {
                    let shown = window.frame_image.clone();
                    (
                        window.source_id.clone(),
                        window.frame_size,
                        window.projector.is_some(),
                        shown,
                    )
                });
                let Ok((source_id, size, projector, shown)) = wanted else {
                    return;
                };
                let backend = backend.clone();
                let captured = cx
                    .background_executor()
                    .spawn(async move {
                        let frame = capture_preview_frame(&backend, source_id.as_deref(), size)?;
                        Ok(preview_frame_image(frame)
                            .and_then(|image| unless_shown(image, shown.as_ref())))
                    })
                    .await;
                let alive = window
                    .update(cx, |window, cx| window.apply_capture(captured, cx))
                    .is_ok();
                if !alive {
                    return;
                }
                // The time the picture took is part of the pace.
                let pace = Duration::from_millis(match projector {
                    true => PROJECTOR_POLL_INTERVAL_MS,
                    false => PREVIEW_POLL_INTERVAL_MS,
                });
                let rest = pace.saturating_sub(begun.elapsed());
                cx.background_executor()
                    .timer(rest.max(Duration::from_millis(2)))
                    .await;
            });
        }
        #[cfg(feature = "obs-backend")]
        {
            let _ = cx;
        }
        #[cfg(not(feature = "obs-backend"))]
        {
            let _ = (backend, cx);
        }
        Task::ready(())
    }

    /// Applies one capture round: refreshes the newest frame on success or
    /// records the failure text (the Svelte window keeps the last frame and
    /// shows the error underneath).
    pub fn apply_capture(
        &mut self,
        captured: Result<Option<Arc<RenderImage>>, BackendError>,
        cx: &mut Context<'_, Self>,
    ) {
        match captured {
            // The picture on screen is still the right one.
            Ok(None) if self.frame_state == PreviewFrameState::Ready => return,
            Ok(image) => {
                self.frame_image = image.or(self.frame_image.take());
                self.frame_state = advance_frame_state(Ok(()));
                self.status = "Live preview".into();
            }
            Err(error) => {
                self.frame_state = advance_frame_state(Err(error.to_string()));
            }
        }
        cx.notify();
    }
}

/// The status/error line shown under the frame surface.
pub fn status_line(status: &str, frame_state: &PreviewFrameState) -> String {
    match frame_state {
        PreviewFrameState::Failed(error) => error.clone(),
        _ => status.to_owned(),
    }
}

impl Render for PreviewWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        self.retirement.rendered(&self.frame_image, window);
        let viewport = window.viewport_size();
        self.frame_size = crate::services::preview_request_size(
            (f32::from(viewport.width), f32::from(viewport.height)),
            window.scale_factor(),
            Some("high"),
        );
        let theme = self.theme;
        let status_text = status_line(&self.status, &self.frame_state);
        if let Some(focus) = &self.projector {
            let failed = match &self.frame_state {
                PreviewFrameState::Failed(error) => Some(error.clone()),
                _ => None,
            };
            return div()
                .id("projector")
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .bg(gpui::black())
                .text_color(gpui::white())
                .cursor(gpui::CursorStyle::None)
                .track_focus(focus)
                .on_key_down(|event: &gpui::KeyDownEvent, window, _| {
                    if event.keystroke.key == "escape" {
                        window.remove_window();
                    }
                })
                .on_click(|event, window, _| {
                    if event.click_count() == 2 {
                        window.remove_window();
                    }
                })
                .children(failed)
                .children(self.frame_image.as_ref().map(|frame| {
                    gpui::img(Arc::clone(frame))
                        .size_full()
                        .object_fit(gpui::ObjectFit::Contain)
                }))
                .into_any_element();
        }

        let mut root = div()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .size_full()
            .bg(theme.background)
            .text_color(theme.text);

        root = match &self.frame_image {
            Some(frame) => root.child(
                div()
                    .id("preview-window-frame")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        gpui::img(Arc::clone(frame))
                            .size_full()
                            .object_fit(gpui::ObjectFit::Contain),
                    ),
            ),
            None => root.child(
                div()
                    .text_color(theme.text_muted)
                    .child(status_placeholder_text(&self.frame_state)),
            ),
        };

        // A picture says for itself that it is there.
        let shown = self.frame_state == PreviewFrameState::Ready;
        let content = root.children((!shown).then(|| {
            div()
                .text_color(match &self.frame_state {
                    PreviewFrameState::Failed(_) => theme.danger,
                    _ => theme.text_muted,
                })
                .child(SharedString::from(status_text))
        }));
        framed(
            window_title(self.name.as_deref()),
            theme,
            content,
            window,
            cx,
            |window, _| window.remove_window(),
        )
        .into_any_element()
    }
}

pub fn window_title(source: Option<&str>) -> String {
    match source {
        Some(name) => format!("Preview: {name} - RevoStream"),
        None => "Preview - RevoStream".into(),
    }
}

/// Surface text for the frame area while no decoded frame is available.
pub fn status_placeholder_text(frame_state: &PreviewFrameState) -> &'static str {
    match frame_state {
        PreviewFrameState::Waiting => "Waiting for first frame...",
        PreviewFrameState::Ready | PreviewFrameState::Failed(_) => MOCK_PLACEHOLDER,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_state_transitions_cover_waiting_ready_and_failed() {
        let state = advance_frame_state(Ok(()));
        assert_eq!(state, PreviewFrameState::Ready);

        let state = advance_frame_state(Err("capture failed".into()));
        assert_eq!(state, PreviewFrameState::Failed("capture failed".into()));

        let recovered = advance_frame_state(Ok(()));
        assert_eq!(recovered, PreviewFrameState::Ready);
    }

    #[test]
    fn mock_backend_starts_in_placeholder_state_without_loop() {
        assert_eq!(initial_status(&AnyBackend::mock()), MOCK_PLACEHOLDER);
    }

    #[test]
    fn status_line_surfaces_capture_errors_over_status_text() {
        assert_eq!(
            status_line("Live preview", &PreviewFrameState::Ready),
            "Live preview"
        );
        assert_eq!(
            status_line("Live preview", &PreviewFrameState::Failed("boom".into())),
            "boom"
        );
        assert_eq!(
            status_line("Starting", &PreviewFrameState::Waiting),
            "Starting"
        );
    }

    #[test]
    fn placeholder_text_tracks_waiting_state() {
        assert_eq!(
            status_placeholder_text(&PreviewFrameState::Waiting),
            "Waiting for first frame..."
        );
        assert_eq!(
            status_placeholder_text(&PreviewFrameState::Ready),
            MOCK_PLACEHOLDER
        );
    }
}
