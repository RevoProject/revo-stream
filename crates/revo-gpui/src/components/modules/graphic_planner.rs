//! Graphic Planner: arranges the current scene's sources on a drawn canvas.
//!
//! "Live preview" shows edits in the scene at once; without it they stay in the
//! planner until Save. It starts off while viewers would see them. Closing
//! without saving restores what live preview changed. Geometry lives in
//! [`revo_core::planner`].

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    div, fill, outline, point, prelude::*, px, size, App, BorderStyle, Bounds, Context,
    CursorStyle, EventEmitter, FocusHandle, Focusable, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, PathBuilder, Pixels, Point, Render, RenderImage, Rgba,
    SharedString, Window,
};
use revo_core::planner::{
    normalize_angle, parse_resolution, snap, Crop, Handle, ItemRect, DEFAULT_SCENE_RESOLUTION,
    HANDLES, MIN_ITEM_SIZE,
};
use revo_core::service::BackendSnapshot;

use crate::components::icon::icon;
use crate::components::modal_shell::{
    action_button, close_x_button, modal_shell_with_body, prompt_layer, switch, ButtonKind,
    ModalConfig, ModalSize,
};
use crate::components::scroll_area::ScrollArea;
use crate::theme::RevoTheme;

/// Screen distances, in pixels.
const SNAP_DISTANCE: f32 = 8.;
const HANDLE_REACH: f32 = 9.;
const HANDLE_SIZE: f32 = 8.;
const ROTATE_ARM: f32 = 24.;
const STAGE_MARGIN: f32 = 36.;
const DEFAULT_UNDO_LIMIT: usize = 25;

#[derive(Clone, Debug, PartialEq)]
pub struct PlannerSource {
    pub id: String,
    pub name: String,
    pub source_type: String,
    pub audio_capable: bool,
    pub visible: bool,
    pub locked: bool,
    /// What can be seen of the source, i.e. without the cropped part.
    pub rect: ItemRect,
    /// `rect` as the backend last reported it.
    original: ItemRect,
    pub crop: Crop,
    original_crop: Crop,
    /// Unscaled, uncropped size.
    base: (f32, f32),
    /// Point of the item the backend's position means, as fractions of its size.
    anchor: (f32, f32),
}

impl PlannerSource {
    /// Sources without a size yet, and mirrored ones, cannot be drawn.
    pub fn placed(&self) -> bool {
        self.rect.width > 0. && self.rect.height > 0.
    }

    pub fn editable(&self) -> bool {
        self.placed() && !self.locked
    }

    pub fn changed(&self) -> bool {
        self.rect != self.original || self.crop != self.original_crop
    }

    /// The source as if nothing were cut off.
    fn uncropped(&self) -> ItemRect {
        self.rect.recropped(self.base, self.crop, Crop::default())
    }

    fn item(&self, rect: ItemRect, crop: Crop) -> PlannerApplyItem {
        let (x, y) = rect.point(self.anchor.0, self.anchor.1);
        let full = rect.recropped(self.base, crop, Crop::default());
        PlannerApplyItem {
            id: self.id.clone(),
            x: x.round() as i32,
            y: y.round() as i32,
            width: full.width.round() as i32,
            height: full.height.round() as i32,
            rotation: normalize_angle(rect.rotation).round() as i32 % 360,
            crop,
        }
    }
}

/// Transform in backend terms: position, full size, rotation, and crop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannerApplyItem {
    pub id: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub rotation: i32,
    pub crop: Crop,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PlannerEvent {
    Select(String),
    ToggleVisible(String),
    ToggleLock(String),
    /// Show these transforms now; they may still be reverted.
    Preview {
        items: Vec<PlannerApplyItem>,
    },
    /// Keep the edit; `previous` is how the same sources were before it.
    Apply {
        items: Vec<PlannerApplyItem>,
        previous: Vec<PlannerApplyItem>,
    },
    /// Close; `restore` undoes what live preview changed.
    Cancel {
        restore: Vec<PlannerApplyItem>,
    },
}

/// One-click arrangements of the selected source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arrange {
    Fit,
    Stretch,
    Original,
    Left,
    CenterH,
    Right,
    Top,
    CenterV,
    Bottom,
    RotateLeft,
    RotateRight,
    Reset,
    Uncrop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    X,
    Y,
    Width,
    Height,
    Rotation,
    CropLeft,
    CropRight,
    CropTop,
    CropBottom,
}

impl Field {
    /// The side whose crop it is.
    fn crop(self, crop: &mut Crop) -> Option<&mut i32> {
        match self {
            Self::CropLeft => Some(&mut crop.left),
            Self::CropRight => Some(&mut crop.right),
            Self::CropTop => Some(&mut crop.top),
            Self::CropBottom => Some(&mut crop.bottom),
            _ => None,
        }
    }
}

const FIELDS: [(Field, &str); 9] = [
    (Field::X, "X"),
    (Field::Y, "Y"),
    (Field::Width, "W"),
    (Field::Height, "H"),
    (Field::Rotation, "°"),
    (Field::CropLeft, "Left"),
    (Field::CropRight, "Right"),
    (Field::CropTop, "Top"),
    (Field::CropBottom, "Bottom"),
];

type Placement = (String, ItemRect, Crop);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Grab {
    Move,
    Resize(Handle),
    Crop(Handle),
    Rotate,
}

#[derive(Clone, Copy, Debug)]
struct Drag {
    grab: Grab,
    /// Pointer and item when the drag began, in canvas coordinates.
    from: (f32, f32),
    rect: ItemRect,
    crop: Crop,
    moved: bool,
}

/// How the canvas is placed on the screen.
#[derive(Clone, Copy, Debug)]
struct View {
    origin: Point<Pixels>,
    scale: f32,
}

impl View {
    fn new(area: Bounds<Pixels>, canvas: (u32, u32)) -> Self {
        let (width, height) = (f32::from(area.size.width), f32::from(area.size.height));
        let canvas = (canvas.0 as f32, canvas.1 as f32);
        let scale = ((width - 2. * STAGE_MARGIN) / canvas.0)
            .min((height - 2. * STAGE_MARGIN) / canvas.1)
            .max(0.01);
        Self {
            origin: point(
                area.origin.x + px((width - canvas.0 * scale) / 2.),
                area.origin.y + px((height - canvas.1 * scale) / 2.),
            ),
            scale,
        }
    }

    fn to_canvas(self, position: Point<Pixels>) -> (f32, f32) {
        (
            f32::from(position.x - self.origin.x) / self.scale,
            f32::from(position.y - self.origin.y) / self.scale,
        )
    }

    fn to_screen(self, (x, y): (f32, f32)) -> Point<Pixels> {
        point(
            self.origin.x + px(x * self.scale),
            self.origin.y + px(y * self.scale),
        )
    }

