//! What the program shows once over its window: the setup of a new user, or what
//! changed for someone who already used an older version.

use gpui::{div, prelude::*, px, Context, EventEmitter, PathPromptOptions, SharedString, Window};
use revo_core::models::{AppSettings, ThemePackage};
use revo_core::service::SnapshotOption;

use crate::components::{icon::icon, scroll_area::ScrollArea};
use crate::theme::{text_px, RevoTheme};

/// `ui_profile` key: the version whose news were shown last, or `UNFINISHED`.
pub const SEEN_KEY: &str = "welcome_seen";
/// The version these news are about.
const NEWS: &str = "0.6.2";
/// The setup was begun but not ended.
const UNFINISHED: &str = "setup";

const LOOKS: [(&str, &str); 4] = [
    ("future", "RevoFuture"),
    ("classic", "RevoClassic"),
    ("theme:macos-sequoia-night", "macOS Sequoia Night"),
    ("theme:nord", "Nord"),
];

/// Title, what it is for, resolution, and frames per second.
const PICTURES: [(&str, &str, &str, &str); 4] = [
    (
        "Full HD, smooth",
        "Games and fast movement",
        "1920x1080",
        "60",
    ),
    (
        "Full HD",
        "Talks, lessons, and most streams",
        "1920x1080",
        "30",
    ),
    (
        "HD, smooth",
        "Games on a slower connection",
        "1280x720",
        "60",
    ),
    ("HD", "Older computers", "1280x720", "30"),
];

/// Icon, title, and text of each change.
const CHANGES: [(&str, &str, &str); 6] = [
    (
        "replay",
        "Replay buffer",
        "Keeps the last seconds in memory. Save them once something worth keeping has happened.",
    ),
    (
        "camera",
        "Virtual camera",
        "Shows your scene as a camera in Discord, Zoom, and other programs.",
    ),
    (
        "browser",
        "Web pages as sources",
        "Alerts and widgets with sound, drawn by the graphics card. On Linux and Windows.",
    ),
    (
        "interact",
        "Developer tools",
        "Select a web page and press F12 to see its elements, console, and network.",
    ),
    (
        "layers",
        "Scenes in scenes",
        "Add a scene as a source, such as one frame with your camera for all of them.",
    ),
    (
        "monitor",
        "Projector and screenshots",
        "Right-click the picture to fill another monitor with it or to save it to a file.",
    ),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    News,
    Start,
    Import,
    Look,
    Picture,
    Sound,
    Ready,
}

/// The five steps; importing is a side road of the first.
const STEPS: [Page; 5] = [
    Page::Start,
    Page::Look,
    Page::Picture,
    Page::Sound,
    Page::Ready,
];

impl Page {
    fn step(self) -> Option<usize> {
        let page = if self == Page::Import {
            Page::Start
        } else {
            self
        };
        STEPS.iter().position(|step| *step == page)
    }

    fn next(self) -> Option<Page> {
        STEPS.get(self.step()? + 1).copied()
    }

    fn previous(self) -> Option<Page> {
        match self {
            Page::Import => Some(Page::Start),
            _ => STEPS.get(self.step()?.checked_sub(1)?).copied(),
        }
    }
}

