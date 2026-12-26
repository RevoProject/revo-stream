//! Add Source, in two steps: which kind of source, then a new one or one that
//! exists already.
//!
//! The kinds can be searched and narrowed down to one plugin. The second step
//! shows what the existing sources of the kind look like; adding one of them
//! shows the same source in another place instead of copying it.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{
    div, img, prelude::*, px, AnyElement, Context, EventEmitter, FocusHandle, Focusable,
    IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, ObjectFit, Render,
    RenderImage, SharedString, Window,
};

use revo_core::models::{ReusableSourceInfo, SourceTypeItem, SCENE_TYPE};

use crate::{
    actions::{ComponentEvent, DropdownField},
    components::editable_text::CaretField,
    components::home::sources_panel::source_type_icon,
    components::icon::icon,
    components::modal_shell::{
        action_button, close_x_button, modal_shell_with_body, ButtonKind, ModalConfig, ModalSize,
    },
    components::naming::default_source_name,
    components::scroll_area::ScrollArea,
    theme::RevoTheme,
};

const FIELD_FONT_PX: f32 = 13.;
const FIELD_PAD_PX: f32 = 8.;

#[derive(Clone, Debug, PartialEq)]
pub enum AddSourceEvent {
    /// A kind was chosen; what exists of it has to be listed.
    KindChosen(String),
    Created {
        name: String,
        source_type: String,
    },
    Existing {
        name: String,
        source_type: String,
    },
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Category {
    Capture,
    Media,
    Graphics,
    Web,
    Audio,
    Other,
}

impl Category {
    const ALL: [Self; 6] = [
        Self::Capture,
        Self::Media,
        Self::Graphics,
        Self::Web,
        Self::Audio,
        Self::Other,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Capture => "Screen and camera",
            Self::Media => "Video and media",
            Self::Graphics => "Images and text",
            Self::Web => "Web",
            Self::Audio => "Audio",
            Self::Other => "Other",
        }
    }

