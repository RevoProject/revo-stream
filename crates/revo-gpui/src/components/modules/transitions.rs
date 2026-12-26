//! Transitions: choose how one scene turns into the next.
//!
//! The kinds are cards with a picture of what they do; beside them is a stage
//! that plays the chosen one with its options and duration, and below it the
//! options the kind has. Nothing changes until Apply. Each kind remembers its
//! options while the application runs; the applied one is saved with the scene
//! collection.
//!
//! Below the kinds are the custom transitions: any number of named ones, such as
//! several stingers, each with a kind and options of its own. They are saved with
//! the scene collection as well.

use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use gpui::{
    div, prelude::*, px, relative, Animation, AnimationExt, AnyElement, Context, Div, FocusHandle,
    IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, PathPromptOptions, Render, Rgba,
    SharedString, Window,
};

use crate::{
    actions::{ColorField, ComponentEvent, DropdownField},
    components::editable_text::CaretField,
    components::icon::icon,
    components::modal_shell::{
        action_button, close_x_button, modal_shell_with_body, switch, ButtonKind, ModalConfig,
        ModalSize,
    },
    components::scroll_area::ScrollArea,
    theme::RevoTheme,
};

const FIELD_FONT_PX: f32 = 13.;
const FIELD_PAD_PX: f32 = 8.;
const DURATION_MS: std::ops::RangeInclusive<u32> = 50..=20_000;
const DURATIONS: [u32; 5] = [200, 300, 500, 1000, 2000];
/// The module of the Move Transition plugin (exeldro/obs-move-transition).
pub const MOVE_PLUGIN_MODULE: &str = "move-transition";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TransitionKind {
    Cut,
    Fade,
    Swipe,
    Slide,
    FadeToColor,
    LumaWipe,
    Stinger,
    /// From the Move Transition plugin.
    Move,
}

impl TransitionKind {
    pub const ALL: [Self; 8] = [
        Self::Cut,
        Self::Fade,
        Self::FadeToColor,
        Self::Slide,
        Self::Swipe,
        Self::LumaWipe,
        Self::Stinger,
        Self::Move,
    ];

    pub fn value(self) -> &'static str {
        match self {
            Self::Cut => "cut",
            Self::Fade => "fade",
            Self::Swipe => "swipe",
            Self::Slide => "slide",
            Self::FadeToColor => "fade_to_color",
            Self::LumaWipe => "luma_wipe",
            Self::Stinger => "stinger",
            Self::Move => "move",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Cut => "Cut",
            Self::Fade => "Fade",
            Self::Swipe => "Swipe",
            Self::Slide => "Slide",
            Self::FadeToColor => "Fade to color",
            Self::LumaWipe => "Luma wipe",
            Self::Stinger => "Stinger",
            Self::Move => "Move",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Cut => "Switches at once.",
            Self::Fade => "Blends one scene into the next.",
            Self::FadeToColor => "Goes through a color in between.",
            Self::Slide => "The next scene pushes the old one out.",
            Self::Swipe => "The old scene slides off the next one.",
            Self::LumaWipe => "Reveals the next scene in a pattern.",
            Self::Stinger => "Plays a video over the switch.",
            Self::Move => "Moves sources both scenes have into place.",
        }
    }

    pub fn from_value(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.value() == value)
    }

    /// Whether it comes from a plugin, which has to be loaded.
    fn plugin_module(self) -> Option<&'static str> {
        match self {
            Self::Move => Some(MOVE_PLUGIN_MODULE),
            _ => None,
        }
    }

    /// A cut takes no time, and a stinger as long as its video.
    fn has_duration(self) -> bool {
        !matches!(self, Self::Cut | Self::Stinger)
    }

    fn defaults(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Cut | Self::Fade | Self::Move => &[],
            Self::Swipe => &[("direction", "left"), ("swipe_in", "false")],
            Self::Slide => &[("direction", "left")],
            Self::FadeToColor => &[("color", "#000000"), ("switch_point", "50")],
            Self::LumaWipe => &[
                ("luma_image", "linear-h.png"),
                ("softness_pct", "3"),
                ("luma_invert", "false"),
            ],
            Self::Stinger => &[("media_file", ""), ("transition_point_ms", "500")],
        }
    }
}

/// Patterns OBS ships, by file.
const PATTERNS: [(&str, &str); 35] = [
    ("linear-h.png", "Horizontal"),
    ("linear-v.png", "Vertical"),
    ("linear-topleft.png", "Diagonal from top left"),
    ("linear-topright.png", "Diagonal from top right"),
    ("barndoor-h.png", "Barn door, horizontal"),
    ("barndoor-v.png", "Barn door, vertical"),
    ("barndoor-topleft.png", "Barn door, top left"),
    ("barndoor-botleft.png", "Barn door, bottom left"),
    ("blinds-h.png", "Blinds"),
    ("box-topleft.png", "Box from top left"),
    ("box-topright.png", "Box from top right"),
    ("box-botleft.png", "Box from bottom left"),
    ("box-botright.png", "Box from bottom right"),
    ("burst.png", "Burst"),
    ("checkerboard-small.png", "Checkerboard"),
    ("circles.png", "Circles"),
    ("clock.png", "Clock"),
    ("cloud.png", "Cloud"),
    ("curtain.png", "Curtain"),
    ("fan.png", "Fan"),
    ("fractal.png", "Fractal"),
    ("iris.png", "Iris"),
    ("parallel-zigzag-h.png", "Parallel zigzag, horizontal"),
    ("parallel-zigzag-v.png", "Parallel zigzag, vertical"),
    ("sinus9.png", "Waves"),
    ("spiral.png", "Spiral"),
    ("square.png", "Square"),
    ("squares.png", "Squares"),
    ("stripes.png", "Stripes"),
    ("strips-h.png", "Strips, horizontal"),
    ("strips-v.png", "Strips, vertical"),
    ("watercolor.png", "Watercolor"),
    ("zigzag-h.png", "Zigzag, horizontal"),
    ("zigzag-v.png", "Zigzag, vertical"),
    ("", "None"),
];

use revo_core::models::TransitionProfile;

pub type TransitionParams = BTreeMap<String, String>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransitionEvent {
    Apply {
        transition: TransitionProfile,
        /// Whether it is one of the named ones.
        custom: bool,
        /// The named ones, where they changed.
        profiles: Option<Vec<TransitionProfile>>,
    },
    /// Only the named ones; what is in use stays.
    Save(Vec<TransitionProfile>),
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    Name,
    Duration,
    Media,
    Point,
}

