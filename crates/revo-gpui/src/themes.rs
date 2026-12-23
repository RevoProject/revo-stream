//! Themes besides RevoClassic and RevoFuture.
//!
//! A `.revotheme` is an archive with a `theme.css` that sets the custom
//! properties of the old web interface. Only those colors are read, and the
//! slots the native interface has beyond them are derived. Eight themes of
//! release 0.1.0 are built in.

use gpui::{rgb, rgba, Rgba};
use revo_core::models::ThemePackage;

use crate::theme::{contrast_ratio, RevoTheme, ThemeKind};

/// `interface_style` of a theme: this and its id.
pub const STYLE_PREFIX: &str = "theme:";

/// Id, name, and style sheet.
pub const BUILT_IN: [(&str, &str, &str); 8] = [
    (
        "cyberpunk",
        "Cyberpunk",
        include_str!("../assets/themes/cyberpunk.css"),
    ),
    (
        "default-white",
        "Default White (Obsidian Light)",
        include_str!("../assets/themes/default-white.css"),
    ),
    (
        "macos-sequoia-night",
        "macOS Sequoia Night",
        include_str!("../assets/themes/macos-sequoia-night.css"),
    ),
    (
        "macos-sonoma",
        "macOS Sonoma",
        include_str!("../assets/themes/macos-sonoma.css"),
    ),
    ("nord", "Nord", include_str!("../assets/themes/nord.css")),
    (
        "retro-terminal",
        "Retro Terminal",
        include_str!("../assets/themes/retro-terminal.css"),
    ),
    (
        "windows-classic",
        "Windows Classic",
        include_str!("../assets/themes/windows-classic.css"),
    ),
    (
        "windows-xp-luna",
        "Windows XP Luna",
        include_str!("../assets/themes/windows-xp-luna.css"),
    ),
];

/// A palette, and whether corners are square.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub kind: ThemeKind,
    pub theme: RevoTheme,
    pub square: bool,
}

/// The look an `interface_style` asks for. A theme that is gone falls back to
/// RevoFuture.
pub fn look(style: &str, installed: &[ThemePackage]) -> Look {
    let kind = match style.eq_ignore_ascii_case("classic") {
        true => ThemeKind::RevoClassic,
        false => ThemeKind::RevoFuture,
    };
    let css = style.strip_prefix(STYLE_PREFIX).and_then(|id| {
        let installed = installed.iter().find(|theme| theme.id == id);
        installed.map(|theme| theme.css.as_str()).or_else(|| {
            let built_in = BUILT_IN.iter().find(|(built_in, _, _)| *built_in == id);
            built_in.map(|(_, _, css)| *css)
        })
    });
    match css {
        Some(css) => Look {
            kind,
            theme: palette(css),
            square: flag(css, "revo-disable-rounded"),
        },
        None => Look {
            kind,
            theme: RevoTheme::for_kind(kind),
            square: false,
        },
    }
}

/// Name and style sheet of a style. The two native ones get one made of their
/// colors.
pub fn source(style: &str, installed: &[ThemePackage]) -> (String, String) {
    let id = style.strip_prefix(STYLE_PREFIX).unwrap_or_default();
    if let Some(theme) = installed.iter().find(|theme| theme.id == id) {
        return (theme.name.clone(), theme.css.clone());
    }
    if let Some((_, name, css)) = BUILT_IN.iter().find(|(built_in, _, _)| *built_in == id) {
        return (name.to_string(), css.to_string());
    }
    let look = look(style, installed);
    let name = match look.kind {
        ThemeKind::RevoClassic => "RevoClassic",
        ThemeKind::RevoFuture => "RevoFuture",
    };
    let theme = look.theme;
    let mut css = ":root {\n  color-scheme: dark;\n".to_string();
    for (property, color) in [
        ("bg", theme.background),
        ("surface", theme.surface),
        ("surface-2", theme.surface_elevated),
        ("surface-3", theme.surface_active),
        ("border", theme.border),
        ("border-strong", theme.border_strong),
        ("text", theme.text),
        ("text-muted", theme.text_muted),
        ("accent", theme.accent),
        ("accent-strong", theme.accent_pressed),
        ("success", theme.success),
        ("danger", theme.danger),
        ("warning", theme.warning),
    ] {
        let byte = |part: f32| (part * 255.).round() as u8;
        css += &format!(
            "  --{property}: #{:02x}{:02x}{:02x};\n",
            byte(color.r),
            byte(color.g),
            byte(color.b)
        );
    }
    css += "  --revo-disable-rounded: 0;\n}\n";
    (name.to_string(), css)
}

