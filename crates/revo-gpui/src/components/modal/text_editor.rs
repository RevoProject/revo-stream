//! A large editor for text of many lines, such as the CSS of a web page. It lies
//! over the window it was opened from and hands back the text on "Save".

use std::{cell::Cell, ops::Range, rc::Rc};

use gpui::{
    canvas, div, fill, point, prelude::*, px, size, uniform_list, App, Bounds, ClipboardItem,
    Context, EventEmitter, FocusHandle, Focusable, KeyDownEvent, ListHorizontalSizingBehavior,
    MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, Render, ScrollStrategy, ShapedLine,
    SharedString, UniformListScrollHandle, Window,
};

use crate::{
    components::modal_shell::{
        action_button, close_x_button, modal_shell_with_body, ButtonKind, ModalConfig, ModalSize,
    },
    theme::{FontFamily, RevoTheme},
};

const FONT_PX: f32 = 13.;
const LINE_PX: f32 = 20.;
const PAD_PX: f32 = 10.;
/// Lines that Page Up and Page Down go.
const PAGE: isize = 15;
const UNDO_STEPS: usize = 200;

/// Text with a caret; all positions are byte offsets at character boundaries.
#[derive(Clone, Debug, Default, PartialEq)]
struct TextBuffer {
    text: String,
    caret: usize,
    /// Where the selection began.
    anchor: Option<usize>,
    /// The column that moving up and down keeps, in characters.
    column: Option<usize>,
}

impl TextBuffer {
    fn new(text: &str) -> Self {
        Self {
            text: text.replace("\r\n", "\n"),
            ..Default::default()
        }
    }

    fn selection(&self) -> Option<Range<usize>> {
        let anchor = self.anchor.filter(|anchor| *anchor != self.caret)?;
        Some(anchor.min(self.caret)..anchor.max(self.caret))
    }

    fn line_ranges(&self) -> Vec<Range<usize>> {
        let mut start = 0;
        self.text
            .split('\n')
            .map(|line| {
                let range = start..start + line.len();
                start = range.end + 1;
                range
            })
            .collect()
    }

    fn line_of(&self, at: usize) -> usize {
        self.text[..at].matches('\n').count()
    }

    fn line_start(&self, at: usize) -> usize {
        self.text[..at].rfind('\n').map_or(0, |found| found + 1)
    }

    fn line_end(&self, at: usize) -> usize {
        self.text[at..]
            .find('\n')
            .map_or(self.text.len(), |found| at + found)
    }

    fn before(&self, at: usize) -> usize {
        self.text[..at]
            .char_indices()
            .last()
            .map_or(0, |(at, _)| at)
    }

    fn after(&self, at: usize) -> usize {
        self.text[at..]
            .chars()
            .next()
            .map_or(at, |c| at + c.len_utf8())
    }

    fn word_before(&self, at: usize) -> usize {
        let text = self.text[..at].trim_end_matches(|c: char| !is_word(c));
        text.trim_end_matches(is_word).len()
    }

    fn word_after(&self, at: usize) -> usize {
        let text = self.text[at..].trim_start_matches(|c: char| !is_word(c));
        self.text.len() - text.trim_start_matches(is_word).len()
    }

    /// The word there, or the single character.
    fn word_at(&self, at: usize) -> Range<usize> {
        let start = self.text[..at].trim_end_matches(is_word).len();
        let end = self.text.len() - self.text[at..].trim_start_matches(is_word).len();
        match start == end {
            true if at < self.line_end(at) => at..self.after(at),
            _ => start..end,
        }
    }

    fn move_to(&mut self, at: usize, select: bool) {
        self.anchor = match select {
            true => self.anchor.or(Some(self.caret)),
            false => None,
        };
        self.caret = at;
        self.column = None;
    }

    fn move_lines(&mut self, by: isize, select: bool) {
        let start = self.line_start(self.caret);
        let column = self
            .column
            .unwrap_or_else(|| self.text[start..self.caret].chars().count());
        let lines = self.line_ranges();
        let line = self.line_of(self.caret) as isize + by;
        let at = match line {
            line if line < 0 => 0,
            line if line >= lines.len() as isize => self.text.len(),
            line => {
                let line = lines[line as usize].clone();
                let inside = &self.text[line.clone()];
                line.start
                    + inside
                        .char_indices()
                        .nth(column)
                        .map_or(inside.len(), |c| c.0)
            }
        };
        self.move_to(at, select);
        self.column = Some(column);
    }

