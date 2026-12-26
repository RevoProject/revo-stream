use gpui::{rgb, rgba, Rgba};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeKind {
    RevoClassic,
    RevoFuture,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RevoTheme {
    pub background: Rgba,
    pub header: Rgba,
    pub surface: Rgba,
    pub surface_elevated: Rgba,
    pub surface_active: Rgba,
    pub sidebar: Rgba,
    pub surface_selected: Rgba,
    pub border_subtle: Rgba,
    pub border: Rgba,
    pub border_strong: Rgba,
    pub border_selected: Rgba,
    pub text_strong: Rgba,
    pub text: Rgba,
    pub text_secondary: Rgba,
    pub text_muted: Rgba,
    pub text_disabled: Rgba,
    pub accent: Rgba,
    pub accent_hover: Rgba,
    pub accent_pressed: Rgba,
    pub danger: Rgba,
    pub danger_hover: Rgba,
    pub danger_pressed: Rgba,
    pub success: Rgba,
    pub success_hover: Rgba,
    /// Calmer success variant for "already active" states (for example the
    /// Go live button while streaming) so long-running active states do not
    /// glow in the bright success accent.
    pub success_active: Rgba,
    pub warning: Rgba,
    pub overlay: Rgba,
    /// Keyboard focus indicator (plan §10): accent normally, white when
    /// "stronger keyboard focus indicators" is enabled.
    pub focus_ring: Rgba,
    /// Text on accent, danger, and success backgrounds.
    pub on_accent: Rgba,
    /// Snow on the buttons and lights below the header.
    pub festive: bool,
}

/// Settings > Accessibility options (plan §10). Stored as strings in the
/// `ui_profile`; the workspace reads them after a settings load and folds them
/// into the palette so they take effect without a restart.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Accessibility {
    pub high_contrast: bool,
    pub reduce_motion: bool,
    pub strong_focus: bool,
    /// Font-size choice index (`FONT_SIZES` in the settings modal).
    pub font_size: FontSize,
    pub font_family: FontFamily,
    pub color_vision: ColorVisionMode,
    /// Size of the whole interface; 1.0 is what the platform asks for.
    pub ui_scale: f32,
}

