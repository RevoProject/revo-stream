//! The frame of a window where the desktop draws none. GNOME on Wayland leaves
//! it to the program: without this, a window could not be moved, resized,
//! minimized, or closed with the mouse.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    canvas, div, prelude::*, px, AnyElement, App, CursorStyle, Decorations, DispatchPhase,
    MouseButton, MouseMoveEvent, ResizeEdge, Tiling, Window,
};

use crate::components::icon::icon;
use crate::theme::{text_px, RevoTheme};

const BAR: f32 = 32.;
/// How far from its edge a window can be grabbed to resize it.
const EDGE: f32 = 5.;
const CORNER: f32 = 12.;

/// Puts a title bar and edges around `content` if nobody else draws them.
/// `close` runs for the close button.
pub fn framed(
    title: impl Into<gpui::SharedString>,
    theme: RevoTheme,
    content: impl IntoElement,
    window: &mut Window,
    cx: &mut App,
    close: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let Decorations::Client { tiling } = window.window_decorations() else {
        return content.into_any_element();
    };
    if window.is_fullscreen() {
        return content.into_any_element();
    }
    div()
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .bg(theme.background)
        .child(bar(title, theme, window, cx, close))
        .child(div().flex_1().min_h_0().w_full().child(content))
        .children(edges(tiling, window.is_maximized()).into_iter().map(edge))
        .into_any_element()
}

fn bar(
    title: impl Into<gpui::SharedString>,
    theme: RevoTheme,
    window: &mut Window,
    cx: &mut App,
    close: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    // The window moves once the pointer does, so that a double click still is one.
    let pressed =
        window.use_keyed_state("window-bar-pressed", cx, |_, _| Rc::new(Cell::new(false)));
    let pressed = pressed.read(cx).clone();
    let down = pressed.clone();
    // Seen by the whole window: a quick pointer has left the bar by then.
    let moves = canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, _| {
                if phase != DispatchPhase::Capture || !pressed.take() {
                    return;
                }
                if event.pressed_button == Some(MouseButton::Left) {
                    window.start_window_move();
                }
            });
        },
    );
    let controls = window.window_controls();
    let button = |id: &'static str, picture: &'static str| {
        div()
            .id(id)
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .w(px(40.))
            .h_full()
            .hover(move |style| style.bg(theme.surface_active))
            .child(icon(theme.text, picture, 14.))
    };
    div()
        .id("window-bar")
        .flex_none()
        .flex()
        .items_center()
        .justify_between()
        .h(px(BAR))
        .w_full()
        .pl_3()
        .bg(theme.surface)
        .border_b_1()
        .border_color(theme.border)
        .text_color(theme.text_muted)
        .text_size(text_px(12.))
        .on_mouse_down(MouseButton::Left, move |event, window, _| {
            down.set(event.click_count == 1);
            if event.click_count == 2 {
                window.zoom_window();
            }
        })
        .on_mouse_down(MouseButton::Right, |event, window, _| {
            window.show_window_menu(event.position);
        })
        .child(moves)
        .child(div().flex_1().min_w_0().truncate().child(title.into()))
        .child(
            div()
                .flex()
                .h_full()
                .children(controls.minimize.then(|| {
                    button("window-minimize", "window-minimize")
                        .on_click(|_, window, _| window.minimize_window())
                }))
                .children(controls.maximize.then(|| {
                    button("window-maximize", "window-maximize")
                        .on_click(|_, window, _| window.zoom_window())
                }))
                .child(
                    button("window-close", "close")
                        .on_click(move |_, window, cx| close(window, cx)),
                ),
        )
}

/// The edges that can be dragged: none that touch the screen or another window.
/// Corners come last and so lie over the sides.
fn edges(tiling: Tiling, maximized: bool) -> Vec<ResizeEdge> {
    use ResizeEdge::*;
    if maximized {
        return Vec::new();
    }
    let free = |edge: &ResizeEdge| match edge {
        Top => !tiling.top,
        Bottom => !tiling.bottom,
        Left => !tiling.left,
        Right => !tiling.right,
        TopLeft => !tiling.top && !tiling.left,
        TopRight => !tiling.top && !tiling.right,
        BottomLeft => !tiling.bottom && !tiling.left,
        BottomRight => !tiling.bottom && !tiling.right,
    };
    [
        Top,
        Bottom,
        Left,
        Right,
        TopLeft,
        TopRight,
        BottomLeft,
        BottomRight,
    ]
    .into_iter()
    .filter(free)
    .collect()
}

fn edge(edge: ResizeEdge) -> impl IntoElement {
    use ResizeEdge::*;
    let area = div().absolute().occlude();
    let area = match edge {
        Top => area.top_0().left_0().w_full().h(px(EDGE)),
        Bottom => area.bottom_0().left_0().w_full().h(px(EDGE)),
        Left => area.top_0().left_0().h_full().w(px(EDGE)),
        Right => area.top_0().right_0().h_full().w(px(EDGE)),
        TopLeft => area.top_0().left_0().size(px(CORNER)),
        // Smaller, since the close button is there.
        TopRight => area.top_0().right_0().size(px(EDGE)),
        BottomLeft => area.bottom_0().left_0().size(px(CORNER)),
        BottomRight => area.bottom_0().right_0().size(px(CORNER)),
    };
    area.cursor(match edge {
        Top | Bottom => CursorStyle::ResizeUpDown,
        Left | Right => CursorStyle::ResizeLeftRight,
        TopLeft | BottomRight => CursorStyle::ResizeUpLeftDownRight,
        TopRight | BottomLeft => CursorStyle::ResizeUpRightDownLeft,
    })
    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
        cx.stop_propagation();
        window.start_window_resize(edge);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_free_edges_can_be_dragged() {
        assert_eq!(edges(Tiling::default(), false).len(), 8);
        assert!(edges(Tiling::default(), true).is_empty());
        assert!(edges(Tiling::tiled(), false).is_empty());
        let left_half = Tiling {
            right: false,
            ..Tiling::tiled()
        };
        assert_eq!(edges(left_half, false), [ResizeEdge::Right]);
    }
}