pub struct TransitionsPanel {
    pub theme: RevoTheme,
    /// Shows the middle of a transition instead of playing it.
    pub reduce_motion: bool,
    /// Plugin modules that are enabled, for the kinds plugins bring.
    pub plugin_modules: Vec<String>,
    /// What is in use.
    applied: (TransitionKind, u32, TransitionParams),
    applied_profile: String,
    profiles: Vec<TransitionProfile>,
    saved_profiles: Vec<TransitionProfile>,
    /// The custom transition being edited.
    custom: Option<usize>,
    /// Duration and options of the plain kinds meanwhile.
    plain: (u32, HashMap<TransitionKind, TransitionParams>),
    kind: TransitionKind,
    duration_ms: u32,
    params: HashMap<TransitionKind, TransitionParams>,
    /// Counts plays; a new number plays again.
    plays: usize,
    focus: FocusHandle,
    /// Set on opening; later the color picker may have the keyboard.
    take_focus: bool,
    field: Option<Field>,
    /// The text being typed, which need not be valid yet.
    text: String,
    caret: CaretField,
}

impl gpui::EventEmitter<TransitionEvent> for TransitionsPanel {}
impl gpui::EventEmitter<ComponentEvent> for TransitionsPanel {}

impl TransitionsPanel {
    pub fn new(theme: RevoTheme, cx: &mut Context<Self>) -> Self {
        Self {
            theme,
            reduce_motion: false,
            plugin_modules: Vec::new(),
            applied: (TransitionKind::Cut, 300, TransitionParams::new()),
            applied_profile: String::new(),
            profiles: Vec::new(),
            saved_profiles: Vec::new(),
            custom: None,
            plain: (300, HashMap::new()),
            kind: TransitionKind::Cut,
            duration_ms: 300,
            params: HashMap::new(),
            plays: 0,
            focus: cx.focus_handle(),
            take_focus: true,
            field: None,
            text: String::new(),
            caret: CaretField::default(),
        }
    }