impl Default for Accessibility {
    fn default() -> Self {
        Self {
            high_contrast: false,
            reduce_motion: false,
            strong_focus: false,
            font_size: FontSize::Default,
            font_family: FontFamily::Default,
            color_vision: ColorVisionMode::None,
            ui_scale: 1.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontSize {
    Small,
    Default,
    Large,
    ExtraLarge,
}

impl FontSize {
    /// Settings-modal order: Small / Default / Large / Extra large.
    pub const ALL: [Self; 4] = [Self::Small, Self::Default, Self::Large, Self::ExtraLarge];

    pub fn from_profile(value: Option<&str>) -> Self {
        match value
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "small" => Self::Small,
            "large" => Self::Large,
            "extra large" | "extra_large" | "xlarge" => Self::ExtraLarge,
            _ => Self::Default,
        }
    }

    /// Multiplier applied to the base text size (1.0 for the default).
    pub fn scale(self) -> f32 {
        match self {
            Self::Small => 0.9,
            Self::Default => 1.0,
            Self::Large => 1.15,
            Self::ExtraLarge => 1.3,
        }
    }
}

/// Factor of the "Font size" option, as the bits of an `f32`.
static TEXT_SCALE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x3f80_0000);

pub fn set_text_scale(scale: f32) {
    TEXT_SCALE.store(scale.to_bits(), std::sync::atomic::Ordering::Relaxed);
}

/// A text size with the "Font size" option applied. Everything that draws or
/// measures text takes its size from here.
pub fn text_px(size: f32) -> gpui::Pixels {
    let scale = f32::from_bits(TEXT_SCALE.load(std::sync::atomic::Ordering::Relaxed));
    gpui::px(size * scale)
}

/// Ships with the application.
pub const BUNDLED_FONT: &str = "Space Grotesk";

/// Factor for a "UI scale (%)" setting.
pub fn ui_scale_from_profile(value: Option<&str>) -> f32 {
    let percent = value.and_then(|value| value.trim().trim_end_matches('%').parse::<f32>().ok());
    (percent.unwrap_or(100.) / 100.).clamp(0.5, 2.)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontFamily {
    /// WCAG-friendly default stack offered by the settings modal.
    Default,
    SansSerif,
    Serif,
    Monospace,
}

impl FontFamily {
    pub fn from_profile(value: Option<&str>) -> Self {
        match value
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "sans-serif" | "sans serif" | "sans_serif" => Self::SansSerif,
            "serif" | "szeryfowy" => Self::Serif,
            "monospace" | "mono" => Self::Monospace,
            _ => Self::Default,
        }
    }

    /// Family to render with: the first of the usual ones that is installed,
    /// otherwise the bundled font.
    pub fn resolve(self, installed: &[String]) -> &'static str {
        let candidates: &[&'static str] = match self {
            Self::Default => &[],
            Self::SansSerif => &[
                "Noto Sans",
                "Inter",
                "Cantarell",
                "Ubuntu",
                "Segoe UI",
                "Helvetica Neue",
                "Liberation Sans",
                "Arial",
                "DejaVu Sans",
            ],
            Self::Serif => &[
                "Noto Serif",
                "Liberation Serif",
                "Georgia",
                "Times New Roman",
                "DejaVu Serif",
            ],
            Self::Monospace => &[
                "JetBrains Mono",
                "Noto Sans Mono",
                "Cascadia Mono",
                "Consolas",
                "Menlo",
                "Liberation Mono",
                "DejaVu Sans Mono",
            ],
        };
        candidates
            .iter()
            .find(|name| installed.iter().any(|font| font == *name))
            .copied()
            .unwrap_or(BUNDLED_FONT)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorVisionMode {
    None,
    Protanopia,
    Deuteranopia,
    Tritanopia,
}

impl ColorVisionMode {
    pub fn from_profile(value: Option<&str>) -> Self {
        match value
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .replace([' ', '-'], "_")
            .as_str()
        {
            "protanopia" => Self::Protanopia,
            "deuteranopia" => Self::Deuteranopia,
            "tritanopia" => Self::Tritanopia,
            _ => Self::None,
        }
    }

    /// 3x3 RGB mixing matrix for the mode (row-major).
    fn matrix(self) -> Option<[f32; 9]> {
        match self {
            Self::None => None,
            // Machado et al. severity-1.0 approximations.
            Self::Protanopia => Some([0.567, 0.433, 0.0, 0.558, 0.442, 0.0, 0.0, 0.242, 0.758]),
            Self::Deuteranopia => Some([0.625, 0.375, 0.0, 0.700, 0.300, 0.0, 0.0, 0.300, 0.700]),
            Self::Tritanopia => Some([0.950, 0.050, 0.0, 0.000, 0.433, 0.567, 0.000, 0.475, 0.525]),
        }
    }

    fn apply(self, color: Rgba) -> Rgba {
        let Some([r0, r1, r2, g0, g1, g2, b0, b1, b2]) = self.matrix() else {
            return color;
        };
        let (r, g, b) = (color.r, color.g, color.b);
        Rgba {
            r: (r0 * r + r1 * g + r2 * b).clamp(0.0, 1.0),
            g: (g0 * r + g1 * g + g2 * b).clamp(0.0, 1.0),
            b: (b0 * r + b1 * g + b2 * b).clamp(0.0, 1.0),
            a: color.a,
        }
    }
}

/// WCAG 2.1 relative-luminance contrast ratio (1.0 = identical, 21.0 = black on
/// white). `None` for fully transparent inputs, which have no defined ratio.
pub fn contrast_ratio(a: Rgba, b: Rgba) -> Option<f32> {
    if a.a == 0.0 || b.a == 0.0 {
        return None;
    }
    let luminance = |color: Rgba| {
        let channel = |value: f32| {
            if value <= 0.03928 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(color.r) + 0.7152 * channel(color.g) + 0.0722 * channel(color.b)
    };
    let (lighter, darker) = {
        let (la, lb) = (luminance(a), luminance(b));
        if la >= lb {
            (la, lb)
        } else {
            (lb, la)
        }
    };
    Some((lighter + 0.05) / (darker + 0.05))
}

impl RevoTheme {
    pub fn for_kind(kind: ThemeKind) -> Self {
        match kind {
            ThemeKind::RevoClassic => Self::classic(),
            ThemeKind::RevoFuture => Self::future(),
        }
    }

    /// Background of the chosen page in a list of pages.
    pub fn chosen(&self) -> Rgba {
        match self.festive {
            true => self.surface_selected,
            false => self.surface_active,
        }
    }

    /// Icons, lines, and frames that mark what is chosen.
    pub fn chosen_mark(&self) -> Rgba {
        match self.festive {
            true => rgb(0xe45c68),
            false => self.accent,
        }
    }

    /// Text on a colored background: the ordinary one where it can be read.
    pub fn text_on(&self, background: Rgba) -> Rgba {
        let contrast = |text| contrast_ratio(text, background).unwrap_or(0.);
        match contrast(self.on_accent) > contrast(self.text) + 1. {
            true => self.on_accent,
            false => self.text,
        }
    }

    /// The accent for icons, words, and lines on the dark surfaces.
    pub fn accent_line(&self) -> Rgba {
        if !self.festive {
            return self.accent;
        }
        let brighter = |part: f32| (part * 1.5).min(1.);
        Rgba {
            r: brighter(self.accent.r),
            g: brighter(self.accent.g),
            b: brighter(self.accent.b),
            a: self.accent.a,
        }
    }

    pub fn classic() -> Self {
        Self {
            background: rgb(0x0f1115),
            header: rgb(0x151820),
            surface: rgb(0x151820),
            surface_elevated: rgb(0x1b1f2a),
            surface_active: rgb(0x232838),
            sidebar: rgb(0x151820),
            surface_selected: rgb(0x232838),
            border_subtle: rgb(0x232838),
            border: rgb(0x2b3142),
            border_strong: rgb(0x3a4258),
            border_selected: rgb(0x5b7cfa),
            text_strong: rgb(0xffffff),
            text: rgb(0xe5e7eb),
            text_secondary: rgb(0xc8ceda),
            text_muted: rgb(0xa1a1aa),
            text_disabled: rgb(0x6b7280),
            accent: rgb(0x5b7cfa),
            accent_hover: rgb(0x7690ff),
            accent_pressed: rgb(0x3b5bdb),
            danger: rgb(0xef4444),
            danger_hover: rgb(0xf26767),
            danger_pressed: rgb(0xef4444),
            success: rgb(0x22c55e),
            success_hover: rgb(0x34d399),
            success_active: rgb(0x15803d),
            warning: rgb(0xf59e0b),
            overlay: rgba(0x000000cc),
            focus_ring: rgb(0x5b7cfa),
            on_accent: rgb(0xffffff),
            festive: false,
        }
    }

    /// High-contrast palette (plan §10): near-black surfaces, near-white text,
    /// stronger borders. Keeps the same semantic slots so every view keeps
    /// working unchanged.
    pub fn high_contrast(kind: ThemeKind) -> Self {
        let accent_family = match kind {
            ThemeKind::RevoClassic => (rgb(0x9ec1ff), rgb(0xc0d6ff), rgb(0x7aa5f5)),
            ThemeKind::RevoFuture => (rgb(0x8fb0ff), rgb(0xb4cbff), rgb(0x6f95f0)),
        };
        Self {
            background: rgb(0x000000),
            header: rgb(0x000000),
            surface: rgb(0x0a0a0a),
            surface_elevated: rgb(0x141414),
            surface_active: rgb(0x242424),
            sidebar: rgb(0x000000),
            surface_selected: rgb(0x2e2e2e),
            border_subtle: rgb(0x5c5c5c),
            border: rgb(0x8a8a8a),
            border_strong: rgb(0xc4c4c4),
            border_selected: rgb(0xffffff),
            text_strong: rgb(0xffffff),
            text: rgb(0xffffff),
            text_secondary: rgb(0xf2f2f2),
            text_muted: rgb(0xd6d6d6),
            text_disabled: rgb(0xa8a8a8),
            accent: accent_family.0,
            accent_hover: accent_family.1,
            accent_pressed: accent_family.2,
            danger: rgb(0xff8a8a),
            danger_hover: rgb(0xffb0b0),
            danger_pressed: rgb(0xe06060),
            success: rgb(0x6ee7a0),
            success_hover: rgb(0x9af0bd),
            success_active: rgb(0x3fae74),
            warning: rgb(0xffcf6b),
            overlay: rgba(0x000000d0),
            focus_ring: rgb(0xffffff),
            on_accent: rgb(0xffffff),
            festive: false,
        }
    }

    /// Applies the accessibility profile to a base palette (plan §10): high
    /// contrast, color-vision-safe semantic accents, and a dedicated keyboard
    /// focus ring.
    pub fn with_accessibility(self, kind: ThemeKind, a11y: Accessibility) -> Self {
        // High contrast swaps in the per-theme high-contrast palette, whose
        // accents are brightened for near-black surfaces.
        let mut theme = if a11y.high_contrast {
            Self::high_contrast(kind)
        } else {
            self
        };
        let mode = a11y.color_vision;
        theme.accent = mode.apply(theme.accent);
        theme.accent_hover = mode.apply(theme.accent_hover);
        theme.accent_pressed = mode.apply(theme.accent_pressed);
        theme.danger = mode.apply(theme.danger);
        theme.danger_hover = mode.apply(theme.danger_hover);
        theme.danger_pressed = mode.apply(theme.danger_pressed);
        theme.success = mode.apply(theme.success);
        theme.success_hover = mode.apply(theme.success_hover);
        theme.success_active = mode.apply(theme.success_active);
        theme.warning = mode.apply(theme.warning);
        // A keyboard focus ring must stay visible on every surface: pure white
        // normally, the accent in high contrast (already near-white).
        theme.focus_ring = if a11y.high_contrast {
            rgb(0xffffff)
        } else if a11y.strong_focus {
            rgb(0xffffff)
        } else {
            theme.accent
        };
        theme
    }

    /// Fir green and berry red, for Christmas.
    pub fn christmas() -> Self {
        Self {
            background: rgb(0x08110d),
            header: rgb(0x34101a),
            surface: rgb(0x0d1a14),
            surface_elevated: rgb(0x13241c),
            surface_active: rgb(0x1c3529),
            sidebar: rgb(0x0b1611),
            surface_selected: rgb(0x451722),
            border_subtle: rgb(0x1b3026),
            border: rgb(0x274236),
            border_strong: rgb(0x3a5c4c),
            border_selected: rgb(0xb8404c),
            text_strong: rgb(0xffffff),
            text: rgb(0xeef3ee),
            text_secondary: rgb(0xd0dbd3),
            text_muted: rgb(0xa9b9ae),
            text_disabled: rgb(0x6f8277),
            // Dark enough that white text on it is sharp: on a green in the
            // middle, two of the three parts of a pixel do all the work.
            accent: rgb(0x155f35),
            accent_hover: rgb(0x1a7340),
            accent_pressed: rgb(0x0f4a29),
            danger: rgb(0xd03440),
            danger_hover: rgb(0xd94a55),
            danger_pressed: rgb(0xb02a35),
            success: rgb(0x43c97b),
            success_hover: rgb(0x62dc94),
            success_active: rgb(0x15803d),
            warning: rgb(0xf2c14e),
            overlay: rgba(0x000000cc),
            focus_ring: rgb(0xf2c14e),
            on_accent: rgb(0xffffff),
            festive: true,
        }
    }

    pub fn future() -> Self {
        Self {
            background: rgb(0x080810),
            header: rgb(0x0a111b),
            surface: rgb(0x0c131b),
            surface_elevated: rgb(0x0f1720),
            surface_active: rgb(0x152238),
            sidebar: rgb(0x0a1017),
            surface_selected: rgb(0x081838),
            border_subtle: rgb(0x182230),
            border: rgb(0x202c3c),
            border_strong: rgb(0x2c3a4e),
            border_selected: rgb(0x1c3a78),
            text_strong: rgb(0xf4f7fc),
            text: rgb(0xe2e8f2),
            text_secondary: rgb(0xb8c2d2),
            text_muted: rgb(0x8b98a9),
            text_disabled: rgb(0x5a6678),
            accent: rgb(0x285cfc),
            accent_hover: rgb(0x4c78fc),
            accent_pressed: rgb(0x2048c8),
            danger: rgb(0xe42c2c),
            danger_hover: rgb(0xf04448),
            danger_pressed: rgb(0xc82028),
            success: rgb(0x20e438),
            success_hover: rgb(0x3cff78),
            success_active: rgb(0x16a34a),
            warning: rgb(0xf0ac50),
            overlay: rgba(0x000000cc),
            focus_ring: rgb(0x285cfc),
            on_accent: rgb(0xf4f7fc),
            festive: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classic_semantic_values_are_exact() {
        let theme = RevoTheme::classic();
        assert_eq!(theme.background, rgb(0x0f1115));
        assert_eq!(theme.surface_elevated, rgb(0x1b1f2a));
        assert_eq!(theme.border_strong, rgb(0x3a4258));
        assert_eq!(theme.text_secondary, rgb(0xc8ceda));
        assert_eq!(theme.accent_hover, rgb(0x7690ff));
        assert_eq!(theme.danger_hover, rgb(0xf26767));
        assert_eq!(theme.success_hover, rgb(0x34d399));
        assert_eq!(theme.success_active, rgb(0x15803d));
    }

    /// Every text colour must stay readable on every surface it can sit on
    /// (WCAG AA: 4.5:1 for body text).
    fn assert_text_contrast(theme: &RevoTheme, label: &str) {
        let surfaces = [
            ("background", theme.background),
            ("surface", theme.surface),
            ("surface_elevated", theme.surface_elevated),
            ("surface_active", theme.surface_active),
            ("surface_selected", theme.surface_selected),
        ];
        let texts = [
            ("text_strong", theme.text_strong),
            ("text", theme.text),
            ("text_secondary", theme.text_secondary),
            ("text_muted", theme.text_muted),
        ];
        for (surface_name, surface) in surfaces {
            for (text_name, text) in texts {
                let ratio = contrast_ratio(text, surface).unwrap_or(0.0);
                assert!(
                    ratio >= 4.5,
                    "{label}: {text_name} on {surface_name} is {ratio:.2}:1 (needs 4.5:1)"
                );
            }
        }
    }

    #[test]
    fn every_palette_meets_wcag_text_contrast() {
        for (label, theme) in [
            ("classic", RevoTheme::classic()),
            ("future", RevoTheme::future()),
            ("christmas", RevoTheme::christmas()),
            (
                "classic high-contrast",
                RevoTheme::high_contrast(ThemeKind::RevoClassic),
            ),
            (
                "future high-contrast",
                RevoTheme::high_contrast(ThemeKind::RevoFuture),
            ),
        ] {
            assert_text_contrast(&theme, label);
        }
        let christmas = RevoTheme::christmas();
        for filled in [christmas.accent, christmas.danger, christmas.header] {
            assert!(contrast_ratio(christmas.on_accent, filled).unwrap() >= 4.5);
        }
        assert!(contrast_ratio(christmas.on_accent, christmas.accent).unwrap() >= 7.);
        for surface in [christmas.surface, christmas.surface_elevated] {
            assert!(contrast_ratio(christmas.accent_line(), surface).unwrap() >= 3.);
        }
    }

    #[test]
    fn high_contrast_keeps_the_semantic_slots_and_darkens_surfaces() {
        let base = RevoTheme::classic();
        let high = RevoTheme::high_contrast(ThemeKind::RevoClassic);
        // Semantic slots survive so existing views keep working, brightened
        // enough to stay readable on near-black surfaces.
        assert!(contrast_ratio(high.accent, high.background).unwrap() >= 7.0);
        assert!(contrast_ratio(high.danger, high.background).unwrap() >= 7.0);
        assert!(contrast_ratio(high.success, high.background).unwrap() >= 7.0);
        // The danger family keeps its hue but is brightened for contrast.
        assert!(high.danger.r > base.danger.r);
        // Surfaces get darker and text brighter.
        assert!(contrast_ratio(high.background, base.background).unwrap() > 1.0);
        assert_eq!(high.text, rgb(0xffffff));
        assert_eq!(high.border_selected, rgb(0xffffff));
    }

    #[test]
    fn color_vision_modes_map_semantic_colors_deterministically() {
        let base = RevoTheme::classic();
        let protan = base.with_accessibility(
            ThemeKind::RevoClassic,
            Accessibility {
                color_vision: ColorVisionMode::Protanopia,
                ..Accessibility::default()
            },
        );
        // Red loses intensity under protanopia; the mapping is stable.
        assert!(protan.danger.r < base.danger.r);
        assert_eq!(
            protan.danger,
            base.with_accessibility(
                ThemeKind::RevoClassic,
                Accessibility {
                    color_vision: ColorVisionMode::Protanopia,
                    ..Accessibility::default()
                },
            )
            .danger
        );
        // Tritanopia leaves red nearly untouched.
        let tritan = base.with_accessibility(
            ThemeKind::RevoClassic,
            Accessibility {
                color_vision: ColorVisionMode::Tritanopia,
                ..Accessibility::default()
            },
        );
        assert!((tritan.danger.r - base.danger.r).abs() < 0.06);
    }

    #[test]
    fn accessibility_flags_compose_without_losing_contrast() {
        let theme = RevoTheme::future().with_accessibility(
            ThemeKind::RevoFuture,
            Accessibility {
                high_contrast: true,
                strong_focus: true,
                reduce_motion: true,
                color_vision: ColorVisionMode::Deuteranopia,
                ..Accessibility::default()
            },
        );
        assert_text_contrast(&theme, "future high-contrast + deuteranopia");
        assert_eq!(theme.focus_ring, rgb(0xffffff));
    }

    #[test]
    fn accessibility_profile_parsers_are_forgiving() {
        assert_eq!(FontSize::from_profile(Some("Large")), FontSize::Large);
        assert_eq!(FontSize::from_profile(Some("nonsense")), FontSize::Default);
        assert_eq!(FontSize::from_profile(None), FontSize::Default);
        assert_eq!(FontSize::ExtraLarge.scale(), 1.3);
        assert_eq!(FontFamily::from_profile(Some("Serif")), FontFamily::Serif);
        assert_eq!(
            ColorVisionMode::from_profile(Some("Protanopia")),
            ColorVisionMode::Protanopia
        );
        assert_eq!(
            ColorVisionMode::from_profile(Some("deuteranopia")),
            ColorVisionMode::Deuteranopia
        );
        assert_eq!(ColorVisionMode::from_profile(None), ColorVisionMode::None);
        // Focus ring defaults to the accent when no flag is set.
        let theme = RevoTheme::classic()
            .with_accessibility(ThemeKind::RevoClassic, Accessibility::default());
        assert_eq!(theme.focus_ring, RevoTheme::classic().accent);
    }

    #[test]
    fn future_semantic_values_are_exact() {
        let theme = RevoTheme::future();
        assert_eq!(theme.background, rgb(0x080810));
        assert_eq!(theme.header, rgb(0x0a111b));
        assert_eq!(theme.surface_selected, rgb(0x081838));
        assert_eq!(theme.border_selected, rgb(0x1c3a78));
        assert_eq!(theme.accent_pressed, rgb(0x2048c8));
        assert_eq!(theme.text_disabled, rgb(0x5a6678));
        assert_eq!(theme.success_active, rgb(0x16a34a));
        assert_eq!(theme.overlay, rgba(0x000000cc));
    }
}

#[cfg(test)]
mod accessibility_tests {
    use super::*;

    #[test]
    fn families_resolve_to_what_is_installed() {
        let installed: Vec<String> = ["DejaVu Serif", "Liberation Sans"].map(String::from).into();
        let resolve = |name| FontFamily::from_profile(Some(name)).resolve(&installed);
        assert_eq!(resolve("Default"), BUNDLED_FONT);
        assert_eq!(resolve("Sans-serif"), "Liberation Sans");
        assert_eq!(resolve("Serif"), "DejaVu Serif");
        assert_eq!(resolve("Monospace"), BUNDLED_FONT, "none installed");
    }

    #[test]
    fn the_ui_scale_is_bounded() {
        assert_eq!(ui_scale_from_profile(Some("125")), 1.25);
        assert_eq!(ui_scale_from_profile(Some(" 90% ")), 0.9);
        assert_eq!(ui_scale_from_profile(None), 1.0);
        assert_eq!(ui_scale_from_profile(Some("9000")), 2.0);
        assert_eq!(ui_scale_from_profile(Some("x")), 1.0);
    }
}
