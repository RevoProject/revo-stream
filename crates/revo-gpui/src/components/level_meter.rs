//! The level meter of an audio channel: a dB scale from -60 to 0 with the
//! usual green, yellow and red zones, ballistics that rise at once and fall
//! smoothly, and a peak mark that holds for a moment.

use std::time::{Duration, Instant};

use gpui::{div, prelude::*, px, relative, SharedString};

use crate::theme::RevoTheme;

/// Quietest level shown, in dB; the engine's percent scale starts there.
pub const FLOOR_DB: f32 = -60.0;
/// Where yellow and red begin, in dB.
const WARNING_DB: f32 = -20.0;
const DANGER_DB: f32 = -9.0;
/// How fast the bar falls, in dB per second.
const FALL_DB_PER_S: f32 = 24.0;
/// How long the peak mark stays before it falls.
const PEAK_HOLD: Duration = Duration::from_millis(1500);
/// Marks of the scale, in dB.
const SCALE: [i32; 7] = [-60, -50, -40, -30, -20, -10, 0];
const SEGMENTS: usize = 48;
/// Room for the letter of a side, left of its bar.
const SIDE_WIDTH: f32 = 12.;

/// Percent of the meter's range (0 to 100) for a level in dB.
pub fn percent_of_db(db: f32) -> f32 {
    ((db - FLOOR_DB) / -FLOOR_DB * 100.).clamp(0., 100.)
}

/// The level in dB for a percent of the meter's range.
pub fn db_of_percent(percent: f32) -> f32 {
    percent.clamp(0., 100.) / 100. * -FLOOR_DB + FLOOR_DB
}

/// "-12 dB", or "-∞" for silence.
pub fn db_label(percent: f32) -> String {
    if percent <= 0.05 {
        return "-∞".to_string();
    }
    format!("{:.0} dB", db_of_percent(percent))
}

/// What a meter shows, and how it got there.
#[derive(Clone, Copy, Debug)]
pub struct Ballistics {
    /// The newest level the engine reported, in percent.
    pub target: f32,
    pub shown: f32,
    pub peak: f32,
    peak_at: Instant,
    at: Instant,
}

impl Ballistics {
    pub fn new(now: Instant) -> Self {
        Self {
            target: 0.,
            shown: 0.,
            peak: 0.,
            peak_at: now,
            at: now,
        }
    }

    /// Moves the bar and the peak mark to `now`.
    pub fn advance(&mut self, now: Instant) {
        let seconds = now.saturating_duration_since(self.at).as_secs_f32();
        self.at = now;
        let fall = FALL_DB_PER_S / -FLOOR_DB * 100. * seconds;
        self.shown = if self.target >= self.shown {
            self.target
        } else {
            (self.shown - fall).max(self.target)
        };
        if self.shown >= self.peak {
            self.peak = self.shown;
            self.peak_at = now;
        } else if now.saturating_duration_since(self.peak_at) > PEAK_HOLD {
            self.peak = (self.peak - fall).max(self.shown);
        }
    }

    /// Whether it still moves with no new level coming in.
    pub fn moving(&self) -> bool {
        self.shown > self.target || self.peak > self.shown
    }
}

fn zone_color(percent: f32, theme: &RevoTheme) -> gpui::Rgba {
    if percent >= percent_of_db(DANGER_DB) {
        theme.danger
    } else if percent >= percent_of_db(WARNING_DB) {
        theme.warning
    } else {
        theme.success
    }
}

/// One side's bar with its zones, segments and peak mark.
fn bar(level: f32, peak: f32, theme: RevoTheme) -> gpui::Div {
    let level = level.clamp(0., 100.);
    let peak = peak.clamp(0., 100.);
    let zones = [
        (0., percent_of_db(WARNING_DB), theme.success),
        (
            percent_of_db(WARNING_DB),
            percent_of_db(DANGER_DB),
            theme.warning,
        ),
        (percent_of_db(DANGER_DB), 100., theme.danger),
    ];
    let mut bar = div()
        .relative()
        .w_full()
        .h(px(6.))
        .rounded_sm()
        .overflow_hidden()
        .bg(theme.border_subtle);
    for (from, to, color) in zones {
        // The whole zone dimmed, and the part of it the level reaches lit.
        bar = bar.child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(relative(from / 100.))
                .w(relative((to - from) / 100.))
                .bg(gpui::Rgba { a: 0.22, ..color }),
        );
        let lit = (level.min(to) - from).max(0.);
        if lit > 0. {
            bar = bar.child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(relative(from / 100.))
                    .w(relative(lit / 100.))
                    .bg(color),
            );
        }
    }
    // Thin gaps make it a row of segments rather than one flat bar.
    for index in 1..SEGMENTS {
        bar = bar.child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(relative(index as f32 / SEGMENTS as f32))
                .w(px(1.))
                .bg(theme.surface_elevated),
        );
    }
    if peak > 0.5 {
        bar = bar.child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(relative((peak / 100.).min(0.995)))
                .w(px(2.))
                .bg(zone_color(peak, &theme)),
        );
    }

    bar
}

