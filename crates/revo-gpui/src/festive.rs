//! The Christmas look: colors, snow on the buttons, a few hats, and a string of
//! lights below the header. It applies by itself from 24 December to 6 January, over
//! the chosen theme, and can be switched off in Settings > Look.
//!
//! Nothing here is drawn as a path: GPUI goes over the whole window for each group
//! of those, which without a GPU doubled the work.

use std::time::Duration;

use gpui::{canvas, div, fill, point, prelude::*, px, rgb, size, Bounds, Div, Pixels, Rgba};

use crate::theme::RevoTheme;

/// `ui_profile` key; only "false" switches the look off.
pub const PROFILE_KEY: &str = "festive_look";

/// Time between two changes of the lights. Each one draws the window again, so
/// they fade in few small steps.
pub const STEP: Duration = Duration::from_millis(1000);

/// Steps until the lights are as they were.
const CYCLE: u32 = 12;

const SNOW: u32 = 0xf4f8fb;

pub fn in_season((month, day): (u32, u32)) -> bool {
    (month == 12 && day >= 24) || (month == 1 && day <= 6)
}

/// Month and day where the user is.
pub fn today() -> (u32, u32) {
    // Tests must not depend on when they run.
    if cfg!(test) {
        return (6, 15);
    }
    // SAFETY: both functions only write to the values they are given, and all
    // fields of `tm` may be zero.
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut local: libc::tm = std::mem::zeroed();
        #[cfg(unix)]
        let known = !libc::localtime_r(&now, &mut local).is_null();
        #[cfg(windows)]
        let known = libc::localtime_s(&mut local, &now) == 0;
        match known {
            true => (local.tm_mon as u32 + 1, local.tm_mday as u32),
            false => (6, 15),
        }
    }
}

/// Lays snow on the upper edge of a button.
pub fn snowy<E: Styled + ParentElement>(button: E, theme: RevoTheme) -> E {
    if !theme.festive {
        return button;
    }
    let snow = canvas(
        |_, _, _| {},
        |bounds: Bounds<Pixels>, _, window, _| {
            let width = f32::from(bounds.size.width);
            let mut heap = |from: f32, to: f32, depth: f32, radius: f32| {
                let at = bounds.origin + point(px(from), px(-1.));
                let quad = fill(
                    Bounds::new(at, size(px((to - from).max(0.)), px(depth + 1.))),
                    rgb(SNOW),
                );
                window.paint_quad(quad.corner_radii(px(radius)));
            };
            // Away from the round corners.
            heap(2., width - 2., 2., 1.5);
            for (from, to, depth) in drifts(width) {
                heap(from, to, depth, (depth + 1.) / 2.);
            }
        },
    );
    // A canvas takes no clicks.
    button
        .relative()
        .child(snow.absolute().top_0().left_0().right_0().h(px(6.)))
}

/// Where the snow hangs down: start, end, and how far.
fn drifts(width: f32) -> Vec<(f32, f32, f32)> {
    const SHAPES: [(f32, f32); 5] = [(13., 5.), (9., 3.5), (17., 5.5), (10., 4.), (12., 3.)];
    let mut all = Vec::new();
    let (mut x, end) = (2., width - 2.);
    for (wide, depth) in SHAPES.into_iter().cycle() {
        if x >= end {
            break;
        }
        // The last one takes what is left when that is little.
        let to = if end - x < wide + 6. { end } else { x + wide };
        all.push((x, to, depth));
        x = to;
    }
    all
}

/// Santa's hat, 18 by 14 pixels, for the corner of something. Its tip hangs to
/// the right, or to the left when `flipped`.
pub fn hat(flipped: bool) -> gpui::Canvas<()> {
    canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, _, window, cx| {
            let at = |x: f32, y: f32| {
                let x = if flipped { 18. - x } else { x };
                bounds.origin + point(px(x), px(y))
            };
            let cloth = match flipped {
                true => "icons/hat-left.svg",
                false => "icons/hat.svg",
            };
            let color = rgb(0xcf3440).into();
            let _ = window.paint_svg(bounds, cloth.into(), Default::default(), color, cx);
            let mut fur = |x: f32, y: f32, width: f32, height: f32| {
                let corner = at(if flipped { x + width } else { x }, y);
                let quad = fill(Bounds::new(corner, size(px(width), px(height))), rgb(SNOW));
                window.paint_quad(quad.corner_radii(px(height / 2.)));
            };
            fur(0.5, 9.5, 14., 4.);
            fur(14., 6., 4., 4.);
        },
    )
    .absolute()
    .w(px(18.))
    .h(px(14.))
}

