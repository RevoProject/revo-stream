//! Names for buttons that show only an icon.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use gpui::{
    div, px, AnyView, App, AppContext, Context, IntoElement, ParentElement, Render, SharedString,
    Styled, Window,
};

use crate::theme::{text_px, RevoTheme};

/// GPUI shows a tooltip this long after the pointer came to rest.
const DELAY: Duration = Duration::from_millis(500);

static LAST_CLICK: Mutex<Option<Instant>> = Mutex::new(None);

/// Call for every mouse press. What was clicked needs no name any more, and
/// the name would cover the menu or dialog that the click opened.
pub fn clicked() {
    *LAST_CLICK.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
}

fn clicked_while_waiting() -> bool {
    LAST_CLICK
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_some_and(|at| at.elapsed() < DELAY + Duration::from_millis(100))
}

struct Tooltip {
    /// `None` shows nothing.
    text: Option<SharedString>,
    theme: RevoTheme,
}

impl Render for Tooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<'_, Self>) -> impl IntoElement {
        // Clear of the pointer, which would cover the first letters.
        div()
            .pt(px(6.))
            .pl(px(6.))
            .children(self.text.clone().map(|text| {
                div()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(self.theme.border_strong)
                    .bg(self.theme.surface_elevated)
                    .text_color(self.theme.text)
                    .text_size(text_px(12.))
                    .child(text)
            }))
    }
}

/// For `.tooltip()` of an element.
pub fn tip(
    text: impl Into<SharedString>,
    theme: RevoTheme,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_, cx| {
        let text = (!clicked_while_waiting()).then(|| text.clone());
        cx.new(|_| Tooltip { text, theme }).into()
    }
}
