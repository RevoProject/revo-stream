//! Pure scene-canvas geometry shared by the Graphic Planner and source
//! output operations. Functions here must not touch libobs, Tauri, or GPUI.

/// Canvas dimensions used when no live or configured resolution resolves.
pub const DEFAULT_SCENE_RESOLUTION: (u32, u32) = (1920, 1080);

/// Aspect ratio (width / height) of [`DEFAULT_SCENE_RESOLUTION`]; the
/// preview frames use it when no configured resolution resolves.
pub const DEFAULT_SCENE_RESOLUTION_RATIO: f32 =
    DEFAULT_SCENE_RESOLUTION.0 as f32 / DEFAULT_SCENE_RESOLUTION.1 as f32;

/// Largest uniform scale that fits `base` inside `canvas`, never upscaling.
pub fn fit_scale(
    base_width: u32,
    base_height: u32,
    canvas_width: u32,
    canvas_height: u32,
) -> Option<f32> {
    if base_width == 0 || base_height == 0 || canvas_width == 0 || canvas_height == 0 {
        return None;
    }
    Some(
        ((canvas_width as f32 / base_width as f32).min(canvas_height as f32 / base_height as f32))
            .min(1.0),
    )
}

/// Independent horizontal and vertical scales that stretch `base` to fill
/// `canvas`, ignoring aspect ratio.
pub fn stretch_scale(
    base_width: u32,
    base_height: u32,
    canvas_width: u32,
    canvas_height: u32,
) -> Option<(f32, f32)> {
    if base_width == 0 || base_height == 0 || canvas_width == 0 || canvas_height == 0 {
        return None;
    }
    Some((
        canvas_width as f32 / base_width as f32,
        canvas_height as f32 / base_height as f32,
    ))
}

/// Top-left position centering an item of `item_width` x `item_height` inside
/// `canvas`. May be negative when the item exceeds the canvas.
pub fn centered_position(
    canvas_width: u32,
    canvas_height: u32,
    item_width: f32,
    item_height: f32,
) -> (f32, f32) {
    (
        (canvas_width as f32 - item_width) * 0.5,
        (canvas_height as f32 - item_height) * 0.5,
    )
}

/// Parses a `WIDTHxHEIGHT` string such as `1920x1080`, tolerating surrounding
/// and inner whitespace, rejecting zero or missing dimensions.
pub fn parse_resolution(raw: &str) -> Option<(u32, u32)> {
    let (width, height) = raw.trim().split_once('x')?;
    let width = width.trim().parse::<u32>().ok()?;
    let height = height.trim().parse::<u32>().ok()?;
    (width > 0 && height > 0).then_some((width, height))
}

/// Selectable base/output resolutions with human labels (plan §8.1),
/// shared by the settings dropdown and the engine catalog.
pub const RESOLUTION_PRESETS: &[(&str, &str)] = &[
    ("640x360", "nHD (360p)"),
    ("854x480", "SD (480p)"),
    ("1280x720", "HD (720p)"),
    ("1920x1080", "Full HD (1080p)"),
    ("2560x1440", "QHD (1440p)"),
    ("3840x2160", "UHD 4K (2160p)"),
];

/// Preset options as (value, label) pairs for select widgets.
pub fn resolution_preset_options() -> Vec<(String, String)> {
    RESOLUTION_PRESETS
        .iter()
        .map(|(value, label)| ((*value).to_string(), (*label).to_string()))
        .collect()
}

#[cfg(test)]
mod preset_tests {
    use super::{parse_resolution, RESOLUTION_PRESETS};