    /// Where the rotation handle is, above the item's top side.
    fn rotate_handle(self, rect: &ItemRect) -> (f32, f32) {
        rect.point(0.5, -ROTATE_ARM / self.scale / rect.height.max(1.))
    }
}

pub struct GraphicPlannerPanel {
    /// Bottom-most first, like the scene.
    pub sources: Vec<PlannerSource>,
    pub selected_id: Option<String>,
    pub theme: RevoTheme,
    /// Program frame drawn behind the outlines.
    pub frame: Option<Arc<RenderImage>>,
    pub undo_limit: usize,
    pub live: bool,
    /// The user's own choice, which outlives closing the planner.
    live_chosen: Option<bool>,
    canvas: (u32, u32),
    scene: Option<String>,
    /// Whether live preview has changed the scene.
    pushed: bool,
    undo: Vec<Vec<Placement>>,
    redo: Vec<Vec<Placement>>,
    /// Source and field of the running series of small steps, which share one
    /// undo entry.
    stepping: Option<(String, Option<Field>)>,
    drag: Option<Drag>,
    hover: Option<Grab>,
    /// The handles crop instead of resizing, also without Alt.
    cropping: bool,
    guides: (Option<f32>, Option<f32>),
    editing: Option<(Field, String)>,
    /// The first key replaces the value, as after selecting it all.
    replace_on_type: bool,
    confirm_discard: bool,
    area: Rc<Cell<Option<Bounds<Pixels>>>>,
    focus: FocusHandle,
    needs_focus: bool,
}

impl EventEmitter<PlannerEvent> for GraphicPlannerPanel {}

impl Focusable for GraphicPlannerPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl GraphicPlannerPanel {
    pub fn new(theme: RevoTheme, cx: &mut Context<Self>) -> Self {
        Self {
            sources: Vec::new(),
            selected_id: None,
            theme,
            frame: None,
            undo_limit: DEFAULT_UNDO_LIMIT,
            live: false,
            live_chosen: None,
            canvas: DEFAULT_SCENE_RESOLUTION,
            scene: None,
            pushed: false,
            undo: Vec::new(),
            redo: Vec::new(),
            stepping: None,
            drag: None,
            hover: None,
            cropping: false,
            guides: (None, None),
            editing: None,
            replace_on_type: false,
            confirm_discard: false,
            area: Rc::default(),
            focus: cx.focus_handle(),
            needs_focus: false,
        }
    }

    /// Starts editing the scene as it is now.
    pub fn open(&mut self, snapshot: &BackendSnapshot) {
        self.forget_edits();
        self.cropping = false;
        self.needs_focus = true;
        let on_air = snapshot.streaming || snapshot.recording;
        self.live = !on_air && self.live_chosen.unwrap_or(true);
        self.sources = read_sources(snapshot);
        self.scene = snapshot.selected_scene.clone();
        self.selected_id = snapshot
            .selected_source
            .clone()
            .filter(|id| self.source(id).is_some())
            .or_else(|| self.sources.last().map(|source| source.id.clone()));
        let settings = snapshot.settings.as_ref();
        self.canvas = settings
            .and_then(|settings| settings.scene_resolution.as_deref())
            .and_then(parse_resolution)
            .unwrap_or(DEFAULT_SCENE_RESOLUTION);
        self.undo_limit = settings
            .and_then(|settings| settings.ui_profile.as_ref())
            .and_then(|profile| profile.get("planner_undo_limit"))
            .and_then(|limit| limit.as_str()?.trim().parse().ok())
            .unwrap_or(DEFAULT_UNDO_LIMIT)
            .clamp(1, 50);
    }

    /// Follows the scene while the planner is open, without losing edits.
    pub fn sync(&mut self, snapshot: &BackendSnapshot) {
        if self.scene != snapshot.selected_scene {
            // Another scene: the edits have nothing left to apply to.
            self.open(snapshot);
            return;
        }
        // Once touched, a source's original is ours: with live preview on, the
        // backend reports our own edits back, possibly outdated ones.
        let edited: Vec<PlannerSource> = self
            .sources
            .iter()
            .filter(|source| source.changed() || self.touched(&source.id))
            .cloned()
            .collect();
        self.sources = read_sources(snapshot);
        for kept in edited {
            if let Some(source) = self.sources.iter_mut().find(|source| source.id == kept.id) {
                source.rect = kept.rect;
                source.original = kept.original;
                source.crop = kept.crop;
                source.original_crop = kept.original_crop;
            }
        }
        if self.selected().is_none() {
            self.drag = None;
            self.editing = None;
            self.selected_id = self.sources.last().map(|source| source.id.clone());
        }
    }

    fn forget_edits(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.stepping = None;
        self.drag = None;
        self.hover = None;
        self.guides = (None, None);
        self.editing = None;
        self.confirm_discard = false;
        self.pushed = false;
    }

    pub fn canvas(&self) -> (u32, u32) {
        self.canvas
    }

    pub fn source(&self, id: &str) -> Option<&PlannerSource> {
        self.sources.iter().find(|source| source.id == id)
    }

    pub fn selected(&self) -> Option<&PlannerSource> {
        self.source(self.selected_id.as_deref()?)
    }

    fn selected_mut(&mut self) -> Option<&mut PlannerSource> {
        let id = self.selected_id.as_deref()?;
        self.sources.iter_mut().find(|source| source.id == id)
    }

    pub fn changed_count(&self) -> usize {
        self.sources
            .iter()
            .filter(|source| source.changed())
            .count()
    }

    pub fn select(&mut self, id: &str) -> Option<PlannerEvent> {
        self.source(id)?;
        if self.selected_id.as_deref() == Some(id) {
            return None;
        }
        self.commit_field();
        self.stepping = None;
        self.selected_id = Some(id.to_owned());
        Some(PlannerEvent::Select(id.to_owned()))
    }

    fn select_next(&mut self, backwards: bool) -> Option<PlannerEvent> {
        let current = self
            .sources
            .iter()
            .position(|source| Some(&source.id) == self.selected_id.as_ref());
        // The list shows the top-most source first.
        let next =
            crate::components::focus_nav::cycle_index(self.sources.len(), current, !backwards)?;
        let id = self.sources[next].id.clone();
        self.select(&id)
    }

    fn remember(&mut self) {
        let state = self.state();
        self.push_undo(state);
    }

    fn state(&self) -> Vec<Placement> {
        self.sources
            .iter()
            .map(|source| (source.id.clone(), source.rect, source.crop))
            .collect()
    }

    fn push_undo(&mut self, state: Vec<Placement>) {
        self.undo.push(state);
        let surplus = self.undo.len().saturating_sub(self.undo_limit);
        self.undo.drain(..surplus);
        self.redo.clear();
        self.stepping = None;
    }

    fn restore(&mut self, state: Vec<Placement>) {
        for (id, rect, crop) in state {
            if let Some(source) = self.sources.iter_mut().find(|source| source.id == id) {
                source.rect = rect;
                source.crop = crop;
            }
        }
        self.stepping = None;
        self.editing = None;
    }

