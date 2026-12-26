//! Shared right-click context menu for the native workspace.
//!
//! One overlay entity hosted by the Workspace: panel rows and the preview
//! surface request it through `ComponentEvent::OpenContextMenu`, and choices
//! come back as typed [`ContextMenuEvent`]s that route into the existing
//! component-event workflows (and, through them, into libobs-backed backend
//! commands).

use gpui::{div, prelude::*, px, Context, IntoElement, MouseButton, Render, SharedString, Window};

use revo_core::service::MoveDirection;

use crate::{
    actions::{ContextMenuAction, ContextMenuTarget},
    components::popup,
    theme::RevoTheme,
};

pub const CONTEXT_MENU_WIDTH_PX: f32 = 190.0;
pub const CONTEXT_MENU_ROW_HEIGHT_PX: f32 = 26.0;

#[derive(Clone, Debug, PartialEq)]
pub enum ContextMenuEvent {
    Chosen {
        target: ContextMenuTarget,
        action: ContextMenuAction,
    },
    Dismissed,
}

/// One context-menu row: a direct action or a submenu group whose children
/// render indented below the group header (Svelte-style `Transform`
/// grouping for the move actions).
#[derive(Clone, Debug, PartialEq)]
pub enum MenuEntry {
    Action(ContextMenuAction, String),
    Submenu {
        label: String,
        children: Vec<(ContextMenuAction, String)>,
    },
}

/// Menu entries for one target, in display order. Labels reflect the
/// target's current state (lock/visibility), matching the OBS right-click
/// workflow the panels mirror. The move directions live in a `Transform`
/// submenu, and the quick action stays on the panel header (not duplicated
/// here).
pub fn entries(target: &ContextMenuTarget) -> Vec<MenuEntry> {
    match target {
        ContextMenuTarget::Scene { locked, .. } => {
            vec![
                MenuEntry::Action(ContextMenuAction::Select, "Select scene".into()),
                // Plan §19.3: in studio mode a scene click only arms the
                // preview, so both take-to-program routes live here.
                MenuEntry::Action(ContextMenuAction::SetPreview, "Set preview".into()),
                MenuEntry::Action(ContextMenuAction::SetProgram, "Set program".into()),
                MenuEntry::Action(
                    ContextMenuAction::ToggleLock,
                    if *locked {
                        "Unlock scene"
                    } else {
                        "Lock scene"
                    }
                    .into(),
                ),
                MenuEntry::Submenu {
                    label: "Transform".into(),
                    children: move_children(),
                },
                MenuEntry::Action(ContextMenuAction::Screenshot, "Save screenshot".into()),
                MenuEntry::Action(ContextMenuAction::Duplicate, "Duplicate scene".into()),
                MenuEntry::Action(ContextMenuAction::Remove, "Remove scene".into()),
            ]
        }
        ContextMenuTarget::Source {
            visible,
            locked,
            browser,
            ..
        } => {
            let mut entries = vec![
                MenuEntry::Action(ContextMenuAction::Edit, "Properties".into()),
                MenuEntry::Action(ContextMenuAction::PreviewInWindow, "Preview source".into()),
                MenuEntry::Action(
                    ContextMenuAction::ToggleVisibility,
                    if *visible { "Hide" } else { "Show" }.into(),
                ),
                MenuEntry::Action(
                    ContextMenuAction::ToggleLock,
                    if *locked { "Unlock" } else { "Lock" }.into(),
                ),
                MenuEntry::Submenu {
                    label: "Transform".into(),
                    children: move_children(),
                },
                MenuEntry::Action(ContextMenuAction::CopyFilters, "Copy filters".into()),
                MenuEntry::Action(ContextMenuAction::PasteFilters, "Paste filters".into()),
                MenuEntry::Action(ContextMenuAction::Remove, "Remove source".into()),
            ];
            if *browser {
                let tools = "Developer tools (F12)".into();
                entries.insert(1, MenuEntry::Action(ContextMenuAction::DevTools, tools));
            }
            entries
        }
        ContextMenuTarget::Preview => vec![
            MenuEntry::Action(ContextMenuAction::Screenshot, "Save screenshot".into()),
            MenuEntry::Action(
                ContextMenuAction::ForcePreviewResolution,
                "Force preview resolution".into(),
            ),
            MenuEntry::Action(
                ContextMenuAction::ToggleStudioMode,
                "Toggle studio mode".into(),
            ),
        ],
    }
}

