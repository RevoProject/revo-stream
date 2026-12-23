use super::*;
use gpui::{Entity, TestAppContext, VisualTestContext};
use revo_core::service::{PlacedSource, SourceSnapshotItem};

fn snapshot() -> BackendSnapshot {
    let item = |id: &str| SourceSnapshotItem {
        id: id.into(),
        name: id.to_uppercase(),
        source_type: "color_source_v3".into(),
        visible: true,
        audio_capable: false,
    };
    let placed = |id: &str, x, width, left| PlacedSource {
        id: id.into(),
        x,
        y: 100,
        width,
        height: 200,
        rotation: 0,
        base: (800, 400),
        crop: Crop {
            left,
            ..Crop::default()
        },
        anchor: (0, 0),
    };
    let mut settings = revo_core::settings::default_settings();
    settings.scene_resolution = Some("1920x1080".into());
    settings.ui_profile = Some(serde_json::json!({ "planner_undo_limit": "5" }));
    BackendSnapshot {
        selected_scene: Some("Scene".into()),
        source_items: vec![item("back"), item("front"), item("unsized")],
        source_transforms: vec![placed("back", 100, 400, 0), placed("front", 300, 400, 200)],
        locked_sources: Vec::new(),
        settings: Some(settings),
        ..BackendSnapshot::default()
    }
}

fn open(cx: &mut TestAppContext) -> (Entity<GraphicPlannerPanel>, &mut VisualTestContext) {
    let (planner, cx) = cx.add_window_view(|_, cx| {
        let mut planner = GraphicPlannerPanel::new(RevoTheme::future(), cx);
        planner.open(&snapshot());
        planner.select("back");
        // Tests of live preview turn it on themselves.
        planner.live = false;
        planner
    });
    cx.run_until_parked();
    (planner, cx)
}

fn rect(planner: &GraphicPlannerPanel, id: &str) -> ItemRect {
    planner.source(id).unwrap().rect
}

#[gpui::test]
fn shows_the_real_scene(cx: &mut TestAppContext) {
    let (planner, cx) = open(cx);
    planner.update(cx, |planner, _| {
        assert_eq!(planner.sources.len(), 3);
        assert_eq!(planner.canvas(), (1920, 1080));
        assert_eq!(planner.undo_limit, 5);
        // The cropped quarter is not part of the outline...
        assert_eq!(rect(planner, "front").width, 300.);
        assert!(!planner.source("unsized").unwrap().editable());
        assert_eq!(planner.select("missing"), None);
        // ...but of the size the backend is told.
        planner.select("front");
        planner.set_field(Field::Width, 600.);
        let PlannerEvent::Apply { items, previous } = planner.apply() else {
            panic!("apply");
        };
        assert_eq!((items.len(), items[0].width), (1, 800));
        assert_eq!(previous[0].width, 400);
    });
}

#[gpui::test]
fn dragging_moves_snaps_and_is_one_undo_step(cx: &mut TestAppContext) {
    let (planner, cx) = open(cx);
    let view = planner.update(cx, |planner, _| planner.view().expect("laid out"));
    let at = |x, y| view.to_screen((x, y));
    let none = gpui::Modifiers::default();
    let left = MouseButton::Left;
    cx.simulate_mouse_down(at(200., 200.), left, none);
    cx.simulate_mouse_move(at(160., 260.), Some(left), none);
    // Five pixels off the left edge of the canvas: snaps onto it.
    cx.simulate_mouse_move(at(105., 420.), Some(left), none);
    planner.update(cx, |planner, _| {
        assert_eq!(planner.guides.0, Some(0.));
    });
    cx.simulate_mouse_up(at(105., 420.), left, none);
    planner.update(cx, |planner, _| {
        assert_eq!(rect(planner, "back").x, 0.);
        assert_eq!(planner.changed_count(), 1);
        assert!(planner.guides.0.is_none() && planner.drag.is_none());
        assert!(planner.undo());
        assert_eq!(planner.changed_count(), 0);
        assert!(!planner.undo());
        assert!(planner.redo());
        assert_eq!(rect(planner, "back").x, 0.);
    });
    // Alt places it freely; a plain click changes nothing.
    let alt = gpui::Modifiers { alt: true, ..none };
    cx.simulate_mouse_down(at(100., 400.), left, none);
    cx.simulate_mouse_move(at(104., 560.), Some(left), alt);
    cx.simulate_mouse_up(at(104., 560.), left, alt);
    planner.update(cx, |planner, _| {
        let x = rect(planner, "back").x;
        assert!((x - 4.).abs() < 1., "{x}");
        let before = planner.undo.len();
        planner.begin_drag(at(100., 500.), false, false);
        planner.drag_to((100.5, 500.5), view.scale, false, false);
        assert!(!planner.end_drag());
        assert_eq!(planner.undo.len(), before);
    });
}