    pub fn undo(&mut self) -> bool {
        let Some(state) = self.undo.pop() else {
            return false;
        };
        self.redo.push(self.state());
        self.restore(state);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(state) = self.redo.pop() else {
            return false;
        };
        self.undo.push(self.state());
        self.restore(state);
        true
    }

    /// Changes the selected source, recording one undo step if that had an
    /// effect.
    fn edit(&mut self, change: impl FnOnce(ItemRect) -> ItemRect) -> bool {
        self.edit_both(|rect, crop| (change(rect), crop))
    }

    /// Shows another part of the selected source.
    fn edit_crop(&mut self, change: impl FnOnce(Crop) -> Crop) -> bool {
        let base = self.selected().map(|source| source.base);
        self.edit_both(|rect, crop| {
            let next = change(crop);
            (rect.recropped(base.unwrap_or_default(), crop, next), next)
        })
    }

    fn edit_both(&mut self, change: impl FnOnce(ItemRect, Crop) -> (ItemRect, Crop)) -> bool {
        let Some(source) = self.selected().filter(|source| source.editable()) else {
            return false;
        };
        let before = (source.rect, source.crop);
        let (rect, crop) = change(before.0, before.1);
        if (rect, crop) == before {
            return false;
        }
        self.remember();
        if let Some(source) = self.selected_mut() {
            (source.rect, source.crop) = (rect, crop);
        }
        true
    }

    pub fn arrange(&mut self, how: Arrange) -> bool {
        self.commit_field();
        let Some(source) = self.selected() else {
            return false;
        };
        let canvas = (self.canvas.0 as f32, self.canvas.1 as f32);
        let (left, top, right, bottom) = source.rect.bounds();
        let (original, original_crop) = (source.original, source.original_crop);
        let (base, visible) = (source.base, source.crop.visible(source.base));
        match how {
            Arrange::Uncrop => return self.edit_crop(|_| Crop::default()),
            Arrange::Reset => return self.edit_both(|_, _| (original, original_crop)),
            _ => {}
        }
        let size = self.canvas;
        self.edit(|rect| match how {
            Arrange::Fit => rect.fitted(size),
            Arrange::Stretch => ItemRect {
                x: 0.,
                y: 0.,
                width: canvas.0,
                height: canvas.1,
                rotation: 0.,
            },
            Arrange::Original if base.0 > 0. && base.1 > 0. => {
                let center = rect.center();
                ItemRect {
                    width: visible.0,
                    height: visible.1,
                    ..rect
                }
                .centered_at(center)
            }
            Arrange::Original => rect,
            Arrange::Left => rect.moved(-left, 0.),
            Arrange::CenterH => rect.moved((canvas.0 - left - right) / 2., 0.),
            Arrange::Right => rect.moved(canvas.0 - right, 0.),
            Arrange::Top => rect.moved(0., -top),
            Arrange::CenterV => rect.moved(0., (canvas.1 - top - bottom) / 2.),
            Arrange::Bottom => rect.moved(0., canvas.1 - bottom),
            Arrange::RotateLeft => rect.rotated_to(rect.rotation - 90.),
            Arrange::RotateRight => rect.rotated_to(rect.rotation + 90.),
            Arrange::Reset | Arrange::Uncrop => rect,
        })
    }

    pub fn field_value(&self, field: Field) -> Option<f32> {
        let source = self.selected()?;
        let (rect, mut crop) = (source.rect, source.crop);
        if let Some(side) = field.crop(&mut crop) {
            return Some(*side as f32);
        }
        Some(match field {
            Field::X => rect.x,
            Field::Y => rect.y,
            Field::Width => rect.width,
            Field::Height => rect.height,
            _ => rect.rotation,
        })
    }

    pub fn set_field(&mut self, field: Field, value: f32) -> bool {
        let Some(source) = self.selected() else {
            return false;
        };
        let base = source.base;
        self.edit_both(|rect, crop| with_field(rect, crop, base, field, value))
    }

    /// Applies what was typed; text that is no number changes nothing.
    fn commit_field(&mut self) -> bool {
        let Some((field, text)) = self.editing.take() else {
            return false;
        };
        let value = text.trim().replace(',', ".").parse::<f32>();
        // Rounded text must not move an item the user only tabbed through.
        match (value, self.field_value(field)) {
            (Ok(value), Some(current)) if value.is_finite() && value != current.round() => {
                self.set_field(field, value)
            }
            _ => false,
        }
    }

    fn edit_field(&mut self, field: Field) -> bool {
        let committed = self.commit_field();
        if let Some(value) = self.field_value(field) {
            self.editing = Some((field, format!("{}", value.round())));
            self.replace_on_type = true;
        }
        committed
    }

    /// Small steps; a series of them is undone at once.
    fn step(&mut self, field: Option<Field>, dx: f32, dy: f32) -> bool {
        let Some(id) = self.selected_id.clone() else {
            return false;
        };
        let series = Some((id, field));
        let Some(source) = self.selected().filter(|source| source.editable()) else {
            return false;
        };
        let (rect, crop) = (source.rect, source.crop);
        let next = match field.zip(field.and_then(|field| self.field_value(field))) {
            Some((field, value)) => with_field(rect, crop, source.base, field, value + dx),
            None => (rect.moved(dx, dy), crop),
        };
        if next == (rect, crop) {
            return false;
        }
        if self.stepping != series {
            self.remember();
            self.stepping = series;
        }
        if let Some(source) = self.selected_mut() {
            (source.rect, source.crop) = next;
        }
        true
    }

    fn changes(&self, pick: fn(&PlannerSource) -> PlannerApplyItem) -> Vec<PlannerApplyItem> {
        self.sources
            .iter()
            .filter(|source| source.changed())
            .map(pick)
            .collect()
    }

    /// What saving would do; only changed sources are written.
    pub fn apply(&mut self) -> PlannerEvent {
        self.commit_field();
        PlannerEvent::Apply {
            items: self.changes(|source| source.item(source.rect, source.crop)),
            previous: self.changes(|source| source.item(source.original, source.original_crop)),
        }
    }

    /// Everything that differs from the saved scene, including sources that
    /// were moved back by undo.
    fn preview(&self) -> PlannerEvent {
        PlannerEvent::Preview {
            items: self
                .sources
                .iter()
                .filter(|source| source.placed())
                .filter(|source| source.changed() || self.touched(&source.id))
                .map(|source| source.item(source.rect, source.crop))
                .collect(),
        }
    }

    /// Whether any remembered state had this source elsewhere.
    fn touched(&self, id: &str) -> bool {
        let Some(source) = self.source(id) else {
            return false;
        };
        self.undo
            .iter()
            .chain(&self.redo)
            .flatten()
            .any(|(other, rect, crop)| {
                other == id && (*rect != source.original || *crop != source.original_crop)
            })
    }