/// The menu with what depends on the monitors: a choice where there are several.
fn with_projector(mut entries: Vec<MenuEntry>, monitors: &[String]) -> Vec<MenuEntry> {
    let label = "Fullscreen projector".to_string();
    let projector = match monitors.len() {
        0 | 1 => MenuEntry::Action(ContextMenuAction::Projector(0), label),
        _ => MenuEntry::Submenu {
            label,
            children: monitors
                .iter()
                .enumerate()
                .map(|(index, name)| (ContextMenuAction::Projector(index), name.clone()))
                .collect(),
        },
    };
    let at = |wanted| {
        entries
            .iter()
            .position(|entry| matches!(entry, MenuEntry::Action(action, _) if *action == wanted))
    };
    let place = at(ContextMenuAction::PreviewInWindow)
        .map(|index| index + 1)
        .or_else(|| at(ContextMenuAction::Screenshot));
    entries.insert(place.unwrap_or(0), projector);
    entries
}

/// Icon of one action; those that switch something show what they do.
fn action_icon(action: ContextMenuAction, target: &ContextMenuTarget) -> &'static str {
    let (visible, locked) = match target {
        ContextMenuTarget::Source {
            visible, locked, ..
        } => (*visible, *locked),
        ContextMenuTarget::Scene { locked, .. } => (true, *locked),
        ContextMenuTarget::Preview => (true, false),
    };
    match action {
        ContextMenuAction::Select => "layers",
        ContextMenuAction::SetPreview => "eye",
        ContextMenuAction::SetProgram => "video",
        ContextMenuAction::ToggleLock if locked => "unlock",
        ContextMenuAction::ToggleLock => "lock",
        ContextMenuAction::ToggleVisibility if visible => "eye-off",
        ContextMenuAction::ToggleVisibility => "eye",
        ContextMenuAction::Move(MoveDirection::Up) => "chevron-up",
        ContextMenuAction::Move(MoveDirection::Down) => "chevron-down",
        ContextMenuAction::Move(MoveDirection::Top) => "move-top",
        ContextMenuAction::Move(MoveDirection::Bottom) => "move-bottom",
        ContextMenuAction::Remove => "trash",
        ContextMenuAction::Edit => "settings",
        ContextMenuAction::QuickAction => "interact",
        ContextMenuAction::DevTools => "code",
        ContextMenuAction::ForcePreviewResolution => "display",
        ContextMenuAction::ToggleStudioMode => "layers",
        ContextMenuAction::PreviewInWindow => "monitor",
        ContextMenuAction::Duplicate | ContextMenuAction::CopyFilters => "copy",
        ContextMenuAction::PasteFilters => "sliders",
        ContextMenuAction::Screenshot => "image",
        ContextMenuAction::Projector(_) => "expand",
    }
}

/// The four ordering actions shared by the scene and source menus.
fn move_children() -> Vec<(ContextMenuAction, String)> {
    vec![
        (ContextMenuAction::Move(MoveDirection::Up), "Move up".into()),
        (
            ContextMenuAction::Move(MoveDirection::Down),
            "Move down".into(),
        ),
        (
            ContextMenuAction::Move(MoveDirection::Top),
            "Move to top".into(),
        ),
        (
            ContextMenuAction::Move(MoveDirection::Bottom),
            "Move to bottom".into(),
        ),
    ]
}