/// The left and right bar, the scale under them, and the louder level in dB
/// beside them.
pub fn level_meter(sides: [Ballistics; 2], theme: RevoTheme) -> gpui::Div {
    let [left, right] = sides;
    let level = left.shown.max(right.shown);
    let mut scale = div().relative().h(px(10.)).ml(px(SIDE_WIDTH));
    for db in SCALE {
        let along = percent_of_db(db as f32) / 100.;
        let width = 24.;
        let label = div()
            .absolute()
            .top_0()
            .w(px(width))
            .text_size(crate::theme::text_px(8.))
            .text_color(theme.text_muted)
            .child(SharedString::from(db.to_string()));
        scale = scale.child(match db {
            // The ends stay inside the bar.
            -60 => label.left_0(),
            0 => label.right_0().text_right(),
            _ => label
                .left(relative(along))
                .ml(px(-width / 2.))
                .text_center(),
        });
    }

    let side = |name: &'static str, side: Ballistics| {
        div()
            .flex()
            .items_center()
            .child(
                div()
                    .flex_none()
                    .w(px(SIDE_WIDTH))
                    .line_height(px(10.))
                    .text_size(crate::theme::text_px(9.))
                    .text_color(theme.text_secondary)
                    .child(name),
            )
            .child(bar(side.shown, side.peak, theme).flex_1())
    };

    div()
        .flex()
        .flex_row()
        .items_start()
        .gap_2()
        .flex_1()
        .child(
            div()
                .flex()
                .flex_col()
                .gap_0p5()
                .flex_1()
                .child(side("L", left))
                .child(side("R", right))
                .child(scale),
        )
        .child(
            div()
                .w(px(44.))
                .flex_none()
                .text_size(crate::theme::text_px(10.))
                .text_right()
                .text_color(if level >= percent_of_db(DANGER_DB) {
                    theme.danger
                } else {
                    theme.text_secondary
                })
                .child(SharedString::from(db_label(level))),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_and_db_convert_both_ways() {
        assert_eq!(percent_of_db(-60.), 0.);
        assert_eq!(percent_of_db(0.), 100.);
        assert_eq!(percent_of_db(-90.), 0.);
        assert_eq!(percent_of_db(6.), 100.);
        assert_eq!(db_of_percent(50.), -30.);
        assert_eq!(db_label(0.), "-∞");
        assert_eq!(db_label(100.), "0 dB");
        assert_eq!(db_label(80.), "-12 dB");
    }

    #[test]
    fn the_bar_rises_at_once_and_falls_smoothly() {
        let start = Instant::now();
        let mut meter = Ballistics::new(start);
        meter.target = 80.;
        meter.advance(start);
        assert_eq!(meter.shown, 80.);
        meter.target = 0.;
        meter.advance(start + Duration::from_millis(500));
        // 24 dB/s is 40 % of the range per second.
        assert!((meter.shown - 60.).abs() < 0.01, "{}", meter.shown);
        assert!(meter.moving());
        meter.advance(start + Duration::from_secs(5));
        assert_eq!(meter.shown, 0.);
    }

    #[test]
    fn the_peak_holds_and_then_falls_after_the_bar() {
        let start = Instant::now();
        let mut meter = Ballistics::new(start);
        meter.target = 90.;
        meter.advance(start);
        meter.target = 10.;
        meter.advance(start + Duration::from_millis(1000));
        assert_eq!(meter.peak, 90., "held");
        meter.advance(start + Duration::from_millis(2000));
        assert!(meter.peak < 90. && meter.peak >= meter.shown);
        meter.advance(start + Duration::from_secs(10));
        assert_eq!(meter.peak, meter.shown);
        assert!(!meter.moving());
    }

    #[test]
    fn zones_follow_the_usual_levels() {
        let theme = RevoTheme::future();
        assert_eq!(zone_color(percent_of_db(-30.), &theme), theme.success);
        assert_eq!(zone_color(percent_of_db(-15.), &theme), theme.warning);
        assert_eq!(zone_color(percent_of_db(-3.), &theme), theme.danger);
    }
}