/// Writes a `.revotheme` file. Blocking; background threads only.
pub fn write(path: &std::path::Path, name: &str, css: &str) -> Result<(), String> {
    use std::io::Write;
    let failed = |error: &dyn std::fmt::Display| format!("The theme cannot be saved: {error}");
    let config = serde_json::json!({"name": name, "author": "", "version": "1.0.0"});
    let mut archive = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for (file, text) in [
        ("theme.css", css.to_string()),
        ("config.revo", format!("{config:#}")),
    ] {
        archive.start_file(file, options).map_err(|e| failed(&e))?;
        archive.write_all(text.as_bytes()).map_err(|e| failed(&e))?;
    }
    let archive = archive.finish().map_err(|e| failed(&e))?.into_inner();
    std::fs::write(path, archive).map_err(|e| failed(&e))
}

/// The last value of a custom property, as the cascade has it.
fn property<'a>(css: &'a str, name: &str) -> Option<&'a str> {
    let mut found = None;
    for part in css.split([';', '{', '}']) {
        // A declaration may follow a comment.
        let part = part.rsplit("*/").next().unwrap_or(part).trim();
        if let Some((key, value)) = part.split_once(':') {
            if key.trim().strip_prefix("--") == Some(name) {
                found = Some(value.trim());
            }
        }
    }
    found
}

fn flag(css: &str, name: &str) -> bool {
    matches!(property(css, name), Some("1" | "true" | "yes"))
}

fn color(css: &str, name: &str) -> Option<Rgba> {
    let hex = property(css, name)?.strip_prefix('#')?;
    let number = u32::from_str_radix(hex, 16).ok()?;
    match hex.len() {
        3 => {
            let digit = |shift: u32| ((number >> shift) & 0xF) * 0x11;
            Some(rgb(digit(8) << 16 | digit(4) << 8 | digit(0)))
        }
        6 => Some(rgb(number)),
        // Surfaces are opaque here.
        8 => Some(rgb(number >> 8)),
        _ => None,
    }
}

fn mix(a: Rgba, b: Rgba, share_of_b: f32) -> Rgba {
    let mix = |a: f32, b: f32| a + (b - a) * share_of_b;
    Rgba {
        r: mix(a.r, b.r),
        g: mix(a.g, b.g),
        b: mix(a.b, b.b),
        a: 1.,
    }
}

/// Black or white, whichever is easier to read on this color.
fn readable_on(color: Rgba) -> Rgba {
    let (white, black) = (rgb(0xffffff), rgb(0x000000));
    match contrast_ratio(white, color) >= contrast_ratio(black, color) {
        true => white,
        false => black,
    }
}

/// Moves a background away from its text until the text can be read.
fn readable_background(mut color: Rgba, text: Rgba) -> Rgba {
    let away = readable_on(text);
    for _ in 0..8 {
        if contrast_ratio(text, color).unwrap_or(0.) >= 4.5 {
            break;
        }
        color = mix(color, away, 0.15);
    }
    color
}