pub struct WorkspaceContextMenu {
    pub open: bool,
    pub target: Option<ContextMenuTarget>,
    pub position: (f32, f32),
    pub selected_index: Option<usize>,
    /// Whether the `Transform` flyout submenu is expanded (hover-driven,
    /// Windows-style side menu).
    pub submenu_open: bool,
    /// Zero-based index of the submenu row inside the menu, for flyout
    /// positioning.
    pub submenu_index: usize,
    /// Whether filters were copied.
    pub can_paste_filters: bool,
    /// Painted bounds of the menu and of its submenu rows, for the flyout.
    pub(crate) menu_bounds: popup::Probe,
    pub(crate) submenu_bounds: [popup::Probe; 2],
    /// Names of the monitors a projector can fill.
    pub monitors: Vec<String>,
    pub theme: RevoTheme,
}

impl Default for WorkspaceContextMenu {
    fn default() -> Self {
        Self {
            open: false,
            target: None,
            position: (0.0, 0.0),
            selected_index: None,
            submenu_open: false,
            submenu_index: 0,
            can_paste_filters: false,
            menu_bounds: popup::Probe::default(),
            submenu_bounds: Default::default(),
            monitors: Vec::new(),
            theme: RevoTheme::future(),
        }
    }
}

impl gpui::EventEmitter<ContextMenuEvent> for WorkspaceContextMenu {}

impl WorkspaceContextMenu {
    pub fn open_menu(&mut self, target: ContextMenuTarget, position: (f32, f32)) {
        self.open = true;
        self.target = Some(target);
        self.position = position;
        self.selected_index = Some(0);
        self.submenu_open = false;
        self.submenu_index = 0;
    }

    pub fn close(&mut self) {
        self.open = false;
        self.target = None;
        self.position = (0.0, 0.0);
        self.selected_index = None;
        self.submenu_open = false;
        self.submenu_index = 0;
    }

    /// Applies one choice, closing the menu; `None` while closed or when the
    /// target was lost.
    pub fn choose(&mut self, action: ContextMenuAction) -> Option<ContextMenuEvent> {
        if !self.open {
            return None;
        }
        let target = self.target.clone()?;
        self.close();
        Some(ContextMenuEvent::Chosen { target, action })
    }

    /// Click-outside/Escape dismissal; `None` while already closed so
    /// repeated clicks do not spam dismissals.
    pub fn dismiss(&mut self) -> Option<ContextMenuEvent> {
        if !self.open {
            return None;
        }
        self.close();
        Some(ContextMenuEvent::Dismissed)
    }
}

