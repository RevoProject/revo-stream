//! Keyboard focus-order helpers shared by the hand-rolled native forms.
//!
//! GPUI 0.2.2 has no first-class text input, so the native modals keep their
//! own `focused_field` index and drive caret sessions from it. These helpers
//! provide the deterministic Tab/Shift+Tab order those forms need without
//! depending on a rendered layout tree.

/// Returns the index to focus after Tab (`backwards == false`) or Shift+Tab.
///
/// Focus wraps at both ends. With no current focus, forward traversal starts
/// at the first item and backward traversal at the last one. A stale index
/// (for example after the visible section changed) restarts traversal rather
/// than panicking. An empty list has no valid target.
pub fn cycle_index(len: usize, current: Option<usize>, backwards: bool) -> Option<usize> {
    if len == 0 {
        return None;
    }
    match current {
        Some(index) if index < len => Some(if backwards {
            (index + len - 1) % len
        } else {
            (index + 1) % len
        }),
        Some(_) => Some(if backwards { len - 1 } else { 0 }),
        None => Some(if backwards { len - 1 } else { 0 }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn traversal_wraps_in_both_directions() {
        assert_eq!(cycle_index(3, Some(0), false), Some(1));
        assert_eq!(cycle_index(3, Some(2), false), Some(0));
        assert_eq!(cycle_index(3, Some(0), true), Some(2));
        assert_eq!(cycle_index(3, Some(1), true), Some(0));
    }

    #[test]
    fn no_current_focus_enters_from_the_matching_end() {
        assert_eq!(cycle_index(3, None, false), Some(0));
        assert_eq!(cycle_index(3, None, true), Some(2));
    }

    #[test]
    fn stale_and_empty_lists_are_safe() {
        assert_eq!(cycle_index(3, Some(9), false), Some(0));
        assert_eq!(cycle_index(3, Some(9), true), Some(2));
        assert_eq!(cycle_index(0, None, false), None);
        assert_eq!(cycle_index(0, Some(0), true), None);
    }
}