/// What to show at the start: nothing, the news, or the setup.
pub fn first_page(settings: &AppSettings) -> Option<Page> {
    let profile = settings
        .ui_profile
        .as_ref()
        .and_then(|profile| profile.as_object())
        .filter(|profile| !profile.is_empty());
    let Some(profile) = profile else {
        return Some(Page::Start);
    };
    match profile.get(SEEN_KEY).and_then(|seen| seen.as_str()) {
        Some(NEWS) => None,
        Some(UNFINISHED) => Some(Page::Start),
        _ => Some(Page::News),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Import {
    /// A `.revotemplate` or `.revotheme`.
    Package,
    Profile,
    RevoScenes,
    ObsScenes,
}

/// What the user wants to do after the setup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Then {
    Nothing,
    AddSource,
    Templates,
}

#[derive(Clone, Debug, PartialEq)]
pub enum WelcomeEvent {
    Save(Box<AppSettings>),
    Import(Import, std::path::PathBuf),
    Close(Then),
}

pub struct WelcomeModal {
    page: Page,
    settings: AppSettings,
    themes: Vec<ThemePackage>,
    microphones: Vec<SnapshotOption>,
    outputs: Vec<SnapshotOption>,
    pub theme: RevoTheme,
}

impl EventEmitter<WelcomeEvent> for WelcomeModal {}

impl WelcomeModal {
    pub fn new(page: Page, settings: AppSettings, theme: RevoTheme) -> Self {
        Self {
            page,
            settings,
            themes: Vec::new(),
            microphones: Vec::new(),
            outputs: Vec::new(),
            theme,
        }
    }

    pub fn page(&self) -> Page {
        self.page
    }

    /// Takes over what the engine knows, such as an imported profile.
    pub fn sync(
        &mut self,
        settings: Option<&AppSettings>,
        themes: &[ThemePackage],
        devices: Option<(&[SnapshotOption], &[SnapshotOption])>,
    ) {
        if let Some(settings) = settings {
            self.settings = settings.clone();
        }
        self.themes = themes.to_vec();
        if let Some((microphones, outputs)) = devices {
            self.microphones = microphones.to_vec();
            self.outputs = outputs.to_vec();
        }
    }

    fn value(&self, key: &str) -> &str {
        let profile = self.settings.ui_profile.as_ref();
        profile
            .and_then(|profile| profile.get(key))
            .and_then(|value| value.as_str())
            .unwrap_or_default()
    }

    fn set(&mut self, values: &[(&str, &str)]) {
        let profile = &mut self.settings.ui_profile;
        if !profile.as_ref().is_some_and(|profile| profile.is_object()) {
            *profile = Some(serde_json::json!({}));
        }
        if let Some(profile) = profile {
            for (key, value) in values {
                profile[*key] = (*value).into();
            }
        }
    }

    /// Stores a choice at once, so that it can be seen and is not lost.
    fn choose(&mut self, values: &[(&str, &str)], cx: &mut Context<Self>) {
        self.set(values);
        self.set(&[(SEEN_KEY, UNFINISHED)]);
        self.save(cx);
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        cx.emit(WelcomeEvent::Save(Box::new(self.settings.clone())));
        cx.notify();
    }

    fn choose_picture(&mut self, resolution: &str, fps: &str, cx: &mut Context<Self>) {
        self.settings.scene_resolution = Some(resolution.into());
        self.choose(
            &[
                ("video_output_resolution", resolution),
                ("video_fps_type", "Common"),
                ("video_fps_common", fps),
                ("video_fps_custom", ""),
            ],
            cx,
        );
    }

    /// Ends the setup or the news for good.
    pub fn finish(&mut self, then: Then, cx: &mut Context<Self>) {
        self.set(&[(SEEN_KEY, NEWS)]);
        self.save(cx);
        cx.emit(WelcomeEvent::Close(then));
    }

    fn go(&mut self, page: Page, cx: &mut Context<Self>) {
        self.page = page;
        cx.notify();
    }

    /// The main button of the page, also behind Enter.
    pub fn advance(&mut self, cx: &mut Context<Self>) {
        match self.page.next() {
            Some(page) => self.go(page, cx),
            None => self.finish(Then::Nothing, cx),
        }
    }

    /// Escape: closes the news, and goes back in the setup.
    pub fn back(&mut self, cx: &mut Context<Self>) {
        if self.page == Page::News {
            self.finish(Then::Nothing, cx);
        } else if let Some(page) = self.page.previous() {
            self.go(page, cx);
        }
    }

    fn browse(&mut self, import: Import, cx: &mut Context<Self>) {
        let prompt = match import {
            Import::Package => "Package (.revotemplate, .revotheme)",
            Import::Profile => "Profile (.json)",
            Import::RevoScenes => "RevoStream scenes (.json)",
            Import::ObsScenes => "OBS Studio scenes (.json)",
        };
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(prompt.into()),
        });
        cx.spawn(async move |modal, cx| {
            let picked = receiver.await.ok().and_then(|result| result.ok().flatten());
            let Some(path) = picked.and_then(|paths| paths.into_iter().next()) else {
                return;
            };
            let _ = modal.update(cx, |_, cx| cx.emit(WelcomeEvent::Import(import, path)));
        })
        .detach();
    }

    fn title(&self) -> (&'static str, &'static str) {
        match self.page {
            Page::News => (
                "What's new in RevoStream 0.6",
                "The most important changes.",
            ),
            Page::Start => (
                "Welcome to RevoStream",
                "Five short steps and you are ready. Everything can be changed later in Settings.",
            ),
            Page::Import => (
                "Import from another place",
                "Choose what you have. You can import several things, one after another.",
            ),
            Page::Look => ("Choose a look", "More themes are in Settings, under Look."),
            Page::Picture => (
                "How should the picture look?",
                "Used for streams and recordings alike.",
            ),
            Page::Sound => (
                "What should be heard?",
                "Recorded and streamed in every scene. Nothing is captured before you choose it.",
            ),
            Page::Ready => ("You are ready", "What would you like to do first?"),
        }
    }

    /// A card that can be clicked, marked when it is the current choice.
    fn card(&self, id: impl Into<SharedString>, chosen: bool) -> gpui::Stateful<gpui::Div> {
        let theme = self.theme;
        div()
            .id(id.into())
            .cursor_pointer()
            .flex()
            .p_4()
            .gap_3()
            .rounded_lg()
            .border_2()
            .border_color(if chosen {
                theme.accent_line()
            } else {
                theme.border
            })
            .bg(theme.surface)
            .hover(move |style| style.bg(theme.surface_active))
    }

    fn words(&self, title: impl Into<SharedString>, text: impl Into<SharedString>) -> gpui::Div {
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap_1()
            .child(
                div()
                    .text_size(text_px(14.))
                    .font_weight(gpui::FontWeight(600.))
                    .text_color(self.theme.text_strong)
                    .child(title.into()),
            )
            .child(
                div()
                    .text_size(text_px(12.))
                    .text_color(self.theme.text_muted)
                    .child(text.into()),
            )
    }

    fn button(
        &self,
        id: &'static str,
        label: &'static str,
        primary: bool,
    ) -> gpui::Stateful<gpui::Div> {
        let theme = self.theme;
        let (background, text, hover) = match primary {
            true => (theme.accent, theme.on_accent, theme.accent_hover),
            false => (theme.surface_active, theme.text, theme.surface_selected),
        };
        div()
            .id(id)
            .cursor_pointer()
            .px_4()
            .py_2()
            .rounded_md()
            .bg(background)
            .text_color(text)
            .hover(move |style| style.bg(hover))
            .child(label)
    }

    fn start(&self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = self.theme;
        let new = self
            .card("welcome-new", true)
            .flex_col()
            .items_center()
            .justify_center()
            .h(px(200.))
            .child(icon(theme.accent_line(), "user", 48.))
            .child(
                div()
                    .text_size(text_px(20.))
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(theme.text_strong)
                    .child("I am new here"),
            )
            .child(
                div()
                    .text_size(text_px(12.))
                    .text_color(theme.text_muted)
                    .child("Choose a look, a picture, and your microphone"),
            )
            .on_click(cx.listener(|this, _, _, cx| this.advance(cx)));
        let import = self
            .card("welcome-import", false)
            .items_center()
            .justify_center()
            .py_2()
            .child(icon(theme.text_muted, "folder", 16.))
            .child(
                div()
                    .text_size(text_px(13.))
                    .text_color(theme.text)
                    .child("Import from another place"),
            )
            .on_click(cx.listener(|this, _, _, cx| this.go(Page::Import, cx)));
        div().flex().flex_col().gap_3().child(new).child(import)
    }

    fn imports(&self, cx: &mut Context<Self>) -> gpui::Div {
        let kinds = [
            (
                Import::Package,
                "tool-templates",
                "RevoStream package",
                "A template or a theme (.revotemplate, .revotheme)",
            ),
            (
                Import::Profile,
                "settings",
                "Profile",
                "Settings exported from RevoStream (.json)",
            ),
            (
                Import::RevoScenes,
                "layers",
                "RevoStream scenes",
                "A scene collection exported from RevoStream (.json)",
            ),
            (
                Import::ObsScenes,
                "video",
                "OBS Studio scenes",
                "A scene collection exported from OBS Studio (.json)",
            ),
        ];
        let theme = self.theme;
        grid(kinds.map(|(kind, picture, title, text)| {
            self.card(format!("welcome-import-{kind:?}"), false)
                .w_full()
                .child(icon(theme.accent_line(), picture, 22.))
                .child(self.words(title, text))
                .on_click(cx.listener(move |this, _, _, cx| this.browse(kind, cx)))
        }))
    }

    fn looks(&self, cx: &mut Context<Self>) -> gpui::Div {
        let current = match self.value("interface_style") {
            "" => "future",
            style => style,
        };
        let cards = LOOKS.map(|(style, name)| {
            let look = crate::themes::look(style, &self.themes);
            let (colors, corner) = (look.theme, if look.square { 0. } else { 6. });
            // The window in small: scenes, sources, and the main button.
            let block = |color| div().rounded(px(corner)).bg(color);
            let picture = div()
                .flex()
                .flex_col()
                .gap_2()
                .p_2()
                .h(px(96.))
                .w_full()
                .rounded(px(corner))
                .border_1()
                .border_color(colors.border)
                .bg(colors.background)
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .child(block(colors.text_strong).w(px(60.)).h(px(8.)))
                        .child(block(colors.accent).w(px(36.)).h(px(12.))),
                )
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .gap_2()
                        .child(block(colors.surface).w(px(50.)).h_full())
                        .child(block(colors.surface_active).flex_1().h_full())
                        .child(block(colors.surface).w(px(50.)).h_full()),
                );
            self.card(format!("welcome-look-{style}"), style == current)
                .w_full()
                .flex_col()
                .child(picture)
                .child(
                    div()
                        .text_size(text_px(13.))
                        .text_color(self.theme.text_strong)
                        .child(name),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.choose(&[("interface_style", style)], cx);
                }))
        });
        let body = grid(cards);
        if !self.theme.festive {
            return body;
        }
        body.child(
            div()
                .text_size(text_px(12.))
                .text_color(self.theme.text_muted)
                .child("The Christmas look lies over your theme until 6 January."),
        )
    }

    fn pictures(&self, cx: &mut Context<Self>) -> gpui::Div {
        let resolution = self
            .settings
            .scene_resolution
            .as_deref()
            .unwrap_or_default();
        let fps = match self.value("video_fps_common") {
            "" => "30",
            fps => fps,
        };
        grid(PICTURES.map(|(title, text, size, rate)| {
            let label = format!("{size}, {rate} frames per second");
            self.card(
                format!("welcome-picture-{size}-{rate}"),
                size == resolution && rate == fps,
            )
            .w_full()
            .child(
                self.words(title, text).child(
                    div()
                        .text_size(text_px(11.))
                        .text_color(self.theme.text_secondary)
                        .child(label),
                ),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.choose_picture(size, rate, cx);
            }))
        }))
    }

    fn devices(
        &self,
        key: &'static str,
        title: &'static str,
        devices: &[SnapshotOption],
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let theme = self.theme;
        let current = match self.value(key) {
            "" => "disabled",
            device => device,
        };
        let none = ("disabled".to_string(), "Nothing".to_string());
        let devices = devices
            .iter()
            .filter(|device| device.value != "disabled")
            .map(|device| (device.value.clone(), device.label.clone()));
        let rows = std::iter::once(none).chain(devices).map(|(value, label)| {
            let chosen = value == current;
            self.card(format!("welcome-{key}-{value}"), chosen)
                .flex_none()
                .items_center()
                .px_3()
                .py_2()
                .text_size(text_px(12.))
                .text_color(theme.text)
                .child(div().min_w_0().truncate().child(label))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.choose(&[(key, value.as_str())], cx);
                }))
        });
        let list = div().flex().flex_col().gap_2().children(rows);
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap_2()
            .child(
                div()
                    .text_size(text_px(13.))
                    .font_weight(gpui::FontWeight(600.))
                    .text_color(theme.text_strong)
                    .child(title),
            )
            .child(div().h(px(230.)).child(ScrollArea::new(key, theme, list)))
    }

    fn sound(&self, cx: &mut Context<Self>) -> gpui::Div {
        div()
            .flex()
            .gap_4()
            .child(self.devices("audio_mic_device", "Microphone", &self.microphones, cx))
            .child(self.devices("audio_desktop_device", "Computer sound", &self.outputs, cx))
    }

    fn ready(&self, cx: &mut Context<Self>) -> gpui::Div {
        let ways = [
            (
                Then::AddSource,
                "display",
                "Add the first source",
                "Your screen, a camera, a picture, or a web page",
            ),
            (
                Then::Templates,
                "tool-templates",
                "Start from a template",
                "Open ready scenes from a .revotemplate file",
            ),
        ];
        let theme = self.theme;
        grid(ways.map(|(then, picture, title, text)| {
            self.card(format!("welcome-then-{then:?}"), false)
                .w_full()
                .child(icon(theme.accent_line(), picture, 22.))
                .child(self.words(title, text))
                .on_click(cx.listener(move |this, _, _, cx| this.finish(then, cx)))
        }))
    }

    fn news(&self) -> gpui::Div {
        let theme = self.theme;
        grid(CHANGES.map(|(picture, title, text)| {
            div()
                .w_full()
                .flex()
                .gap_3()
                .p_4()
                .rounded_lg()
                .border_1()
                .border_color(theme.border)
                .bg(theme.surface)
                .child(icon(theme.accent_line(), picture, 22.))
                .child(self.words(title, text))
        }))
    }

    fn footer(&self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = self.theme;
        let mut left = div().flex().gap_2();
        let mut right = div().flex().gap_2();
        if self.page.previous().is_some() {
            left = left.child(
                self.button("welcome-back", "Back", false)
                    .on_click(cx.listener(|this, _, _, cx| this.back(cx))),
            );
        }
        match self.page {
            Page::News => {
                left = left.child(
                    self.button("welcome-setup", "Go through the setup", false)
                        .on_click(cx.listener(|this, _, _, cx| this.go(Page::Start, cx))),
                );
            }
            Page::Ready => {}
            _ => {
                right = right.child(
                    self.button("welcome-skip", "Skip the setup", false)
                        .on_click(cx.listener(|this, _, _, cx| this.finish(Then::Nothing, cx))),
                );
            }
        }
        let label = match self.page {
            Page::News => "Continue",
            Page::Ready => "Open RevoStream",
            _ => "Next",
        };
        if self.page != Page::Start {
            right = right.child(
                self.button("welcome-next", label, true)
                    .on_click(cx.listener(|this, _, _, cx| this.advance(cx))),
            );
        }
        let step = self.page.step();
        let dots = (0..STEPS.len()).filter(|_| step.is_some()).map(|index| {
            let reached = step.is_some_and(|step| index <= step);
            div().w(px(28.)).h(px(4.)).rounded_full().bg(if reached {
                theme.accent
            } else {
                theme.border
            })
        });
        div()
            .flex()
            .items_center()
            .justify_between()
            .child(left.flex_1())
            .child(div().flex().gap_1().children(dots))
            .child(right.flex_1().justify_end())
    }
}

