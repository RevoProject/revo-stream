//! Shared single-line keystroke handling for native text fields.
//!
//! GPUI 0.2.2 has no first-class text input element, so focused fields handle
//! `KeyDownEvent` themselves. This pure function is the canonical policy:
//! printable text appends, backspace pops, escape clears, and modifier combos
//! or navigation keys leave the value untouched.

/// Normalizes pasted text for a single-line field: line breaks and tabs
/// become spaces and remaining control characters are dropped.
pub fn sanitize_single_line(text: &str) -> String {
    text.replace("\r\n", "\n")
        .chars()
        .filter_map(|ch| match ch {
            '\r' | '\n' | '\t' => Some(' '),
            ch if ch.is_control() => None,
            ch => Some(ch),
        })
        .collect()
}

/// Appends sanitized clipboard text to an append-only line field.
pub fn append_pasted_text(text: &str, clipboard: &str) -> Option<String> {
    let pasted = sanitize_single_line(clipboard);
    if pasted.is_empty() {
        None
    } else {
        Some(format!("{text}{pasted}"))
    }
}

/// Applies one keystroke to a single-line text value, returning the new value
/// when it changed.
pub fn apply_line_keystroke(
    text: &str,
    key: &str,
    key_char: Option<&str>,
    control: bool,
    alt: bool,
    platform: bool,
) -> Option<String> {
    if control || alt || platform {
        return None;
    }
    match key {
        "backspace" => {
            let mut next = text.to_owned();
            next.pop();
            Some(next)
        }
        "escape" => Some(String::new()),
        "enter" | "tab" | "up" | "down" | "left" | "right" | "home" | "end" | "pageup"
        | "pagedown" => None,
        _ => match key_char {
            Some(chars) if !chars.chars().any(char::is_control) => {
                let mut next = text.to_owned();
                next.push_str(chars);
                Some(next)
            }
            _ => None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn printable_text_appends_and_backspace_pops() {
        assert_eq!(
            apply_line_keystroke("", "a", Some("a"), false, false, false),
            Some("a".into())
        );
        assert_eq!(
            apply_line_keystroke("ab", "backspace", None, false, false, false),
            Some("a".into())
        );
        assert_eq!(
            apply_line_keystroke("", "escape", None, false, false, false),
            Some(String::new())
        );
    }

    #[test]
    fn modifier_combos_and_navigation_are_ignored() {
        assert_eq!(
            apply_line_keystroke("keep", "c", Some("c"), true, false, false),
            None
        );
        assert_eq!(
            apply_line_keystroke("keep", "left", None, false, false, false),
            None
        );
        assert_eq!(
            apply_line_keystroke("keep", "enter", None, false, false, false),
            None
        );
    }

    #[test]
    fn pasted_text_is_flattened_and_appended() {
        assert_eq!(sanitize_single_line("a\r\nb\tc"), "a b c");
        assert_eq!(
            append_pasted_text("obs", " log\nline"),
            Some("obs log line".into())
        );
        assert_eq!(append_pasted_text("obs", "\n\t"), Some("obs  ".into()));
        assert_eq!(append_pasted_text("obs", ""), None);
    }
}