    /// The kinds to offer: a plugin's only while it is enabled, or in use.
    fn offered(&self) -> impl Iterator<Item = TransitionKind> + '_ {
        TransitionKind::ALL.into_iter().filter(|kind| {
            kind.plugin_module().is_none_or(|module| {
                self.plugin_modules.iter().any(|known| known == module)
                    || self.applied.0 == *kind
                    || self.kind == *kind
            })
        })
    }

    /// Starts from what is in use.
    pub fn open(
        &mut self,
        kind: &str,
        duration_ms: u32,
        params: &TransitionParams,
        profile: &str,
        profiles: &[TransitionProfile],
    ) {
        self.leave_custom();
        self.profiles = profiles.to_vec();
        let kind = TransitionKind::from_value(kind).unwrap_or(TransitionKind::Cut);
        let duration_ms = duration_ms.clamp(*DURATION_MS.start(), *DURATION_MS.end());
        self.applied_profile = profile.to_string();
        match profiles.iter().position(|known| known.name == profile) {
            Some(index) => {
                self.choose_custom(index);
                // As it is in use, which the profile may not be any more.
                let current = (self.kind, self.duration_ms, self.current_params());
                let running = params.clone();
                let same = current.0 == kind
                    && current.1 == duration_ms
                    && current
                        .2
                        .iter()
                        .all(|(key, value)| running.get(key) == Some(value));
                self.applied = match same {
                    true => current,
                    false => (kind, duration_ms, running),
                };
            }
            None => {
                self.applied_profile.clear();
                self.kind = kind;
                self.duration_ms = duration_ms;
                self.params.insert(kind, params.clone());
                self.applied = (kind, self.duration_ms, self.current_params());
            }
        }
        self.saved_profiles = self.profiles.clone();
        self.field = None;
        self.plays = 0;
        self.take_focus = true;
    }

    /// Back to the plain kinds and what was set for them.
    fn leave_custom(&mut self) {
        if self.custom.take().is_some() {
            (self.duration_ms, self.params) = std::mem::take(&mut self.plain);
        }
    }

    fn choose_custom(&mut self, index: usize) {
        let Some(profile) = self.profiles.get(index).cloned() else {
            return;
        };
        self.leave_custom();
        self.plain = (self.duration_ms, std::mem::take(&mut self.params));
        self.custom = Some(index);
        self.kind = TransitionKind::from_value(&profile.kind).unwrap_or(TransitionKind::Fade);
        let range = *DURATION_MS.start()..=*DURATION_MS.end();
        self.duration_ms = profile.duration_ms.clamp(*range.start(), *range.end());
        self.params.insert(self.kind, profile.params);
        self.field = None;
        self.plays += 1;
        self.store();
    }

    /// Keeps the edited custom transition in the list.
    fn store(&mut self) {
        let (kind, duration_ms, params) = (self.kind, self.duration_ms, self.current_params());
        if let Some(profile) = self.custom.and_then(|index| self.profiles.get_mut(index)) {
            profile.kind = kind.value().to_string();
            profile.duration_ms = duration_ms;
            profile.params = params;
        }
    }

    /// Adds a custom transition like the one that is shown.
    fn add_custom(&mut self) {
        let name = (1..)
            .map(|number| format!("Custom {number}"))
            .find(|name| !self.profiles.iter().any(|known| known.name == *name))
            .unwrap_or_default();
        // A cut has nothing to set up; stingers are what people have several of.
        let (kind, params) = match self.kind {
            TransitionKind::Cut => (TransitionKind::Stinger, TransitionParams::new()),
            kind => (kind, self.current_params()),
        };
        self.profiles.push(TransitionProfile {
            name,
            kind: kind.value().to_string(),
            duration_ms: self.duration_ms,
            params,
        });
        self.choose_custom(self.profiles.len() - 1);
        self.edit_field(Field::Name);
    }

    fn remove_custom(&mut self, index: usize) {
        if index >= self.profiles.len() {
            return;
        }
        let shown = self.custom;
        self.profiles.remove(index);
        match shown {
            Some(shown) if shown == index => self.leave_custom(),
            Some(shown) if shown > index => self.custom = Some(shown - 1),
            _ => {}
        }
        self.field = None;
    }

    /// Starts typing; what was there is replaced.
    fn edit_field(&mut self, field: Field) {
        self.field = Some(field);
        self.text = self.field_text(field);
        self.caret = CaretField::default();
        self.caret.set_value(self.text.clone());
        self.caret.session.anchor = Some(0);
        self.caret.session.cursor = self.caret.session.len();
    }

    /// Name of the custom transition that is shown; empty for a plain kind.
    fn custom_name(&self) -> String {
        let profile = self.custom.and_then(|index| self.profiles.get(index));
        profile.map_or(String::new(), |profile| profile.name.trim().to_string())
    }

    /// The custom transitions with tidy names, where they changed.
    fn changed_profiles(&self) -> Option<Vec<TransitionProfile>> {
        let mut profiles = self.profiles.clone();
        for profile in &mut profiles {
            profile.name = profile.name.trim().to_string();
        }
        (profiles != self.saved_profiles).then_some(profiles)
    }

    /// Why the custom transitions cannot be saved.
    fn profiles_problem(&self) -> Option<&'static str> {
        let mut names = std::collections::HashSet::new();
        for profile in &self.profiles {
            let name = profile.name.trim().to_lowercase();
            if name.is_empty() {
                return Some("Give the custom transition a name.");
            }
            if !names.insert(name) {
                return Some("Two custom transitions have the same name.");
            }
        }
        None
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.profiles_problem().is_some() {
            return;
        }
        if let Some(profiles) = self.changed_profiles() {
            self.saved_profiles = profiles.clone();
            self.profiles = profiles.clone();
            // The one in use may be gone or renamed.
            let known = |name: &String| profiles.iter().any(|profile| profile.name == *name);
            if !known(&self.applied_profile) {
                self.applied_profile.clear();
            }
            cx.emit(TransitionEvent::Save(profiles));
        }
    }

    /// Options of the chosen kind, with defaults for what was never set.
    fn current_params(&self) -> TransitionParams {
        let set = self.params.get(&self.kind);
        self.kind
            .defaults()
            .iter()
            .map(|(key, default)| {
                let value = set.and_then(|params| params.get(*key)).cloned();
                (
                    key.to_string(),
                    value.unwrap_or_else(|| default.to_string()),
                )
            })
            .collect()
    }

    fn param(&self, key: &str) -> String {
        self.current_params().remove(key).unwrap_or_default()
    }

    fn number(&self, key: &str) -> i64 {
        self.param(key).trim().parse().unwrap_or(0)
    }

    pub fn set_param(&mut self, key: &str, value: String) {
        let mut params = self.current_params();
        params.insert(key.to_string(), value);
        self.params.insert(self.kind, params);
        self.plays += 1;
        self.store();
    }

    fn set_duration(&mut self, duration_ms: u32) {
        self.duration_ms = duration_ms.clamp(*DURATION_MS.start(), *DURATION_MS.end());
        self.field = None;
        self.plays += 1;
        self.store();
    }

    /// Changes the kind of the custom transition.
    fn set_kind(&mut self, kind: TransitionKind) {
        self.kind = kind;
        self.field = None;
        self.plays += 1;
        self.store();
    }

    fn choose(&mut self, kind: TransitionKind) {
        self.leave_custom();
        self.kind = kind;
        self.field = None;
        self.plays += 1;
    }

    fn is_changed(&self) -> bool {
        let (kind, duration, params) = &self.applied;
        *kind != self.kind
            || (self.kind.has_duration() && *duration != self.duration_ms)
            || *params != self.current_params()
            || self.custom_name() != self.applied_profile
    }

    /// Why this cannot be applied.
    fn problem(&self) -> Option<&'static str> {
        if let Some(problem) = self.profiles_problem() {
            return Some(problem);
        }
        let missing =
            self.kind == TransitionKind::Stinger && self.param("media_file").trim().is_empty();
        missing.then_some("Choose the video of the stinger first.")
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        if !self.is_changed() || self.problem().is_some() {
            return;
        }
        cx.emit(TransitionEvent::Apply {
            transition: TransitionProfile {
                name: self.custom_name(),
                kind: self.kind.value().to_string(),
                duration_ms: self.duration_ms,
                params: self.current_params(),
            },
            custom: self.custom.is_some(),
            profiles: self.changed_profiles(),
        });
    }

    fn field_text(&self, field: Field) -> String {
        match field {
            Field::Name => {
                let profile = self.custom.and_then(|index| self.profiles.get(index));
                profile.map_or(String::new(), |profile| profile.name.clone())
            }
            Field::Duration => self.duration_ms.to_string(),
            Field::Media => self.param("media_file"),
            Field::Point => self.param("transition_point_ms"),
        }
    }

    /// Takes over the typed text as far as it makes sense.
    fn commit_text(&mut self, field: Field) {
        let text = self.text.trim().to_string();
        match field {
            Field::Name => {
                if let Some(profile) = self.custom.and_then(|index| self.profiles.get_mut(index)) {
                    profile.name = self.text.chars().take(80).collect();
                }
            }
            Field::Duration => {
                if let Ok(value) = text.parse::<u32>() {
                    self.duration_ms = value.clamp(*DURATION_MS.start(), *DURATION_MS.end());
                    self.store();
                }
            }
            Field::Media => self.set_param("media_file", text),
            Field::Point => {
                if text.parse::<u32>().is_ok() {
                    self.set_param("transition_point_ms", text);
                }
            }
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "escape" if self.field.is_some() => self.field = None,
            "escape" => cx.emit(TransitionEvent::Close),
            "enter" if self.field.is_some() => {
                self.field = None;
                self.plays += 1;
            }
            "enter" => self.apply(cx),
            _ => {
                let Some(field) = self.field else { return };
                let typed = event.keystroke.key_char.as_deref().unwrap_or("");
                let digits = typed.chars().all(|c| c.is_ascii_digit());
                if !matches!(field, Field::Media | Field::Name)
                    && !digits
                    && !event.keystroke.modifiers.control
                {
                    return;
                }
                if let Some(next) = self.caret.keystroke(event, &self.text, cx) {
                    self.text = next;
                    self.commit_text(field);
                }
            }
        }
        cx.notify();
    }

    fn browse(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Stinger video".into()),
        });
        cx.spawn(async move |panel, cx| {
            let picked = receiver.await.ok().and_then(|result| result.ok().flatten());
            let Some(path) = picked.and_then(|paths| paths.into_iter().next()) else {
                return;
            };
            let _ = panel.update(cx, |panel, cx| {
                panel.field = None;
                panel.set_param("media_file", path.to_string_lossy().into_owned());
                cx.notify();
            });
        })
        .detach();
    }

    fn look(&self, kind: TransitionKind) -> StageLook {
        self.look_of(kind, self.params.get(&kind))
    }

    fn look_of(&self, kind: TransitionKind, params: Option<&TransitionParams>) -> StageLook {
        let get = |key: &str| {
            params
                .and_then(|params| params.get(key))
                .map(String::as_str)
        };
        StageLook {
            kind,
            direction: get("direction").unwrap_or("left").to_string(),
            swipe_in: get("swipe_in") == Some("true"),
            color: get("color").and_then(parse_color).unwrap_or(gpui::rgb(0)),
            switch_point: get("switch_point")
                .and_then(|value| value.parse::<f32>().ok())
                .map_or(0.5, |value| (value / 100.).clamp(0.01, 0.99)),
            vertical: get("luma_image").is_some_and(|image| image.ends_with("-v.png")),
            softness: get("softness_pct")
                .and_then(|value| value.parse::<f32>().ok())
                .map_or(0.03, |value| (value / 100.).clamp(0., 1.)),
            theme: self.theme,
        }
    }

    fn kind_card(&self, kind: TransitionKind, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;
        let selected = self.custom.is_none() && self.kind == kind;
        let in_use = self.applied_profile.is_empty() && self.applied.0 == kind;
        div()
            .id(SharedString::from(format!("transition-{}", kind.value())))
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .w_full()
            .p_2()
            .cursor_pointer()
            .rounded_md()
            .border_1()
            .border_color(if selected {
                theme.accent_line()
            } else {
                theme.border
            })
            .bg(if selected {
                theme.surface_selected
            } else {
                theme.surface_elevated
            })
            .hover(move |style| style.border_color(theme.border_selected))
            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                this.choose(kind);
                if event.click_count() == 2 {
                    this.apply(cx);
                }
                cx.notify();
            }))
            .child(
                // Not with the options of the custom one that is edited.
                match self.custom {
                    Some(_) => self.look_of(kind, self.plain.1.get(&kind)),
                    None => self.look(kind),
                }
                .draw(stage(px(64.), px(36.)), middle_of(kind), false),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .text_size(crate::theme::text_px(13.))
                            .child(kind.label())
                            .children(in_use.then(|| {
                                div()
                                    .px_1()
                                    .rounded_sm()
                                    .bg(theme.success_active)
                                    .text_size(crate::theme::text_px(10.))
                                    .text_color(theme.on_accent)
                                    .child("In use")
                            })),
                    )
                    .child(
                        div()
                            .text_size(crate::theme::text_px(10.5))
                            .text_color(theme.text_muted)
                            .child(kind.description()),
                    ),
            )
            .into_any_element()
    }

    fn custom_card(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;
        let profile = &self.profiles[index];
        let kind = TransitionKind::from_value(&profile.kind).unwrap_or(TransitionKind::Fade);
        let selected = self.custom == Some(index);
        let in_use = !self.applied_profile.is_empty() && self.applied_profile == profile.name;
        let file = profile.params.get("media_file").map(std::path::Path::new);
        let file = file.and_then(|path| path.file_name());
        let details = match (kind, file) {
            (TransitionKind::Stinger, Some(file)) => {
                format!("{} · {}", kind.label(), file.to_string_lossy())
            }
            (TransitionKind::Stinger, None) => format!("{} · no video yet", kind.label()),
            (TransitionKind::Cut, _) => kind.label().to_string(),
            _ => format!("{} · {} ms", kind.label(), profile.duration_ms),
        };
        div()
            .id(("transition-custom", index))
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .w_full()
            .p_2()
            .cursor_pointer()
            .rounded_md()
            .border_1()
            .border_color(if selected {
                theme.accent_line()
            } else {
                theme.border
            })
            .bg(if selected {
                theme.surface_selected
            } else {
                theme.surface_elevated
            })
            .hover(move |style| style.border_color(theme.border_selected))
            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                if this.custom != Some(index) {
                    this.choose_custom(index);
                }
                if event.click_count() == 2 {
                    this.apply(cx);
                }
                cx.notify();
            }))
            .child(self.look_of(kind, Some(&profile.params)).draw(
                stage(px(64.), px(36.)),
                middle_of(kind),
                false,
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .text_size(crate::theme::text_px(13.))
                            .child(div().min_w_0().truncate().child(profile.name.clone()))
                            .children(in_use.then(|| {
                                div()
                                    .px_1()
                                    .rounded_sm()
                                    .bg(theme.success_active)
                                    .text_size(crate::theme::text_px(10.))
                                    .text_color(theme.on_accent)
                                    .child("In use")
                            })),
                    )
                    .child(
                        div()
                            .text_size(crate::theme::text_px(10.5))
                            .text_color(theme.text_muted)
                            .truncate()
                            .child(details),
                    ),
            )
            .child(
                div()
                    .id(("transition-remove", index))
                    .flex_none()
                    .px_1()
                    .text_size(crate::theme::text_px(12.))
                    .text_color(theme.text_muted)
                    .hover(move |style| style.text_color(theme.danger))
                    .child("✕")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.remove_custom(index);
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    /// Name and kind of the custom transition.
    fn custom_rows(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
        let name = self
            .text_field(Field::Name, "transition-name", "Name", window, cx)
            .flex_1()
            .min_w_0();
        let mut kinds = div().flex().flex_wrap().gap_1();
        let offered: Vec<_> = self.offered().collect();
        for kind in offered {
            let id = format!("transition-kind-{}", kind.value());
            kinds = kinds.child(
                self.chip(id, kind.label().into(), self.kind == kind)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_kind(kind);
                        cx.notify();
                    })),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(self.row("Name", div().flex().flex_1().min_w_0().child(name)))
            .child(self.row("Type", div().flex_1().min_w_0().child(kinds)))
    }

    /// The stage, playing after each change.
    fn preview(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;
        let look = self.look(self.kind);
        let base = stage(px(400.), px(225.));
        let picture = if self.reduce_motion || self.plays == 0 {
            look.draw(base, middle_of(self.kind), true)
                .into_any_element()
        } else {
            let duration = match self.kind {
                TransitionKind::Cut => 400,
                TransitionKind::Stinger => 1200,
                _ => self.duration_ms,
            };
            // The scenes rest for a moment before and after.
            let rest = 300.;
            let total = duration as f32 + 2. * rest;
            base.with_animation(
                ("transition-stage", self.plays),
                Animation::new(Duration::from_millis(total as u64)),
                move |stage, t| {
                    let t = (t * total - rest) / duration as f32;
                    look.draw(stage, t.clamp(0., 1.), true)
                },
            )
            .into_any_element()
        };
        div()
            .flex()
            .flex_none()
            .items_end()
            .gap_3()
            .child(picture)
            .child(
                action_button(
                    "transition-play",
                    "▶ Play",
                    ButtonKind::Plain,
                    !self.reduce_motion,
                    theme,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.plays += 1;
                    cx.notify();
                })),
            )
            .into_any_element()
    }

    fn row(&self, label: &'static str, control: impl IntoElement) -> Div {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_3()
            .min_h(px(34.))
            .child(
                div()
                    .w(px(130.))
                    .flex_none()
                    .text_size(crate::theme::text_px(12.5))
                    .text_color(self.theme.text_secondary)
                    .child(label),
            )
            .child(control)
    }

    /// One of several choices side by side.
    fn chip(&self, id: String, label: String, selected: bool) -> gpui::Stateful<Div> {
        let theme = self.theme;
        div()
            .id(SharedString::from(id))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .h(px(28.))
            .min_w(px(34.))
            .px_2()
            .cursor_pointer()
            .rounded_md()
            .border_1()
            .border_color(if selected {
                theme.accent_line()
            } else {
                theme.border
            })
            .bg(if selected {
                theme.surface_selected
            } else {
                theme.surface_elevated
            })
            .text_size(crate::theme::text_px(12.))
            .hover(move |style| style.border_color(theme.border_selected))
            .child(label)
    }

    fn text_field(
        &mut self,
        field: Field,
        id: &'static str,
        placeholder: &'static str,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let theme = self.theme;
        let focused = self.field == Some(field);
        let value = self.field_text(field);
        let content = if focused {
            self.caret.set_value(self.text.clone());
            self.caret.display(
                window,
                FIELD_FONT_PX,
                FIELD_PAD_PX,
                theme.text,
                theme.accent,
            )
        } else if value.is_empty() {
            div()
                .text_color(theme.text_muted)
                .child(placeholder)
                .into_any_element()
        } else {
            div().truncate().child(value).into_any_element()
        };
        div()
            .id(id)
            .relative()
            .flex()
            .items_center()
            .h(px(30.))
            .px(px(FIELD_PAD_PX))
            .cursor_text()
            .rounded_md()
            .border_1()
            .border_color(if focused {
                theme.focus_ring
            } else {
                theme.border_strong
            })
            .bg(theme.surface_elevated)
            .text_size(crate::theme::text_px(FIELD_FONT_PX))
            .overflow_hidden()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    if this.field != Some(field) {
                        this.edit_field(field);
                    } else {
                        let text = this.text.clone();
                        this.caret.place_caret_with_clicks(
                            window,
                            event.position.x,
                            &text,
                            FIELD_FONT_PX,
                            FIELD_PAD_PX,
                            event.click_count,
                            event.modifiers.shift,
                        );
                        this.caret.end_drag();
                    }
                    this.focus.focus(window);
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .child(content)
            .children(focused.then(|| self.caret.bounds_probe()))
    }

    fn duration_row(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
        let field = self
            .text_field(Field::Duration, "transition-duration", "ms", window, cx)
            .w(px(64.));
        let mut controls = div().flex().flex_wrap().items_center().gap_1();
        for duration in DURATIONS {
            let label = match duration {
                0..1000 => format!("{duration} ms"),
                _ => format!("{} s", duration / 1000),
            };
            let selected = self.duration_ms == duration;
            controls = controls.child(
                self.chip(format!("transition-ms-{duration}"), label, selected)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_duration(duration);
                        cx.notify();
                    })),
            );
        }
        controls = controls.child(field).child(
            div()
                .text_size(crate::theme::text_px(12.))
                .text_color(self.theme.text_muted)
                .child("ms"),
        );
        self.row("Duration", controls)
    }

    fn direction_row(&self, cx: &mut Context<Self>) -> Div {
        let current = self.param("direction");
        let mut controls = div().flex().gap_1();
        for (value, label) in [
            ("left", "← Left"),
            ("right", "→ Right"),
            ("up", "↑ Up"),
            ("down", "↓ Down"),
        ] {
            controls = controls.child(
                self.chip(
                    format!("transition-to-{value}"),
                    label.into(),
                    current == value,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_param("direction", value.into());
                    cx.notify();
                })),
            );
        }
        self.row("Direction", controls)
    }

    /// A percentage with buttons to step it.
    fn percent_row(
        &self,
        label: &'static str,
        key: &'static str,
        step: i64,
        cx: &mut Context<Self>,
    ) -> Div {
        let value = self.number(key).clamp(0, 100);
        let button = |sign: &'static str, next: i64, cx: &mut Context<Self>| {
            self.chip(format!("transition-{key}{sign}"), sign.into(), false)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_param(key, next.clamp(0, 100).to_string());
                    cx.notify();
                }))
        };
        let down = button("−", value - step, cx);
        let up = button("+", value + step, cx);
        let theme = self.theme;
        self.row(
            label,
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(down)
                .child(
                    div()
                        .w(px(140.))
                        .h(px(6.))
                        .rounded_full()
                        .bg(theme.surface_active)
                        .child(
                            div()
                                .h_full()
                                .w(relative(value as f32 / 100.))
                                .rounded_full()
                                .bg(theme.accent),
                        ),
                )
                .child(up)
                .child(
                    div()
                        .text_size(crate::theme::text_px(12.))
                        .child(format!("{value}%")),
                ),
        )
    }

    fn switch_row(&self, label: &'static str, key: &'static str, cx: &mut Context<Self>) -> Div {
        let on = self.param(key) == "true";
        self.row(
            label,
            div()
                .id(key)
                .cursor_pointer()
                .child(switch(on, self.theme))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_param(key, (!on).to_string());
                    cx.notify();
                })),
        )
    }

    fn color_row(&self, cx: &mut Context<Self>) -> Div {
        let theme = self.theme;
        let current = self.param("color");
        let mut controls = div().flex().items_center().gap_1();
        for color in ["#000000", "#ffffff", "#285cfc", "#e02d2d"] {
            let selected = current.eq_ignore_ascii_case(color);
            controls = controls.child(
                div()
                    .id(color)
                    .size(px(28.))
                    .cursor_pointer()
                    .rounded_md()
                    .border_2()
                    .border_color(if selected {
                        theme.accent_line()
                    } else {
                        theme.border
                    })
                    .bg(parse_color(color).unwrap_or(gpui::rgb(0)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_param("color", color.into());
                        cx.notify();
                    })),
            );
        }
        let picked = current.clone();
        controls = controls.child(
            self.chip("transition-color".into(), "More colors…".into(), false)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |_, event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        cx.emit(ComponentEvent::OpenColorPicker {
                            field: ColorField::Transition,
                            current: picked.clone(),
                            position: (f32::from(event.position.x), f32::from(event.position.y)),
                        });
                    }),
                ),
        );
        controls = controls.child(
            div()
                .size(px(28.))
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .bg(parse_color(&current).unwrap_or(gpui::rgb(0))),
        );
        self.row("Color", controls)
    }

    fn pattern_row(&self, cx: &mut Context<Self>) -> Div {
        let theme = self.theme;
        let current = self.param("luma_image");
        let label = PATTERNS
            .iter()
            .find(|(file, _)| *file == current)
            .map_or(current.clone(), |(_, label)| label.to_string());
        self.row(
            "Pattern",
            div()
                .id("transition-pattern")
                .flex()
                .items_center()
                .justify_between()
                .w(px(240.))
                .h(px(30.))
                .px_2()
                .cursor_pointer()
                .rounded_md()
                .border_1()
                .border_color(theme.border_strong)
                .bg(theme.surface_elevated)
                .text_size(crate::theme::text_px(FIELD_FONT_PX))
                .child(label)
                .child(icon(theme.text_muted, "chevron-down", 14.))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |_, event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        cx.emit(ComponentEvent::OpenDropdown {
                            field: DropdownField::TransitionPattern,
                            options: PATTERNS
                                .iter()
                                .map(|(file, label)| (file.to_string(), label.to_string()))
                                .collect(),
                            current: current.clone(),
                            position: (f32::from(event.position.x), f32::from(event.position.y)),
                        });
                    }),
                ),
        )
    }

    fn options(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
        let mut rows = div().flex().flex_col().gap_1().w_full();
        if self.custom.is_some() {
            rows = rows.child(self.custom_rows(window, cx));
        }
        if self.kind.has_duration() {
            rows = rows.child(self.duration_row(window, cx));
        }
        match self.kind {
            TransitionKind::Cut => {
                rows = rows.child(
                    div()
                        .text_size(crate::theme::text_px(12.5))
                        .text_color(self.theme.text_muted)
                        .child("A cut has no options."),
                );
            }
            TransitionKind::Fade => {}
            TransitionKind::Move => {
                let loaded = self
                    .plugin_modules
                    .iter()
                    .any(|module| module == MOVE_PLUGIN_MODULE);
                let note = match loaded {
                    true => "Sources in both scenes move to their new place; the others fade. Easing and the other options are the plugin's defaults.",
                    false => "The Move Transition plugin is not enabled. Enable it under Plugins and restart the engine; until then a fade is used.",
                };
                rows = rows.child(
                    div()
                        .text_size(crate::theme::text_px(12.5))
                        .text_color(self.theme.text_muted)
                        .child(note),
                );
            }
            TransitionKind::Slide => rows = rows.child(self.direction_row(cx)),
            TransitionKind::Swipe => {
                rows = rows
                    .child(self.direction_row(cx))
                    .child(self.switch_row("Swipe in", "swipe_in", cx));
            }
            TransitionKind::FadeToColor => {
                rows = rows.child(self.color_row(cx)).child(self.percent_row(
                    "Color at",
                    "switch_point",
                    5,
                    cx,
                ));
            }
            TransitionKind::LumaWipe => {
                rows = rows
                    .child(self.pattern_row(cx))
                    .child(self.percent_row("Softness", "softness_pct", 3, cx))
                    .child(self.switch_row("Reverse", "luma_invert", cx));
            }
            TransitionKind::Stinger => {
                let file = self
                    .text_field(Field::Media, "transition-media", "Video file", window, cx)
                    .flex_1()
                    .min_w_0();
                let browse = action_button(
                    "transition-browse",
                    "Browse…",
                    ButtonKind::Plain,
                    true,
                    self.theme,
                )
                .on_click(cx.listener(|this, _, _, cx| this.browse(cx)));
                let point = self
                    .text_field(Field::Point, "transition-point", "ms", window, cx)
                    .w(px(80.));
                rows = rows
                    .child(
                        self.row(
                            "Video",
                            div()
                                .flex()
                                .flex_1()
                                .min_w_0()
                                .gap_2()
                                .child(file)
                                .child(browse),
                        ),
                    )
                    .child(
                        self.row(
                            "Switch scenes after",
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(point)
                                .child(div().text_size(crate::theme::text_px(12.)).child("ms")),
                        ),
                    );
            }
        }
        rows
    }
}