    #[test]
    fn presets_parse_and_default_is_listed() {
        for (value, _label) in RESOLUTION_PRESETS {
            assert!(parse_resolution(value).is_some(), "preset {value}");
        }
        assert!(RESOLUTION_PRESETS
            .iter()
            .any(|(value, _)| *value == "1920x1080"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_scale_matches_current_behavior() {
        assert_eq!(fit_scale(3840, 2160, 1920, 1080), Some(0.5));
        assert_eq!(fit_scale(2560, 1080, 1920, 1080), Some(0.75));
        assert_eq!(fit_scale(640, 480, 1920, 1080), Some(1.0));
        assert_eq!(fit_scale(0, 480, 1920, 1080), None);
        assert_eq!(fit_scale(640, 0, 1920, 1080), None);
        assert_eq!(fit_scale(640, 480, 0, 1080), None);
    }

    #[test]
    fn centered_position_locks_existing_geometry() {
        let scale = fit_scale(1920, 1440, 1920, 1080).unwrap();
        assert_eq!(
            centered_position(1920, 1080, 1920.0 * scale, 1440.0 * scale),
            (240.0, 0.0)
        );
        assert_eq!(
            centered_position(1920, 1080, 3840.0, 2160.0),
            (-960.0, -540.0)
        );
    }

    #[test]
    fn stretch_scale_matches_current_behavior() {
        assert_eq!(stretch_scale(640, 480, 1920, 1080), Some((3.0, 2.25)));
        assert_eq!(stretch_scale(0, 480, 1920, 1080), None);
        assert_eq!(stretch_scale(640, 0, 1920, 1080), None);
        assert_eq!(stretch_scale(640, 480, 0, 1080), None);
    }

    #[test]
    fn parse_resolution_matches_current_behavior() {
        assert_eq!(parse_resolution("1920x1080"), Some((1920, 1080)));
        assert_eq!(parse_resolution(" 1280 x 720 "), Some((1280, 720)));
        assert_eq!(parse_resolution("0x1080"), None);
        assert_eq!(parse_resolution("1920"), None);
        assert_eq!(parse_resolution("axb"), None);
        assert_eq!(parse_resolution("1x2x3"), None);
        assert_eq!(parse_resolution(""), None);
        assert_eq!(parse_resolution("x"), None);
    }
}

/// Smallest side of an item the planner produces.
pub const MIN_ITEM_SIZE: f32 = 16.0;

/// A scene item on the canvas: `x`/`y` is the corner it rotates about (its
/// top-left one, as in libobs), angles are clockwise degrees.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ItemRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub rotation: f32,
}

/// What is cut off each side of a source, in its own pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Crop {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Crop {
    /// What is left of a source of this size.
    pub fn visible(&self, base: (f32, f32)) -> (f32, f32) {
        (
            base.0 - (self.left + self.right) as f32,
            base.1 - (self.top + self.bottom) as f32,
        )
    }
}

/// Which sides a resize handle moves: -1 left/top, 0 neither, 1 right/bottom.
pub type Handle = (i8, i8);

pub const HANDLES: [Handle; 8] = [
    (-1, -1),
    (0, -1),
    (1, -1),
    (1, 0),
    (1, 1),
    (0, 1),
    (-1, 1),
    (-1, 0),
];

fn rotate(x: f32, y: f32, degrees: f32) -> (f32, f32) {
    let (sin, cos) = degrees.to_radians().sin_cos();
    (x * cos - y * sin, x * sin + y * cos)
}

/// Brings an angle into `0..360`.
pub fn normalize_angle(angle: f32) -> f32 {
    let turned = angle.rem_euclid(360.0);
    if turned >= 360.0 {
        0.0
    } else {
        turned
    }
}

impl ItemRect {
    /// Canvas position of a point given as fractions of the item's size.
    pub fn point(&self, across: f32, down: f32) -> (f32, f32) {
        let (x, y) = rotate(across * self.width, down * self.height, self.rotation);
        (self.x + x, self.y + y)
    }

    /// Corners, clockwise from the top-left one.
    pub fn corners(&self) -> [(f32, f32); 4] {
        [(0., 0.), (1., 0.), (1., 1.), (0., 1.)].map(|(x, y)| self.point(x, y))
    }

    pub fn center(&self) -> (f32, f32) {
        self.point(0.5, 0.5)
    }

    pub fn handle_position(&self, (across, down): Handle) -> (f32, f32) {
        self.point(
            (f32::from(across) + 1.0) / 2.0,
            (f32::from(down) + 1.0) / 2.0,
        )
    }

    /// Left, top, right, and bottom of what the item covers once rotated.
    pub fn bounds(&self) -> (f32, f32, f32, f32) {
        let corners = self.corners();
        let fold = |pick: fn(&(f32, f32)) -> f32| {
            corners
                .iter()
                .map(pick)
                .fold((f32::MAX, f32::MIN), |(low, high), value| {
                    (low.min(value), high.max(value))
                })
        };
        let (left, right) = fold(|corner| corner.0);
        let (top, bottom) = fold(|corner| corner.1);
        (left, top, right, bottom)
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        let (x, y) = rotate(x - self.x, y - self.y, -self.rotation);
        (0.0..=self.width).contains(&x) && (0.0..=self.height).contains(&y)
    }

    pub fn moved(mut self, dx: f32, dy: f32) -> Self {
        self.x += dx;
        self.y += dy;
        self
    }

    /// Moves the item so that its center lands there.
    pub fn centered_at(self, (x, y): (f32, f32)) -> Self {
        let (center_x, center_y) = self.center();
        self.moved(x - center_x, y - center_y)
    }

    /// Turns the item about its center.
    pub fn rotated_to(mut self, degrees: f32) -> Self {
        let center = self.center();
        self.rotation = normalize_angle(degrees);
        self.centered_at(center)
    }

