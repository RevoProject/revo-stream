pub mod color_picker;
pub mod context_menu;
pub mod drag_row;
pub mod dropdown_picker;
pub mod editable_text;
pub mod focus_nav;
pub mod font_picker;
pub mod frame_retirement;
pub mod home;
pub mod icon;
pub mod level_meter;
pub mod modal;
pub mod modal_shell;
pub mod modules;
pub(crate) mod naming;
pub mod popup;
pub mod quick_modal;
pub mod scroll_area;
pub mod slider;
pub mod text_field;
pub mod tooltip;

use gpui::{div, prelude::*, Div};

use crate::theme::RevoTheme;

pub(crate) fn panel(theme: RevoTheme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .bg(theme.surface)
        .border_1()
        .border_color(theme.border)
        .rounded_lg()
        .text_color(theme.text)
}
