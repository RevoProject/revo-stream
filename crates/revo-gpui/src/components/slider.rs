//! A horizontal slider: press the track to jump, drag to follow the pointer,
//! also outside the track, until the button is released.
//!
//! The slider keeps no state of its own. The host passes the value in and
//! gets the new one back through `on_change`, which is called for every
//! pointer position (the host decides when a change is final).

use std::{cell::Cell, rc::Rc};

use gpui::{
    div, prelude::*, px, App, Bounds, Context, ElementId, IntoElement, MouseButton, Pixels, Render,
    SharedString, Window,
};

use crate::theme::RevoTheme;

const THUMB: f32 = 12.;
const TRACK: f32 = 4.;
const HEIGHT: f32 = 18.;

/// Marks a drag that started on the slider with this id.
struct SliderDrag(SharedString);

/// What follows the pointer during a drag; paints nothing.
struct DragGhost;

impl Render for DragGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<'_, Self>) -> impl IntoElement {
        div()
    }
}

/// How far along `min..=max` a pointer at `x` is on a track spanning
/// `left..left + width`, snapped to `step` (0 = continuous) and clamped.
pub fn value_at(x: f32, left: f32, width: f32, min: f64, max: f64, step: f64) -> f64 {
    if width <= 0. || max <= min {
        return min;
    }
    let along = f64::from(((x - left) / width).clamp(0., 1.));
    let raw = min + along * (max - min);
    let snapped = if step > 0. {
        min + ((raw - min) / step).round() * step
    } else {
        raw
    };
    snapped.clamp(min, max)
}

/// Where `value` sits along the track, 0 to 1.
pub fn fraction(value: f64, min: f64, max: f64) -> f32 {
    if max <= min {
        return 0.;
    }
    (((value - min) / (max - min)).clamp(0., 1.)) as f32
}

pub struct Slider {
    pub id: SharedString,
    pub value: f64,
    pub min: f64,
    pub max: f64,
    /// 0 for a continuous slider.
    pub step: f64,
    pub enabled: bool,
    pub theme: RevoTheme,
}

impl Slider {
    pub fn new(
        id: impl Into<SharedString>,
        value: f64,
        (min, max): (f64, f64),
        step: f64,
        theme: RevoTheme,
    ) -> Self {
        Self {
            id: id.into(),
            value,
            min,
            max,
            step,
            enabled: true,
            theme,
        }
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn render(
        self,
        on_change: impl Fn(f64, &mut Window, &mut App) + 'static,
    ) -> gpui::AnyElement {
        let Slider {
            id,
            value,
            min,
            max,
            step,
            enabled,
            theme,
        } = self;
        let along = fraction(value, min, max);
        // Painted by this frame's track, read by this frame's listeners.
        let track_bounds: Rc<Cell<Option<Bounds<Pixels>>>> = Rc::default();
        let on_change = Rc::new(on_change);
        let read = {
            let track_bounds = Rc::clone(&track_bounds);
            move |x: Pixels| {
                track_bounds.get().map(|bounds| {
                    value_at(
                        f32::from(x),
                        f32::from(bounds.left()),
                        f32::from(bounds.size.width),
                        min,
                        max,
                        step,
                    )
                })
            }
        };
        let (fill, knob) = if enabled {
            (theme.accent, theme.text_strong)
        } else {
            (theme.border_strong, theme.text_disabled)
        };
        let element_id = ElementId::Name(id.clone());
        let mut root = div()
            .id(element_id)
            .flex()
            .flex_row()
            .items_center()
            .h(px(HEIGHT))
            .min_w(px(80.))
            .flex_1()
            .px(px(THUMB / 2.))
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(TRACK))
                    .rounded_full()
                    .bg(theme.border_subtle)
                    .child(crate::components::popup::probe(&track_bounds))
                    .child(
                        div()
                            .h_full()
                            .w(gpui::relative(along))
                            .rounded_full()
                            .bg(fill),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(-(THUMB - TRACK) / 2.))
                            .left(gpui::relative(along))
                            .ml(px(-THUMB / 2.))
                            .size(px(THUMB))
                            .rounded_full()
                            .bg(knob)
                            .border_1()
                            .border_color(theme.border_strong),
                    ),
            );
        if enabled {
            let down = {
                let on_change = Rc::clone(&on_change);
                let read = read.clone();
                move |event: &gpui::MouseDownEvent, window: &mut Window, cx: &mut App| {
                    if let Some(next) = read(event.position.x) {
                        on_change(next, window, cx);
                    }
                    cx.stop_propagation();
                }
            };
            let drag_id = id.clone();
            root = root
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, down)
                .on_drag(SliderDrag(id), |_, _, _, cx| cx.new(|_| DragGhost))
                .on_drag_move(move |event: &gpui::DragMoveEvent<SliderDrag>, window, cx| {
                    if event.drag(cx).0 != drag_id {
                        return;
                    }
                    if let Some(next) = read(event.event.position.x) {
                        on_change(next, window, cx);
                    }
                });
        }
        root.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointer_maps_to_the_value_and_snaps_to_the_step() {
        assert_eq!(value_at(100., 100., 200., 0., 100., 1.), 0.);
        assert_eq!(value_at(300., 100., 200., 0., 100., 1.), 100.);
        assert_eq!(value_at(200., 100., 200., 0., 100., 1.), 50.);
        // Past either end it stays on the end.
        assert_eq!(value_at(-50., 100., 200., 0., 100., 1.), 0.);
        assert_eq!(value_at(900., 100., 200., 0., 100., 1.), 100.);
        // 37 % of 0..10 in steps of 2.
        assert_eq!(value_at(174., 100., 200., 0., 10., 2.), 4.);
        // A range that does not start at zero.
        assert_eq!(value_at(200., 100., 200., -100., 100., 1.), 0.);
        let continuous = value_at(130., 100., 200., 0., 1., 0.);
        assert!((continuous - 0.15).abs() < 1e-6);
    }

    #[test]
    fn a_degenerate_track_or_range_gives_the_minimum() {
        assert_eq!(value_at(50., 0., 0., 3., 9., 1.), 3.);
        assert_eq!(value_at(50., 0., 100., 5., 5., 1.), 5.);
        assert_eq!(fraction(7., 5., 5.), 0.);
    }

    #[test]
    fn fraction_clamps_into_the_track() {
        assert_eq!(fraction(-100., -100., 100.), 0.);
        assert_eq!(fraction(0., -100., 100.), 0.5);
        assert_eq!(fraction(500., -100., 100.), 1.);
    }
}