    fn show_live(&mut self, changed: bool, cx: &mut Context<Self>) {
        if changed && self.live {
            self.pushed = true;
            cx.emit(self.preview());
        }
        cx.notify();
    }

    fn toggle_live(&mut self, cx: &mut Context<Self>) {
        self.live = !self.live;
        self.live_chosen = Some(self.live);
        if self.live {
            self.show_live(self.changed_count() > 0, cx);
        } else if std::mem::take(&mut self.pushed) {
            cx.emit(PlannerEvent::Preview {
                items: self.restore_items(),
            });
        }
        cx.notify();
    }

    fn restore_items(&self) -> Vec<PlannerApplyItem> {
        self.sources
            .iter()
            .filter(|source| source.changed() || self.touched(&source.id))
            .filter(|source| source.original.width > 0.)
            .map(|source| source.item(source.original, source.original_crop))
            .collect()
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let event = self.apply();
        if self.changed_count() == 0 {
            self.close(cx);
            return;
        }
        self.forget_edits();
        cx.emit(event);
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        let restore = if self.pushed {
            self.restore_items()
        } else {
            Vec::new()
        };
        self.forget_edits();
        cx.emit(PlannerEvent::Cancel { restore });
        cx.notify();
    }

    fn request_close(&mut self, cx: &mut Context<Self>) {
        self.commit_field();
        if self.changed_count() > 0 {
            self.confirm_discard = true;
            cx.notify();
        } else {
            self.close(cx);
        }
    }

    /// Whether the handles of the selection crop it.
    fn crops(&self) -> bool {
        match self.drag.map(|drag| drag.grab).or(self.hover) {
            Some(Grab::Crop(_)) => true,
            Some(Grab::Resize(_)) => false,
            _ => self.cropping,
        }
    }

    fn view(&self) -> Option<View> {
        Some(View::new(self.area.get()?, self.canvas))
    }

    /// What a press at this position would take hold of. Handles of the
    /// selected source win over sources lying on top of it.
    /// With `crop` the handles crop.
    fn grab_at(&self, position: Point<Pixels>, crop: bool) -> Option<(String, Grab)> {
        let crop = crop || self.cropping;
        let view = self.view()?;
        let at = view.to_canvas(position);
        let near = |target: (f32, f32)| {
            (target.0 - at.0).hypot(target.1 - at.1) * view.scale <= HANDLE_REACH
        };
        if let Some(source) = self.selected().filter(|source| source.editable()) {
            if near(view.rotate_handle(&source.rect)) {
                return Some((source.id.clone(), Grab::Rotate));
            }
            // Corners first: on a small item they overlap the sides.
            let handles = HANDLES.iter().filter(|handle| handle.0 * handle.1 != 0);
            for handle in handles.chain(HANDLES.iter()) {
                if near(source.rect.handle_position(*handle)) {
                    let grab = match crop {
                        true => Grab::Crop(*handle),
                        false => Grab::Resize(*handle),
                    };
                    return Some((source.id.clone(), grab));
                }
            }
            // Keeps a covered selection movable.
            if source.rect.contains(at.0, at.1) {
                return Some((source.id.clone(), Grab::Move));
            }
        }
        self.sources
            .iter()
            .rev()
            .find(|source| source.visible && source.placed() && source.rect.contains(at.0, at.1))
            .map(|source| (source.id.clone(), Grab::Move))
    }

    /// Top-most source under the pointer, whatever is selected.
    fn top_at(&self, at: (f32, f32)) -> Option<String> {
        self.sources
            .iter()
            .rev()
            .find(|source| source.visible && source.placed() && source.rect.contains(at.0, at.1))
            .map(|source| source.id.clone())
    }

    fn begin_drag(
        &mut self,
        position: Point<Pixels>,
        double: bool,
        crop: bool,
    ) -> Option<PlannerEvent> {
        self.commit_field();
        let view = self.view()?;
        let at = view.to_canvas(position);
        // A double click reaches the source lying on top of the selection.
        let (id, grab) = match double.then(|| self.top_at(at)).flatten() {
            Some(top) => (top, Grab::Move),
            None => self.grab_at(position, crop)?,
        };
        let event = self.select(&id);
        if let Some(source) = self.selected().filter(|source| source.editable()) {
            self.drag = Some(Drag {
                grab,
                from: at,
                rect: source.rect,
                crop: source.crop,
                moved: false,
            });
        }
        event
    }

    /// Canvas and source edges and centers, as (vertical, horizontal) lines.
    fn snap_lines(&self) -> (Vec<f32>, Vec<f32>) {
        let (width, height) = (self.canvas.0 as f32, self.canvas.1 as f32);
        let mut lines = (vec![0., width / 2., width], vec![0., height / 2., height]);
        for source in &self.sources {
            if source.visible && source.placed() && Some(&source.id) != self.selected_id.as_ref() {
                let (left, top, right, bottom) = source.rect.bounds();
                lines.0.extend([left, (left + right) / 2., right]);
                lines.1.extend([top, (top + bottom) / 2., bottom]);
            }
        }
        lines
    }