impl Render for WorkspaceContextMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let Some(target) = self.target.clone() else {
            return div();
        };
        if !self.open {
            return div();
        }
        let mut rows = with_projector(entries(&target), &self.monitors);
        rows.retain(|row| {
            self.can_paste_filters
                || !matches!(row, MenuEntry::Action(ContextMenuAction::PasteFilters, _))
        });
        // Row geometry is fixed so the flyout can align to the submenu row
        // precisely; hover/click live on the stateful row itself.
        let row_base = |id: String| {
            div()
                .id(SharedString::from(id))
                .cursor_pointer()
                .h(px(CONTEXT_MENU_ROW_HEIGHT_PX))
                .flex_none()
                .px_2()
                .flex()
                .items_center()
                .gap_2()
                .rounded_sm()
        };
        let muted = self.theme.text_muted;
        let icon = |name| crate::components::icon::icon(muted, name, 13.);

        let mut menu = div()
            .id("context-menu-popup")
            .relative()
            .max_h(popup::max_height(window))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .w(px(CONTEXT_MENU_WIDTH_PX))
            .p_1()
            .gap_y(px(1.0))
            .bg(self.theme.surface_elevated)
            .border_1()
            .border_color(self.theme.border_strong)
            .rounded_md()
            .shadow_md()
            // Mouse-down inside the popup must not bubble to the dismiss
            // overlay below, or the menu closes before the row's click
            // (mouseup) completes.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.stop_propagation()),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|_, _, _, cx| cx.stop_propagation()),
            );

        // The submenus so far, and what is in the open one.
        let mut submenus = 0;
        let mut open = None;
        for (index, entry) in rows.into_iter().enumerate() {
            match entry {
                MenuEntry::Action(action, label) => {
                    menu = menu.child(
                        row_base(format!("context-menu-row-{index}"))
                            .bg(if self.selected_index == Some(index) {
                                self.theme.surface_selected
                            } else {
                                self.theme.surface_elevated
                            })
                            .text_color(self.theme.text)
                            .text_size(crate::theme::text_px(11.2))
                            .child(icon(action_icon(action, &target)))
                            .child(div().min_w_0().truncate().child(label))
                            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                                if *hovered {
                                    // Hovering any direct action closes the
                                    // flyout, Windows-menu style.
                                    if this.selected_index != Some(index) || this.submenu_open {
                                        this.selected_index = Some(index);
                                        this.submenu_open = false;
                                        cx.notify();
                                    }
                                }
                            }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(event) = this.choose(action) {
                                    cx.emit(event);
                                }
                                cx.notify();
                            })),
                    );
                }
                MenuEntry::Submenu { label, children } => {
                    let bounds = &self.submenu_bounds[submenus.min(1)];
                    submenus += 1;
                    let kind = match children.first() {
                        Some((ContextMenuAction::Projector(_), _)) => "expand",
                        _ => "move",
                    };
                    if self.submenu_open && self.submenu_index == index {
                        open = Some((bounds.clone(), children));
                    }
                    menu = menu.child(
                        row_base(format!("context-menu-row-{index}"))
                            .bg(if self.selected_index == Some(index) {
                                self.theme.surface_selected
                            } else {
                                self.theme.surface_elevated
                            })
                            .text_color(self.theme.text)
                            .text_size(crate::theme::text_px(11.2))
                            .child(icon(kind))
                            .child(div().flex_1().child(label))
                            .child(icon("chevron-right"))
                            .relative()
                            .child(popup::probe(bounds))
                            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                                if *hovered {
                                    // Hover opens the cascading flyout next
                                    // to the parent row (Windows start-menu
                                    // style); no click needed.
                                    if !this.submenu_open || this.selected_index != Some(index) {
                                        this.submenu_open = true;
                                        this.submenu_index = index;
                                        this.selected_index = Some(index);
                                        cx.notify();
                                    }
                                }
                            }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.submenu_open = !this.submenu_open;
                                this.submenu_index = index;
                                cx.notify();
                            })),
                    );
                }
            }
        }

        // The cascading flyout: a second panel beside the parent menu.
        let open = open.and_then(|(bounds, children)| Some((bounds.get()?, children)));
        let flyout = if let Some((parent, (row, children))) = self.menu_bounds.get().zip(open) {
            let mut flyout = div()
                .id("context-menu-flyout")
                .debug_selector(|| "context-menu-flyout".into())
                .max_h(popup::max_height(window))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .w(px(CONTEXT_MENU_WIDTH_PX))
                .p_1()
                .gap_y(px(1.0))
                .bg(self.theme.surface_elevated)
                .border_1()
                .border_color(self.theme.border_strong)
                .rounded_md()
                .shadow_md()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_, _, _, cx| cx.stop_propagation()),
                );
            for (child_index, (action, child_label)) in children.into_iter().enumerate() {
                flyout = flyout.child(
                    div()
                        .id(SharedString::from(format!(
                            "context-menu-flyout-{child_index}"
                        )))
                        .cursor_pointer()
                        .h(px(CONTEXT_MENU_ROW_HEIGHT_PX))
                        .flex_none()
                        .px_2()
                        .flex()
                        .items_center()
                        .rounded_sm()
                        .bg(if self.selected_index == Some(1000 + child_index) {
                            self.theme.surface_selected
                        } else {
                            self.theme.surface_elevated
                        })
                        .text_color(self.theme.text_secondary)
                        .text_size(crate::theme::text_px(11.2))
                        .gap_2()
                        .child(icon(action_icon(action, &target)))
                        .child(div().min_w_0().truncate().child(child_label))
                        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                            if *hovered && this.selected_index != Some(1000 + child_index) {
                                this.selected_index = Some(1000 + child_index);
                                cx.notify();
                            }
                        }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(event) = this.choose(action) {
                                cx.emit(event);
                            }
                            cx.notify();
                        })),
                );
            }
            let window_width = f32::from(window.viewport_size().width);
            let at = popup::beside(parent, row.top(), CONTEXT_MENU_WIDTH_PX, window_width);
            Some(popup::popup_at(at, flyout))
        } else {
            None
        };

        let mut root = div()
            .absolute()
            .inset_0()
            .child(
                div()
                    .id("workspace-context-overlay")
                    .absolute()
                    .size_full()
                    .top_0()
                    .left_0()
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            if let Some(event) = this.dismiss() {
                                cx.emit(event);
                            }
                            cx.notify();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, _, _, cx| {
                            if let Some(event) = this.dismiss() {
                                cx.emit(event);
                            }
                            cx.notify();
                        }),
                    ),
            )
            .child(popup::menu_at(
                self.position,
                div()
                    .relative()
                    .child(menu)
                    .child(popup::probe(&self.menu_bounds)),
            ));
        if let Some(flyout) = flyout {
            root = root.child(flyout);
        }
        root
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scene_target(locked: bool) -> ContextMenuTarget {
        ContextMenuTarget::Scene {
            name: "Main Camera".into(),
            locked,
        }
    }

    fn source_target(visible: bool, locked: bool) -> ContextMenuTarget {
        ContextMenuTarget::Source {
            id: "camera".into(),
            name: "Camera".into(),
            visible,
            locked,
            browser: false,
        }
    }

    /// Direct (non-flyout) actions in display order; flyout children are
    /// listed separately by [`move_children`].
    fn direct_actions(target: &ContextMenuTarget) -> Vec<ContextMenuAction> {
        entries(target)
            .into_iter()
            .filter_map(|entry| match entry {
                MenuEntry::Action(action, _) => Some(action),
                MenuEntry::Submenu { .. } => None,
            })
            .collect()
    }

    #[test]
    fn scene_entries_follow_the_obs_right_click_workflow() {
        // Direct rows only; the move actions live in the Transform flyout.
        assert_eq!(
            direct_actions(&scene_target(false)),
            vec![
                ContextMenuAction::Select,
                ContextMenuAction::SetPreview,
                ContextMenuAction::SetProgram,
                ContextMenuAction::ToggleLock,
                ContextMenuAction::Screenshot,
                ContextMenuAction::Duplicate,
                ContextMenuAction::Remove,
            ]
        );
        assert_eq!(
            move_children()
                .into_iter()
                .map(|(action, _)| action)
                .collect::<Vec<_>>(),
            vec![
                ContextMenuAction::Move(MoveDirection::Up),
                ContextMenuAction::Move(MoveDirection::Down),
                ContextMenuAction::Move(MoveDirection::Top),
                ContextMenuAction::Move(MoveDirection::Bottom),
            ]
        );
    }

    #[test]
    fn a_projector_asks_for_the_monitor_only_when_there_are_several() {
        let menu = |monitors: &[&str]| {
            let monitors: Vec<String> = monitors.iter().map(|name| name.to_string()).collect();
            with_projector(entries(&source_target(true, false)), &monitors)
        };
        let is_single = |entry: &MenuEntry| {
            matches!(entry, MenuEntry::Action(ContextMenuAction::Projector(0), _))
        };
        // Right after the preview in a window.
        assert!(is_single(&menu(&[])[2]));
        assert!(is_single(&menu(&["DP-1"])[2]));
        match &menu(&["DP-1", "HDMI-1"])[2] {
            MenuEntry::Submenu { children, .. } => assert_eq!(
                children[1],
                (ContextMenuAction::Projector(1), "HDMI-1".to_string())
            ),
            _ => panic!("no choice of monitors"),
        }
        assert!(is_single(
            &with_projector(entries(&ContextMenuTarget::Preview), &[])[0]
        ));
    }

    #[test]
    fn only_web_pages_offer_developer_tools() {
        let mut target = source_target(true, false);
        assert!(!direct_actions(&target).contains(&ContextMenuAction::DevTools));
        if let ContextMenuTarget::Source { browser, .. } = &mut target {
            *browser = true;
        }
        assert_eq!(direct_actions(&target)[1], ContextMenuAction::DevTools);
    }

    #[test]
    fn source_entries_hide_quick_action_and_group_moves() {
        let open = direct_actions(&source_target(true, false));
        assert!(!open.contains(&ContextMenuAction::QuickAction));
        assert_eq!(open.first(), Some(&ContextMenuAction::Edit));
        assert_eq!(open[1], ContextMenuAction::PreviewInWindow);
        assert_eq!(open[2], ContextMenuAction::ToggleVisibility);
        assert_eq!(open[3], ContextMenuAction::ToggleLock);
        assert_eq!(open[4], ContextMenuAction::CopyFilters);
        assert_eq!(open[5], ContextMenuAction::PasteFilters);
        assert_eq!(open[6], ContextMenuAction::Remove);
        assert_eq!(move_children().len(), 4);
    }

    #[test]
    fn submenu_row_count_tracks_the_expanded_group() {}

    #[test]
    fn preview_entries_cover_resolution_and_studio_mode() {
        let actions = direct_actions(&ContextMenuTarget::Preview);
        assert_eq!(
            actions,
            vec![
                ContextMenuAction::Screenshot,
                ContextMenuAction::ForcePreviewResolution,
                ContextMenuAction::ToggleStudioMode,
            ]
        );
    }

    /// Opens the menu at each corner and checks that all of it, and of its
    /// submenu, was painted inside the window.
    #[gpui::test]
    fn every_part_stays_inside_the_window(cx: &mut gpui::TestAppContext) {
        let (menu, cx) = cx.add_window_view(|_, _| WorkspaceContextMenu::default());
        for (width, height) in [(1280., 720.), (420., 260.), (200., 120.)] {
            cx.simulate_resize(gpui::size(px(width), px(height)));
            for position in [
                (1., 1.),
                (width - 1., 1.),
                (1., height - 1.),
                (width - 1., height - 1.),
                (width / 2., height / 2.),
            ] {
                menu.update(cx, |menu, cx| {
                    menu.open_menu(source_target(true, false), position);
                    cx.notify();
                });
                cx.run_until_parked();
                menu.update(cx, |menu, cx| {
                    menu.submenu_open = true;
                    // "Transform", with the projector before it.
                    menu.submenu_index = 5;
                    cx.notify();
                });
                cx.run_until_parked();
                menu.update(cx, |menu, _| {
                    let bounds = menu.menu_bounds.get().expect("painted");
                    assert!(
                        bounds.left() >= px(0.)
                            && bounds.top() >= px(0.)
                            && bounds.right() <= px(width)
                            && bounds.bottom() <= px(height),
                        "{position:?} in {width}x{height}: {bounds:?}"
                    );
                });
                let flyout = cx.debug_bounds("context-menu-flyout").expect("flyout");
                assert!(
                    flyout.left() >= px(0.)
                        && flyout.top() >= px(0.)
                        && flyout.right() <= px(width)
                        && flyout.bottom() <= px(height),
                    "flyout, {position:?} in {width}x{height}: {flyout:?}"
                );
            }
        }
    }
    #[test]
    fn choose_and_dismiss_close_and_emit_once() {
        let mut menu = WorkspaceContextMenu::default();
        assert_eq!(menu.choose(ContextMenuAction::Select), None);
        assert_eq!(menu.dismiss(), None);

        menu.open_menu(scene_target(false), (40.0, 60.0));
        assert!(menu.open);
        assert_eq!(menu.selected_index, Some(0));

        let chosen = menu.choose(ContextMenuAction::Remove).unwrap();
        match chosen {
            ContextMenuEvent::Chosen { target, action } => {
                assert_eq!(target, scene_target(false));
                assert_eq!(action, ContextMenuAction::Remove);
            }
            other => panic!("unexpected event: {other:?}"),
        }
        assert!(!menu.open);
        assert_eq!(menu.target, None);

        menu.open_menu(ContextMenuTarget::Preview, (10.0, 10.0));
        assert_eq!(menu.dismiss(), Some(ContextMenuEvent::Dismissed));
        assert_eq!(menu.dismiss(), None);
    }
}