#[gpui::test]
fn handles_resize_and_rotate_and_escape_aborts(cx: &mut TestAppContext) {
    let (planner, cx) = open(cx);
    planner.update(cx, |planner, _| {
        let view = planner.view().unwrap();
        let corner = rect(planner, "back").handle_position((1, 1));
        planner.begin_drag(view.to_screen(corner), false, false);
        assert_eq!(planner.drag.unwrap().grab, Grab::Resize((1, 1)));
        planner.drag_to((corner.0 + 200., corner.1), view.scale, true, false);
        assert!(planner.end_drag());
        let resized = rect(planner, "back");
        assert!((resized.width / resized.height - 2.).abs() < 0.01);
        assert!((resized.width - 600.).abs() < 2.);

        let knob = view.rotate_handle(&resized);
        planner.begin_drag(view.to_screen(knob), false, false);
        assert_eq!(planner.drag.unwrap().grab, Grab::Rotate);
        let center = resized.center();
        planner.drag_to((center.0 + 300., center.1 + 6.), view.scale, false, false);
        assert_eq!(rect(planner, "back").rotation, 90.);
        planner.abort_drag();
        assert_eq!(rect(planner, "back"), resized);
    });
}

#[gpui::test]
fn keys_nudge_undo_and_edit_numbers(cx: &mut TestAppContext) {
    let (planner, cx) = open(cx);
    cx.simulate_keystrokes("right right shift-down");
    planner.update(cx, |planner, _| {
        assert_eq!(rect(planner, "back").x, 102.);
        assert_eq!(rect(planner, "back").y, 110.);
        assert_eq!(planner.undo.len(), 1, "a series of steps is one entry");
    });
    cx.simulate_keystrokes("ctrl-z");
    planner.update(cx, |planner, _| assert_eq!(planner.changed_count(), 0));
    // Typing replaces the value; Tab goes to the next field and applies it.
    planner.update(cx, |planner, cx| {
        planner.edit_field(Field::X);
        cx.notify();
    });
    cx.simulate_keystrokes("2 5 0 tab 4 enter");
    planner.update(cx, |planner, _| {
        assert_eq!(
            (rect(planner, "back").x, rect(planner, "back").y),
            (250., 4.)
        );
        assert!(planner.editing.is_none());
        planner.edit_field(Field::Width);
        planner.editing = Some((Field::Width, "-".into()));
        assert!(!planner.commit_field(), "no number, no change");
    });
    cx.simulate_keystrokes("tab");
    planner.update(cx, |planner, _| {
        assert_ne!(planner.selected_id.as_deref(), Some("back"));
    });
}

#[gpui::test]
fn the_undo_limit_holds(cx: &mut TestAppContext) {
    let (planner, cx) = open(cx);
    planner.update(cx, |planner, _| {
        for x in 1..=20 {
            planner.set_field(Field::X, x as f32);
        }
        assert_eq!(planner.undo.len(), 5);
        // A series that starts at the limit still costs one entry.
        planner.step(None, 1., 0.);
        planner.step(None, 1., 0.);
        assert_eq!(planner.undo.len(), 5);
        planner.undo();
        assert_eq!(rect(planner, "back").x, 20.);
    });
}

#[gpui::test]
fn arrangements_use_what_is_visible(cx: &mut TestAppContext) {
    let (planner, cx) = open(cx);
    planner.update(cx, |planner, _| {
        planner.arrange(Arrange::Fit);
        let fitted = rect(planner, "back");
        assert!((fitted.width - 1920.).abs() < 0.01 && (fitted.height - 960.).abs() < 0.01);
        planner.arrange(Arrange::Original);
        assert_eq!(rect(planner, "back").width, 800.);
        planner.arrange(Arrange::RotateRight);
        planner.arrange(Arrange::Left);
        planner.arrange(Arrange::Bottom);
        let (left, _, _, bottom) = rect(planner, "back").bounds();
        assert!(left.abs() < 0.01 && (bottom - 1080.).abs() < 0.01);
        planner.arrange(Arrange::Reset);
        assert_eq!(planner.changed_count(), 0);
    });
}