    /// Moves the drag on. `free` switches snapping off; `constrain` lets
    /// corners change the proportions and rotation move in 15° steps.
    fn drag_to(&mut self, at: (f32, f32), scale: f32, free: bool, constrain: bool) {
        let Some(mut drag) = self.drag else {
            return;
        };
        let (dx, dy) = (at.0 - drag.from.0, at.1 - drag.from.1);
        // A click is no edit, even with a shaky hand.
        if !drag.moved && dx.hypot(dy) * scale < 3. {
            return;
        }
        let reach = if free { -1. } else { SNAP_DISTANCE / scale };
        let lines = self.snap_lines();
        let mut guides = (None, None);
        let Some(base) = self.selected().map(|source| source.base) else {
            return;
        };
        let mut crop = drag.crop;
        let rect = match drag.grab {
            Grab::Move => {
                let mut rect = drag.rect.moved(dx, dy);
                let (left, top, right, bottom) = rect.bounds();
                if let Some((by, line)) = snap(&[left, (left + right) / 2., right], &lines.0, reach)
                {
                    rect = rect.moved(by, 0.);
                    guides.0 = Some(line);
                }
                if let Some((by, line)) = snap(&[top, (top + bottom) / 2., bottom], &lines.1, reach)
                {
                    rect = rect.moved(0., by);
                    guides.1 = Some(line);
                }
                rect
            }
            Grab::Resize(handle) => {
                let keep = !constrain;
                let mut rect = drag.rect.resized(handle, dx, dy, keep);
                // Sides of a rotated item are not parallel to any line.
                if rect.rotation == 0. {
                    let (edge_x, edge_y) = rect.handle_position(handle);
                    let corner = handle.0 != 0 && handle.1 != 0;
                    let ratio = drag.rect.width / drag.rect.height.max(1.);
                    let by_x = snap(&[edge_x], &lines.0, reach).filter(|_| handle.0 != 0);
                    if let Some((by, line)) = by_x {
                        let width = rect.width + by * f32::from(handle.0);
                        let height = if keep && corner {
                            width / ratio
                        } else {
                            rect.height
                        };
                        rect = rect.with_size(handle, width, height);
                        guides.0 = Some(line);
                    }
                    let by_y = snap(&[edge_y], &lines.1, reach).filter(|_| handle.1 != 0);
                    // With fixed proportions only one direction can snap.
                    if let Some((by, line)) = by_y.filter(|_| !(keep && corner && by_x.is_some())) {
                        let height = rect.height + by * f32::from(handle.1);
                        let width = if keep && corner {
                            height * ratio
                        } else {
                            rect.width
                        };
                        rect = rect.with_size(handle, width, height);
                        guides.1 = Some(line);
                    }
                }
                rect
            }
            Grab::Crop(handle) => {
                let edge = drag.rect.handle_position(handle);
                let edge = (edge.0 + dx, edge.1 + dy);
                let straight = drag.rect.rotation == 0.;
                let to_line = |moves: i8, edge: f32, lines: &[f32]| {
                    snap(&[edge], lines, reach).filter(|_| straight && moves != 0)
                };
                let by_x = to_line(handle.0, edge.0, &lines.0);
                let by_y = to_line(handle.1, edge.1, &lines.1);
                guides = (by_x.map(|(_, line)| line), by_y.map(|(_, line)| line));
                let dx = dx + by_x.map_or(0., |(by, _)| by);
                let dy = dy + by_y.map_or(0., |(by, _)| by);
                crop = drag.rect.crop_dragged(base, drag.crop, handle, dx, dy);
                drag.rect.recropped(base, drag.crop, crop)
            }
            Grab::Rotate => {
                let center = drag.rect.center();
                let mut angle = (at.1 - center.1).atan2(at.0 - center.0).to_degrees() + 90.;
                if constrain {
                    angle = (angle / 15.).round() * 15.;
                } else if !free && (angle / 90. - (angle / 90.).round()).abs() * 90. < 3. {
                    angle = (angle / 90.).round() * 90.;
                }
                drag.rect.rotated_to(angle.round())
            }
        };
        if !drag.moved {
            drag.moved = true;
            self.remember();
        }
        self.drag = Some(drag);
        self.guides = guides;
        if let Some(source) = self.selected_mut() {
            (source.rect, source.crop) = (rect, crop);
        }
    }

    /// Whether these keys switch snapping off. Alt already means cropping when
    /// that is what is being dragged.
    fn places_freely(&self, keys: gpui::Modifiers) -> bool {
        let crops = matches!(self.drag.map(|drag| drag.grab), Some(Grab::Crop(_)));
        keys.control || (keys.alt && !crops)
    }

    /// Ends the drag; `true` when it changed something.
    fn end_drag(&mut self) -> bool {
        self.guides = (None, None);
        self.drag.take().is_some_and(|drag| drag.moved)
    }