/// Two equal columns.
fn grid<E: IntoElement, const N: usize>(cards: [E; N]) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(div().grid().grid_cols(2).gap_3().children(cards))
}

impl Render for WelcomeModal {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let (title, text) = self.title();
        let body = match self.page {
            Page::News => self.news(),
            Page::Start => self.start(cx),
            Page::Import => self.imports(cx),
            Page::Look => self.looks(cx),
            Page::Picture => self.pictures(cx),
            Page::Sound => self.sound(cx),
            Page::Ready => self.ready(cx),
        };
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .p_6()
            .bg(theme.background)
            .text_color(theme.text)
            .child(
                div()
                    .w(px(760.))
                    .max_w_full()
                    .flex()
                    .flex_col()
                    .gap_5()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(text_px(26.))
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(theme.text_strong)
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_size(text_px(13.))
                                    .text_color(theme.text_secondary)
                                    .child(text),
                            ),
                    )
                    .child(body)
                    .child(self.footer(cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use revo_core::settings::default_settings;
    use serde_json::json;

    fn page(profile: serde_json::Value) -> Option<Page> {
        first_page(&AppSettings {
            ui_profile: Some(profile),
            ..default_settings()
        })
    }

    #[test]
    fn new_users_are_set_up_and_others_see_the_news_once() {
        assert_eq!(first_page(&default_settings()), Some(Page::Start));
        assert_eq!(page(json!({})), Some(Page::Start));
        assert_eq!(page(json!({SEEN_KEY: UNFINISHED})), Some(Page::Start));
        assert_eq!(
            page(json!({"interface_style": "classic"})),
            Some(Page::News)
        );
        assert_eq!(page(json!({SEEN_KEY: "0.5.0"})), Some(Page::News));
        assert_eq!(page(json!({SEEN_KEY: NEWS})), None);
    }

    #[test]
    fn the_setup_has_five_steps_and_a_side_road() {
        let mut page = Page::Start;
        for expected in [Page::Look, Page::Picture, Page::Sound, Page::Ready] {
            assert_eq!(expected.previous(), Some(page));
            page = page.next().unwrap();
            assert_eq!(page, expected);
        }
        assert_eq!(page.next(), None);
        assert_eq!(Page::Import.previous(), Some(Page::Start));
        assert_eq!(Page::Import.next(), Some(Page::Look));
        assert_eq!(Page::News.next(), None);
    }

    #[test]
    fn the_offered_looks_exist() {
        for (style, _) in &LOOKS[1..] {
            assert_ne!(crate::themes::look(style, &[]).theme, RevoTheme::future());
        }
    }
}
