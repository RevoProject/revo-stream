//! Scrolling container with a visible bar at its right edge.
//!
//! GPUI scrolls but draws no scrollbar. The bar is thin until the pointer is
//! over it, can be dragged, and a click beside the thumb moves by a page. It
//! only exists while the content does not fit.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    canvas, div, fill, point, prelude::*, px, size, App, Bounds, Div, ElementId, HitboxBehavior,
    IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels,
    RenderOnce, ScrollHandle, Window,
};

use crate::theme::RevoTheme;

/// Width of the strip that takes the pointer.
pub const BAR_WIDTH: f32 = 12.;
const THIN: f32 = 4.;
const WIDE: f32 = 8.;
const MIN_THUMB: f32 = 28.;

/// Where the thumb is within a track of this length: offset and length.
fn thumb(track: f32, viewport: f32, overflow: f32, scrolled: f32) -> (f32, f32) {
    let length = (track * viewport / (viewport + overflow))
        .max(MIN_THUMB)
        .min(track);
    let share = (scrolled / overflow).clamp(0., 1.);
    ((track - length) * share, length)
}

/// The bar alone, for a container that tracks this handle itself.
#[derive(IntoElement)]
pub struct ScrollBar {
    id: ElementId,
    theme: RevoTheme,
    handle: ScrollHandle,
}

impl ScrollBar {
    pub fn new(id: impl Into<ElementId>, theme: RevoTheme, handle: &ScrollHandle) -> Self {
        Self {
            id: id.into(),
            theme,
            handle: handle.clone(),
        }
    }
}

impl RenderOnce for ScrollBar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id, cx, |_, _| BarState {
            handle: ScrollHandle::new(),
            grabbed: Rc::default(),
            hovered: Rc::default(),
        });
        let state = state.read(cx);
        scrollbar(
            self.handle,
            state.grabbed.clone(),
            state.hovered.clone(),
            self.theme,
        )
    }
}

struct BarState {
    handle: ScrollHandle,
    /// Distance from the pointer to the top of the thumb while it is dragged.
    grabbed: Rc<Cell<Option<f32>>>,
    hovered: Rc<Cell<bool>>,
}

#[derive(IntoElement)]
pub struct ScrollArea {
    id: ElementId,
    theme: RevoTheme,
    base: Div,
    content: Div,
    handle: Option<ScrollHandle>,
}

impl ScrollArea {
    /// The content, usually a column, scrolls inside an area that takes the
    /// remaining height of its flex column.
    pub fn new(id: impl Into<ElementId>, theme: RevoTheme, content: Div) -> Self {
        Self {
            id: id.into(),
            theme,
            base: div().flex_auto(),
            content,
            handle: None,
        }
    }

    /// Scrolls through this handle instead of one of its own.
    pub fn track(mut self, handle: &ScrollHandle) -> Self {
        self.handle = Some(handle.clone());
        self
    }

    /// Changes the outer box, e.g. limits its height.
    pub fn outer(mut self, change: impl FnOnce(Div) -> Div) -> Self {
        self.base = change(self.base);
        self
    }
}

impl RenderOnce for ScrollArea {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state =
            window.use_keyed_state(ElementId::from((self.id.clone(), "bar")), cx, |_, _| {
                BarState {
                    handle: ScrollHandle::new(),
                    grabbed: Rc::default(),
                    hovered: Rc::default(),
                }
            });
        let state = state.read(cx);
        let handle = self.handle.unwrap_or_else(|| state.handle.clone());
        let bar = scrollbar(
            handle.clone(),
            state.grabbed.clone(),
            state.hovered.clone(),
            self.theme,
        );
        self.base
            .relative()
            .flex()
            .flex_col()
            .min_h_0()
            .min_w_0()
            .child(
                div()
                    .id(self.id)
                    .flex_auto()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .track_scroll(&handle)
                    // Keeps the content clear of the bar.
                    .child(self.content.pr(px(BAR_WIDTH + 2.)).flex_none()),
            )
            .child(bar)
    }
}

