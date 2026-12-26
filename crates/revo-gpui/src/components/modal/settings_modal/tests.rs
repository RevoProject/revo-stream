use super::*;
use gpui::TestAppContext;

#[gpui::test]
fn settings_modal_field_keystrokes_update_draft(cx: &mut TestAppContext) {
    let (entity, cx) = cx.add_window_view(|window, cx| {
        let _ = window;
        SettingsModal::new(
            revo_core::settings::default_settings(),
            RevoTheme::future(),
            cx,
        )
    });
    // Focus the field exactly the way the field_row click handler does.
    cx.update(|window, cx| {
        entity.update(cx, |modal, cx| {
            modal.focused_field = Some(TextField::StreamUrl);
            modal.field_focus.focus(window);
            cx.notify();
        });
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        entity.update(cx, |modal, cx| {
            let _ = cx;
            assert!(
                modal.field_focus.is_focused(window),
                "field focus should be set on the window"
            );
        });
    });
    cx.simulate_keystrokes("a b c");
    cx.run_until_parked();
    entity.update(cx, |modal, cx| {
        assert_eq!(
            modal.draft.settings().stream_url,
            "abc",
            "typed text should reach the draft"
        );
        cx.notify();
    });
}

#[gpui::test]
fn cancelling_asks_before_dropping_edits(cx: &mut TestAppContext) {
    let (entity, cx) = cx.add_window_view(|_, cx| {
        SettingsModal::new(
            revo_core::settings::default_settings(),
            RevoTheme::future(),
            cx,
        )
    });
    let mut events = cx.events(&entity);
    cx.update(|window, cx| {
        entity.update(cx, |modal, cx| {
            modal
                .draft
                .set_field_text(TextField::StreamUrl, "rtmp://host/app".into());
            modal.focused_field = Some(TextField::StreamUrl);
            modal.field_focus.focus(window);
            cx.notify();
        });
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("escape");
    entity.update(cx, |modal, _| assert!(modal.discard_confirm));
    // Nothing typed under the prompt reaches the form, and Escape returns.
    cx.simulate_keystrokes("x escape");
    entity.update(cx, |modal, _| {
        assert!(!modal.discard_confirm);
        assert_eq!(modal.draft.settings().stream_url, "rtmp://host/app");
    });
    assert!(events.try_recv().is_err(), "nothing was closed");
    entity.update(cx, |modal, cx| {
        modal.request_cancel(cx);
        modal.discard_edits(cx);
        assert!(!modal.draft.is_dirty());
    });
    assert!(matches!(events.try_recv(), Ok(SettingsEvent::Cancelled)));
    // A clean draft closes without asking.
    entity.update(cx, |modal, cx| modal.request_cancel(cx));
    assert!(matches!(events.try_recv(), Ok(SettingsEvent::Cancelled)));
}

#[gpui::test]
fn run_transfer_with_typed_path_emits_without_dialog(cx: &mut TestAppContext) {
    // Plan §3.1: a typed path transfers directly; the native dialog is
    // only the fallback, and the events are the workspace's existing
    // BackendCommand bridge.
    let (entity, cx) = cx.add_window_view(|window, cx| {
        let _ = window;
        SettingsModal::new(
            revo_core::settings::default_settings(),
            RevoTheme::future(),
            cx,
        )
    });
    let mut events = cx.events(&entity);
    entity.update(cx, |modal, cx| {
        modal.draft.import_export_path = "/tmp/coll.json".into();
        modal.run_transfer(TransferIntent::ExportRevo, cx);
    });
    cx.run_until_parked();
    let first = events.try_recv().expect("transfer event emitted");
    assert_eq!(
        first,
        SettingsEvent::ExportRevoSceneCollection {
            path: "/tmp/coll.json".into()
        }
    );
}

#[gpui::test]
fn dropdown_targets_write_profile_and_typed_fields(cx: &mut TestAppContext) {
    let (entity, cx) = cx.add_window_view(|window, cx| {
        let _ = window;
        SettingsModal::new(
            revo_core::settings::default_settings(),
            RevoTheme::future(),
            cx,
        )
    });
    entity.update(cx, |modal, _| {
        modal.write_target(
            DropdownTarget::Profile("record_video_encoder"),
            "h264_nvenc".into(),
        );
        modal.write_target(
            DropdownTarget::Text(TextField::SceneResolution),
            "1280x720".into(),
        );
        assert_eq!(
            modal.draft.profile_value("record_video_encoder"),
            "h264_nvenc"
        );
        assert_eq!(
            modal.draft.field_text(TextField::SceneResolution),
            "1280x720"
        );
        assert_eq!(
            modal.target_value(DropdownTarget::Profile("record_video_encoder")),
            "h264_nvenc"
        );
    });
}

#[gpui::test]
fn catalog_options_map_engine_pairs(cx: &mut TestAppContext) {
    let (entity, cx) = cx.add_window_view(|window, cx| {
        let _ = window;
        SettingsModal::new(
            revo_core::settings::default_settings(),
            RevoTheme::future(),
            cx,
        )
    });
    // Without a catalog the picker yields nothing and rows fall back.
    entity.update(cx, |modal, _| {
        assert!(modal
            .catalog_options(|options| &options.recording_video_encoders)
            .is_empty());
    });
    entity.update(cx, |modal, cx| {
        modal.set_select_options(
            Some(revo_core::service::SnapshotSelectOptions {
                recording_video_encoders: vec![revo_core::service::SnapshotOption {
                    value: "x264".into(),
                    label: "x264 (very fast)".into(),
                }],
                ..Default::default()
            }),
            cx,
        );
        assert_eq!(
            modal.catalog_options(|options| &options.recording_video_encoders),
            vec![("x264".to_string(), "x264 (very fast)".to_string())]
        );
    });
}

#[gpui::test]
fn settings_modal_edits_at_the_caret_after_navigation(cx: &mut TestAppContext) {
    let (entity, cx) = cx.add_window_view(|window, cx| {
        let _ = window;
        SettingsModal::new(
            revo_core::settings::default_settings(),
            RevoTheme::future(),
            cx,
        )
    });
    cx.update(|window, cx| {
        entity.update(cx, |modal, cx| {
            modal.focused_field = Some(TextField::StreamUrl);
            modal.field_focus.focus(window);
            cx.notify();
        });
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("a b c");
    cx.simulate_keystrokes("left left");
    cx.simulate_keystrokes("x");
    cx.run_until_parked();
    entity.update(cx, |modal, _| {
        assert_eq!(
            modal.draft.settings().stream_url,
            "axbc",
            "navigation then insert must edit inside the value, not append"
        );
    });
}

#[gpui::test]
fn settings_modal_tab_cycles_text_fields(cx: &mut TestAppContext) {
    let (entity, cx) = cx.add_window_view(|window, cx| {
        let _ = window;
        SettingsModal::new(
            revo_core::settings::default_settings(),
            RevoTheme::future(),
            cx,
        )
    });
    // Broadcast is the densest two-field section; switching sections
    // rebuilds the visible Tab order on the next frame.
    entity.update(cx, |modal, cx| {
        modal.draft.select_section(SettingsSection::Broadcast);
        cx.notify();
    });
    cx.run_until_parked();

    // First render focuses the form, so Tab enters at the first field.
    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    entity.update(cx, |modal, _| {
        assert_eq!(
            modal.field_order,
            vec![TextField::StreamUrl, TextField::StreamKey],
            "only the fields of the active section join the Tab order"
        );
        assert_eq!(modal.focused_field, Some(TextField::StreamUrl));
    });

    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    entity.update(cx, |modal, _| {
        assert_eq!(modal.focused_field, Some(TextField::StreamKey));
    });

    // Shift+Tab walks backward and wraps from the first field to the last.
    cx.simulate_keystrokes("shift-tab");
    cx.run_until_parked();
    entity.update(cx, |modal, _| {
        assert_eq!(modal.focused_field, Some(TextField::StreamUrl));
    });
    cx.simulate_keystrokes("shift-tab");
    cx.run_until_parked();
    entity.update(cx, |modal, _| {
        assert_eq!(modal.focused_field, Some(TextField::StreamKey));
    });
}

#[gpui::test]
fn settings_modal_shift_selection_replaces_range(cx: &mut TestAppContext) {
    let (entity, cx) = cx.add_window_view(|window, cx| {
        let _ = window;
        SettingsModal::new(
            revo_core::settings::default_settings(),
            RevoTheme::future(),
            cx,
        )
    });
    cx.update(|window, cx| {
        entity.update(cx, |modal, cx| {
            modal.focused_field = Some(TextField::StreamUrl);
            modal.field_focus.focus(window);
            cx.notify();
        });
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("a b c d");
    cx.simulate_keystrokes("home");
    cx.simulate_keystrokes("shift-right shift-right");
    cx.simulate_keystrokes("z");
    cx.run_until_parked();
    entity.update(cx, |modal, _| {
        assert_eq!(
            modal.draft.settings().stream_url,
            "zcd",
            "typing over a selection must replace the selected range"
        );
    });
}

#[gpui::test]
fn shortcut_capture_writes_into_the_settings_draft(cx: &mut TestAppContext) {
    // Plan §9: the capture dialog is nested in Settings and its Accept
    // lands in the draft, so the normal Save pipeline persists it.
    let (entity, cx) = cx.add_window_view(|window, cx| {
        let _ = window;
        SettingsModal::new(
            revo_core::settings::default_settings(),
            RevoTheme::future(),
            cx,
        )
    });
    cx.update(|_, cx| {
        entity.update(cx, |modal, cx| {
            modal.draft.select_section(SettingsSection::Shortcuts);
            modal.open_shortcut_capture("shortcut_start_stream", cx);
            assert!(modal.shortcut_modal.is_some(), "capture dialog opened");
        });
    });
    cx.run_until_parked();

    let capture = entity.update(cx, |modal, _| {
        modal.shortcut_modal.clone().expect("capture dialog entity")
    });
    capture.update(cx, |modal, cx| {
        assert_eq!(
            modal.apply_keystroke(&gpui::Keystroke {
                modifiers: gpui::Modifiers {
                    control: true,
                    shift: true,
                    ..Default::default()
                },
                key: "s".into(),
                key_char: Some("s".into()),
            }),
            crate::components::modal::shortcut_capture_modal::CaptureStep::Captured
        );
        assert!(modal.accept(cx));
    });
    cx.run_until_parked();

    entity.update(cx, |modal, _| {
        assert!(
            modal.shortcut_modal.is_none(),
            "accept closes the capture dialog"
        );
        assert_eq!(
            modal.draft.profile_value("shortcut_start_stream"),
            "Ctrl+Shift+S"
        );
        assert!(modal.draft.is_dirty(), "accepted shortcut awaits Save");
    });
}

fn font_size_dropdown(active: usize) -> DropdownState {
    DropdownState {
        target: DropdownTarget::Profile("a11y_font_size"),
        x: 0.,
        y: 0.,
        options: FONT_SIZES
            .iter()
            .map(|value| (value.to_string(), value.to_string()))
            .collect(),
        active,
        scroll: ScrollHandle::new(),
    }
}

#[test]
fn dropdown_active_wraps_at_both_ends() {
    let mut state = font_size_dropdown(0);
    state.move_active(-1);
    assert_eq!(state.active, FONT_SIZES.len() - 1);
    state.move_active(1);
    assert_eq!(state.active, 0);
    assert_eq!(state.active_value().as_deref(), Some("Small"));
}

#[gpui::test]
fn dropdown_arrows_and_enter_pick_a_value(cx: &mut TestAppContext) {
    // Plan §13.3: arrows move the highlight from the stored value, Enter
    // writes it, and the popup closes.
    let (entity, cx) = cx.add_window_view(|window, cx| {
        let _ = window;
        SettingsModal::new(
            revo_core::settings::default_settings(),
            RevoTheme::future(),
            cx,
        )
    });
    cx.update(|window, cx| {
        entity.update(cx, |modal, cx| {
            modal
                .draft
                .set_profile_value("a11y_font_size", "Default".into());
            // Rebase so "not dirty" means the popup changed nothing.
            let _ = modal.draft.commit();
            // "Default" is the second option; Down previews "Large".
            modal.open_dropdown = Some(font_size_dropdown(1));
            modal.field_focus.focus(window);
            cx.notify();
        });
    });
    cx.run_until_parked();

    cx.simulate_keystrokes("down");
    cx.run_until_parked();
    entity.update(cx, |modal, _| {
        assert_eq!(modal.open_dropdown.as_ref().map(|s| s.active), Some(2));
        assert_eq!(
            modal.draft.profile_value("a11y_font_size"),
            "Default",
            "moving the highlight must not write the draft"
        );
    });

    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    entity.update(cx, |modal, _| {
        assert!(modal.open_dropdown.is_none(), "Enter closes the popup");
        assert_eq!(modal.draft.profile_value("a11y_font_size"), "Large");
        assert!(modal.draft.is_dirty(), "the picked value awaits Save");
    });
}

#[gpui::test]
fn dropdown_escape_closes_without_changing_the_value(cx: &mut TestAppContext) {
    let (entity, cx) = cx.add_window_view(|window, cx| {
        let _ = window;
        SettingsModal::new(
            revo_core::settings::default_settings(),
            RevoTheme::future(),
            cx,
        )
    });
    cx.update(|window, cx| {
        entity.update(cx, |modal, cx| {
            modal
                .draft
                .set_profile_value("a11y_font_size", "Default".into());
            // Rebase so dirty tracking ignores the test setup write.
            let _ = modal.draft.commit();
            modal.open_dropdown = Some(font_size_dropdown(1));
            modal.field_focus.focus(window);
            cx.notify();
        });
    });
    cx.run_until_parked();

    cx.simulate_keystrokes("up up escape");
    cx.run_until_parked();
    entity.update(cx, |modal, _| {
        assert!(modal.open_dropdown.is_none(), "Escape closes the popup");
        assert_eq!(
            modal.draft.profile_value("a11y_font_size"),
            "Default",
            "Escape keeps the stored selection"
        );
        assert!(!modal.draft.is_dirty());
    });
}

#[gpui::test]
fn search_finds_rows_of_every_section_and_escape_ends_it(cx: &mut TestAppContext) {
    let (entity, cx) = cx.add_window_view(|_, cx| {
        SettingsModal::new(
            revo_core::settings::default_settings(),
            RevoTheme::future(),
            cx,
        )
    });
    let mut events = cx.events(&entity);
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-f b i t r a t e space k b p s");
    cx.run_until_parked();
    entity.update(cx, |modal, _| {
        assert_eq!(modal.draft.search, "bitrate kbps");
        // One streaming and two recording fields, each once.
        assert_eq!(
            modal.field_order,
            vec![
                TextField::ProfileKey("streaming_bitrate"),
                TextField::ProfileKey("record_custom_video_bitrate"),
                TextField::ProfileKey("record_custom_audio_bitrate"),
            ]
        );
        assert!(!modal.draft.is_dirty(), "searching is no edit");
    });
    // Results are edited in place.
    cx.simulate_keystrokes("tab 5");
    cx.run_until_parked();
    entity.update(cx, |modal, _| {
        assert!(modal
            .draft
            .profile_value("streaming_bitrate")
            .ends_with('5'));
    });
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    entity.update(cx, |modal, _| {
        assert!(modal.draft.search.is_empty() && !modal.discard_confirm);
    });
    assert!(events.try_recv().is_err());
}

#[gpui::test]
fn every_section_renders_and_the_keyboard_reaches_it(cx: &mut TestAppContext) {
    let (entity, cx) = cx.add_window_view(|_, cx| {
        SettingsModal::new(
            revo_core::settings::default_settings(),
            RevoTheme::classic(),
            cx,
        )
    });
    for (section, _, _) in SECTION_LABELS {
        cx.run_until_parked();
        entity.update(cx, |modal, _| {
            assert_eq!(modal.draft.active_section, section)
        });
        cx.simulate_keystrokes("ctrl-tab");
    }
    entity.update(cx, |modal, _| {
        assert_eq!(modal.draft.active_section, SettingsSection::General);
    });
}

#[gpui::test]
fn only_valid_changes_are_saved(cx: &mut TestAppContext) {
    let folder = std::env::temp_dir().join(format!("revo-save-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("file"), "").unwrap();
    let file = |name: &str| folder.join(name).to_string_lossy().into_owned();
    let (entity, cx) = cx.add_window_view(|_, cx| {
        let mut settings = revo_core::settings::default_settings();
        settings.record_path = file("clip.mkv");
        SettingsModal::new(settings, RevoTheme::future(), cx)
    });
    let mut events = cx.events(&entity);
    let url = |cx: &mut gpui::VisualTestContext, text: &str| {
        entity.update(cx, |modal, _| {
            modal
                .draft
                .set_field_text(TextField::StreamUrl, text.into());
        });
        cx.simulate_keystrokes("ctrl-s");
    };
    cx.simulate_keystrokes("ctrl-s");
    url(cx, "ftp://host");
    assert!(events.try_recv().is_err());
    url(cx, "rtmp://host/app");
    assert!(matches!(events.try_recv(), Ok(SettingsEvent::Saved(_))));

    // A path that cannot be used is asked for again, and shown.
    let path = |cx: &mut gpui::VisualTestContext, path: String| {
        entity.update(cx, |modal, _| {
            modal.draft.set_field_text(TextField::RecordPath, path);
        });
        cx.simulate_keystrokes("ctrl-s");
    };
    path(cx, file("file/clip.mkv"));
    assert!(events.try_recv().is_err());
    entity.update(cx, |modal, _| {
        assert_eq!(modal.draft.active_section, SettingsSection::Output);
        assert_eq!(modal.draft.output_tab, OutputTab::Recording);
        assert_eq!(modal.focused_field, Some(TextField::RecordPath));
        assert!(modal.draft.field_issue(TextField::RecordPath).is_some());
    });
    path(cx, file("new/clip.mkv"));
    assert!(matches!(events.try_recv(), Ok(SettingsEvent::Saved(_))));
    assert!(folder.join("new").is_dir());
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn the_service_is_told_by_its_address() {
    for (name, url) in BROADCAST_SERVICES {
        assert_eq!(service_of(url), name);
    }
    assert_eq!(
        service_of("rtmp://waw02.contribute.live-video.net/app"),
        "Custom"
    );
    assert_eq!(service_of("rtmps://a.rtmps.youtube.com/live2"), "YouTube");
    assert_eq!(service_of("rtmp://nottwitch.tv/live"), "Custom");
}
