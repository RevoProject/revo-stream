//! Templates: take scenes or sources out into a `.revotemplate` file, or bring
//! one in. What the computer has no plugin for is named and cannot be chosen.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    div, prelude::*, px, AnyElement, Context, Div, EventEmitter, FocusHandle, Focusable,
    IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, PathPromptOptions, Render,
    SharedString, Window,
};
use revo_core::template::{source_filters, source_type, Template, TemplateType};

use crate::{
    components::{
        editable_text::CaretField,
        home::sources_panel::source_type_icon,
        icon::icon,
        modal_shell::{
            action_button, close_x_button, modal_shell_with_body, ButtonKind, ModalConfig,
            ModalSize,
        },
        scroll_area::ScrollArea,
    },
    services::AnyBackend,
    templates::{self, Info, Opened},
    theme::RevoTheme,
};

const FIELD_FONT_PX: f32 = 13.;
const FIELD_PAD_PX: f32 = 8.;

#[derive(Clone, Debug, PartialEq)]
pub enum TemplatesEvent {
    Import(Box<Template>),
    Failed(String),
    Close,
}

/// What can be put into a template.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Offer {
    pub scenes: Vec<String>,
    /// Sources of the current scene: id, name, type.
    pub sources: Vec<(String, String, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Field {
    Name,
    Author,
    Description,
    Password,
    Repeat,
    Unlock,
}

#[derive(Clone)]
struct Review {
    opened: Arc<Opened>,
    available: HashMap<String, bool>,
    directory: PathBuf,
    chosen: BTreeSet<(usize, usize)>,
}

#[derive(Clone)]
enum Page {
    Start,
    Create,
    Password(PathBuf),
    Review(Box<Review>),
    Done(String),
}

pub struct TemplatesModal {
    pub theme: RevoTheme,
    backend: AnyBackend,
    offer: Offer,
    page: Page,
    /// What is being waited for.
    busy: Option<&'static str>,
    note: Option<String>,
    /// Whether sources of the current scene are put into the template.
    sources: bool,
    chosen: BTreeSet<String>,
    texts: HashMap<Field, String>,
    carets: HashMap<Field, CaretField>,
    field: Option<Field>,
    focus: FocusHandle,
    did_initial_focus: bool,
}

impl EventEmitter<TemplatesEvent> for TemplatesModal {}

impl Focusable for TemplatesModal {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Review {
    fn has(&self, id: &str) -> bool {
        self.available.get(id).copied().unwrap_or(false)
    }

    fn source(&self, name: &str) -> &serde_json::Value {
        &self.opened.template.sources[name]
    }

    fn importable(&self, (scene, item): (usize, usize)) -> bool {
        let scene = self.opened.template.scenes.get(scene);
        let item = scene.and_then(|scene| scene.items.get(item));
        item.is_some_and(|item| self.has(source_type(self.source(&item.source))))
    }

    fn all(&self) -> Vec<(usize, usize)> {
        let scenes = self.opened.template.scenes.iter().enumerate();
        scenes
            .flat_map(|(index, scene)| (0..scene.items.len()).map(move |item| (index, item)))
            .collect()
    }

    /// Types that are missing here, by plugin.
    fn missing(&self) -> Vec<(String, Vec<String>)> {
        let described = |id: &str| -> TemplateType {
            let types = &self.opened.template.types;
            let known = types.iter().find(|known| known.id == id).cloned();
            known.unwrap_or_else(|| TemplateType {
                id: id.into(),
                label: id.into(),
                plugin: String::new(),
            })
        };
        let mut missing: Vec<(String, Vec<String>)> = Vec::new();
        for id in self.opened.types() {
            if self.has(&id) {
                continue;
            }
            let kind = described(&id);
            let plugin = match kind.plugin.as_str() {
                "" => "Unknown plugin".to_string(),
                plugin => plugin.to_string(),
            };
            match missing.iter_mut().find(|(known, _)| *known == plugin) {
                Some((_, labels)) => labels.push(kind.label),
                None => missing.push((plugin, vec![kind.label])),
            }
        }
        missing
    }
}

impl TemplatesModal {
    pub fn new(
        backend: AnyBackend,
        offer: Offer,
        theme: RevoTheme,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            theme,
            backend,
            offer,
            page: Page::Start,
            busy: None,
            note: None,
            sources: false,
            chosen: BTreeSet::new(),
            texts: HashMap::new(),
            carets: HashMap::new(),
            field: None,
            focus: cx.focus_handle(),
            did_initial_focus: false,
        }
    }

    fn text(&self, field: Field) -> String {
        self.texts.get(&field).cloned().unwrap_or_default()
    }

    fn fail(&mut self, message: String, cx: &mut Context<Self>) {
        self.busy = None;
        cx.emit(TemplatesEvent::Failed(message));
        cx.notify();
    }

    /// The engine refused the import.
    pub fn import_failed(&mut self) {
        self.busy = None;
    }

    pub fn imported(&mut self, message: String) {
        self.busy = None;
        self.page = Page::Done(message);
    }

    /// Starts importing the file at `path`.
    pub fn open(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.note = None;
        match templates::needs_password(&path) {
            Ok(true) => {
                self.texts.remove(&Field::Unlock);
                self.field = Some(Field::Unlock);
                self.page = Page::Password(path);
                cx.notify();
            }
            Ok(false) => self.read(path, None, cx),
            Err(error) => self.fail(error, cx),
        }
    }

    fn read(&mut self, path: PathBuf, password: Option<String>, cx: &mut Context<Self>) {
        self.busy = Some("Opening the template…");
        let backend = self.backend.clone();
        let locked = password.is_some();
        cx.spawn(async move |modal, cx| {
            let read = cx
                .background_executor()
                .spawn(async move {
                    let opened = templates::read(&path, password.as_deref())?;
                    let types = opened.types();
                    let (available, directory) =
                        crate::services::template_check(&backend, types.clone())
                            .map_err(|error| plain(&error))?;
                    let available = types.into_iter().zip(available).collect();
                    Ok::<_, String>((opened, available, directory))
                })
                .await;
            let _ = modal.update(cx, |modal, cx| match read {
                Ok((opened, available, directory)) => {
                    modal.review(opened, available, directory.into());
                    cx.notify();
                }
                // The password can be tried again where it was asked for.
                Err(error) if locked => {
                    modal.busy = None;
                    modal.note = Some(sentence(&error));
                    cx.notify();
                }
                Err(error) => {
                    modal.page = Page::Start;
                    modal.fail(error, cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn review(&mut self, opened: Opened, available: HashMap<String, bool>, directory: PathBuf) {
        self.busy = None;
        self.note = None;
        self.field = None;
        self.texts.remove(&Field::Unlock);
        let mut review = Review {
            opened: Arc::new(opened),
            available,
            directory,
            chosen: BTreeSet::new(),
        };
        let all = review.all().into_iter();
        review.chosen = all.filter(|item| review.importable(*item)).collect();
        self.page = Page::Review(Box::new(review));
    }

    fn import(&mut self, cx: &mut Context<Self>) {
        let Page::Review(review) = &self.page else {
            return;
        };
        if review.chosen.is_empty() || self.busy.is_some() {
            return;
        }
        let review = review.clone();
        self.busy = Some("Importing…");
        cx.spawn(async move |modal, cx| {
            let unpacked = cx
                .background_executor()
                .spawn(async move {
                    let chosen: Vec<_> = review.chosen.iter().copied().collect();
                    let has = |id: &str| review.has(id);
                    review.opened.unpack(&chosen, has, &review.directory)
                })
                .await;
            let _ = modal.update(cx, |modal, cx| match unpacked {
                Ok(template) => cx.emit(TemplatesEvent::Import(Box::new(template))),
                Err(error) => modal.fail(error, cx),
            });
        })
        .detach();
        cx.notify();
    }

    fn browse(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Template (.revotemplate)".into()),
        });
        cx.spawn(async move |modal, cx| {
            let picked = receiver.await.ok().and_then(|result| result.ok().flatten());
            let Some(path) = picked.and_then(|paths| paths.into_iter().next()) else {
                return;
            };
            let _ = modal.update(cx, |modal, cx| modal.open(path, cx));
        })
        .detach();
    }

    /// Why the template cannot be saved yet.
    fn obstacle(&self) -> Option<&'static str> {
        if self.chosen.is_empty() {
            return Some(match self.sources {
                true => "Choose at least one source.",
                false => "Choose at least one scene.",
            });
        }
        if self.text(Field::Name).trim().is_empty() {
            return Some("Give the template a name.");
        }
        let repeated = self.text(Field::Password) == self.text(Field::Repeat);
        (!repeated).then_some("The passwords are not the same.")
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.obstacle().is_some() || self.busy.is_some() {
            return;
        }
        let name = self.text(Field::Name).trim().to_string();
        let file: String = name
            .chars()
            .map(|c| match c {
                c if c.is_alphanumeric() || " -_".contains(c) => c,
                _ => '_',
            })
            .collect();
        let folder = std::env::var_os("HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_default();
        let suggested = format!("{file}.{}", templates::EXTENSION);
        let receiver = cx.prompt_for_new_path(&folder, Some(&suggested));
        cx.spawn(async move |modal, cx| {
            let picked = receiver.await.ok().and_then(|result| result.ok().flatten());
            let Some(mut path) = picked else { return };
            let extension = path.extension().map(|e| e.to_ascii_lowercase());
            if extension.is_none_or(|extension| extension != templates::EXTENSION) {
                path.as_mut_os_string()
                    .push(format!(".{}", templates::EXTENSION));
            }
            let _ = modal.update(cx, |modal, cx| modal.write(path, cx));
        })
        .detach();
    }

    fn write(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.busy = Some("Saving the template…");
        let info = Info {
            name: self.text(Field::Name).trim().into(),
            author: self.text(Field::Author).trim().into(),
            description: self.text(Field::Description).trim().into(),
        };
        let chosen: Vec<String> = self.chosen.iter().cloned().collect();
        let (scenes, sources) = match self.sources {
            true => (Vec::new(), chosen),
            // In the order they have.
            false => {
                let scenes = self.offer.scenes.iter();
                let chosen = scenes.filter(|scene| chosen.contains(scene)).cloned();
                (chosen.collect(), Vec::new())
            }
        };
        let password = self.text(Field::Password);
        let backend = self.backend.clone();
        cx.spawn(async move |modal, cx| {
            let target = path.clone();
            let written = cx
                .background_executor()
                .spawn(async move {
                    let template = crate::services::template_export(&backend, scenes, sources)
                        .map_err(|error| plain(&error))?;
                    templates::write(&target, &info, template, Some(&password))
                })
                .await;
            let _ = modal.update(cx, |modal, cx| match written {
                Ok(assets) => {
                    modal.busy = None;
                    modal.texts.remove(&Field::Password);
                    modal.texts.remove(&Field::Repeat);
                    let files = match assets.files.len() {
                        0 => "It uses no files.".to_string(),
                        1 => format!("It includes 1 file ({}).", size(assets.bytes)),
                        count => format!("It includes {count} files ({}).", size(assets.bytes)),
                    };
                    modal.page = Page::Done(format!(
                        "The template is saved as {}. {files}",
                        path.display()
                    ));
                    cx.notify();
                }
                Err(error) => modal.fail(error, cx),
            });
        })
        .detach();
        cx.notify();
    }

    fn primary(&mut self, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        match self.page.clone() {
            Page::Start => self.browse(cx),
            Page::Create => self.save(cx),
            Page::Password(path) => {
                let password = self.text(Field::Unlock);
                if !password.is_empty() {
                    self.note = None;
                    self.read(path, Some(password), cx);
                }
            }
            Page::Review(_) => self.import(cx),
            Page::Done(_) => cx.emit(TemplatesEvent::Close),
        }
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        self.page = Page::Start;
        self.field = None;
        self.note = None;
        for secret in [Field::Password, Field::Repeat, Field::Unlock] {
            self.texts.remove(&secret);
        }
        cx.notify();
    }

    fn on_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        match keystroke.key.as_str() {
            "escape" if self.busy.is_some() => {}
            "escape" if matches!(self.page, Page::Start | Page::Done(_)) => {
                cx.emit(TemplatesEvent::Close)
            }
            "escape" => self.back(cx),
            "enter" => self.primary(cx),
            "tab" if matches!(self.page, Page::Create) => {
                let order = [
                    Field::Name,
                    Field::Author,
                    Field::Description,
                    Field::Password,
                    Field::Repeat,
                ];
                let at = order.iter().position(|field| Some(*field) == self.field);
                let count = order.len();
                let next = match (at, keystroke.modifiers.shift) {
                    (None, _) => 0,
                    (Some(at), false) => (at + 1) % count,
                    (Some(at), true) => (at + count - 1) % count,
                };
                self.field = Some(order[next]);
            }
            key => {
                let Some(field) = self.field else { return };
                // Passwords do not go to the clipboard.
                let copies = keystroke.modifiers.control && matches!(key, "c" | "x");
                if copies && is_secret(field) {
                    return;
                }
                let text = self.text(field);
                let caret = self.carets.entry(field).or_default();
                if let Some(next) = caret.keystroke(event, &text, cx) {
                    self.texts.insert(field, next);
                    self.note = None;
                }
            }
        }
        cx.notify();
    }

    fn text_field(
        &mut self,
        field: Field,
        placeholder: &'static str,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let theme = self.theme;
        let focused = self.field == Some(field);
        let text = self.text(field);
        let shown = match is_secret(field) {
            true => "•".repeat(text.chars().count()),
            false => text.clone(),
        };
        let empty = text.is_empty();
        let caret = self.carets.entry(field).or_default();
        caret.set_value(text.clone());
        let content = if focused {
            // The positions are the same, only the letters are not shown.
            caret.session.value = shown;
            let content = caret.display(
                window,
                FIELD_FONT_PX,
                FIELD_PAD_PX,
                theme.text,
                theme.accent,
            );
            caret.session.value = text;
            content
        } else if empty {
            div()
                .text_color(theme.text_muted)
                .child(placeholder)
                .into_any_element()
        } else {
            div().truncate().child(shown).into_any_element()
        };
        div()
            .id(SharedString::from(format!("template-field-{field:?}")))
            .relative()
            .flex()
            .items_center()
            .w_full()
            .h(px(32.))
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
                    cx.stop_propagation();
                    let text = this.text(field);
                    let was = this.field.replace(field) == Some(field);
                    let caret = this.carets.entry(field).or_default();
                    caret.set_value(text.clone());
                    if was {
                        caret.place_caret(
                            window,
                            event.position.x,
                            &text,
                            FIELD_FONT_PX,
                            FIELD_PAD_PX,
                        );
                        caret.end_drag();
                    } else {
                        caret.session.anchor = None;
                        caret.session.cursor = caret.session.len();
                    }
                    this.focus.focus(window);
                    cx.notify();
                }),
            )
            .child(content)
            .child(self.carets[&field].bounds_probe())
    }

    fn labelled(&self, label: &'static str, control: impl IntoElement) -> Div {
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_1()
            .w(px(350.))
            .child(
                div()
                    .text_size(crate::theme::text_px(11.5))
                    .text_color(self.theme.text_secondary)
                    .child(label),
            )
            .child(control)
    }

    fn muted(&self, text: impl Into<SharedString>) -> Div {
        div()
            .text_size(crate::theme::text_px(12.))
            .text_color(self.theme.text_muted)
            .child(text.into())
    }

    fn check_box(&self, on: bool, enabled: bool) -> Div {
        let theme = self.theme;
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(16.))
            .rounded_sm()
            .border_1()
            .border_color(match (on, enabled) {
                (true, _) => theme.accent_line(),
                (_, true) => theme.border_strong,
                _ => theme.border,
            })
            .when(on, |check| check.bg(theme.accent))
            .text_size(crate::theme::text_px(11.))
            .text_color(theme.on_accent)
            .children(on.then_some("✓"))
    }

    fn start_page(&self, cx: &mut Context<Self>) -> Div {
        let theme = self.theme;
        let card = |id: &'static str, icon_name, title: &'static str, text: &'static str| {
            div()
                .id(id)
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap_2()
                .p_4()
                .cursor_pointer()
                .rounded_md()
                .border_1()
                .border_color(theme.border_strong)
                .bg(theme.surface_elevated)
                .hover(move |style| style.border_color(theme.accent_line()))
                .child(icon(theme.accent_line(), icon_name, 26.))
                .child(div().text_size(crate::theme::text_px(15.)).child(title))
                .child(
                    div()
                        .text_size(crate::theme::text_px(12.))
                        .text_color(theme.text_muted)
                        .child(text),
                )
        };
        div()
            .flex()
            .gap_3()
            .w_full()
            .child(
                card(
                    "template-import",
                    "folder",
                    "Import a template",
                    "Opens a .revotemplate file. You see what is in it and choose what to add; \
                     nothing you have is changed.",
                )
                .on_click(cx.listener(|this, _, _, cx| this.browse(cx))),
            )
            .child(
                card(
                    "template-create",
                    "plus",
                    "Create a template",
                    "Saves scenes or sources, with their filters, images, and other files, \
                     to keep or to give away.",
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.page = Page::Create;
                    this.field = Some(Field::Name);
                    cx.notify();
                })),
            )
    }

    fn create_page(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
        let theme = self.theme;
        let entries: Vec<(String, String, &'static str)> = match self.sources {
            false => {
                let scenes = self.offer.scenes.iter();
                scenes
                    .map(|name| (name.clone(), name.clone(), "layers"))
                    .collect()
            }
            true => {
                let sources = self.offer.sources.iter();
                sources
                    .map(|(id, name, kind)| {
                        (id.clone(), name.clone(), source_type_icon(kind, false))
                    })
                    .collect()
            }
        };
        let mut list = div().flex().flex_col().gap_1().w_full();
        if entries.is_empty() {
            list = list.child(self.muted("There is nothing here yet."));
        }
        for (key, label, icon_name) in entries {
            let on = self.chosen.contains(&key);
            list = list.child(
                div()
                    .id(SharedString::from(format!("template-entry-{key}")))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .h(px(32.))
                    .cursor_pointer()
                    .rounded_md()
                    .hover(move |row| row.bg(theme.surface_active))
                    .text_size(crate::theme::text_px(13.))
                    .child(self.check_box(on, true))
                    .child(icon(theme.text_secondary, icon_name, 15.))
                    .child(div().min_w_0().truncate().child(label))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.chosen.remove(&key) {
                            this.chosen.insert(key.clone());
                        }
                        cx.notify();
                    })),
            );
        }
        let tab = |label: &'static str, sources: bool, this: &Self, cx: &mut Context<Self>| {
            let kind = match this.sources == sources {
                true => ButtonKind::Primary,
                false => ButtonKind::Plain,
            };
            action_button(label, label, kind, true, theme).on_click(cx.listener(
                move |this, _, _, cx| {
                    if this.sources != sources {
                        this.sources = sources;
                        this.chosen.clear();
                    }
                    cx.notify();
                },
            ))
        };
        let scenes = tab("Scenes", false, self, cx);
        let sources = tab("Sources of this scene", true, self, cx);
        let mut form = div().flex().flex_col().gap_2().w_full();
        for (field, label, placeholder) in [
            (Field::Name, "Name", "What it is called"),
            (Field::Author, "Author (optional)", "Who made it"),
            (
                Field::Description,
                "Description (optional)",
                "What it is for",
            ),
            (
                Field::Password,
                "Password (optional)",
                "Without one anybody can open it",
            ),
        ] {
            let control = self.text_field(field, placeholder, window, cx);
            form = form.child(self.labelled(label, control));
        }
        if !self.text(Field::Password).is_empty() {
            let control = self.text_field(Field::Repeat, "The same again", window, cx);
            form = form.child(self.labelled("Repeat the password", control));
        }
        form = form.child(self.muted(
            "The files the sources use are included, and so are web addresses. Stored passwords \
             and tokens are left out. A password cannot be recovered.",
        ));
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .gap_4()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .gap_1()
                            .child(scenes)
                            .child(sources),
                    )
                    .child(
                        ScrollArea::new("template-entries", theme, list)
                            .outer(|area| area.flex_1()),
                    ),
            )
            .child(
                div().flex().flex_col().flex_1().min_w_0().min_h_0().child(
                    ScrollArea::new("template-form", theme, form).outer(|area| area.flex_1()),
                ),
            )
    }

    fn password_page(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
        let field = self.text_field(Field::Unlock, "Password", window, cx);
        div()
            .flex()
            .flex_col()
            .gap_2()
            .w_full()
            .child(div().child("This template is protected with a password."))
            .child(field)
    }

    fn review_page(&self, review: &Review, cx: &mut Context<Self>) -> Div {
        let theme = self.theme;
        let info = &review.opened.info;
        let mut heading = div().flex().flex_col().flex_none().gap_1().child(
            div()
                .text_size(crate::theme::text_px(16.))
                .text_color(theme.text_strong)
                .child(info.name.clone()),
        );
        if !info.author.is_empty() {
            heading = heading.child(self.muted(format!("by {}", info.author)));
        }
        if !info.description.is_empty() {
            heading = heading.child(
                div()
                    .text_size(crate::theme::text_px(13.))
                    .text_color(theme.text_secondary)
                    .child(info.description.clone()),
            );
        }
        let files = match review.opened.files {
            0 => "No files".to_string(),
            1 => format!("1 file, {}", size(review.opened.bytes)),
            count => format!("{count} files, {}", size(review.opened.bytes)),
        };
        heading = heading.child(self.muted(files));

        let mut list = div().flex().flex_col().gap_1().w_full();
        let missing = review.missing();
        if !missing.is_empty() {
            let mut notice = div()
                .flex()
                .flex_col()
                .flex_none()
                .gap_1()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(theme.warning)
                .text_size(crate::theme::text_px(12.5))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(icon(theme.warning, "warning", 16.))
                        .child("Not everything can be imported. These plugins are missing:"),
                );
            for (plugin, labels) in missing {
                notice = notice.child(
                    div()
                        .pl_6()
                        .text_color(theme.text_secondary)
                        .child(format!("{plugin} (for {})", labels.join(", "))),
                );
            }
            notice = notice.child(
                div()
                    .pl_6()
                    .text_color(theme.text_muted)
                    .child("Install them and open the template again, or import the rest."),
            );
            list = list.child(notice);
        }
        for (index, scene) in review.opened.template.scenes.iter().enumerate() {
            let items: Vec<(usize, usize)> = (0..scene.items.len())
                .map(|item| (index, item))
                .filter(|item| review.importable(*item))
                .collect();
            let all = !items.is_empty() && items.iter().all(|item| review.chosen.contains(item));
            let title = match scene.name.as_str() {
                "" => "Into the current scene".to_string(),
                name => format!("Scene “{name}”"),
            };
            list = list.child(
                div()
                    .id(("template-scene", index))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .h(px(32.))
                    .px_2()
                    .cursor_pointer()
                    .text_size(crate::theme::text_px(13.5))
                    .text_color(theme.text_strong)
                    .child(self.check_box(all, !items.is_empty()))
                    .child(icon(theme.text_secondary, "layers", 15.))
                    .child(title)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Page::Review(review) = &mut this.page {
                            for item in &items {
                                match all {
                                    true => review.chosen.remove(item),
                                    false => review.chosen.insert(*item),
                                };
                            }
                        }
                        cx.notify();
                    })),
            );
            // As in the Sources panel: the front one first.
            for (position, item) in scene.items.iter().enumerate().rev() {
                list = list.child(self.review_row(review, (index, position), item, cx));
            }
        }
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .w_full()
            .gap_3()
            .child(heading)
            .child(ScrollArea::new("template-review", theme, list).outer(|area| area.flex_1()))
    }

    fn review_row(
        &self,
        review: &Review,
        at: (usize, usize),
        item: &revo_core::template::TemplateItem,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = self.theme;
        let source = review.source(&item.source);
        let id = source_type(source);
        let possible = review.importable(at);
        let on = review.chosen.contains(&at);
        let described = review.opened.template.types.iter().find(|t| t.id == id);
        let label = described.map_or(id.to_string(), |kind| kind.label.clone());
        let mut details = vec![label];
        let address = ["url", "input"]
            .iter()
            .find_map(|key| source["settings"][*key].as_str())
            .filter(|address| !address.is_empty());
        details.extend(address.map(str::to_string));
        let lost = source_filters(source)
            .iter()
            .filter(|filter| !review.has(source_type(filter)))
            .count();
        if possible && lost > 0 {
            details.push(format!("without {lost} of its filters"));
        }
        if !possible {
            let plugin = described.map_or("", |kind| kind.plugin.as_str());
            details.push(match plugin {
                "" => "not available here".to_string(),
                plugin => format!("needs the plugin {plugin}"),
            });
        }
        let row = div()
            .id(SharedString::from(format!(
                "template-item-{}-{}",
                at.0, at.1
            )))
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .pl_6()
            .pr_2()
            .min_h(px(30.))
            .rounded_md()
            .text_size(crate::theme::text_px(13.))
            .text_color(if possible {
                theme.text
            } else {
                theme.text_disabled
            })
            .child(self.check_box(on, possible))
            .child(icon(theme.text_secondary, source_type_icon(id, false), 15.))
            .child(div().flex_none().child(item.source.clone()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(crate::theme::text_px(11.5))
                    .text_color(if possible {
                        theme.text_muted
                    } else {
                        theme.warning
                    })
                    .child(details.join(" · ")),
            );
        match possible {
            false => row.into_any_element(),
            true => row
                .cursor_pointer()
                .hover(move |row| row.bg(theme.surface_active))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Page::Review(review) = &mut this.page {
                        if !review.chosen.remove(&at) {
                            review.chosen.insert(at);
                        }
                    }
                    cx.notify();
                }))
                .into_any_element(),
        }
    }
}