    fn of(item: &SourceTypeItem) -> Self {
        let id = item.id.to_ascii_lowercase();
        let has = |words: &[&str]| words.iter().any(|word| id.contains(word));
        if has(&["browser"]) {
            Self::Web
        } else if has(&["text", "image", "slideshow", "color"]) || id == SCENE_TYPE {
            Self::Graphics
        } else if has(&[
            "pulse",
            "alsa",
            "jack",
            "wasapi",
            "coreaudio",
            "audio_input",
            "audio_output",
        ]) {
            Self::Audio
        } else if has(&["ffmpeg", "vlc", "media"]) {
            Self::Media
        } else if has(&[
            "capture",
            "screen",
            "display",
            "monitor",
            "window",
            "xshm",
            "xcomposite",
            "pipewire",
            "v4l2",
            "dshow",
            "decklink",
            "camera",
        ]) {
            Self::Capture
        } else if item.audio_capable && has(&["audio", "sound"]) {
            Self::Audio
        } else {
            Self::Other
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    Search,
    Name,
}

pub struct AddSourceModal {
    pub theme: RevoTheme,
    pub source_types: Vec<SourceTypeItem>,
    /// Names in use, so that the default name is free.
    pub existing_names: Vec<String>,
    search: String,
    /// Narrows the kinds down to this plugin.
    plugin: Option<String>,
    /// The chosen kind, in the second step.
    kind: Option<SourceTypeItem>,
    /// Sources of that kind; `None` until they are listed.
    existing: Option<Vec<ReusableSourceInfo>>,
    previews: HashMap<String, Arc<RenderImage>>,
    /// The existing source to add; `None` creates a new one.
    reuse: Option<String>,
    name: String,
    focus: FocusHandle,
    field: Field,
    did_initial_focus: bool,
    search_caret: CaretField,
    name_caret: CaretField,
    retirement: crate::components::frame_retirement::FrameRetirement,
}

impl EventEmitter<AddSourceEvent> for AddSourceModal {}
impl EventEmitter<ComponentEvent> for AddSourceModal {}

impl Focusable for AddSourceModal {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl AddSourceModal {
    pub fn new(
        source_types: Vec<SourceTypeItem>,
        existing_names: Vec<String>,
        theme: RevoTheme,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            theme,
            source_types,
            existing_names,
            search: String::new(),
            plugin: None,
            kind: None,
            existing: None,
            previews: HashMap::new(),
            reuse: None,
            name: String::new(),
            focus: cx.focus_handle(),
            field: Field::Search,
            did_initial_focus: false,
            search_caret: CaretField::default(),
            name_caret: CaretField::default(),
            retirement: Default::default(),
        }
    }

    pub fn kind(&self) -> Option<&str> {
        self.kind.as_ref().map(|kind| kind.id.as_str())
    }

    /// Whether a scene is to be shown in this one.
    fn of_scenes(&self) -> bool {
        self.kind() == Some(SCENE_TYPE)
    }

    /// What exists of the chosen kind. A late answer about another is dropped.
    pub fn set_existing(&mut self, kind: &str, sources: Vec<ReusableSourceInfo>) -> bool {
        if self.kind() != Some(kind) {
            return false;
        }
        self.existing_names
            .extend(sources.iter().map(|source| source.name.clone()));
        if self.of_scenes() {
            self.reuse = sources.first().map(|scene| scene.name.clone());
        }
        self.existing = Some(sources);
        true
    }

    pub fn set_preview(&mut self, name: &str, image: Arc<RenderImage>) {
        self.previews.insert(name.to_owned(), image);
    }

    /// Pictures whose textures have to be released when the modal closes.
    pub fn take_previews(&mut self) -> Vec<Arc<RenderImage>> {
        self.previews.drain().map(|(_, image)| image).collect()
    }

    /// Plugins that provide kinds, by name.
    fn plugins(&self) -> Vec<String> {
        let mut plugins: Vec<String> = self
            .source_types
            .iter()
            .map(|item| item.plugin.clone())
            .filter(|plugin| !plugin.is_empty())
            .collect();
        plugins.sort_by_key(|plugin| plugin.to_lowercase());
        plugins.dedup();
        plugins
    }

    /// Dropdown pick; empty means every plugin.
    pub fn set_plugin(&mut self, plugin: &str) {
        self.plugin = (!plugin.is_empty()).then(|| plugin.to_owned());
    }

    /// Kinds that match the search and the plugin; every word has to occur.
    fn matches(&self) -> Vec<&SourceTypeItem> {
        let search = self.search.to_lowercase();
        self.source_types
            .iter()
            .filter(|item| {
                let plugin = self.plugin.as_ref();
                plugin.is_none_or(|plugin| *plugin == item.plugin)
            })
            .filter(|item| {
                let text = format!(
                    "{} {} {} {}",
                    item.label,
                    item.id,
                    item.plugin,
                    Category::of(item).label()
                )
                .to_lowercase();
                search.split_whitespace().all(|word| text.contains(word))
            })
            .collect()
    }

    /// Goes on to the second step; unknown kinds are refused.
    fn choose(&mut self, kind: &str, cx: &mut Context<Self>) -> bool {
        let Some(item) = self.source_types.iter().find(|item| item.id == kind) else {
            return false;
        };
        self.kind = Some(item.clone());
        self.existing = None;
        self.reuse = None;
        self.name.clear();
        self.field = Field::Name;
        cx.emit(AddSourceEvent::KindChosen(kind.to_owned()));
        cx.notify();
        true
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        self.kind = None;
        self.existing = None;
        self.previews.clear();
        self.field = Field::Search;
        cx.notify();
    }

    fn default_name(&self) -> String {
        match &self.kind {
            Some(kind) => default_source_name(&self.existing_names, &kind.label),
            None => String::new(),
        }
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        let Some(kind) = &self.kind else { return };
        if let Some(name) = &self.reuse {
            cx.emit(AddSourceEvent::Existing {
                name: name.clone(),
                source_type: kind.id.clone(),
            });
            return;
        }
        // A new scene is made in the list of scenes.
        if self.of_scenes() {
            return;
        }
        let typed = self.name.trim();
        let name = match typed.is_empty() {
            true => self.default_name(),
            false => typed.to_owned(),
        };
        cx.emit(AddSourceEvent::Created {
            name,
            source_type: kind.id.clone(),
        });
    }

    fn on_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "escape" if self.kind.is_some() => return self.back(cx),
            "escape" if self.search.is_empty() => return cx.emit(AddSourceEvent::Cancelled),
            "enter" if self.kind.is_some() => return self.confirm(cx),
            "enter" => {
                let first = self.ordered().first().map(|item| item.id.clone());
                if let Some(first) = first {
                    self.choose(&first, cx);
                }
                return;
            }
            _ => {}
        }
        match self.field {
            Field::Search => {
                if let Some(next) = self.search_caret.keystroke(event, &self.search, cx) {
                    self.search = next;
                }
            }
            Field::Name if self.of_scenes() => {}
            Field::Name => {
                if let Some(next) = self.name_caret.keystroke(event, &self.name, cx) {
                    self.name = next;
                    self.reuse = None;
                }
            }
        }
        cx.notify();
    }