/// Where a kind is best seen standing still.
fn middle_of(kind: TransitionKind) -> f32 {
    match kind {
        TransitionKind::Cut => 1.,
        TransitionKind::FadeToColor => 0.3,
        _ => 0.5,
    }
}

fn stage(width: gpui::Pixels, height: gpui::Pixels) -> Div {
    div()
        .relative()
        .flex_none()
        .w(width)
        .h(height)
        .rounded_md()
        .overflow_hidden()
}

fn parse_color(value: &str) -> Option<Rgba> {
    let hex = value.trim().strip_prefix('#')?;
    if hex.len() != 6 {
        return None;
    }
    u32::from_str_radix(hex, 16).ok().map(gpui::rgb)
}

/// What the stage needs to draw one moment of a transition.
#[derive(Clone)]
struct StageLook {
    kind: TransitionKind,
    direction: String,
    swipe_in: bool,
    color: Rgba,
    switch_point: f32,
    vertical: bool,
    softness: f32,
    theme: RevoTheme,
}

impl StageLook {
    /// Distance in stage widths and heights the old scene has moved by `t`.
    fn offset(&self, t: f32) -> (f32, f32) {
        match self.direction.as_str() {
            "right" => (t, 0.),
            "up" => (0., -t),
            "down" => (0., t),
            _ => (-t, 0.),
        }
    }