    /// Puts text in place of the selection.
    fn insert(&mut self, text: &str) {
        let range = self.selection().unwrap_or(self.caret..self.caret);
        self.replace(range, text);
    }

    fn replace(&mut self, range: Range<usize>, text: &str) {
        self.caret = range.start + text.len();
        self.text.replace_range(range, text);
        self.anchor = None;
        self.column = None;
    }

    /// A new line, indented like the current one.
    fn new_line(&mut self) {
        let at = self.selection().map_or(self.caret, |range| range.start);
        let line = &self.text[self.line_start(at)..at];
        let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
        let text = format!("\n{}", &line[..indent]);
        self.insert(&text);
    }

    /// Applies a key that needs no clipboard. `false` when it is none of ours.
    fn key(&mut self, key: &str, typed: Option<&str>, word: bool, shift: bool) -> bool {
        match key {
            "left" | "right" if !shift && !word && self.selection().is_some() => {
                let range = self.selection().unwrap_or_default();
                self.move_to(
                    if key == "left" {
                        range.start
                    } else {
                        range.end
                    },
                    false,
                );
            }
            "left" if word => self.move_to(self.word_before(self.caret), shift),
            "left" => self.move_to(self.before(self.caret), shift),
            "right" if word => self.move_to(self.word_after(self.caret), shift),
            "right" => self.move_to(self.after(self.caret), shift),
            "up" => self.move_lines(-1, shift),
            "down" => self.move_lines(1, shift),
            "pageup" => self.move_lines(-PAGE, shift),
            "pagedown" => self.move_lines(PAGE, shift),
            "home" if word => self.move_to(0, shift),
            "home" => self.move_to(self.line_start(self.caret), shift),
            "end" if word => self.move_to(self.text.len(), shift),
            "end" => self.move_to(self.line_end(self.caret), shift),
            "a" if word => {
                self.move_to(0, false);
                self.move_to(self.text.len(), true);
            }
            "backspace" | "delete" => {
                let range = self.selection().unwrap_or_else(|| match (key, word) {
                    ("backspace", true) => self.word_before(self.caret)..self.caret,
                    ("backspace", false) => self.before(self.caret)..self.caret,
                    (_, true) => self.caret..self.word_after(self.caret),
                    (_, false) => self.caret..self.after(self.caret),
                });
                self.replace(range, "");
            }
            "enter" if !word => self.new_line(),
            "tab" if !word && !shift => self.insert("  "),
            _ => match typed {
                Some(text) if !word && !text.chars().any(char::is_control) => self.insert(text),
                _ => return false,
            },
        }
        true
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-')
}

#[derive(Clone, Debug, PartialEq)]
pub enum TextEditorEvent {
    Saved(String),
    Closed,
}

pub struct TextEditor {
    theme: RevoTheme,
    title: String,
    buffer: TextBuffer,
    /// The text as it was opened.
    original: String,
    undo: Vec<TextBuffer>,
    redo: Vec<TextBuffer>,
    /// Whether the last change was typing, which is undone in one go.
    typing: bool,
    /// "Close" was chosen although there are changes.
    asked: bool,
    font: SharedString,
    scroll: UniformListScrollHandle,
    list_bounds: Rc<Cell<Bounds<Pixels>>>,
    /// The caret was moved and has to be scrolled into view.
    follow: bool,
    selecting: bool,
    focus: FocusHandle,
    focused_once: bool,
}

impl EventEmitter<TextEditorEvent> for TextEditor {}

impl Focusable for TextEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TextEditor {
    pub fn new(title: String, text: &str, theme: RevoTheme, cx: &mut Context<Self>) -> Self {
        let buffer = TextBuffer::new(text);
        let installed = cx.text_system().all_font_names();
        Self {
            theme,
            title,
            original: buffer.text.clone(),
            buffer,
            undo: Vec::new(),
            redo: Vec::new(),
            typing: false,
            asked: false,
            font: FontFamily::Monospace.resolve(&installed).into(),
            scroll: UniformListScrollHandle::new(),
            list_bounds: Rc::default(),
            follow: false,
            selecting: false,
            focus: cx.focus_handle(),
            focused_once: false,
        }
    }

    fn changed(&self) -> bool {
        self.buffer.text != self.original
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        cx.emit(TextEditorEvent::Saved(self.buffer.text.clone()));
    }

    /// Asks once before changes are lost.
    fn close(&mut self, cx: &mut Context<Self>) {
        if self.changed() && !self.asked {
            self.asked = true;
            cx.notify();
            return;
        }
        cx.emit(TextEditorEvent::Closed);
    }