    /// The matching kinds in the order they are shown in.
    fn ordered(&self) -> Vec<SourceTypeItem> {
        let matches = self.matches();
        Category::ALL
            .iter()
            .flat_map(|category| {
                matches
                    .iter()
                    .filter(move |item| Category::of(item) == *category)
            })
            .map(|item| (*item).clone())
            .collect()
    }

    fn text_field(
        &mut self,
        field: Field,
        id: &'static str,
        placeholder: String,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = self.theme;
        let focused = self.field == field && self.focus.is_focused(window);
        let (value, caret) = match field {
            Field::Search => (&self.search, &mut self.search_caret),
            Field::Name => (&self.name, &mut self.name_caret),
        };
        caret.set_value(value.clone());
        let content = if focused {
            caret.display(
                window,
                FIELD_FONT_PX,
                FIELD_PAD_PX,
                theme.text,
                theme.accent,
            )
        } else if value.is_empty() {
            div().child(placeholder.clone()).into_any_element()
        } else {
            div().child(value.clone()).into_any_element()
        };
        let hint = (focused && value.is_empty()).then(|| {
            // Behind the caret, which an empty field still shows.
            div()
                .absolute()
                .left(px(FIELD_PAD_PX + 4.))
                .text_color(theme.text_muted)
                .child(placeholder)
        });
        div()
            .id(id)
            .relative()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .h(px(34.))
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
            .text_color(if value.is_empty() {
                theme.text_muted
            } else {
                theme.text
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    this.field = field;
                    this.focus.focus(window);
                    let (value, caret) = match field {
                        Field::Search => (&this.search, &mut this.search_caret),
                        Field::Name => {
                            this.reuse = None;
                            (&this.name, &mut this.name_caret)
                        }
                    };
                    caret.place_caret_with_clicks(
                        window,
                        event.position.x,
                        value,
                        FIELD_FONT_PX,
                        FIELD_PAD_PX,
                        event.click_count,
                        event.modifiers.shift,
                    );
                    cx.notify();
                }),
            )
            .on_mouse_move(
                cx.listener(move |this, event: &MouseMoveEvent, window, cx| {
                    let (value, caret) = match field {
                        Field::Search => (&this.search, &mut this.search_caret),
                        Field::Name => (&this.name, &mut this.name_caret),
                    };
                    if event.pressed_button != Some(MouseButton::Left) || !caret.is_dragging() {
                        return;
                    }
                    caret.drag_to(window, event.position.x, value, FIELD_FONT_PX, FIELD_PAD_PX);
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, _, _, _| match field {
                    Field::Search => this.search_caret.end_drag(),
                    Field::Name => this.name_caret.end_drag(),
                }),
            )
            .children(hint)
            .child(content)
            .child(match field {
                Field::Search => self.search_caret.bounds_probe(),
                Field::Name => self.name_caret.bounds_probe(),
            })
            .into_any_element()
    }