    fn scene(&self, next: bool, label: bool) -> Div {
        let theme = self.theme;
        let (background, text) = match next {
            false => (theme.accent, "Now"),
            true => (theme.success_active, "Next"),
        };
        let scene = div()
            .absolute()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(background);
        match label {
            true => scene
                .text_color(theme.text_strong)
                .text_size(crate::theme::text_px(22.))
                .child(text),
            false => scene,
        }
    }

    fn at(element: Div, (x, y): (f32, f32)) -> Div {
        element.left(relative(x)).top(relative(y))
    }

    fn draw(&self, stage: Div, t: f32, label: bool) -> Div {
        let now = || self.scene(false, label);
        let next = || self.scene(true, label);
        let origin = (0., 0.);
        match self.kind {
            TransitionKind::Cut => stage.child(if t < 0.5 { now() } else { next() }),
            TransitionKind::Fade => stage.child(now()).child(next().opacity(t)),
            TransitionKind::Move => {
                // The scene drifts into place while the old one gives way.
                let drift = 0.12 * (1. - t);
                stage
                    .child(now().opacity(1. - t))
                    .child(Self::at(next(), (drift, drift)).opacity(t))
            }
            TransitionKind::FadeToColor => {
                let cover = div().absolute().size_full().bg(self.color);
                let point = self.switch_point;
                if t < point {
                    stage.child(now()).child(cover.opacity(t / point))
                } else {
                    let rest = (1. - t) / (1. - point);
                    stage.child(next()).child(cover.opacity(rest))
                }
            }
            TransitionKind::Slide => {
                let (x, y) = self.offset(t);
                let (full_x, full_y) = self.offset(1.);
                stage
                    .child(Self::at(now(), (x, y)))
                    .child(Self::at(next(), (x - full_x, y - full_y)))
            }
            TransitionKind::Swipe if self.swipe_in => {
                let (x, y) = self.offset(t);
                let (full_x, full_y) = self.offset(1.);
                stage
                    .child(Self::at(now(), origin))
                    .child(Self::at(next(), (x - full_x, y - full_y)))
            }
            TransitionKind::Swipe => stage
                .child(Self::at(next(), origin))
                .child(Self::at(now(), self.offset(t))),
            TransitionKind::LumaWipe => {
                // Steps of opacity stand for the soft edge.
                let mut stage = stage.child(now());
                let soft = self.softness.max(0.02);
                for step in 0..5 {
                    let edge = t * (1. + soft) - soft * step as f32 / 4.;
                    let edge = relative(edge.clamp(0., 1.));
                    let part = div().absolute().overflow_hidden();
                    let part = match self.vertical {
                        true => part.w_full().h(edge),
                        false => part.h_full().w(edge),
                    };
                    stage = stage.child(part.child(next().opacity(0.35)));
                }
                if t >= 1. {
                    stage = stage.child(next());
                }
                stage
            }
            TransitionKind::Stinger => {
                let cover = div()
                    .absolute()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(self.theme.warning)
                    .children(label.then(|| {
                        div()
                            .text_color(gpui::rgb(0))
                            .text_size(crate::theme::text_px(22.))
                            .child("Video")
                    }));
                let x = if label { 1. - 2. * t } else { 0.5 };
                stage
                    .child(if t < 0.5 { now() } else { next() })
                    .child(Self::at(cover, (x, 0.)))
            }
        }
    }
}

