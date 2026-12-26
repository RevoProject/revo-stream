//! Default names for new scenes and sources, which never collide with an
//! existing one.

/// Returns the next free number for `prefix`-numbered names among
/// `existing`: one past the highest parsed suffix, or `1` when none match.
fn next_number(existing: &[String], prefix: &str) -> u32 {
    let mut max = 0u32;
    for name in existing {
        if let Some(suffix) = name.strip_prefix(prefix) {
            if !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()) {
                if let Ok(number) = suffix.parse::<u32>() {
                    max = max.max(number);
                }
            }
        }
    }
    max.saturating_add(1)
}

/// Default source name: the label of its kind, numbered from the second on.
pub fn default_source_name(existing: &[String], label: &str) -> String {
    let taken = |name: &str| existing.iter().any(|existing| existing == name);
    if !taken(label) {
        return label.to_string();
    }
    (2..)
        .map(|number| format!("{label} {number}"))
        .find(|name| !taken(name))
        .unwrap_or_default()
}

/// Default scene name: `scene-{nr}` with the first free `{nr}`.
pub fn default_scene_name(existing: &[String]) -> String {
    let prefix = "scene-";
    format!("{prefix}{}", next_number(existing, prefix))
}

/// Name for a copy: the same with the next free number.
pub fn copy_name(existing: &[String], name: &str) -> String {
    let base = match name.rsplit_once(' ') {
        Some((base, number)) if number.parse::<u32>().is_ok() => base,
        _ => name,
    };
    (2..)
        .map(|number| format!("{base} {number}"))
        .find(|name| !existing.contains(name))
        .expect("some number is free")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> Vec<String> {
        vec!["scene-1".into(), "My Camera".into()]
    }

    #[test]
    fn the_second_source_of_a_kind_is_numbered() {
        let existing = vec!["Image".to_string(), "Image 3".to_string()];
        assert_eq!(default_source_name(&existing, "Image"), "Image 2");
        assert_eq!(default_source_name(&existing, "Browser"), "Browser");
    }

    #[test]
    fn copies_take_the_next_free_number() {
        let existing = ["Game", "Game 2", "Cam"].map(String::from);
        assert_eq!(copy_name(&existing, "Game"), "Game 3");
        assert_eq!(copy_name(&existing, "Game 2"), "Game 3");
        assert_eq!(copy_name(&existing, "Cam"), "Cam 2");
    }

    #[test]
    fn scene_default_continues_after_highest_suffix() {
        assert_eq!(default_scene_name(&names()), "scene-2");
        assert_eq!(default_scene_name(&[]), "scene-1");
    }

    #[test]
    fn non_numeric_suffixes_are_ignored() {
        let existing = vec!["scene-x".into()];
        assert_eq!(default_scene_name(&existing), "scene-1");
    }

    #[test]
    fn generated_defaults_avoid_existing_duplicates() {
        let existing = vec!["scene-2".into(), "scene-2".into()];
        assert_eq!(default_scene_name(&existing), "scene-3");
    }
}