    /// Puts the item back where the drag took it from.
    fn abort_drag(&mut self) {
        self.guides = (None, None);
        if self.drag.take().is_some_and(|drag| drag.moved) {
            if let Some(state) = self.undo.pop() {
                self.restore(state);
            }
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        let key = keystroke.key.as_str();
        cx.stop_propagation();
        if self.confirm_discard {
            match key {
                "escape" => {
                    self.confirm_discard = false;
                    cx.notify();
                }
                "enter" => self.close(cx),
                _ => {}
            }
            return;
        }
        if modifiers.control || modifiers.platform {
            let changed = match key {
                "z" if modifiers.shift => self.redo(),
                "z" => self.undo(),
                "y" => self.redo(),
                "s" => {
                    self.save(cx);
                    return;
                }
                _ => false,
            };
            self.show_live(changed, cx);
            return;
        }
        let distance = if modifiers.shift { 10. } else { 1. };
        if let Some((field, text)) = self.editing.clone() {
            let changed = match key {
                "escape" => {
                    self.editing = None;
                    false
                }
                "enter" => self.commit_field(),
                "tab" => {
                    let position = FIELDS.iter().position(|(other, _)| *other == field);
                    let next = crate::components::focus_nav::cycle_index(
                        FIELDS.len(),
                        position,
                        modifiers.shift,
                    );
                    self.edit_field(FIELDS[next.unwrap_or(0)].0)
                }
                "up" | "down" => {
                    let typed = self.commit_field();
                    let by = if key == "up" { distance } else { -distance };
                    let stepped = self.step(Some(field), by, 0.);
                    self.editing = self
                        .field_value(field)
                        .map(|value| (field, format!("{}", value.round())));
                    self.replace_on_type = true;
                    typed || stepped
                }
                _ => {
                    let start = if std::mem::take(&mut self.replace_on_type) {
                        ""
                    } else {
                        &text
                    };
                    if let Some(next) = crate::components::text_field::apply_line_keystroke(
                        start,
                        key,
                        keystroke.key_char.as_deref(),
                        false,
                        modifiers.alt,
                        false,
                    ) {
                        let next: String = next
                            .chars()
                            .filter(|c| c.is_ascii_digit() || matches!(c, '-' | '.' | ','))
                            .take(8)
                            .collect();
                        self.editing = Some((field, next));
                    }
                    false
                }
            };
            self.show_live(changed, cx);
            return;
        }
        let changed = match key {
            "escape" if self.drag.is_some() => {
                self.abort_drag();
                false
            }
            "escape" => {
                self.request_close(cx);
                return;
            }
            "left" => self.step(None, -distance, 0.),
            "right" => self.step(None, distance, 0.),
            "up" => self.step(None, 0., -distance),
            "down" => self.step(None, 0., distance),
            "tab" => {
                if let Some(event) = self.select_next(modifiers.shift) {
                    cx.emit(event);
                }
                false
            }
            "f" => self.arrange(Arrange::Fit),
            "c" => {
                let horizontal = self.arrange(Arrange::CenterH);
                self.arrange(Arrange::CenterV) || horizontal
            }
            _ => false,
        };
        self.show_live(changed, cx);
    }

    fn stage(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let area = Rc::clone(&self.area);
        let canvas = self.canvas;
        let frame = self.frame.clone();
        let guides = self.guides;
        let items: Vec<(ItemRect, bool, bool)> = self
            .sources
            .iter()
            .filter(|source| source.placed() && source.visible)
            .filter(|source| Some(&source.id) != self.selected_id.as_ref())
            .map(|source| (source.rect, false, source.editable()))
            // The selection is drawn last, over everything else.
            .chain(
                self.selected()
                    .filter(|source| source.placed())
                    .map(|source| (source.rect, true, source.editable())),
            )
            .collect();
        let cursor = match self.drag.map(|drag| drag.grab).or(self.hover) {
            Some(Grab::Rotate) => CursorStyle::Crosshair,
            Some(Grab::Resize((_, 0)) | Grab::Crop((_, 0))) => CursorStyle::ResizeLeftRight,
            Some(Grab::Resize((0, _)) | Grab::Crop((0, _))) => CursorStyle::ResizeUpDown,
            Some(Grab::Resize((x, y)) | Grab::Crop((x, y))) if x == y => {
                CursorStyle::ResizeUpLeftDownRight
            }
            Some(Grab::Resize(_) | Grab::Crop(_)) => CursorStyle::ResizeUpRightDownLeft,
            Some(Grab::Move) => CursorStyle::PointingHand,
            None => CursorStyle::Arrow,
        };
        let crops = self.crops();
        let uncropped = self
            .selected()
            .filter(|source| crops && source.editable())
            .map(PlannerSource::uncropped);
        let measured = Rc::clone(&self.area);
        let entity = cx.entity_id();
        div()
            .id("planner-stage")
            .relative()
            .flex_1()
            .min_w_0()
            .min_h(px(160.))
            .overflow_hidden()
            .rounded_md()
            .bg(theme.background)
            .border_1()
            .border_color(theme.border)
            .cursor(cursor)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.focus.focus(window);
                    let double = event.click_count == 2;
                    let selected = this.begin_drag(event.position, double, event.modifiers.alt);
                    if let Some(selected) = selected {
                        cx.emit(selected);
                    }
                    cx.notify();
                }),
            )
            .child(
                gpui::canvas(
                    move |bounds, _, cx| {
                        // The first layout decides where the canvas is drawn.
                        if measured.replace(Some(bounds)) != Some(bounds) {
                            cx.notify(entity);
                        }
                    },
                    move |_, _, window, _| {
                        let Some(view) = area.get().map(|area| View::new(area, canvas)) else {
                            return;
                        };
                        let page = Bounds {
                            origin: view.origin,
                            size: size(
                                px(canvas.0 as f32 * view.scale),
                                px(canvas.1 as f32 * view.scale),
                            ),
                        };
                        window.paint_quad(fill(page, gpui::rgb(0x000000)));
                        if let Some(frame) = frame {
                            let _ = window.paint_image(page, Default::default(), frame, 0, false);
                        }
                        window.paint_quad(outline(page, theme.border_strong, BorderStyle::Solid));
                        if let Some(rect) = uncropped {
                            let corners = rect.corners().map(|corner| view.to_screen(corner));
                            stroke(&corners, true, 1., theme.text_muted, window);
                        }
                        for (rect, selected, editable) in items {
                            paint_item(view, &rect, selected, editable, crops, theme, window);
                        }
                        let line = |from: (f32, f32), to: (f32, f32), window: &mut Window| {
                            stroke(
                                &[view.to_screen(from), view.to_screen(to)],
                                false,
                                1.,
                                theme.warning,
                                window,
                            );
                        };
                        if let Some(x) = guides.0 {
                            line((x, 0.), (x, canvas.1 as f32), window);
                        }
                        if let Some(y) = guides.1 {
                            line((0., y), (canvas.0 as f32, y), window);
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
            .when(self.sources.is_empty(), |stage| {
                stage.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(theme.text_muted)
                        .child("This scene has no sources yet. Add one in the Sources panel."),
                )
            })
    }

    fn toggle_visible(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(source) = self.sources.iter_mut().find(|source| source.id == id) {
            source.visible = !source.visible;
            cx.emit(PlannerEvent::ToggleVisible(id.to_owned()));
            cx.notify();
        }
    }

    fn toggle_lock(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(source) = self.sources.iter_mut().find(|source| source.id == id) {
            source.locked = !source.locked;
            cx.emit(PlannerEvent::ToggleLock(id.to_owned()));
            cx.notify();
        }
    }

    fn source_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let mut list = div().flex().flex_col().gap_1();
        for source in self.sources.iter().rev() {
            let selected = Some(&source.id) == self.selected_id.as_ref();
            let toggle = |name: &'static str, icon_name, on: bool| {
                div()
                    .id(SharedString::from(format!("planner-{name}-{}", source.id)))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(22.))
                    .rounded_sm()
                    .cursor_pointer()
                    .hover(move |button| button.bg(theme.surface_elevated))
                    .child(icon(
                        if on { theme.text } else { theme.text_disabled },
                        icon_name,
                        14.,
                    ))
            };
            let eye = if source.visible { "eye" } else { "eye-off" };
            let lock = if source.locked { "lock" } else { "unlock" };
            let (eye_id, lock_id) = (source.id.clone(), source.id.clone());
            let eye =
                toggle("eye", eye, source.visible).on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.toggle_visible(&eye_id, cx);
                }));
            let lock =
                toggle("lock", lock, source.locked).on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.toggle_lock(&lock_id, cx);
                }));
            let note = if source.placed() { "" } else { "no size" };
            let dim = !source.visible || !source.placed();
            let kind = crate::components::home::sources_panel::source_type_icon(
                &source.source_type,
                source.audio_capable,
            );
            let id = source.id.clone();
            list = list.child(
                div()
                    .id(SharedString::from(format!("planner-source-{}", source.id)))
                    .cursor_pointer()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .h(px(32.))
                    .rounded_md()
                    .text_size(crate::theme::text_px(13.))
                    .border_1()
                    .border_color(if selected {
                        theme.border_selected
                    } else {
                        theme.surface
                    })
                    .when(selected, |row| row.bg(theme.surface_selected))
                    .hover(|row| row.bg(theme.surface_active))
                    .text_color(if dim { theme.text_muted } else { theme.text })
                    .child(icon(
                        if selected {
                            theme.accent_line()
                        } else {
                            theme.text_secondary
                        },
                        kind,
                        15.,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(source.name.clone()),
                    )
                    .child(
                        div()
                            .text_size(crate::theme::text_px(11.))
                            .text_color(theme.text_muted)
                            .child(note),
                    )
                    .when(source.changed(), |row| {
                        row.child(div().text_color(theme.warning).child("•"))
                    })
                    .child(eye)
                    .child(lock)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.focus.focus(window);
                        if let Some(event) = this.select(&id) {
                            cx.emit(event);
                        }
                        cx.notify();
                    })),
            );
        }
        ScrollArea::new("planner-sources", theme, list).outer(|area| area.min_h(px(60.)).flex_1())
    }

    fn fields(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let editable = self.selected().is_some_and(PlannerSource::editable);
        let mut grid = div().flex().flex_row().flex_wrap().gap_2();
        for (field, label) in FIELDS {
            if field == Field::CropLeft {
                grid = grid.child(self.crop_switch(editable, cx));
            }
            let editing = self.editing.as_ref().filter(|(other, _)| *other == field);
            let text = match editing {
                Some((_, text)) if self.replace_on_type => text.clone(),
                Some((_, text)) => format!("{text}|"),
                None => self
                    .field_value(field)
                    .filter(|_| editable)
                    .map(|value| format!("{}", value.round()))
                    .unwrap_or_else(|| "–".into()),
            };
            grid = grid.child(
                div()
                    .id(label)
                    .flex()
                    .items_center()
                    .gap_2()
                    .w(px(100.))
                    .h(px(28.))
                    .px_2()
                    .rounded_md()
                    .border_1()
                    .border_color(if editing.is_some() {
                        theme.accent_line()
                    } else {
                        theme.border_strong
                    })
                    .bg(theme.surface_elevated)
                    .text_size(crate::theme::text_px(13.))
                    .child(div().text_color(theme.text_muted).child(label))
                    .child(
                        div()
                            .px_1()
                            .rounded_sm()
                            .when(editing.is_some() && self.replace_on_type, |value| {
                                value.bg(theme.surface_selected)
                            })
                            .text_color(if editable {
                                theme.text
                            } else {
                                theme.text_disabled
                            })
                            .child(text),
                    )
                    .when(editable, |box_| {
                        box_.cursor_text()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.focus.focus(window);
                                let changed = this.edit_field(field);
                                this.show_live(changed, cx);
                            }))
                    }),
            );
        }
        let is_text = self
            .selected()
            .is_some_and(|source| source.source_type.starts_with("text_"));
        grid.when(is_text, |grid| {
            grid.child(
                div()
                    .w_full()
                    .text_size(crate::theme::text_px(11.))
                    .text_color(theme.text_muted)
                    .child(
                        "W and H scale the picture. The font size is in the source's properties.",
                    ),
            )
        })
    }

    /// Heads the crop fields and lets the handles crop without a key.
    fn crop_switch(&self, editable: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        div()
            .id("planner-crop")
            .flex()
            .items_center()
            .justify_between()
            .w(px(208.))
            .text_size(crate::theme::text_px(12.))
            .text_color(theme.text_secondary)
            .child("Crop with the handles")
            .child(switch(self.cropping, theme))
            .when(editable, |row| {
                row.cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.focus.focus(window);
                        this.cropping = !this.cropping;
                        cx.notify();
                    }))
            })
    }

    fn arrange_buttons(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let enabled = self.selected().is_some_and(PlannerSource::editable);
        let groups: [(&str, &[(&str, Arrange)]); 3] = [
            (
                "Size",
                &[
                    ("Fit", Arrange::Fit),
                    ("Stretch", Arrange::Stretch),
                    ("Original", Arrange::Original),
                ],
            ),
            (
                "Align",
                &[
                    ("Left", Arrange::Left),
                    ("Center", Arrange::CenterH),
                    ("Right", Arrange::Right),
                    ("Top", Arrange::Top),
                    ("Middle", Arrange::CenterV),
                    ("Bottom", Arrange::Bottom),
                ],
            ),
            (
                "Transform",
                &[
                    ("−90°", Arrange::RotateLeft),
                    ("+90°", Arrange::RotateRight),
                    ("Uncrop", Arrange::Uncrop),
                    ("Reset", Arrange::Reset),
                ],
            ),
        ];
        let mut column = div().flex().flex_col().gap_2();
        for (title, buttons) in groups {
            let mut row = div().flex().flex_row().flex_wrap().gap_1();
            for (label, how) in buttons {
                let how = *how;
                row = row.child(
                    action_button(
                        SharedString::from(format!("planner-{how:?}")),
                        *label,
                        ButtonKind::Plain,
                        enabled,
                        theme,
                    )
                    .w(px(68.))
                    .when(enabled, |button| {
                        button.on_click(cx.listener(move |this, _, window, cx| {
                            this.focus.focus(window);
                            let changed = this.arrange(how);
                            this.show_live(changed, cx);
                        }))
                    }),
                );
            }
            column = column
                .child(
                    div()
                        .text_size(crate::theme::text_px(11.))
                        .text_color(theme.text_muted)
                        .child(title),
                )
                .child(row);
        }
        column
    }

    fn footer(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = self.theme;
        let changed = self.changed_count();
        let history = |id: &'static str, label: &'static str, enabled: bool| {
            action_button(id, label, ButtonKind::Plain, enabled, theme)
        };
        div()
            .flex()
            .flex_wrap()
            .flex_none()
            .items_center()
            .gap_2()
            .p_3()
            .text_size(crate::theme::text_px(13.))
            .child(
                history("planner-undo", "Undo", !self.undo.is_empty()).on_click(cx.listener(
                    |this, _, _, cx| {
                        let changed = this.undo();
                        this.show_live(changed, cx);
                    },
                )),
            )
            .child(
                history("planner-redo", "Redo", !self.redo.is_empty()).on_click(cx.listener(
                    |this, _, _, cx| {
                        let changed = this.redo();
                        this.show_live(changed, cx);
                    },
                )),
            )
            .child(
                div()
                    .id("planner-live")
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .child(switch(self.live, theme))
                    .child("Live preview")
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_live(cx))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_color(if changed > 0 {
                        theme.warning
                    } else {
                        theme.text_muted
                    })
                    .child(match changed {
                        0 => "No changes".to_string(),
                        count => {
                            let sources = match count {
                                1 => "1 source".to_string(),
                                count => format!("{count} sources"),
                            };
                            match self.live {
                                true => format!("{sources} changed, not saved yet"),
                                false => format!("{sources} changed, shown after Save"),
                            }
                        }
                    }),
            )
            .child(
                action_button("planner-cancel", "Cancel", ButtonKind::Plain, true, theme)
                    .on_click(cx.listener(|this, _, _, cx| this.request_close(cx))),
            )
            .child(
                action_button(
                    "planner-save",
                    "Save",
                    ButtonKind::Primary,
                    changed > 0 || self.editing.is_some(),
                    theme,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    if this.changed_count() > 0 || this.editing.is_some() {
                        this.save(cx);
                    }
                })),
            )
            .into_any_element()
    }
}