    /// Changes the size so that the side or corner opposite the handle stays
    /// where it is.
    pub fn with_size(mut self, handle: Handle, width: f32, height: f32) -> Self {
        let opposite = (-handle.0, -handle.1);
        let anchor = self.handle_position(opposite);
        self.width = width.max(MIN_ITEM_SIZE);
        self.height = height.max(MIN_ITEM_SIZE);
        let moved = self.handle_position(opposite);
        self.moved(anchor.0 - moved.0, anchor.1 - moved.1)
    }

    /// Drags a handle by a canvas distance. Corners can keep the proportions.
    pub fn resized(self, handle: Handle, dx: f32, dy: f32, keep_aspect: bool) -> Self {
        let (dx, dy) = rotate(dx, dy, -self.rotation);
        let mut width = self.width + f32::from(handle.0) * dx;
        let mut height = self.height + f32::from(handle.1) * dy;
        if keep_aspect && handle.0 != 0 && handle.1 != 0 && self.width > 0. && self.height > 0. {
            let smallest = (MIN_ITEM_SIZE / self.width).max(MIN_ITEM_SIZE / self.height);
            let scale = (width / self.width).max(height / self.height).max(smallest);
            width = self.width * scale;
            height = self.height * scale;
        }
        self.with_size(handle, width, height)
    }

    /// Canvas pixels per source pixel, for an item showing this part of it.
    pub fn scale(&self, base: (f32, f32), crop: Crop) -> Option<(f32, f32)> {
        let visible = crop.visible(base);
        (visible.0 >= 1. && visible.1 >= 1. && self.width > 0. && self.height > 0.)
            .then(|| (self.width / visible.0, self.height / visible.1))
    }

    /// Shows another part of the source; what was visible stays where it is.
    pub fn recropped(mut self, base: (f32, f32), from: Crop, to: Crop) -> Self {
        let Some((scale_x, scale_y)) = self.scale(base, from) else {
            return self;
        };
        let (x, y) = rotate(
            (to.left - from.left) as f32 * scale_x,
            (to.top - from.top) as f32 * scale_y,
            self.rotation,
        );
        let visible = to.visible(base);
        self.width = visible.0 * scale_x;
        self.height = visible.1 * scale_y;
        self.moved(x, y)
    }

    /// The crop after dragging a handle by a canvas distance.
    pub fn crop_dragged(
        &self,
        base: (f32, f32),
        crop: Crop,
        handle: Handle,
        dx: f32,
        dy: f32,
    ) -> Crop {
        let Some((scale_x, scale_y)) = self.scale(base, crop) else {
            return crop;
        };
        let (dx, dy) = rotate(dx, dy, -self.rotation);
        // Enough stays visible to take hold of it again.
        let side = |now: i32, other: i32, by: f32, full: f32, scale: f32| {
            let least = (MIN_ITEM_SIZE / scale).ceil().max(1.) as i32;
            let most = (full as i32 - other - least).max(now);
            (now + by.round() as i32).clamp(0, most)
        };
        let mut next = crop;
        match handle.0 {
            -1 => next.left = side(crop.left, crop.right, dx / scale_x, base.0, scale_x),
            1 => next.right = side(crop.right, crop.left, -dx / scale_x, base.0, scale_x),
            _ => {}
        }
        match handle.1 {
            -1 => next.top = side(crop.top, crop.bottom, dy / scale_y, base.1, scale_y),
            1 => next.bottom = side(crop.bottom, crop.top, -dy / scale_y, base.1, scale_y),
            _ => {}
        }
        next
    }

    /// Largest size with the same proportions that fits the canvas, centered
    /// and upright.
    pub fn fitted(mut self, canvas: (u32, u32)) -> Self {
        if self.width <= 0. || self.height <= 0. {
            return self;
        }
        let canvas = (canvas.0 as f32, canvas.1 as f32);
        let scale = (canvas.0 / self.width).min(canvas.1 / self.height);
        self.width *= scale;
        self.height *= scale;
        self.rotation = 0.0;
        self.centered_at((canvas.0 / 2., canvas.1 / 2.))
    }
}

/// Distance to the nearest target within the threshold, and that target.
pub fn snap(edges: &[f32], targets: &[f32], threshold: f32) -> Option<(f32, f32)> {
    edges
        .iter()
        .flat_map(|edge| targets.iter().map(move |target| (target - edge, *target)))
        .filter(|(distance, _)| distance.abs() <= threshold)
        .min_by(|a, b| a.0.abs().total_cmp(&b.0.abs()))
}

#[cfg(test)]
mod item_tests {
    use super::*;

    fn item() -> ItemRect {
        ItemRect {
            x: 100.,
            y: 50.,
            width: 400.,
            height: 200.,
            rotation: 0.,
        }
    }