    fn on_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        let command = (modifiers.control || modifiers.platform) && !modifiers.alt;
        let before = self.buffer.clone();
        let mut typing = false;
        let handled = match key {
            "escape" => {
                self.close(cx);
                return;
            }
            "s" if command => {
                self.save(cx);
                return;
            }
            "z" | "y" if command => {
                let again = key == "y" || modifiers.shift;
                let (from, to) = match again {
                    true => (&mut self.redo, &mut self.undo),
                    false => (&mut self.undo, &mut self.redo),
                };
                if let Some(buffer) = from.pop() {
                    to.push(std::mem::replace(&mut self.buffer, buffer));
                }
                self.typing = false;
                self.follow = true;
                cx.notify();
                return;
            }
            "c" | "x" if command => {
                if let Some(range) = self.buffer.selection() {
                    let text = self.buffer.text[range.clone()].to_owned();
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    if key == "x" {
                        self.buffer.replace(range, "");
                    }
                }
                true
            }
            "v" if command => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    self.buffer.insert(&text.replace("\r\n", "\n"));
                }
                true
            }
            _ => {
                let typed = event.keystroke.key_char.as_deref();
                typing = typed.is_some_and(|text| !text.trim().is_empty()) && !command;
                // AltGr types characters and may come with Alt or Ctrl.
                let altgr = typing && modifiers.alt;
                let word = (command || modifiers.alt) && !altgr;
                self.buffer.key(key, typed, word, modifiers.shift)
            }
        };
        if !handled {
            return;
        }
        if self.buffer.text != before.text {
            if !(typing && self.typing) {
                self.undo.push(before);
                if self.undo.len() > UNDO_STEPS {
                    self.undo.remove(0);
                }
            }
            self.redo.clear();
            self.typing = typing;
        } else {
            self.typing = false;
        }
        self.asked = false;
        self.follow = true;
        cx.notify();
    }

    fn font_size(window: &Window) -> Pixels {
        gpui::AbsoluteLength::Pixels(crate::theme::text_px(FONT_PX)).to_pixels(window.rem_size())
    }

    /// A line as it is drawn. A tab is as wide as a space, so that every
    /// position in the text is one in the picture.
    fn shape(&self, line: Range<usize>, window: &Window) -> ShapedLine {
        let text = self.buffer.text[line].replace('\t', " ");
        let mut style = window.text_style();
        style.font_family = self.font.clone();
        style.color = self.theme.text.into();
        let run = style.to_run(text.len());
        window
            .text_system()
            .shape_line(text.into(), Self::font_size(window), &[run], None)
    }

    fn offset(&self) -> Point<Pixels> {
        self.scroll.0.borrow().base_handle.offset()
    }

    fn position_at(&self, pointer: Point<Pixels>, window: &Window) -> usize {
        let inside = pointer - self.list_bounds.get().origin - self.offset();
        let lines = self.buffer.line_ranges();
        let line = (inside.y / Self::line_height()).floor().max(0.) as usize;
        let line = lines[line.min(lines.len() - 1)].clone();
        let shaped = self.shape(line.clone(), window);
        line.start + shaped.closest_index_for_x(inside.x - px(PAD_PX))
    }

    fn line_height() -> Pixels {
        // Whole pixels, so that lines and the caret meet.
        px((f32::from(crate::theme::text_px(LINE_PX))).round())
    }

    fn on_press(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window);
        let at = self.position_at(event.position, window);
        match event.click_count {
            2 => {
                let word = self.buffer.word_at(at);
                self.buffer.move_to(word.start, false);
                self.buffer.move_to(word.end, true);
            }
            3.. => {
                let end = self.buffer.after(self.buffer.line_end(at));
                self.buffer.move_to(self.buffer.line_start(at), false);
                self.buffer.move_to(end, true);
            }
            _ => {
                self.buffer.move_to(at, event.modifiers.shift);
                self.selecting = true;
            }
        }
        self.typing = false;
        cx.notify();
    }

    fn on_drag(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selecting {
            return;
        }
        if event.pressed_button != Some(MouseButton::Left) {
            self.selecting = false;
            return;
        }
        let at = self.position_at(event.position, window);
        if at != self.buffer.caret {
            self.buffer.move_to(at, true);
            self.follow = true;
            cx.notify();
        }
    }

    /// Scrolls the caret into view.
    fn follow_caret(&mut self, window: &Window) {
        self.follow = false;
        let caret = self.buffer.caret;
        let line = self.buffer.line_of(caret);
        self.scroll.scroll_to_item(line, ScrollStrategy::Top);
        let start = self.buffer.line_start(caret);
        let x = self.shape(start..caret, window).width + px(PAD_PX);
        let width = self.list_bounds.get().size.width;
        let mut offset = self.offset();
        let margin = px(30.);
        if x + offset.x > width - margin {
            offset.x = width - margin - x;
        } else if x + offset.x < px(PAD_PX) {
            offset.x = (margin - x).min(px(0.));
        }
        self.scroll.0.borrow().base_handle.set_offset(offset);
    }

    fn lines(&mut self, range: Range<usize>, window: &mut Window) -> Vec<gpui::Div> {
        let lines = self.buffer.line_ranges();
        let selection = self.buffer.selection();
        let caret = self.buffer.caret;
        let height = Self::line_height();
        let marked = gpui::Rgba {
            a: 0.3,
            ..self.theme.accent
        };
        let accent = self.theme.accent;
        range
            .filter_map(|index| lines.get(index).cloned())
            .map(|line| {
                let shaped = self.shape(line.clone(), window);
                let x = |at: usize| px(PAD_PX) + shaped.x_for_index(at - line.start);
                let marked_part = selection
                    .as_ref()
                    .filter(|marked| marked.start <= line.end && marked.end >= line.start)
                    .map(|marked| {
                        // A selected line break shows as a little more.
                        let more = if marked.end > line.end {
                            px(6.)
                        } else {
                            px(0.)
                        };
                        let from = x(marked.start.max(line.start));
                        (from, x(marked.end.min(line.end)) + more)
                    });
                let caret_x = (line.start..=line.end).contains(&caret).then(|| x(caret));
                let width = shaped.width + px(PAD_PX * 2.);
                div().h(height).min_w(width).w_full().child(
                    canvas(
                        |_, _, _| {},
                        move |bounds: Bounds<Pixels>, _, window, cx| {
                            let mut block = |from: Pixels, width: Pixels, color: gpui::Rgba| {
                                let at = bounds.origin + point(from, px(0.));
                                window
                                    .paint_quad(fill(Bounds::new(at, size(width, height)), color));
                            };
                            if let Some((from, to)) = marked_part {
                                block(from, to - from, marked);
                            }
                            if let Some(x) = caret_x {
                                block(x, px(1.5), accent);
                            }
                            let at = bounds.origin + point(px(PAD_PX), px(0.));
                            let _ = shaped.paint(at, height, window, cx);
                        },
                    )
                    .size_full(),
                )
            })
            .collect()
    }
}