fn is_secret(field: Field) -> bool {
    matches!(field, Field::Password | Field::Repeat | Field::Unlock)
}

/// The message without what says where it came from.
fn plain(error: &revo_core::service::BackendError) -> String {
    match error {
        revo_core::service::BackendError::Runtime(message) => message.clone(),
        other => other.to_string(),
    }
}

fn sentence(text: &str) -> String {
    let mut letters = text.chars();
    match letters.next() {
        Some(first) => format!("{}{}.", first.to_uppercase(), letters.as_str()),
        None => String::new(),
    }
}

fn size(bytes: u64) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{} KiB", bytes / 1024),
        _ => format!("{:.1} MiB", bytes as f64 / 1_048_576.),
    }
}

impl Render for TemplatesModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        if !self.did_initial_focus {
            self.did_initial_focus = true;
            self.focus.focus(window);
        }
        let theme = self.theme;
        let page = self.page.clone();
        let (title, body) = match &page {
            Page::Start => ("Templates", self.start_page(cx)),
            Page::Create => ("Create a template", self.create_page(window, cx)),
            Page::Password(_) => ("Import a template", self.password_page(window, cx)),
            Page::Review(review) => ("Import a template", self.review_page(review, cx)),
            Page::Done(message) => (
                "Templates",
                div()
                    .flex()
                    .gap_3()
                    .child(icon(theme.success, "info", 22.))
                    .child(div().flex_1().min_w_0().child(message.clone())),
            ),
        };
        let idle = self.busy.is_none();
        let obstacle = match &page {
            Page::Create => self.obstacle(),
            _ => None,
        };
        let note = match (self.busy, &self.note, obstacle) {
            (Some(busy), _, _) => (busy.to_string(), theme.text_muted),
            (_, Some(note), _) => (note.clone(), theme.danger),
            (_, _, Some(obstacle)) => (obstacle.to_string(), theme.text_muted),
            _ => (String::new(), theme.text_muted),
        };
        let mut actions = div().flex().flex_none().gap_2();
        if !matches!(page, Page::Start | Page::Done(_)) {
            actions = actions.child(
                action_button("templates-back", "‹ Back", ButtonKind::Plain, idle, theme)
                    .when(idle, |button| {
                        button.on_click(cx.listener(|this, _, _, cx| this.back(cx)))
                    }),
            );
        }
        if !matches!(page, Page::Done(_)) {
            actions = actions.child(
                action_button("templates-cancel", "Cancel", ButtonKind::Plain, true, theme)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(TemplatesEvent::Close))),
            );
        }
        let primary = match &page {
            Page::Start => None,
            Page::Create => Some(("Save as…".to_string(), obstacle.is_none())),
            Page::Password(_) => {
                let typed = !self.text(Field::Unlock).is_empty();
                Some(("Open".to_string(), typed))
            }
            Page::Review(review) => {
                let count = review.chosen.len();
                Some((format!("Import {count}"), count > 0))
            }
            Page::Done(_) => Some(("Close".to_string(), true)),
        };
        if let Some((label, possible)) = primary {
            let enabled = possible && idle;
            actions = actions.child(
                action_button(
                    "templates-primary",
                    label,
                    ButtonKind::Primary,
                    enabled,
                    theme,
                )
                .when(enabled, |button| {
                    button.on_click(cx.listener(|this, _, _, cx| this.primary(cx)))
                }),
            );
        }
        let footer = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap_3()
            .p_3()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(crate::theme::text_px(12.))
                    .text_color(note.1)
                    .child(note.0),
            )
            .child(actions)
            .into_any_element();
        let close = close_x_button("templates-close", theme)
            .on_click(cx.listener(|_, _, _, cx| cx.emit(TemplatesEvent::Close)))
            .into_any_element();
        let config = match &page {
            Page::Create | Page::Review(_) => {
                ModalConfig::standard(title, ModalSize::Large).filling()
            }
            _ => ModalConfig::standard(title, ModalSize::Medium),
        };
        let body = body
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event, _, cx| this.on_key(event, cx)));
        modal_shell_with_body(&config, theme, body, Some(footer), Some(close))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use revo_core::template::{TemplateItem, TemplateScene, TEMPLATE_FORMAT};
    use serde_json::json;

    fn written(dir: &std::path::Path, password: Option<&str>) -> PathBuf {
        let item = |source: &str| TemplateItem {
            source: source.into(),
            ..Default::default()
        };
        let template = Template {
            format: TEMPLATE_FORMAT,
            canvas: (1920, 1080),
            scenes: vec![TemplateScene {
                name: "Intro".into(),
                items: vec![item("logo"), item("cam")],
            }],
            sources: [
                (
                    "logo".into(),
                    json!({"id": "image_source", "filters": [{"id": "vst"}]}),
                ),
                ("cam".into(), json!({"id": "special_camera"})),
            ]
            .into(),
            types: vec![TemplateType {
                id: "special_camera".into(),
                label: "Special Camera".into(),
                plugin: "special-plugin".into(),
            }],
        };
        let path = dir.join("t.revotemplate");
        templates::write(&path, &Info::default(), template, password).unwrap();
        path
    }

    #[gpui::test]
    fn what_has_no_plugin_is_named_and_not_chosen(cx: &mut TestAppContext) {
        let dir = std::env::temp_dir().join(format!("revo-tplm-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = written(&dir, None);
        let opened = templates::read(&path, None).unwrap();
        let (modal, cx) = cx.add_window_view(|_, cx| {
            let backend = crate::services::AnyBackend::mock();
            TemplatesModal::new(backend, Offer::default(), RevoTheme::future(), cx)
        });
        modal.update(cx, |modal, cx| {
            let available = [
                ("image_source".to_string(), true),
                ("special_camera".to_string(), false),
                ("vst".to_string(), false),
            ];
            modal.review(opened, available.into(), dir.join("out"));
            let Page::Review(review) = &modal.page else {
                panic!("expected the review");
            };
            assert_eq!(review.chosen, [(0, 0)].into());
            assert!(!review.importable((0, 1)) && !review.importable((7, 7)));
            assert_eq!(
                review.missing(),
                [
                    (
                        "special-plugin".to_string(),
                        vec!["Special Camera".to_string()]
                    ),
                    ("Unknown plugin".to_string(), vec!["vst".to_string()]),
                ]
            );
            modal.import(cx);
            assert!(modal.busy.is_some());
        });
        let events = cx.events(&modal);
        cx.run_until_parked();
        drop(events);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[gpui::test]
    fn a_template_needs_content_a_name_and_one_password(cx: &mut TestAppContext) {
        let (modal, cx) = cx.add_window_view(|_, cx| {
            let backend = crate::services::AnyBackend::mock();
            TemplatesModal::new(backend, Offer::default(), RevoTheme::future(), cx)
        });
        modal.update(cx, |modal, cx| {
            assert!(modal.obstacle().unwrap().contains("scene"));
            modal.chosen.insert("Intro".into());
            assert!(modal.obstacle().unwrap().contains("name"));
            modal.texts.insert(Field::Name, "Mine".into());
            assert!(modal.obstacle().is_none());
            modal.texts.insert(Field::Password, "a".into());
            assert!(modal.obstacle().unwrap().contains("same"));
            modal.texts.insert(Field::Repeat, "a".into());
            assert!(modal.obstacle().is_none());
            modal.back(cx);
            assert_eq!(modal.text(Field::Password), "", "not kept around");
        });
    }
}
