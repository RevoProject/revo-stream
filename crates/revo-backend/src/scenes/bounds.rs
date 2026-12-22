//! OBS can fit an item into a box. Revo knows only position and scale, so a
//! box is turned into those as soon as the size of the source is known.

use revo_lib::obs;

/// libobs' `matrix4`, which the bindings leave opaque.
#[repr(C, align(16))]
struct Matrix([[f32; 4]; 4]);

unsafe fn draw_transform(item: *mut obs::obs_scene_item) -> Matrix {
    let mut matrix = Matrix([[0.; 4]; 4]);
    obs::obs_sceneitem_force_update_transform(item);
    obs::obs_sceneitem_get_draw_transform(item, &mut matrix as *mut Matrix as *mut obs::matrix4);
    matrix
}

/// Scale along both axes of a transform turned by `rotation` degrees; negative
/// when mirrored.
fn scale_of(matrix: &Matrix, rotation: f32) -> (f32, f32) {
    let (sin, cos) = rotation.to_radians().sin_cos();
    let [x, y, ..] = matrix.0;
    (x[0] * cos + x[1] * sin, y[1] * cos - y[0] * sin)
}

/// Replaces the box of `item` with the position and scale that look the same.
/// Does nothing while the source has no size.
///
/// # Safety
/// `item` must be alive.
pub unsafe fn settle(item: *mut obs::obs_scene_item) {
    if obs::obs_sceneitem_get_bounds_type(item) == obs::obs_bounds_type_OBS_BOUNDS_NONE {
        return;
    }
    let source = obs::obs_sceneitem_get_source(item);
    if source.is_null()
        || obs::obs_source_get_width(source) == 0
        || obs::obs_source_get_height(source) == 0
    {
        return;
    }
    let before = draw_transform(item);
    let (x, y) = scale_of(&before, obs::obs_sceneitem_get_rot(item));
    if !(x.is_finite() && y.is_finite()) || x == 0. || y == 0. {
        return;
    }
    obs::obs_sceneitem_set_bounds_type(item, obs::obs_bounds_type_OBS_BOUNDS_NONE);
    let mut scale: obs::vec2 = std::mem::zeroed();
    scale.__bindgen_anon_1.__bindgen_anon_1.x = x;
    scale.__bindgen_anon_1.__bindgen_anon_1.y = y;
    obs::obs_sceneitem_set_scale(item, &scale);
    let after = draw_transform(item);
    let mut pos: obs::vec2 = std::mem::zeroed();
    obs::obs_sceneitem_get_pos(item, &mut pos);
    pos.__bindgen_anon_1.__bindgen_anon_1.x += before.0[3][0] - after.0[3][0];
    pos.__bindgen_anon_1.__bindgen_anon_1.y += before.0[3][1] - after.0[3][1];
    obs::obs_sceneitem_set_pos(item, &pos);
}

#[cfg(test)]
#[test]
fn the_scale_survives_rotation_and_mirroring() {
    for (sx, sy, degrees) in [
        (2., 3., 0f32),
        (-2., 3., 0.),
        (0.5, 1.5, 90.),
        (1., -2., 30.),
    ] {
        let (sin, cos) = degrees.to_radians().sin_cos();
        let matrix = Matrix([
            [sx * cos, sx * sin, 0., 0.],
            [-sy * sin, sy * cos, 0., 0.],
            [0., 0., 1., 0.],
            [7., 8., 0., 1.],
        ]);
        let (x, y) = scale_of(&matrix, degrees);
        assert!((x - sx).abs() < 1e-4 && (y - sy).abs() < 1e-4, "{x} {y}");
    }
}