/// Sets one value; sizes grow from the item's own top-left corner.
fn with_field(
    mut rect: ItemRect,
    crop: Crop,
    base: (f32, f32),
    field: Field,
    value: f32,
) -> (ItemRect, Crop) {
    let handle = match field {
        Field::CropLeft => Some((-1, 0)),
        Field::CropRight => Some((1, 0)),
        Field::CropTop => Some((0, -1)),
        Field::CropBottom => Some((0, 1)),
        _ => None,
    };
    if let Some(handle) = handle {
        // From an upright item of the source's own size, a pixel is a pixel.
        let (width, height) = crop.visible(base);
        let mut now = crop;
        let side = field.crop(&mut now).map_or(0, |side| *side) as f32;
        let by = (value - side) * -f32::from(handle.0 + handle.1);
        let upright = ItemRect {
            width,
            height,
            ..ItemRect::default()
        };
        let next = upright.crop_dragged(base, crop, handle, by, by);
        return (rect.recropped(base, crop, next), next);
    }
    match field {
        Field::X => rect.x = value,
        Field::Y => rect.y = value,
        Field::Width => rect.width = value.clamp(MIN_ITEM_SIZE, 16384.),
        Field::Height => rect.height = value.clamp(MIN_ITEM_SIZE, 16384.),
        _ => rect = rect.rotated_to(value),
    }
    (rect, crop)
}