impl Render for TextEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        if !self.focused_once {
            self.focused_once = true;
            self.focus.focus(window);
        }
        if self.follow {
            self.follow_caret(window);
        }
        let theme = self.theme;
        let lines = self.buffer.line_ranges();
        let longest = (0..lines.len()).max_by_key(|index| lines[*index].len());
        let measured = Rc::clone(&self.list_bounds);
        let list = uniform_list(
            "text-editor-lines",
            lines.len(),
            cx.processor(|this, range, window, _| this.lines(range, window)),
        )
        .track_scroll(self.scroll.clone())
        .with_width_from_item(longest)
        .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
        .size_full();
        let text = div()
            .id("text-editor")
            .relative()
            .flex_1()
            .min_h_0()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(theme.border_strong)
            .bg(theme.background)
            .cursor_text()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event, _, cx| {
                cx.stop_propagation();
                this.on_key(event, cx);
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_press))
            .on_mouse_move(cx.listener(Self::on_drag))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.selecting = false),
            )
            .child(
                div()
                    .relative()
                    .size_full()
                    .child(
                        canvas(move |bounds, _, _| measured.set(bounds), |_, _, _, _| {})
                            .absolute()
                            .inset_0(),
                    )
                    .child(list),
            );
        let at = self.buffer.caret;
        let column = self.buffer.text[self.buffer.line_start(at)..at]
            .chars()
            .count()
            + 1;
        let (note, color) = match self.asked {
            true => (
                "Your changes are not saved. Close again to drop them.".to_owned(),
                theme.danger,
            ),
            false => (
                format!("Line {}, column {column}", self.buffer.line_of(at) + 1),
                theme.text_muted,
            ),
        };
        let footer = div()
            .flex()
            .flex_none()
            .justify_between()
            .items_center()
            .gap_3()
            .p_3()
            .child(
                div()
                    .text_size(crate::theme::text_px(12.))
                    .text_color(color)
                    .child(note),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap_2()
                    .child(
                        action_button("text-editor-close", "Close", ButtonKind::Plain, true, theme)
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                    )
                    .child(
                        action_button("text-editor-save", "Save", ButtonKind::Primary, true, theme)
                            .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                    ),
            )
            .into_any_element();
        let close = close_x_button("text-editor-x", theme)
            .on_click(cx.listener(|this, _, _, cx| this.close(cx)))
            .into_any_element();
        let config = ModalConfig::standard(self.title.clone(), ModalSize::Workspace).filling();
        modal_shell_with_body(&config, theme, text, Some(footer), Some(close))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(buffer: &mut TextBuffer, keys: &[&str]) {
        for key in keys {
            let typed = (key.chars().count() == 1).then_some(*key);
            assert!(buffer.key(key, typed, false, false), "{key}");
        }
    }

    #[test]
    fn typing_makes_lines() {
        let mut buffer = TextBuffer::new("");
        keys(&mut buffer, &["a", "{", "enter", "tab", "ż", "enter", "x"]);
        assert_eq!(buffer.text, "a{\n  ż\n  x");
        keys(&mut buffer, &["up", "backspace", "home", "delete"]);
        assert_eq!(buffer.text, "a{\n \n  x");
        assert_eq!(buffer.line_of(buffer.caret), 1);
    }

    #[test]
    fn moving_up_and_down_keeps_the_column() {
        let mut buffer = TextBuffer::new("abcdef\nż\nabcdef");
        buffer.move_to(5, false);
        keys(&mut buffer, &["down"]);
        assert_eq!(buffer.caret, "abcdef\nż".len());
        keys(&mut buffer, &["down"]);
        assert_eq!(buffer.caret, "abcdef\nż\nabcde".len());
        keys(&mut buffer, &["down"]);
        assert_eq!(buffer.caret, buffer.text.len());
        keys(&mut buffer, &["pageup"]);
        assert_eq!(buffer.caret, 0);
    }

    #[test]
    fn selections_are_replaced_across_lines() {
        let mut buffer = TextBuffer::new("one\r\ntwo\r\nthree");
        assert_eq!(buffer.text, "one\ntwo\nthree");
        buffer.move_to(1, false);
        buffer.move_to(9, true);
        assert_eq!(buffer.selection(), Some(1..9));
        keys(&mut buffer, &["-"]);
        assert_eq!(buffer.text, "o-hree");
        assert!(buffer.key("a", Some("a"), true, false));
        keys(&mut buffer, &["backspace"]);
        assert_eq!((buffer.text.as_str(), buffer.caret), ("", 0));
        keys(&mut buffer, &["backspace", "delete", "left", "right", "up"]);
        assert_eq!(buffer.line_ranges(), [0..0]);
    }

    #[test]
    fn words_end_at_punctuation() {
        let mut buffer = TextBuffer::new("body { font-size: 2px }");
        assert_eq!(buffer.word_at(9), 7..16);
        assert_eq!(buffer.word_after(4), 16);
        assert_eq!(buffer.word_before(18), 7);
        buffer.move_to(16, false);
        assert!(buffer.key("backspace", None, true, false));
        assert_eq!(buffer.text, "body { : 2px }");
    }

    #[gpui::test]
    fn changes_are_not_lost_by_one_click(cx: &mut gpui::TestAppContext) {
        let editor = cx.new(|cx| TextEditor::new("CSS".into(), "a", RevoTheme::future(), cx));
        let events = Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = Rc::clone(&events);
        let _subscription = cx.update(|cx| {
            cx.subscribe(&editor, move |_, event: &TextEditorEvent, _| {
                seen.borrow_mut().push(event.clone());
            })
        });
        let press = |key: &str| KeyDownEvent {
            keystroke: gpui::Keystroke::parse(key).unwrap(),
            is_held: false,
        };
        editor.update(cx, |editor, cx| {
            editor.on_key(&press("enter"), cx);
            assert_eq!(editor.buffer.text, "\na");
            editor.close(cx);
        });
        assert!(events.borrow().is_empty());
        editor.update(cx, |editor, cx| {
            editor.on_key(&press("ctrl-z"), cx);
            assert_eq!(editor.buffer.text, "a");
            editor.on_key(&press("ctrl-y"), cx);
            editor.on_key(&press("ctrl-s"), cx);
            editor.close(cx);
        });
        assert_eq!(
            *events.borrow(),
            [
                TextEditorEvent::Saved("\na".into()),
                TextEditorEvent::Closed
            ]
        );
    }
}