    fn close(a: (f32, f32), b: (f32, f32)) -> bool {
        (a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01
    }

    #[test]
    fn cropping_keeps_the_picture_in_place_at_any_angle() {
        // Half size: two source pixels for one on the canvas.
        let base = (800., 400.);
        let from = Crop::default();
        for rotation in [0., 30., 90., 200., 345.] {
            let before = item().rotated_to(rotation);
            for handle in HANDLES {
                let inwards = rotate(
                    -40. * f32::from(handle.0),
                    -20. * f32::from(handle.1),
                    rotation,
                );
                let to = before.crop_dragged(base, from, handle, inwards.0, inwards.1);
                let expected = |side: bool, by| if side { by } else { 0 };
                assert_eq!(to.left, expected(handle.0 < 0, 80));
                assert_eq!(to.right, expected(handle.0 > 0, 80));
                assert_eq!(to.top, expected(handle.1 < 0, 40));
                assert_eq!(to.bottom, expected(handle.1 > 0, 40));
                let after = before.recropped(base, from, to);
                let opposite = (-handle.0, -handle.1);
                assert!(close(
                    before.handle_position(opposite),
                    after.handle_position(opposite)
                ));
                let back = after.recropped(base, to, from);
                assert!(close((back.x, back.y), (before.x, before.y)));
                assert!(close(
                    (back.width, back.height),
                    (before.width, before.height)
                ));
            }
        }
    }

    #[test]
    fn crops_stay_within_the_source() {
        let base = (800., 400.);
        let crop = Crop {
            left: 100,
            ..Crop::default()
        };
        let item = item();
        let left = |dx| item.crop_dragged(base, crop, (-1, 0), dx, 0.).left;
        assert_eq!(left(-9999.), 0);
        let most = left(9999.);
        let shown = item.recropped(base, crop, Crop { left: most, ..crop });
        assert!(shown.width >= MIN_ITEM_SIZE && shown.width < MIN_ITEM_SIZE + 1.);
        // Without a size there is nothing to crop.
        assert_eq!(item.crop_dragged((0., 0.), crop, (-1, 0), 50., 0.), crop);
    }

    #[test]
    fn resizing_keeps_the_opposite_side_in_place_at_any_angle() {
        for rotation in [0., 30., 90., 200., 345.] {
            let before = item().rotated_to(rotation);
            for handle in HANDLES {
                let after = before.resized(handle, 37., -21., false);
                let opposite = (-handle.0, -handle.1);
                assert!(
                    close(
                        before.handle_position(opposite),
                        after.handle_position(opposite)
                    ),
                    "{handle:?} at {rotation}"
                );
            }
        }
    }

    #[test]
    fn corners_keep_the_proportions_and_nothing_collapses() {
        let grown = item().resized((1, 1), 100., 0., true);
        assert_eq!((grown.width, grown.height), (500., 250.));
        let tiny = item().resized((1, 1), -9000., -9000., true);
        assert!((tiny.width / tiny.height - 2.).abs() < 0.01);
        assert!(tiny.height >= MIN_ITEM_SIZE);
        let flat = item().resized((0, 1), 0., -9000., true);
        assert_eq!((flat.width, flat.height), (400., MIN_ITEM_SIZE));
    }

    #[test]
    fn turning_keeps_the_center_and_swaps_the_bounds() {
        let turned = item().rotated_to(450.);
        assert_eq!(turned.rotation, 90.);
        assert!(close(turned.center(), item().center()));
        let (left, top, right, bottom) = turned.bounds();
        assert!(close((right - left, bottom - top), (200., 400.)));
    }

    #[test]
    fn hit_tests_follow_the_rotation() {
        assert!(item().contains(490., 240.));
        let turned = item().rotated_to(90.);
        assert!(!turned.contains(490., 240.));
        assert!(turned.contains(300., 340.));
    }

    #[test]
    fn fitting_fills_one_direction_and_centers() {
        let fitted = item().rotated_to(20.).fitted((1920, 1080));
        assert!(close((fitted.width, fitted.height), (1920., 960.)));
        assert!(close((fitted.x, fitted.y), (0., 60.)));
    }

    #[test]
    fn snapping_takes_the_nearest_target_in_reach() {
        assert_eq!(snap(&[95., 300.], &[0., 100., 302.], 8.), Some((2., 302.)));
        assert_eq!(snap(&[50.], &[0., 100.], 8.), None);
        assert_eq!(snap(&[], &[0.], 8.), None);
    }

    #[test]
    fn angles_stay_in_one_turn() {
        assert_eq!(normalize_angle(-90.), 270.);
        assert_eq!(normalize_angle(720.), 0.);
        assert_eq!(normalize_angle(-1e-9), 0.);
    }
}