#[gpui::test]
fn locked_sources_stay_where_they_are(cx: &mut TestAppContext) {
    let (planner, cx) = open(cx);
    planner.update(cx, |planner, _| {
        let mut locked = snapshot();
        locked.locked_sources.push("back".into());
        planner.sync(&locked);
        assert!(!planner.arrange(Arrange::Fit));
        assert!(!planner.step(None, 1., 0.));
        let view = planner.view().unwrap();
        planner.begin_drag(view.to_screen((200., 200.)), false, false);
        assert!(planner.drag.is_none());
    });
}

#[gpui::test]
fn snapshots_update_everything_but_the_edits(cx: &mut TestAppContext) {
    let (planner, cx) = open(cx);
    planner.update(cx, |planner, _| {
        planner.set_field(Field::X, 7.);
        let mut next = snapshot();
        next.source_transforms[0].x = 500;
        next.source_transforms[1].x = 640;
        planner.sync(&next);
        assert_eq!(rect(planner, "back").x, 7.);
        assert_eq!(rect(planner, "front").x, 640.);
        assert_eq!(planner.changed_count(), 1);
        // A removed source takes its edits with it.
        next.source_items.remove(0);
        planner.sync(&next);
        assert_eq!(planner.changed_count(), 0);
        assert_ne!(planner.selected_id.as_deref(), Some("back"));
        next.selected_scene = Some("Other".into());
        planner.sync(&next);
        assert!(planner.undo.is_empty());
    });
}

#[gpui::test]
fn live_preview_is_on_unless_viewers_would_see_it(cx: &mut TestAppContext) {
    let (planner, cx) = open(cx);
    planner.update(cx, |planner, cx| {
        planner.open(&snapshot());
        assert!(planner.live);
        for (streaming, recording) in [(true, false), (false, true)] {
            planner.open(&BackendSnapshot {
                streaming,
                recording,
                ..snapshot()
            });
            assert!(!planner.live);
        }
        planner.open(&snapshot());
        planner.toggle_live(cx);
        planner.open(&snapshot());
        assert!(!planner.live, "the choice is kept");
    });
}

#[gpui::test]
fn closing_asks_first_and_restores_what_live_preview_changed(cx: &mut TestAppContext) {
    let (planner, cx) = open(cx);
    let mut events = cx.events(&planner);
    cx.simulate_keystrokes("right escape");
    planner.update(cx, |planner, _| assert!(planner.confirm_discard));
    cx.simulate_keystrokes("escape");
    planner.update(cx, |planner, cx| {
        assert!(!planner.confirm_discard);
        planner.toggle_live(cx);
    });
    assert!(matches!(
        events.try_recv(),
        Ok(PlannerEvent::Preview { items }) if items[0].x == 101
    ));
    cx.simulate_keystrokes("escape enter");
    assert!(matches!(
        events.try_recv(),
        Ok(PlannerEvent::Cancel { restore }) if restore.len() == 1 && restore[0].x == 100
    ));
}

#[gpui::test]
fn undoing_reaches_the_live_scene_and_saving_writes_only_changes(cx: &mut TestAppContext) {
    let (planner, cx) = open(cx);
    let mut events = cx.events(&planner);
    planner.update(cx, |planner, cx| planner.toggle_live(cx));
    cx.simulate_keystrokes("right ctrl-z");
    assert!(matches!(events.try_recv(), Ok(PlannerEvent::Preview { items }) if items[0].x == 101));
    assert!(matches!(events.try_recv(), Ok(PlannerEvent::Preview { items }) if items[0].x == 100));
    cx.simulate_keystrokes("left ctrl-s");
    assert!(matches!(
        events.try_recv(),
        Ok(PlannerEvent::Preview { .. })
    ));
    assert!(matches!(
        events.try_recv(),
        Ok(PlannerEvent::Apply { items, previous })
            if items.len() == 1 && items[0].x == 99 && previous[0].x == 100
    ));
}