    fn plugin_filter(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let plugins = self.plugins();
        let current = self.plugin.clone().unwrap_or_default();
        let label = match &self.plugin {
            Some(plugin) => plugin.clone(),
            None => format!("All plugins ({})", plugins.len()),
        };
        div()
            .id("add-source-plugin")
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap_2()
            .w(px(220.))
            .h(px(34.))
            .px_2()
            .cursor_pointer()
            .rounded_md()
            .border_1()
            .border_color(if self.plugin.is_some() {
                theme.accent_line()
            } else {
                theme.border_strong
            })
            .bg(theme.surface_elevated)
            .text_size(crate::theme::text_px(FIELD_FONT_PX))
            .child(div().min_w_0().truncate().child(label))
            .child(icon(theme.text_muted, "chevron-down", 14.))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |_, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let mut options = vec![(String::new(), "All plugins".to_string())];
                    options.extend(plugins.iter().map(|name| (name.clone(), name.clone())));
                    cx.emit(ComponentEvent::OpenDropdown {
                        field: DropdownField::AddSourcePlugin,
                        options,
                        current: current.clone(),
                        position: (f32::from(event.position.x), f32::from(event.position.y)),
                    });
                }),
            )
    }

    fn kind_tile(&self, item: &SourceTypeItem, first: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;
        let id = item.id.clone();
        div()
            .id(SharedString::from(format!("source-kind-{}", item.id)))
            .flex()
            .items_center()
            .gap_2()
            .w(px(240.))
            .h(px(48.))
            .px_2()
            .cursor_pointer()
            .rounded_md()
            .border_1()
            // What Enter chooses.
            .border_color(if first {
                theme.accent_line()
            } else {
                theme.border
            })
            .bg(theme.surface_elevated)
            .hover(move |style| style.bg(theme.surface_active))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.choose(&id, cx);
            }))
            .child(icon(
                theme.text_secondary,
                source_type_icon(&item.id, item.audio_capable),
                20.,
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(crate::theme::text_px(12.5))
                            .text_color(theme.text)
                            .truncate()
                            .child(item.label.clone()),
                    )
                    .child(
                        div()
                            .text_size(crate::theme::text_px(10.))
                            .text_color(theme.text_muted)
                            .truncate()
                            .child(item.plugin.clone()),
                    ),
            )
            .into_any_element()
    }

    fn kinds_step(&mut self, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let theme = self.theme;
        let ordered = self.ordered();
        let searching = !self.search.trim().is_empty();
        let mut list = div().flex().flex_col().gap_3().w_full();
        for category in Category::ALL {
            let items: Vec<&SourceTypeItem> = ordered
                .iter()
                .filter(|item| Category::of(item) == category)
                .collect();
            if items.is_empty() {
                continue;
            }
            let mut tiles = div().flex().flex_wrap().gap_2();
            for item in items {
                let first = searching && ordered.first().is_some_and(|first| first.id == item.id);
                tiles = tiles.child(self.kind_tile(item, first, cx));
            }
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_size(crate::theme::text_px(11.))
                            .text_color(theme.text_secondary)
                            .child(category.label()),
                    )
                    .child(tiles),
            );
        }
        if ordered.is_empty() {
            list = list.child(
                div()
                    .text_size(crate::theme::text_px(13.))
                    .text_color(theme.text_muted)
                    .child(if self.source_types.is_empty() {
                        "There are no source types yet. Start OBS to load them."
                    } else {
                        "No source type matches. Change the search or the plugin."
                    }),
            );
        }
        let placeholder = "Search source types…".to_string();
        let search = self.text_field(Field::Search, "add-source-search", placeholder, window, cx);
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap_2()
                    .child(search)
                    .child(self.plugin_filter(cx)),
            )
            .child(ScrollArea::new("add-source-kinds", theme, list).outer(|area| area.flex_1()))
    }

    fn existing_card(&self, source: &ReusableSourceInfo, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;
        let selected = self.reuse.as_deref() == Some(source.name.as_str());
        let name = source.name.clone();
        let picture = match (self.previews.get(&source.name), &self.kind) {
            (Some(image), _) => img(image.clone())
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            (None, Some(kind)) => icon(
                theme.text_muted,
                source_type_icon(&kind.id, kind.audio_capable),
                26.,
            )
            .into_any_element(),
            (None, None) => div().into_any_element(),
        };
        div()
            .id(SharedString::from(format!("existing-{}", source.name)))
            .flex()
            .flex_col()
            .gap_1()
            .w(px(238.))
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
            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                this.reuse = Some(name.clone());
                if event.click_count() == 2 {
                    this.confirm(cx);
                }
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w_full()
                    .h(px(124.))
                    .rounded_md()
                    .overflow_hidden()
                    .bg(gpui::black())
                    .child(picture),
            )
            .child(
                div()
                    .text_size(crate::theme::text_px(12.5))
                    .text_color(theme.text)
                    .truncate()
                    .child(source.name.clone()),
            )
            .child(
                div()
                    .text_size(crate::theme::text_px(10.))
                    .text_color(theme.text_muted)
                    .truncate()
                    .child(match source.scenes.is_empty() {
                        true => "In no other scene".to_string(),
                        false => format!("In {}", source.scenes.join(", ")),
                    }),
            )
            .into_any_element()
    }

    fn source_step(&mut self, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let theme = self.theme;
        let creating = self.reuse.is_none();
        let default_name = self.default_name();
        let name = self.text_field(Field::Name, "add-source-name", default_name, window, cx);
        let new = div()
            .id("add-source-new")
            .flex()
            .flex_col()
            .flex_none()
            .gap_2()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(if creating {
                theme.accent_line()
            } else {
                theme.border
            })
            .bg(theme.surface_elevated)
            .on_click(cx.listener(|this, _, _, cx| {
                this.reuse = None;
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_size(crate::theme::text_px(13.))
                    .child(icon(theme.text, "plus", 14.))
                    .child("Create new"),
            )
            .child(div().flex().child(name));
        let mut body = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap_3()
            .children((!self.of_scenes()).then_some(new));
        match self.existing.clone() {
            Some(existing) if !existing.is_empty() => {
                let mut cards = div().flex().flex_wrap().gap_2();
                for source in &existing {
                    cards = cards.child(self.existing_card(source, cx));
                }
                body = body
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_none()
                            .text_size(crate::theme::text_px(13.))
                            .child(match self.of_scenes() {
                                true => "Choose a scene to show in this one",
                                false => "Use one you already have",
                            })
                            .child(
                                div()
                                    .text_size(crate::theme::text_px(11.))
                                    .text_color(theme.text_muted)
                                    .child("It stays one source: changes show everywhere it is."),
                            ),
                    )
                    .child(
                        ScrollArea::new("add-source-existing", theme, cards)
                            .outer(|area| area.flex_1()),
                    );
            }
            Some(_) if self.of_scenes() => {
                body = body.child(
                    div()
                        .text_size(crate::theme::text_px(12.))
                        .text_color(theme.text_muted)
                        .child("There is no other scene this one can show. Add a scene first."),
                );
            }
            Some(_) => {}
            None => {
                body = body.child(
                    div()
                        .text_size(crate::theme::text_px(12.))
                        .text_color(theme.text_muted)
                        .child("Looking for existing sources…"),
                );
            }
        }
        body
    }
}

