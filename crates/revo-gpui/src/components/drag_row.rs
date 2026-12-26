//! Rows of a list that can be dragged to another place in it.

use std::marker::PhantomData;

use gpui::{div, prelude::*, px, App, Context, Div, Pixels, Point, Render, Stateful, Window};

use crate::theme::RevoTheme;

/// A row on its way. `List` tells the lists apart, so that a scene cannot be
/// dropped between the sources.
pub struct DraggedRow<List> {
    pub id: String,
    label: String,
    /// Counted from the top.
    place: usize,
    theme: RevoTheme,
    list: PhantomData<List>,
}

impl<List> DraggedRow<List> {
    pub fn new(id: &str, label: &str, place: usize, theme: RevoTheme) -> Self {
        Self {
            id: id.to_owned(),
            label: label.to_owned(),
            place,
            theme,
            list: PhantomData,
        }
    }
}

/// Lets `row` be dragged, unless it is `fixed`, and take others. A dropped row
/// takes the place of the one below the pointer, on the side the line shows.
pub fn reorderable<List: 'static>(
    row: Stateful<Div>,
    dragged: DraggedRow<List>,
    fixed: bool,
    on_drop: impl Fn(&DraggedRow<List>, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let (place, theme) = (dragged.place, dragged.theme);
    let row = row
        .drag_over::<DraggedRow<List>>(move |style, dragged, _, _| {
            let style = style.border_color(theme.accent_line());
            match dragged.place.cmp(&place) {
                std::cmp::Ordering::Less => style.border_b(px(3.)),
                std::cmp::Ordering::Equal => style,
                std::cmp::Ordering::Greater => style.border_t(px(3.)),
            }
        })
        .on_drop(on_drop);
    if fixed {
        return row;
    }
    row.on_drag(dragged, |dragged, grabbed, _, cx| {
        cx.new(|_| Ghost {
            label: dragged.label.clone(),
            grabbed,
            theme: dragged.theme,
        })
    })
}

/// The name of the row, beside the pointer.
struct Ghost {
    label: String,
    /// Where in the row the pointer took it.
    grabbed: Point<Pixels>,
    theme: RevoTheme,
}

impl Render for Ghost {
    fn render(&mut self, _: &mut Window, _: &mut Context<'_, Self>) -> impl IntoElement {
        div()
            .pl(self.grabbed.x + px(12.))
            .pt(self.grabbed.y + px(4.))
            .child(
                div()
                    .px_2()
                    .py_1()
                    .max_w(px(240.))
                    .truncate()
                    .rounded_md()
                    .border_1()
                    .border_color(self.theme.accent_line())
                    .bg(self.theme.surface_elevated)
                    .text_color(self.theme.text)
                    .text_size(crate::theme::text_px(12.))
                    .child(self.label.clone()),
            )
    }
}