#[gpui::test]
fn anchored_sources_are_drawn_and_saved_where_they_are(cx: &mut TestAppContext) {
    let (planner, cx) = open(cx);
    planner.update(cx, |planner, _| {
        let mut centered = snapshot();
        centered.source_transforms[0].anchor = (1, 1);
        centered.source_transforms[0].rotation = 90;
        planner.open(&centered);
        planner.select("back");
        let drawn = rect(planner, "back");
        assert!((drawn.center().0 - 100.).abs() < 0.01 && (drawn.center().1 - 100.).abs() < 0.01);
        planner.step(None, 5., 0.);
        let PlannerEvent::Apply { items, .. } = planner.apply() else {
            panic!("apply");
        };
        assert_eq!((items[0].x, items[0].y, items[0].rotation), (105, 100, 90));
        // Resizing moves the anchor along with the center.
        planner.set_field(Field::Width, 600.);
        let PlannerEvent::Apply { items, .. } = planner.apply() else {
            panic!("apply");
        };
        assert_eq!((items[0].x, items[0].y), (105, 200));
    });
}

#[gpui::test]
fn a_late_snapshot_does_not_replace_the_original(cx: &mut TestAppContext) {
    let (planner, cx) = open(cx);
    planner.update(cx, |planner, cx| {
        planner.toggle_live(cx);
        planner.set_field(Field::X, 400.);
        planner.undo();
        let mut late = snapshot();
        late.source_transforms[0].x = 400;
        planner.sync(&late);
        assert_eq!(rect(planner, "back").x, 100.);
        assert_eq!(planner.restore_items()[0].x, 100);
    });
}

#[gpui::test]
fn alt_on_a_handle_crops_and_is_one_undo_step(cx: &mut TestAppContext) {
    let (planner, cx) = open(cx);
    let view = planner.update(cx, |planner, _| planner.view().expect("laid out"));
    let none = gpui::Modifiers::default();
    let alt = gpui::Modifiers { alt: true, ..none };
    let left = MouseButton::Left;
    // 400×200 on the canvas is half of the source's size.
    let side = view.to_screen((500., 200.));
    let to = view.to_screen((433., 215.));
    cx.simulate_mouse_down(side, left, alt);
    cx.simulate_mouse_move(
        to,
        Some(left),
        gpui::Modifiers {
            control: true,
            ..alt
        },
    );
    planner.update(cx, |planner, _| assert!(planner.crops()));
    cx.simulate_mouse_up(to, left, none);
    planner.update(cx, |planner, _| {
        let source = planner.source("back").unwrap();
        let crop = source.crop;
        assert!((crop.right - 134).abs() <= 2, "{crop:?}");
        assert_eq!((crop.left, crop.top, crop.bottom), (0, 0, 0));
        assert_eq!((source.rect.x, source.rect.height), (100., 200.));
        assert!((source.uncropped().width - 400.).abs() < 0.01);
        let PlannerEvent::Apply { items, previous } = planner.apply() else {
            panic!("apply");
        };
        // The scale stays, only the crop changes.
        assert_eq!(
            (items[0].x, items[0].width, items[0].crop),
            (100, 400, crop)
        );
        assert_eq!(previous[0].crop, Crop::default());
        assert!(planner.undo() && !planner.undo());
        assert_eq!(planner.changed_count(), 0);
        assert!(planner.redo());
        assert!(planner.arrange(Arrange::Uncrop));
        assert_eq!(planner.changed_count(), 0);
        // Aborting brings back both.
        planner.cropping = true;
        planner.begin_drag(side, false, false);
        planner.drag_to((400., 200.), view.scale, true, false);
        assert_ne!(planner.source("back").unwrap().crop, Crop::default());
        planner.abort_drag();
        assert_eq!(planner.changed_count(), 0);
    });
}

#[gpui::test]
fn crops_can_be_typed_and_survive_snapshots(cx: &mut TestAppContext) {
    let (planner, cx) = open(cx);
    planner.update(cx, |planner, _| {
        assert!(planner.set_field(Field::CropLeft, 80.));
        let edited = rect(planner, "back");
        assert_eq!((edited.x, edited.width), (140., 360.));
        assert_eq!(planner.field_value(Field::CropLeft), Some(80.));
        planner.sync(&snapshot());
        assert_eq!(planner.source("back").unwrap().crop.left, 80);
        planner.set_field(Field::CropTop, -5.);
        assert_eq!(planner.field_value(Field::CropTop), Some(0.));
        planner.set_field(Field::CropBottom, 5000.);
        assert!(rect(planner, "back").height >= 1.);
        planner.arrange(Arrange::Reset);
        assert_eq!(planner.changed_count(), 0);
    });
}