impl Render for AddSourceModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        if !self.did_initial_focus {
            self.did_initial_focus = true;
            self.focus.focus(window);
        }
        self.retirement.rendered(self.previews.values(), window);
        let theme = self.theme;
        let body = match self.kind {
            Some(_) => self.source_step(window, cx),
            None => self.kinds_step(window, cx),
        };
        let mut left = div().flex().min_w_0();
        let mut right = div().flex().flex_none().gap_2().child(
            action_button(
                "add-source-cancel",
                "Cancel",
                ButtonKind::Plain,
                true,
                theme,
            )
            .on_click(cx.listener(|_, _, _, cx| cx.emit(AddSourceEvent::Cancelled))),
        );
        if self.kind.is_some() {
            left = left.child(
                action_button("add-source-back", "‹ Back", ButtonKind::Plain, true, theme)
                    .on_click(cx.listener(|this, _, _, cx| this.back(cx))),
            );
            let label = match self.reuse {
                _ if self.of_scenes() => "Add scene",
                Some(_) => "Add existing",
                None => "Create",
            };
            let ready = self.reuse.is_some() || !self.of_scenes();
            right = right.child(
                action_button(
                    "add-source-create",
                    label,
                    ButtonKind::Primary,
                    ready,
                    theme,
                )
                .on_click(cx.listener(|this, _, _, cx| this.confirm(cx))),
            );
        }
        let footer = div()
            .flex()
            .flex_none()
            .justify_between()
            .p_3()
            .child(left)
            .child(right)
            .into_any_element();
        let close = close_x_button("add-source-close", theme)
            .on_click(cx.listener(|_, _, _, cx| cx.emit(AddSourceEvent::Cancelled)))
            .into_any_element();
        let title = match &self.kind {
            Some(kind) => format!("Add Source: {}", kind.label),
            None => "Add Source".to_string(),
        };
        let body = body
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event, _, cx| this.on_key(event, cx)));
        modal_shell_with_body(
            &ModalConfig::standard(title, ModalSize::Large).filling(),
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

    fn kind(id: &str, label: &str, plugin: &str) -> SourceTypeItem {
        SourceTypeItem {
            id: id.into(),
            label: label.into(),
            audio_capable: false,
            plugin: plugin.into(),
        }
    }

    fn kinds() -> Vec<SourceTypeItem> {
        vec![
            kind("color_source_v3", "Color Source", "image-source"),
            kind("image_source", "Image", "image-source"),
            kind("pulse_input_capture", "Audio Input", "linux-pulseaudio"),
            kind("xshm_input", "Screen Capture", "linux-capture"),
        ]
    }

    #[gpui::test]
    fn kinds_are_found_by_words_and_plugin(cx: &mut TestAppContext) {
        let (modal, cx) = cx.add_window_view(|_, cx| {
            AddSourceModal::new(kinds(), Vec::new(), RevoTheme::future(), cx)
        });
        cx.run_until_parked();
        modal.update(cx, |modal, _| {
            assert!(modal.did_initial_focus, "ready to type into");
            let ids = |modal: &AddSourceModal| -> Vec<String> {
                modal.ordered().into_iter().map(|item| item.id).collect()
            };
            assert_eq!(ids(modal)[0], "xshm_input", "captures come first");
            modal.search = "source COLOR".into();
            assert_eq!(ids(modal), ["color_source_v3"]);
            modal.search.clear();
            modal.set_plugin("image-source");
            assert_eq!(ids(modal).len(), 2);
            modal.set_plugin("");
            assert_eq!(ids(modal).len(), 4);
            assert_eq!(modal.plugins().len(), 3);
        });
    }

    #[gpui::test]
    fn a_scene_is_chosen_and_never_created(cx: &mut TestAppContext) {
        let scene = |name: &str| ReusableSourceInfo {
            name: name.into(),
            source_type: SCENE_TYPE.into(),
            scenes: Vec::new(),
        };
        let types = vec![kind(SCENE_TYPE, "Scene", "RevoStream")];
        let modal = cx.new(|cx| AddSourceModal::new(types, Vec::new(), RevoTheme::future(), cx));
        let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let events = seen.clone();
        let _subscription = cx.update(|cx| {
            cx.subscribe(&modal, move |_, event: &AddSourceEvent, _| {
                events.borrow_mut().push(event.clone())
            })
        });
        modal.update(cx, |modal, cx| {
            modal.choose(SCENE_TYPE, cx);
            modal.set_existing(SCENE_TYPE, Vec::new());
            modal.confirm(cx);
            modal.set_existing(SCENE_TYPE, vec![scene("Camera"), scene("Frame")]);
            modal.confirm(cx);
        });
        cx.run_until_parked();
        assert_eq!(
            *seen.borrow(),
            [
                AddSourceEvent::KindChosen(SCENE_TYPE.into()),
                AddSourceEvent::Existing {
                    name: "Camera".into(),
                    source_type: SCENE_TYPE.into()
                }
            ]
        );
    }

    #[gpui::test]
    fn the_second_step_creates_or_reuses(cx: &mut TestAppContext) {
        let (modal, cx) = cx.add_window_view(|_, cx| {
            AddSourceModal::new(kinds(), vec!["Image".into()], RevoTheme::future(), cx)
        });
        let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = events.clone();
        cx.update(|_, cx| {
            cx.subscribe(&modal, move |_, event: &AddSourceEvent, _| {
                seen.borrow_mut().push(event.clone());
            })
            .detach();
        });
        modal.update(cx, |modal, cx| {
            assert!(!modal.choose("nothing", cx));
            assert!(modal.choose("image_source", cx));
            let found = ReusableSourceInfo {
                name: "Logo".into(),
                source_type: "image_source".into(),
                scenes: vec!["Intro".into()],
            };
            assert!(!modal.set_existing("color_source_v3", vec![found.clone()]));
            assert!(modal.set_existing("image_source", vec![found]));
            modal.confirm(cx);
            modal.reuse = Some("Logo".into());
            modal.confirm(cx);
        });
        cx.run_until_parked();
        assert_eq!(
            *events.borrow(),
            [
                AddSourceEvent::KindChosen("image_source".into()),
                AddSourceEvent::Created {
                    name: "Image 2".into(),
                    source_type: "image_source".into()
                },
                AddSourceEvent::Existing {
                    name: "Logo".into(),
                    source_type: "image_source".into()
                },
            ]
        );
    }
}