/// The lights, hanging from the lower edge of the element they are put in.
/// `step` counts the changes; without it they glow evenly.
pub fn lights(step: Option<u32>) -> Div {
    const COLORS: [u32; 4] = [0xe0525c, 0xf2c14e, 0x4fb477, 0xf3ead7];
    const SPACING: f32 = 34.;
    let string = canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, _, window, _| {
            let count = (f32::from(bounds.size.width) / SPACING).floor().max(1.) as usize;
            let spacing = f32::from(bounds.size.width) / count as f32;
            // The wire sags between two bulbs, in steps of a pixel.
            const WIRE: [(f32, f32, f32); 5] = [
                (0., 0.12, 1.),
                (0.12, 0.3, 2.),
                (0.3, 0.7, 3.),
                (0.7, 0.88, 2.),
                (0.88, 1., 1.),
            ];
            for index in 0..=count {
                for (from, to, y) in WIRE {
                    let along = |part: f32| {
                        ((index as f32 - 0.5 + part) * spacing).clamp(0., count as f32 * spacing)
                    };
                    let at = bounds.origin + point(px(along(from)), px(y - 0.5));
                    let length = px(along(to) - along(from));
                    window.paint_quad(fill(Bounds::new(at, size(length, px(1.))), rgb(0x3a6b4f)));
                }
            }
            let mut dot = |x: f32, y: f32, width: f32, height: f32, color: Rgba| {
                let at = bounds.origin + point(px(x - width / 2.), px(y));
                let quad = fill(Bounds::new(at, size(px(width), px(height))), color);
                window.paint_quad(quad.corner_radii(px(width.min(height) / 2.)));
            };
            for index in 0..count {
                let x = (index as f32 + 0.5) * spacing;
                let glow = brightness(step, index);
                let color = |alpha| Rgba {
                    a: alpha,
                    ..rgb(COLORS[index % COLORS.len()])
                };
                dot(x, 0., 10., 8., color(0.18 * glow));
                dot(x, 1., 5., 6., color(glow));
            }
        },
    );
    div()
        .absolute()
        .left(px(12.))
        .right(px(12.))
        .bottom(px(-9.))
        .h(px(9.))
        .child(string.size_full())
}

/// Between 0.5 and 0.9; neighbors take turns.
fn brightness(step: Option<u32>, light: usize) -> f32 {
    let Some(step) = step else {
        return 0.75;
    };
    let turn = (step % CYCLE) as f32 / CYCLE as f32 + light as f32 / 3.;
    0.7 + 0.2 * (turn * std::f32::consts::TAU).sin()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_season_spans_the_new_year() {
        for day in [(12, 24), (12, 31), (1, 1), (1, 6)] {
            assert!(in_season(day), "{day:?}");
        }
        for day in [(12, 23), (1, 7), (6, 15), (11, 24), (2, 1)] {
            assert!(!in_season(day), "{day:?}");
        }
    }

    #[test]
    fn lights_fade_gently() {
        for light in 0..4 {
            for step in 0..CYCLE {
                let now = brightness(Some(step), light);
                let next = brightness(Some(step + 1), light);
                assert!((0.5..=0.9).contains(&now));
                assert!((next - now).abs() < 0.12, "no blinking");
            }
        }
        assert_eq!(brightness(None, 0), brightness(None, 1));
    }

    #[test]
    fn snow_covers_the_edge_without_gaps() {
        for width in [20., 30., 78., 180.] {
            let all = drifts(width);
            assert_eq!((all[0].0, all[all.len() - 1].1), (2., width - 2.));
            assert!(all.windows(2).all(|pair| pair[0].1 == pair[1].0));
            assert!(all.iter().all(|(from, to, _)| from < to));
        }
        assert!(drifts(0.).is_empty());
    }
}