impl Render for TransitionsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        if std::mem::take(&mut self.take_focus) {
            self.focus.focus(window);
        }
        let theme = self.theme;
        let mut cards = div().flex().flex_col().gap_2().w_full();
        let offered: Vec<_> = self.offered().collect();
        for kind in offered {
            cards = cards.child(self.kind_card(kind, cx));
        }
        cards = cards.child(
            div()
                .pt_2()
                .text_size(crate::theme::text_px(12.))
                .text_color(theme.text_secondary)
                .child("Custom"),
        );
        for index in 0..self.profiles.len() {
            cards = cards.child(self.custom_card(index, cx));
        }
        cards = cards.child(
            div()
                .id("transition-add")
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .gap_2()
                .h(px(38.))
                .cursor_pointer()
                .rounded_md()
                .border_1()
                .border_dashed()
                .border_color(theme.border_strong)
                .text_size(crate::theme::text_px(13.))
                .text_color(theme.text_secondary)
                .hover(move |style| style.border_color(theme.accent_line()))
                .child(icon(theme.text_secondary, "plus", 14.))
                .child("New custom transition")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.add_custom();
                    this.focus.focus(window);
                    cx.notify();
                })),
        );
        let options = self.options(window, cx);
        let preview = self.preview(cx);
        let body = div()
            .flex()
            .flex_1()
            .min_h_0()
            .gap_4()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event, _, cx| this.on_key(event, cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.field = None;
                    cx.notify();
                }),
            )
            .child(
                ScrollArea::new("transition-kinds", theme, cards)
                    .outer(|area| area.flex_none().w(px(380.)).h_full()),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .gap_3()
                    .child(preview)
                    .child(
                        ScrollArea::new("transition-options", theme, options)
                            .outer(|area| area.flex_1()),
                    ),
            );
        let problem = self.problem();
        let changed = self.is_changed();
        let unsaved = self.changed_profiles().is_some();
        let savable = unsaved && self.profiles_problem().is_none();
        let note = match problem {
            Some(problem) => problem,
            None if changed => "Not applied yet",
            None if unsaved => "Not saved yet",
            None => "",
        };
        let footer = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .p_3()
            .child(
                div()
                    .text_size(crate::theme::text_px(12.))
                    .text_color(theme.warning)
                    .child(note),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        action_button(
                            "transition-cancel",
                            "Cancel",
                            ButtonKind::Plain,
                            true,
                            theme,
                        )
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(TransitionEvent::Close))),
                    )
                    .child(
                        action_button(
                            "transition-save",
                            "Save custom",
                            ButtonKind::Plain,
                            savable,
                            theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.save(cx);
                            cx.notify();
                        })),
                    )
                    .child(
                        action_button(
                            "transition-apply",
                            "Apply",
                            ButtonKind::Primary,
                            changed && problem.is_none(),
                            theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.apply(cx))),
                    ),
            )
            .into_any_element();
        let close = close_x_button("transition-close", theme)
            .on_click(cx.listener(|_, _, _, cx| cx.emit(TransitionEvent::Close)))
            .into_any_element();
        modal_shell_with_body(
            &ModalConfig::standard("Transition between scenes", ModalSize::Workspace).filling(),
            theme,
            body,
            Some(footer),
            Some(close),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[gpui::test]
    fn changes_wait_for_apply_and_kinds_keep_their_options(cx: &mut TestAppContext) {
        let (panel, cx) =
            cx.add_window_view(|_, cx| TransitionsPanel::new(RevoTheme::future(), cx));
        let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = events.clone();
        cx.update(|_, cx| {
            cx.subscribe(&panel, move |_, event: &TransitionEvent, _| {
                seen.borrow_mut().push(event.clone());
            })
            .detach();
        });
        let up = TransitionParams::from([("direction".to_string(), "up".to_string())]);
        panel.update(cx, |panel, cx| {
            panel.open("slide", 500, &up, "", &[]);
            assert!(!panel.is_changed());
            panel.apply(cx);
            panel.choose(TransitionKind::FadeToColor);
            panel.set_param("color", "#ffffff".into());
            panel.choose(TransitionKind::Slide);
            assert_eq!(panel.param("direction"), "up");
            assert!(!panel.is_changed(), "back where it started");
            panel.choose(TransitionKind::FadeToColor);
            panel.set_duration(10);
            panel.apply(cx);
        });
        cx.run_until_parked();
        let events = events.borrow();
        assert_eq!(events.len(), 1, "nothing to apply is not applied");
        let TransitionEvent::Apply {
            transition,
            custom: false,
            profiles: None,
        } = &events[0]
        else {
            panic!("expected Apply");
        };
        assert_eq!(transition.kind, "fade_to_color");
        assert_eq!(transition.duration_ms, *DURATION_MS.start());
        let params = &transition.params;
        assert_eq!(params["color"], "#ffffff");
        assert_eq!(params["switch_point"], "50");
    }

    #[gpui::test]
    fn a_stinger_needs_its_video(cx: &mut TestAppContext) {
        let (panel, cx) =
            cx.add_window_view(|_, cx| TransitionsPanel::new(RevoTheme::future(), cx));
        panel.update(cx, |panel, _| {
            panel.open("nonsense", 1, &TransitionParams::new(), "", &[]);
            assert_eq!(panel.kind, TransitionKind::Cut);
            panel.choose(TransitionKind::Stinger);
            assert!(panel.problem().is_some());
            panel.set_param("media_file", "/tmp/a.webm".into());
            assert!(panel.problem().is_none());
        });
    }

    #[gpui::test]
    fn custom_transitions_are_independent_of_the_kinds(cx: &mut TestAppContext) {
        let (panel, cx) =
            cx.add_window_view(|_, cx| TransitionsPanel::new(RevoTheme::future(), cx));
        panel.update(cx, |panel, _| {
            panel.open("fade", 700, &TransitionParams::new(), "", &[]);
            panel.choose(TransitionKind::Stinger);
            panel.set_param("media_file", "/a.webm".into());
            panel.add_custom();
            assert_eq!(panel.custom_name(), "Custom 1");
            panel.set_param("media_file", "/b.webm".into());
            panel.add_custom();
            assert_eq!(panel.custom_name(), "Custom 2");
            assert_eq!(panel.param("media_file"), "/b.webm", "like the one shown");
            panel.set_kind(TransitionKind::Slide);
            panel.set_duration(1000);
            let kinds: Vec<_> = panel.profiles.iter().map(|p| p.kind.as_str()).collect();
            assert_eq!(kinds, ["stinger", "slide"]);

            panel.choose(TransitionKind::Stinger);
            assert_eq!(panel.param("media_file"), "/a.webm");
            assert_eq!(panel.duration_ms, 700);
            panel.choose_custom(0);
            assert_eq!(panel.param("media_file"), "/b.webm");

            panel.text = "custom 2".into();
            panel.commit_text(Field::Name);
            assert!(panel.problem().unwrap().contains("same name"));
            panel.text = " ".into();
            panel.commit_text(Field::Name);
            assert!(panel.problem().unwrap().contains("name"));
            panel.text = " Intro ".into();
            panel.commit_text(Field::Name);
            assert_eq!(panel.problem(), None);
            let saved = panel.changed_profiles().unwrap();
            assert_eq!(saved[0].name, "Intro");

            panel.remove_custom(0);
            assert_eq!(panel.custom, None);
            assert_eq!(panel.profiles.len(), 1);

            // Opening it again starts from the one in use.
            let params = saved[0].params.clone();
            panel.open("stinger", 700, &params, "Intro", &saved);
            assert_eq!(panel.custom, Some(0));
            assert!(!panel.is_changed());
            assert_eq!(panel.changed_profiles(), None);
            panel.choose(TransitionKind::Stinger);
            assert!(panel.is_changed(), "the plain one is another");
        });
    }

    #[test]
    fn every_kind_has_its_own_value() {
        for kind in TransitionKind::ALL {
            assert_eq!(TransitionKind::from_value(kind.value()), Some(kind));
        }
        assert_eq!(TransitionKind::from_value(""), None);
        assert_eq!(
            TransitionKind::from_value("move"),
            Some(TransitionKind::Move)
        );
    }

    #[gpui::test]
    fn move_is_offered_while_its_plugin_is_enabled(cx: &mut TestAppContext) {
        let (panel, cx) =
            cx.add_window_view(|_, cx| TransitionsPanel::new(RevoTheme::future(), cx));
        panel.update(cx, |panel, _| {
            let offers_move =
                |panel: &TransitionsPanel| panel.offered().any(|kind| kind == TransitionKind::Move);
            panel.open("fade", 300, &TransitionParams::new(), "", &[]);
            assert!(!offers_move(panel));
            panel.plugin_modules = vec![MOVE_PLUGIN_MODULE.to_string()];
            assert!(offers_move(panel));
            // One in use stays visible after its plugin is turned off.
            panel.open("move", 600, &TransitionParams::new(), "", &[]);
            panel.plugin_modules.clear();
            assert!(offers_move(panel));
            assert_eq!(panel.kind, TransitionKind::Move);
        });
    }
}