fn read_sources(snapshot: &BackendSnapshot) -> Vec<PlannerSource> {
    snapshot
        .source_items
        .iter()
        .map(|item| {
            let placed = snapshot
                .source_transforms
                .iter()
                .find(|placed| placed.id == item.id)
                .cloned()
                .unwrap_or_default();
            let base = (placed.base.0 as f32, placed.base.1 as f32);
            let full = ItemRect {
                width: placed.width as f32,
                height: placed.height as f32,
                ..ItemRect::default()
            };
            let visible = full.recropped(base, Crop::default(), placed.crop);
            let anchor = (placed.anchor.0 as f32 / 2., placed.anchor.1 as f32 / 2.);
            let at_origin = ItemRect {
                x: 0.,
                y: 0.,
                width: visible.width.max(0.),
                height: visible.height.max(0.),
                rotation: normalize_angle(placed.rotation as f32),
            };
            let (offset_x, offset_y) = at_origin.point(anchor.0, anchor.1);
            let rect = at_origin.moved(placed.x as f32 - offset_x, placed.y as f32 - offset_y);
            PlannerSource {
                id: item.id.clone(),
                name: item.name.clone(),
                source_type: item.source_type.clone(),
                audio_capable: item.audio_capable,
                visible: item.visible,
                locked: snapshot.locked_sources.contains(&item.id),
                rect,
                original: rect,
                crop: placed.crop,
                original_crop: placed.crop,
                base,
                anchor,
            }
        })
        .collect()
}

fn stroke(points: &[Point<Pixels>], closed: bool, width: f32, color: Rgba, window: &mut Window) {
    let mut path = PathBuilder::stroke(px(width));
    path.add_polygon(points, closed);
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

fn paint_item(
    view: View,
    rect: &ItemRect,
    selected: bool,
    editable: bool,
    crops: bool,
    theme: RevoTheme,
    window: &mut Window,
) {
    let corners = rect.corners().map(|corner| view.to_screen(corner));
    let color = match (selected, editable) {
        (true, true) if crops => theme.success,
        (true, true) => theme.accent,
        (true, false) => theme.warning,
        (false, _) => Rgba {
            a: 0.6,
            ..theme.text_muted
        },
    };
    stroke(
        &corners,
        true,
        if selected { 2. } else { 1. },
        color,
        window,
    );
    if !selected || !editable {
        return;
    }
    let knob = |at: Point<Pixels>, round: bool, window: &mut Window| {
        let bounds = Bounds::centered_at(at, size(px(HANDLE_SIZE), px(HANDLE_SIZE)));
        let quad = fill(bounds, theme.text_strong)
            .border_widths(1.)
            .border_color(color)
            .corner_radii(px(if round { HANDLE_SIZE / 2. } else { 1. }));
        window.paint_quad(quad);
    };
    let turn = view.to_screen(view.rotate_handle(rect));
    let top = view.to_screen(rect.point(0.5, 0.));
    stroke(&[top, turn], false, 1., color, window);
    knob(turn, true, window);
    for handle in HANDLES {
        knob(view.to_screen(rect.handle_position(handle)), false, window);
    }
}

impl Render for GraphicPlannerPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        if std::mem::take(&mut self.needs_focus) {
            self.focus.focus(window);
        }
        let theme = self.theme;
        let mut config = ModalConfig::standard("Graphic Planner", ModalSize::Workspace).filling();
        config.title = SharedString::from(format!(
            "Graphic Planner — {} ({}×{})",
            self.scene.as_deref().unwrap_or("no scene"),
            self.canvas.0,
            self.canvas.1
        ));
        let name = match self.selected() {
            Some(source) if source.locked => format!("{} (locked)", source.name),
            Some(source) => source.name.clone(),
            None => "Nothing selected".into(),
        };
        let controls = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .w_full()
                    .text_color(theme.text_strong)
                    .text_size(crate::theme::text_px(13.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(name),
            )
            .child(self.fields(cx))
            .child(self.arrange_buttons(cx));
        let side = div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_3()
            .w(px(238.))
            .h_full()
            .min_h_0()
            .child(self.source_list(cx))
            .child(
                ScrollArea::new("planner-side", theme, controls).outer(|area| area.flex_initial()),
            );
        let hint = "Arrows move by 1 px, Shift by 10. Alt on a handle: crop. Ctrl: no snapping. \
                    Shift on a corner: free proportions, while rotating: 15° steps. Tab: next \
                    source.";
        let body = div()
            .flex()
            .flex_row()
            .gap_3()
            .size_full()
            .min_h_0()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .gap_2()
                    .child(self.stage(cx))
                    .child(
                        div()
                            .flex_none()
                            .text_size(crate::theme::text_px(11.))
                            .text_color(theme.text_muted)
                            .child(hint),
                    ),
            )
            .child(side);
        let close = close_x_button("planner-close", theme)
            .on_click(cx.listener(|this, _, _, cx| this.request_close(cx)))
            .into_any_element();
        let shell = modal_shell_with_body(&config, theme, body, Some(self.footer(cx)), Some(close));
        div()
            .relative()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event, _, cx| this.on_key(event, cx)))
            .child(
                shell
                    // On the whole window, so a drag may leave the stage.
                    .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                        let Some(view) = this.view() else {
                            return;
                        };
                        if this.drag.is_some() {
                            if event.pressed_button == Some(MouseButton::Left) {
                                this.drag_to(
                                    view.to_canvas(event.position),
                                    view.scale,
                                    this.places_freely(event.modifiers),
                                    event.modifiers.shift,
                                );
                                cx.notify();
                            } else {
                                // Released outside the window.
                                let changed = this.end_drag();
                                this.show_live(changed, cx);
                            }
                            return;
                        }
                        let hover = this
                            .grab_at(event.position, event.modifiers.alt)
                            .map(|(_, grab)| grab);
                        if this.hover != hover {
                            this.hover = hover;
                            cx.notify();
                        }
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            if this.drag.is_some() {
                                let changed = this.end_drag();
                                this.show_live(changed, cx);
                            }
                        }),
                    ),
            )
            .when(self.confirm_discard, |root| {
                root.child(prompt_layer(
                    "planner-discard-layer",
                    "Discard your changes?",
                    "The new layout has not been saved.",
                    theme,
                    [
                        action_button(
                            "planner-keep",
                            "Keep editing",
                            ButtonKind::Plain,
                            true,
                            theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.confirm_discard = false;
                            cx.notify();
                        })),
                        action_button(
                            "planner-discard",
                            "Discard",
                            ButtonKind::Danger,
                            true,
                            theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                    ],
                ))
            })
    }
}

#[cfg(test)]
mod tests;
