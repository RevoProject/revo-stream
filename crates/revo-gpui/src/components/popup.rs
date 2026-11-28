//! Places menus and pickers so that all of them is inside the window.
//!
//! Popups cannot leave it: GPUI 0.2 gives them no pointer grab on X11 and no
//! popup windows at all on Wayland. Sizes are measured, never assumed, so a
//! longer label or another font cannot push a menu over the edge.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{anchored, div, point, prelude::*, px, Anchored, Bounds, IntoElement, Pixels, Window};

/// Space kept to the edges of the window.
pub const MARGIN: f32 = 8.;

/// Menu at the pointer. Opens to the other side where there is no room, as
/// native menus do, and is moved inside where neither side has any.
pub fn menu_at((x, y): (f32, f32), menu: impl IntoElement) -> Anchored {
    anchored().position(point(px(x), px(y))).child(menu)
}

/// Popup whose corner belongs at this point; moved inside when it does not fit.
pub fn popup_at((x, y): (f32, f32), popup: impl IntoElement) -> Anchored {
    anchored()
        .position(point(px(x), px(y)))
        .snap_to_window_with_margin(px(MARGIN))
        .child(popup)
}

/// Tallest a popup can be; what is longer scrolls.
pub fn max_height(window: &Window) -> Pixels {
    (window.viewport_size().height - px(2. * MARGIN)).max(px(40.))
}

/// Where an element was painted last.
pub type Probe = Rc<Cell<Option<Bounds<Pixels>>>>;

/// Invisible child that records the bounds of the element around it, which has
/// to be positioned relatively.
pub fn probe(probe: &Probe) -> impl IntoElement {
    let probe = Rc::clone(probe);
    div().absolute().inset_0().child(
        gpui::canvas(move |bounds, _, _| probe.set(Some(bounds)), |_, _, _, _| {}).size_full(),
    )
}

/// Corner of a submenu beside its parent menu: on the right if it fits there,
/// otherwise on the left.
pub fn beside(parent: Bounds<Pixels>, top: Pixels, width: f32, window_width: f32) -> (f32, f32) {
    let right = f32::from(parent.right()) + 2.;
    let left = f32::from(parent.left()) - 2. - width;
    let fits = right + width + MARGIN <= window_width;
    let x = if fits || left < MARGIN { right } else { left };
    (x, f32::from(top))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::size;

    #[test]
    fn submenus_open_where_there_is_room() {
        let parent = |x| Bounds {
            origin: point(px(x), px(50.)),
            size: size(px(180.), px(150.)),
        };
        let x = |at, window| beside(parent(at), px(60.), 180., window).0;
        assert_eq!(x(100., 1280.), 282.);
        assert_eq!(x(1000., 1280.), 818.);
        // No room on either side: stays right and is moved inside afterwards.
        assert_eq!(x(20., 300.), 202.);
    }
}