fn scrollbar(
    handle: ScrollHandle,
    grabbed: Rc<Cell<Option<f32>>>,
    hovered: Rc<Cell<bool>>,
    theme: RevoTheme,
) -> impl IntoElement {
    let measured = handle.clone();
    let area = canvas(
        move |bounds: Bounds<Pixels>, window, _| {
            let overflow = f32::from(measured.max_offset().height);
            let track = f32::from(bounds.size.height);
            (overflow >= 1. && track > MIN_THUMB).then(|| {
                let scrolled = -f32::from(measured.offset().y);
                let (top, length) = thumb(track, track, overflow, scrolled);
                let hitbox = window.insert_hitbox(bounds, HitboxBehavior::BlockMouse);
                (hitbox, overflow, track, top, length)
            })
        },
        move |bounds, metrics, window, _| {
            let Some((hitbox, overflow, track, top, length)) = metrics else {
                grabbed.set(None);
                return;
            };
            let active = hitbox.is_hovered(window) || grabbed.get().is_some();
            hovered.set(active);
            let width = if active { WIDE } else { THIN };
            let left = bounds.right() - px(width + 2.);
            if active {
                let track = Bounds {
                    origin: point(left, bounds.top()),
                    size: size(px(width), bounds.size.height),
                };
                window.paint_quad(fill(track, theme.surface_active).corner_radii(px(width / 2.)));
            }
            let bar = Bounds {
                origin: point(left, bounds.top() + px(top)),
                size: size(px(width), px(length)),
            };
            let color = match (grabbed.get().is_some(), active) {
                (true, _) => theme.accent,
                (false, true) => theme.text_secondary,
                (false, false) => theme.text_muted,
            };
            window.paint_quad(fill(bar, color).corner_radii(px(width / 2.)));

            let scroll_to = {
                let handle = handle.clone();
                move |thumb_top: f32| {
                    let share = (thumb_top / (track - length).max(1.)).clamp(0., 1.);
                    handle.set_offset(point(handle.offset().x, px(-share * overflow)));
                }
            };
            let view = window.current_view();
            window.on_mouse_event({
                let (hitbox, grabbed, scroll_to, handle) = (
                    hitbox.clone(),
                    grabbed.clone(),
                    scroll_to.clone(),
                    handle.clone(),
                );
                move |event: &MouseDownEvent, phase, window, cx| {
                    if !phase.bubble()
                        || event.button != MouseButton::Left
                        || !hitbox.is_hovered(window)
                    {
                        return;
                    }
                    let at = f32::from(event.position.y - bounds.top());
                    if (top..=top + length).contains(&at) {
                        grabbed.set(Some(at - top));
                    } else {
                        let page = if at < top { -track } else { track };
                        let scrolled = (-f32::from(handle.offset().y) + page * 0.9).max(0.);
                        scroll_to(thumb(track, track, overflow, scrolled).0);
                    }
                    cx.stop_propagation();
                    cx.notify(view);
                }
            });
            window.on_mouse_event({
                let grabbed = grabbed.clone();
                let hovered = hovered.clone();
                move |event: &MouseMoveEvent, phase, window, cx| {
                    if !phase.capture() {
                        return;
                    }
                    match grabbed.get() {
                        Some(_) if event.pressed_button != Some(MouseButton::Left) => {
                            // Released outside the window.
                            grabbed.set(None);
                            cx.notify(view);
                        }
                        Some(offset) => {
                            scroll_to(f32::from(event.position.y - bounds.top()) - offset);
                            cx.stop_propagation();
                            cx.notify(view);
                        }
                        None if hitbox.is_hovered(window) != hovered.get() => cx.notify(view),
                        None => {}
                    }
                }
            });
            window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                if phase.capture() && grabbed.take().is_some() {
                    cx.notify(view);
                }
            });
        },
    );
    div()
        .absolute()
        .top_0()
        .right_0()
        .bottom_0()
        .w(px(BAR_WIDTH))
        .child(area.size_full())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Modifiers, TestAppContext};

    #[test]
    fn the_thumb_covers_the_track_from_end_to_end() {
        assert_eq!(thumb(100., 100., 100., 0.), (0., 50.));
        assert_eq!(thumb(100., 100., 100., 100.), (50., 50.));
        // Never too small to hold, never longer than its track.
        assert_eq!(thumb(100., 100., 100_000., 0.).1, MIN_THUMB);
        assert_eq!(thumb(20., 20., 100., 0.).1, 20.);
    }

    struct Page(ScrollHandle, f32);
    impl gpui::Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            div().flex().flex_col().w(px(200.)).h(px(100.)).child(
                ScrollArea::new(
                    "page",
                    RevoTheme::future(),
                    div().child(div().h(px(self.1)).w_full()),
                )
                .track(&self.0),
            )
        }
    }

    #[gpui::test]
    fn the_bar_drags_pages_and_hides(cx: &mut TestAppContext) {
        let handle = ScrollHandle::new();
        let (page, cx) = cx.add_window_view({
            let handle = handle.clone();
            move |_, _| Page(handle, 400.)
        });
        cx.run_until_parked();
        assert_eq!(handle.max_offset().height, px(300.));
        let at = |y| point(px(194.), px(y));
        let (left, none) = (MouseButton::Left, Modifiers::default());
        // The thumb is 28 high: 72 px of travel stand for 300 px of content.
        cx.simulate_mouse_down(at(10.), left, none);
        cx.simulate_mouse_move(at(46.), Some(left), none);
        assert_eq!(handle.offset().y, px(-150.));
        cx.simulate_mouse_move(at(900.), Some(left), none);
        cx.simulate_mouse_up(at(900.), left, none);
        assert_eq!(handle.offset().y, px(-300.));
        cx.simulate_mouse_move(at(10.), None, none);
        assert_eq!(handle.offset().y, px(-300.), "released");
        // Above the thumb: one page up.
        cx.simulate_mouse_down(at(5.), left, none);
        cx.simulate_mouse_up(at(5.), left, none);
        let offset = f32::from(handle.offset().y);
        assert!((offset + 210.).abs() < 1., "{offset}");
        page.update(cx, |page, cx| {
            page.1 = 50.;
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(handle.max_offset().height, px(0.));
    }
}