pub fn palette(css: &str) -> RevoTheme {
    let base = RevoTheme::classic();
    let get = |name: &str, fallback: Rgba| color(css, name).unwrap_or(fallback);
    let background = get("bg", base.background);
    let surface = get("surface", base.surface);
    let elevated = get("surface-2", base.surface_elevated);
    let active = get("surface-3", base.surface_active);
    let border = get("border", base.border);
    let text = get("text", base.text);
    let muted = get("text-muted", base.text_muted);
    let accent = get("accent", base.accent);
    let pressed = get("accent-strong", base.accent_pressed);
    let danger = get("danger", base.danger);
    let success = get("success", base.success);
    let warning = get("warning", base.warning);
    let extreme = readable_on(background);
    let on_accent = readable_on(accent);
    let hover = |color| mix(color, extreme, 0.12);
    RevoTheme {
        background,
        header: surface,
        surface,
        surface_elevated: elevated,
        surface_active: active,
        sidebar: surface,
        surface_selected: mix(active, accent, 0.18),
        border_subtle: mix(border, surface, 0.5),
        border,
        border_strong: get("border-strong", base.border_strong),
        border_selected: accent,
        text_strong: mix(text, extreme, 0.5),
        text,
        text_secondary: mix(text, muted, 0.4),
        text_muted: muted,
        text_disabled: mix(muted, surface, 0.45),
        accent,
        accent_hover: readable_background(hover(accent), on_accent),
        accent_pressed: pressed,
        danger: readable_background(danger, on_accent),
        danger_hover: readable_background(hover(danger), on_accent),
        danger_pressed: readable_background(mix(danger, background, 0.2), on_accent),
        success,
        success_hover: hover(success),
        success_active: readable_background(success, on_accent),
        warning,
        overlay: rgba(0x000000b0),
        focus_ring: accent,
        on_accent,
        festive: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_themes_are_complete_and_readable() {
        for (id, _, css) in BUILT_IN {
            for name in [
                "bg",
                "surface",
                "surface-2",
                "surface-3",
                "border",
                "border-strong",
                "text",
                "text-muted",
                "accent",
                "accent-strong",
                "success",
                "danger",
                "warning",
            ] {
                assert!(color(css, name).is_some(), "{id} lacks {name}");
            }
            let theme = look(&format!("{STYLE_PREFIX}{id}"), &[]).theme;
            let contrast = |a, b| contrast_ratio(a, b).unwrap();
            assert!(contrast(theme.text, theme.surface) >= 4.5, "{id}");
            for background in [theme.accent, theme.danger, theme.success_active] {
                assert!(contrast(theme.on_accent, background) >= 3., "{id}");
            }
        }
    }

    #[test]
    fn style_sheets_are_read_like_the_cascade() {
        let css = ":root { --bg: #111; /* a: note; */ --text:#ABCDEF; }\n:root{--bg:#22334480}";
        assert_eq!(color(css, "bg"), Some(rgb(0x223344)));
        assert_eq!(color(css, "text"), Some(rgb(0xabcdef)));
        assert_eq!(color(css, "accent"), None);
        assert_eq!(palette("").background, RevoTheme::classic().background);
        assert_eq!(color("--bg: url(x)", "bg"), None);
        assert_eq!(color("--bg: #żó", "bg"), None);
    }

    #[test]
    fn extracted_themes_have_the_colors_they_came_from() {
        for style in ["future", "classic", "theme:nord"] {
            let (name, css) = source(style, &[]);
            assert!(!name.is_empty());
            let (made, from) = (palette(&css), look(style, &[]).theme);
            assert_eq!(made.background, from.background, "{style}");
            assert_eq!(made.accent, from.accent, "{style}");
            assert_eq!(made.text, from.text, "{style}");
            assert_eq!(color(&css, "warning"), Some(from.warning), "{style}");
        }
        let path = std::env::temp_dir().join(format!("revo-{}.revotheme", std::process::id()));
        write(&path, "Mine", ":root{}").unwrap();
        let file = std::fs::File::open(&path).unwrap();
        assert_eq!(zip::ZipArchive::new(file).unwrap().len(), 2);
        std::fs::remove_file(&path).unwrap();
        assert!(write(std::path::Path::new("/nowhere/x"), "a", "").is_err());
    }

    #[test]
    fn styles_name_what_to_show() {
        assert_eq!(look("classic", &[]).theme, RevoTheme::classic());
        assert_eq!(look("theme:gone", &[]).theme, RevoTheme::future());
        assert!(look("theme:windows-classic", &[]).square);
        assert!(!look("theme:nord", &[]).square);
        let own = ThemePackage {
            id: "nord".into(),
            name: "Mine".into(),
            author: String::new(),
            version: String::new(),
            css: ":root{--bg:#010203}".into(),
        };
        assert_eq!(look("theme:nord", &[own]).theme.background, rgb(0x010203));
    }
}
