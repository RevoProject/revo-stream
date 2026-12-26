use super::*;
use crate::services::MockBackendRuntime;
use gpui::TestAppContext;
use revo_core::service::{BackendService, PlacedSource, SourceSnapshotItem};

#[cfg(feature = "obs-backend")]
#[test]
fn studio_column_frames_reserve_room_for_their_caption() {
    // A short, wide column is height-limited, so the reserve is what keeps
    // the frame from filling the band and pushing its caption away.
    let container = std::rc::Rc::new(std::cell::Cell::new(Some(gpui::size(
        gpui::px(960.),
        gpui::px(400.),
    ))));
    let (width, height) =
        Workspace::aspect_frame_size(&container, 16. / 9., (0., PREVIEW_COLUMN_LABEL_RESERVE_PX))
            .expect("measured frame");
    assert!((f32::from(height) - 380.).abs() < 0.5);
    assert!((f32::from(width) - 380. * 16. / 9.).abs() < 0.5);

    // Without a reserve the same column fills its full height.
    let (width, height) =
        Workspace::aspect_frame_size(&container, 16. / 9., (0., 0.)).expect("measured frame");
    assert_eq!(f32::from(height), 400.);
    assert!((f32::from(width) - 400. * 16. / 9.).abs() < 0.5);
}

#[test]
fn studio_transition_events_map_to_typed_commands() {
    // Plan §19.2: the armed scene travels with the event, so the router
    // needs no extra context.
    let mut state = WorkspaceState::default();
    assert_eq!(
        state.route(ComponentEvent::StudioCut {
            scene: "Preview".into()
        }),
        Some(BackendCommand::StudioCut {
            scene: "Preview".into()
        })
    );
    assert_eq!(
        state.route(ComponentEvent::StudioFade {
            scene: "Preview".into(),
            duration_ms: 300,
        }),
        Some(BackendCommand::StudioFade {
            scene: "Preview".into(),
            duration_ms: 300,
        })
    );
    assert_eq!(
        state.route(ComponentEvent::StudioTransition {
            scene: "Preview".into(),
            duration_ms: 450,
        }),
        Some(BackendCommand::StudioTransition {
            scene: "Preview".into(),
            duration_ms: 450,
        })
    );
}

#[cfg(feature = "obs-backend")]
#[test]
fn the_frame_keeps_its_shape_beside_the_padding() {
    let container = MeasuredContainer::default();
    container.set(Some(gpui::size(px(848.), px(900.))));
    let (width, height) =
        Workspace::aspect_frame_size(&container, 16. / 9., (48., 4.)).expect("measured frame");
    assert_eq!(f32::from(width), 800.);
    assert!((f32::from(height) - 450.).abs() < 0.01);
}

#[test]
fn layout_breakpoints_are_classified_at_contract_boundaries() {
    assert_eq!(LayoutMode::for_width(1199.9), LayoutMode::Medium);
    assert_eq!(LayoutMode::for_width(1200.0), LayoutMode::Wide);
    assert_eq!(LayoutMode::for_width(799.9), LayoutMode::Compact);
    assert_eq!(LayoutMode::for_width(800.0), LayoutMode::Medium);
}

#[test]
fn lower_panels_grow_with_the_window_until_a_height_is_chosen() {
    let wide = |chosen, height| LayoutMode::Wide.band_height(chosen, height);
    assert_eq!(wide(None, 600.), 240.);
    assert_eq!(wide(None, 1300.), 1300. * 0.2);
    assert_eq!(wide(None, 2160.), 360.);
    assert_eq!(wide(Some(150.), 2160.), 150.);
    assert!(LayoutMode::Medium.band_height(None, 720.) > wide(None, 720.));
}

#[test]
fn modal_events_open_typed_workspace_state_and_close_cleanly() {
    let mut state = WorkspaceState::default();
    state.route(ComponentEvent::EditSource("camera".into()));
    assert_eq!(
        state.active_modal,
        ActiveModal::SourceEditor("camera".into())
    );

    state.route(ComponentEvent::QuickSourceAction {
        id: "title".into(),
        action: QuickSourceAction::EditText,
    });
    assert_eq!(
        state.active_modal,
        ActiveModal::QuickAction {
            source_id: "title".into(),
            action: QuickSourceAction::EditText,
        }
    );
    state.close_modal();
    assert_eq!(state.active_modal, ActiveModal::None);
}

#[test]
fn lifecycle_events_cross_only_the_typed_backend_boundary() {
    let mut state = WorkspaceState::default();
    assert_eq!(
        state.route(ComponentEvent::StartStreaming),
        Some(BackendCommand::StartStreaming)
    );
    assert_eq!(state.last_command, Some(BackendCommand::StartStreaming));
    assert_eq!(state.active_modal, ActiveModal::None);

    assert_eq!(
        state.route(ComponentEvent::SetStudioMode(true)),
        Some(BackendCommand::SetStudioMode(true))
    );
    assert_eq!(
        state.last_command,
        Some(BackendCommand::SetStudioMode(true))
    );
}

#[test]
fn auxiliary_window_events_set_requested_window_without_backend_commands() {
    let mut state = WorkspaceState::default();
    state.route(ComponentEvent::OpenPreviewWindow);
    assert_eq!(
        state.requested_window.take(),
        Some(AuxiliaryWindowKind::Preview { source_id: None })
    );
    assert_eq!(state.requested_window.take(), None);
    assert_eq!(state.last_command, None);

    state.route(ComponentEvent::OpenDebugConsoleWindow);
    assert_eq!(
        state.requested_window.take(),
        Some(AuxiliaryWindowKind::DebugConsole)
    );

    assert_eq!(state.active_modal, ActiveModal::None);
}

#[test]
fn right_click_requests_open_the_context_menu_without_backend_commands() {
    let mut state = WorkspaceState::default();
    let target = ContextMenuTarget::Scene {
        name: "Main Camera".into(),
        locked: false,
    };
    state.route(ComponentEvent::OpenContextMenu {
        target: target.clone(),
        position: (40.0, 60.0),
    });
    assert_eq!(state.requested_menu.take(), Some((target, (40.0, 60.0))));
    assert_eq!(state.requested_menu.take(), None);
    assert_eq!(state.last_command, None);
}

#[test]
fn context_menu_scene_actions_route_into_typed_backend_commands() {
    let mut state = WorkspaceState::default();
    assert_eq!(
        state.route(ComponentEvent::SetSceneLock {
            name: "Main Camera".into(),
            locked: true,
        }),
        Some(BackendCommand::SetSceneLock {
            name: "Main Camera".into(),
            locked: true,
        })
    );
    assert_eq!(
        state.route(ComponentEvent::RemoveScene("Be Right Back".into())),
        Some(BackendCommand::RemoveScene("Be Right Back".into()))
    );
    assert_eq!(
        state.route(ComponentEvent::RemoveSource("camera".into())),
        Some(BackendCommand::RemoveSource("camera".into()))
    );
    assert_eq!(
        state.last_command,
        Some(BackendCommand::RemoveSource("camera".into()))
    );
}

#[test]
fn mock_service_executes_scene_lock_removal_and_source_removal() {
    let service = BackendService::new(4, MockBackendRuntime::default).unwrap();
    service
        .execute(BackendCommand::SetSceneLock {
            name: "Main Camera".into(),
            locked: true,
        })
        .unwrap();
    let snapshot = service.snapshot().unwrap();
    assert!(snapshot.locked_scenes.contains(&"Main Camera".into()));

    service
        .execute(BackendCommand::RemoveSource("camera".into()))
        .unwrap();
    service
        .execute(BackendCommand::RemoveScene("Starting Soon".into()))
        .unwrap();
    let snapshot = service.snapshot().unwrap();
    assert!(!snapshot.sources.contains(&"camera".into()));
    assert!(!snapshot.visible_sources.contains(&"camera".into()));
    assert_eq!(
        snapshot
            .scenes
            .iter()
            .position(|scene| scene == "Starting Soon"),
        None
    );
    // Removing the selected scene falls back to the first remaining one.
    service
        .execute(BackendCommand::RemoveScene("Main Camera".into()))
        .unwrap();
    let snapshot = service.snapshot().unwrap();
    assert_eq!(snapshot.selected_scene.as_deref(), Some("Be Right Back"));
    service.shutdown().unwrap();
}

#[test]
fn mock_service_creates_scenes_and_sources() {
    let service = BackendService::new(4, MockBackendRuntime::default).unwrap();
    service
        .execute(BackendCommand::AddScene("Interview".into()))
        .unwrap();
    let snapshot = service.snapshot().unwrap();
    assert!(snapshot.scenes.contains(&"Interview".into()));
    // Creating a scene switches to it, mirroring obs create_scene.
    assert_eq!(snapshot.selected_scene.as_deref(), Some("Interview"));

    service
        .execute(BackendCommand::AddSource {
            name: "Alerts overlay".into(),
            source_type: "browser_source".into(),
            params: Default::default(),
        })
        .unwrap();
    service
        .execute(BackendCommand::AddSource {
            name: "Alerts overlay".into(),
            source_type: "browser_source".into(),
            params: Default::default(),
        })
        .unwrap();
    let snapshot = service.snapshot().unwrap();
    let created: Vec<&revo_core::service::SourceSnapshotItem> = snapshot
        .source_items
        .iter()
        .filter(|source| source.name == "Alerts overlay")
        .collect();
    assert_eq!(created.len(), 2);
    assert_eq!(created[0].id, "alerts-overlay");
    assert_eq!(created[1].id, "alerts-overlay-2");
    assert!(snapshot
        .sources
        .iter()
        .all(|id| id != "camera" || snapshot.sources.iter().any(|other| other == id)));

    // The add-source modal tiles read the available types.
    assert!(snapshot
        .available_source_types
        .iter()
        .any(|item| item.id == "browser_source" && item.label == "Browser"));

    service
        .execute(BackendCommand::AddScene("".into()))
        .expect_err("empty scene names are rejected");
    service.shutdown().unwrap();
}

#[test]
fn mock_service_tracks_plugin_profile_states() {
    let service = BackendService::new(4, MockBackendRuntime::default).unwrap();
    service
        .execute(BackendCommand::SetPluginProfile {
            profile_name: "streaming".into(),
            modules: vec!["obs-websocket".into(), "obs-vst".into()],
        })
        .unwrap();
    let snapshot = service.snapshot().unwrap();
    let state = snapshot
        .plugin_profile_states
        .iter()
        .find(|state| state.profile_name == "streaming")
        .expect("saved profile state in snapshot");
    assert_eq!(
        state.enabled_modules,
        vec!["obs-websocket".to_owned(), "obs-vst".to_owned()]
    );

    service
        .execute(BackendCommand::SetActivePluginProfile("streaming".into()))
        .unwrap();
    let snapshot = service.snapshot().unwrap();
    assert_eq!(snapshot.active_plugin_profile.as_deref(), Some("streaming"));
    assert_eq!(
        snapshot.enabled_plugin_modules,
        vec!["obs-websocket".to_owned(), "obs-vst".to_owned()]
    );
    service.shutdown().unwrap();
}

#[test]
fn mock_service_executes_lifecycle_scene_and_source_commands() {
    let service = BackendService::new(4, MockBackendRuntime::default).unwrap();
    service.execute(BackendCommand::StartObs).unwrap();
    service
        .execute(BackendCommand::SelectScene("Be Right Back".into()))
        .unwrap();
    service
        .execute(BackendCommand::SelectSource("camera".into()))
        .unwrap();
    service
        .execute(BackendCommand::ToggleSourceVisibility("camera".into()))
        .unwrap();

    let snapshot = service.snapshot().unwrap();
    assert!(snapshot.obs_running);
    assert_eq!(snapshot.selected_scene.as_deref(), Some("Be Right Back"));
    assert_eq!(snapshot.selected_source.as_deref(), Some("camera"));
    assert!(!snapshot.visible_sources.contains(&"camera".into()));
    service.shutdown().unwrap();
}

#[test]
fn mixer_events_route_into_typed_backend_commands() {
    let mut state = WorkspaceState::default();
    assert_eq!(
        state.route_mixer(MixerEvent::VolumeCommitted {
            id: "camera".into(),
            percent: 150.0,
        }),
        Some(BackendCommand::SetSourceVolume {
            id: "camera".into(),
            percent: 150.0,
        })
    );
    assert_eq!(
        state.last_command,
        Some(BackendCommand::SetSourceVolume {
            id: "camera".into(),
            percent: 150.0,
        })
    );

    assert_eq!(
        state.route_mixer(MixerEvent::MuteToggled {
            id: "camera".into(),
            muted: true,
        }),
        Some(BackendCommand::SetSourceMuted {
            id: "camera".into(),
            muted: true,
        })
    );
    assert_eq!(
        state.route_mixer(MixerEvent::LockToggled {
            id: "camera".into(),
            locked: true,
        }),
        Some(BackendCommand::SetSourceVolumeLocked {
            id: "camera".into(),
            locked: true,
        })
    );
    assert_eq!(state.route_mixer(MixerEvent::AdvancedCancelled), None);
    assert_eq!(
        state.route_mixer(MixerEvent::OpenFilters {
            id: "camera".into()
        }),
        None
    );
}

#[test]
fn applying_a_transition_saves_profiles_first_and_closes_the_dialog() {
    let mut state = WorkspaceState::default();
    state.active_modal = ActiveModal::Transitions;
    let transition = revo_core::models::TransitionProfile {
        name: "Mine".into(),
        kind: "fade".into(),
        duration_ms: 500,
        params: Default::default(),
    };
    let profiles = vec![transition.clone()];
    assert_eq!(
        state.route_transition(TransitionEvent::Save(profiles.clone())),
        [BackendCommand::SetTransitionProfiles(profiles.clone())]
    );
    assert_eq!(state.active_modal, ActiveModal::Transitions);
    let commands = state.route_transition(TransitionEvent::Apply {
        transition,
        custom: true,
        profiles: Some(profiles.clone()),
    });
    let set = BackendCommand::SetTransition {
        kind: "fade".into(),
        duration_ms: 500,
        params: Default::default(),
        profile: "Mine".into(),
    };
    assert_eq!(
        commands,
        [BackendCommand::SetTransitionProfiles(profiles), set]
    );
    assert_eq!(state.active_modal, ActiveModal::None);
    assert!(state.route_transition(TransitionEvent::Close).is_empty());
}

#[test]
fn planner_apply_routes_one_transform_command_per_source() {
    use crate::components::modules::graphic_planner::PlannerApplyItem;

    let mut state = WorkspaceState::default();
    let commands = state.route_planner(PlannerEvent::Apply {
        items: vec![PlannerApplyItem {
            id: "camera".into(),
            x: 640,
            y: 300,
            width: 640,
            height: 480,
            rotation: 0,
            crop: Default::default(),
        }],
        previous: Vec::new(),
    });
    assert_eq!(
        commands,
        vec![BackendCommand::SetSourceTransform {
            id: "camera".into(),
            x: 640,
            y: 300,
            width: 640,
            height: 480,
            rotation: 0,
            crop: Some(Default::default()),
        }]
    );
    assert_eq!(state.last_command, commands.last().cloned());
    assert!(state
        .route_planner(PlannerEvent::Select("camera".into()))
        .is_empty());
    assert_eq!(state.status, "Planner selected camera");
}

#[test]
fn advanced_and_planner_travel_through_active_modal_state() {
    let mut state = WorkspaceState::default();
    state.route(ComponentEvent::OpenGraphicPlanner);
    assert_eq!(state.active_modal, ActiveModal::GraphicPlanner);
    state.close_modal();

    state.route_mixer(MixerEvent::OpenAdvanced {
        id: "camera".into(),
    });
    assert_eq!(state.status, "Advanced audio properties: camera");
    state.active_modal = ActiveModal::AudioMixerAdvanced("camera".into());
    state.close_modal();
    assert_eq!(state.active_modal, ActiveModal::None);
}

#[test]
fn snapshot_panel_items_preserve_backend_order_and_flags() {
    let snapshot = BackendSnapshot {
        selected_scene: Some("Main Cameras".into()),
        scenes: vec!["Starting Soon".into(), "Main Cameras".into()],
        locked_scenes: vec!["Main Cameras".into()],
        locked_sources: vec!["browser-chat".into()],
        source_items: vec![
            SourceSnapshotItem {
                id: "camera".into(),
                name: "Camera".into(),
                source_type: "v4l2_input".into(),
                visible: true,
                audio_capable: true,
            },
            SourceSnapshotItem {
                id: "lower-third".into(),
                name: "Lower Third".into(),
                source_type: "text_ft2_source_v2".into(),
                visible: false,
                audio_capable: false,
            },
        ],
        source_transforms: vec![PlacedSource {
            id: "camera".into(),
            x: 1,
            y: 2,
            width: 3,
            height: 4,
            rotation: 0,
            ..Default::default()
        }],
        ..BackendSnapshot::default()
    };

    let scenes = snapshot_scene_items(&snapshot);
    assert_eq!(
        scenes,
        vec![
            SceneItem {
                name: "Starting Soon".into(),
                active: false,
                locked: false,
            },
            SceneItem {
                name: "Main Cameras".into(),
                active: true,
                locked: true,
            },
        ]
    );

    let sources = snapshot_source_items(&snapshot);
    assert_eq!(
        sources,
        vec![
            SourceItem {
                id: "camera".into(),
                name: "Camera".into(),
                source_type: "v4l2_input".into(),
                visible: true,
                audio_capable: true,
                locked: false,
            },
            SourceItem {
                id: "lower-third".into(),
                name: "Lower Third".into(),
                source_type: "text_ft2_source_v2".into(),
                visible: false,
                audio_capable: false,
                locked: false,
            },
        ]
    );
    assert_eq!(
        snapshot.source_transforms,
        vec![PlacedSource {
            id: "camera".into(),
            x: 1,
            y: 2,
            width: 3,
            height: 4,
            rotation: 0,
            ..Default::default()
        }]
    );
}

#[test]
fn workspace_state_snapshot_surfaces_backend_errors_and_recovery() {
    let mut state = WorkspaceState::default();
    state.route(ComponentEvent::SelectScene("Main Cameras".into()));
    let errored = String::from("obs_startup failed");
    state.apply_snapshot(&BackendSnapshot {
        last_error: Some(errored.clone()),
        ..BackendSnapshot::default()
    });
    assert_eq!(state.status, "Backend error: obs_startup failed");

    state.apply_snapshot(&BackendSnapshot::default());
    assert_eq!(state.status, "Backend state synced");
}

#[test]
fn mock_service_snapshot_round_trip_feeds_panel_builders() {
    let service = BackendService::new(4, MockBackendRuntime::default).unwrap();
    let snapshot = service.snapshot().unwrap();
    service.shutdown().unwrap();

    let scenes = snapshot_scene_items(&snapshot);
    assert!(scenes.iter().any(|scene| scene.name == "Main Camera"));
    // The mock runtime carries source items now, so the mock shell
    // renders real source rows (type icon, actions) like the obs
    // backend does.
    assert!(snapshot
        .source_items
        .iter()
        .any(|source| source.id == "camera" && source.source_type == "v4l2_input"));
    assert!(snapshot.locked_sources.contains(&"browser-chat".into()));
    assert!(snapshot_scene_items(&snapshot).iter().all(|scene| {
        (snapshot.selected_scene.as_deref() == Some(scene.name.as_str())) == scene.active
    }));
}

#[test]
fn confirm_toggles_gate_lifecycle_requests() {
    use serde_json::json;
    let mut state = WorkspaceState::default();
    // Unset toggles never gate (legacy direct dispatch).
    assert!(state
        .confirm_request(&ComponentEvent::StartStreaming)
        .is_none());
    state.settings = Some(revo_core::settings::default_settings());
    state.settings.as_mut().unwrap().ui_profile = Some(json!({
        "confirm_start_stream": "true",
        "confirm_stop_record": true,
    }));
    let pending = state
        .confirm_request(&ComponentEvent::StartStreaming)
        .expect("string toggle gates");
    assert_eq!(pending.command, Some(BackendCommand::StartStreaming));
    assert_eq!(pending.event, ComponentEvent::StartStreaming);
    // JSON bool form gates too; untouched lifecycle keeps dispatching.
    assert!(state
        .confirm_request(&ComponentEvent::StopRecording)
        .is_some());
    assert!(state
        .confirm_request(&ComponentEvent::StartRecording)
        .is_none());
    // Non-lifecycle events are never gated.
    assert!(state
        .confirm_request(&ComponentEvent::OpenSettings)
        .is_none());
    // Removing asks unless that is switched off.
    state.settings.as_mut().unwrap().ui_profile = Some(json!({ "confirm_delete": "false" }));
    assert!(state
        .confirm_request(&ComponentEvent::RemoveScene("A".into()))
        .is_none());
    state.settings.as_mut().unwrap().ui_profile = None;
    let delete = state
        .confirm_request(&ComponentEvent::RemoveScene("Studio".into()))
        .expect("delete gated");
    assert_eq!(
        delete.command,
        Some(BackendCommand::RemoveScene("Studio".into()))
    );
    assert!(delete.message.contains("Studio"));
    assert!(state
        .confirm_request(&ComponentEvent::RemoveSource("mic".into()))
        .is_some());
}

#[gpui::test]
fn gated_start_streaming_holds_dispatch_until_accept(cx: &mut TestAppContext) {
    use serde_json::json;
    let (workspace, cx) = cx.add_window_view(|_window, cx| Workspace::new(cx));
    workspace.update(cx, |w, _| {
        w.state.settings = Some(revo_core::settings::default_settings());
        w.state.settings.as_mut().unwrap().ui_profile =
            Some(json!({ "confirm_start_stream": "true" }));
    });
    // Gated: no command reaches the backend, the dialog opens instead.
    workspace.update(cx, |w, cx| {
        w.route_event(ComponentEvent::StartStreaming, cx);
    });
    workspace.update(cx, |w, _| {
        assert_eq!(w.state.active_modal, ActiveModal::Confirm);
        assert!(w.state.pending_confirm.is_some());
        assert_eq!(w.state.last_command, None);
    });
    // Accept dispatches the held command exactly once and closes.
    workspace.update(cx, |w, cx| w.accept_pending_confirm(cx));
    workspace.update(cx, |w, _| {
        assert_eq!(w.state.active_modal, ActiveModal::None);
        assert!(w.state.pending_confirm.is_none());
        assert_eq!(w.state.last_command, Some(BackendCommand::StartStreaming));
    });
}

#[gpui::test]
fn undo_restores_removed_scene_in_scenes_panel(cx: &mut TestAppContext) {
    // Plan §15.3: undo must re-dispatch and re-seed the panels from the
    // snapshot, not just update the status line.
    let (workspace, cx) = cx.add_window_view(|_window, cx| Workspace::new(cx));
    cx.run_until_parked();
    workspace.update(cx, |w, cx| {
        w.route_event(ComponentEvent::RemoveScene("Main Camera".into()), cx);
        // Without the checked box nothing is removed.
        w.accept_pending_confirm(cx);
        assert_eq!(w.state.active_modal, ActiveModal::Confirm);
        w.toggle_sure(cx);
        w.accept_pending_confirm(cx);
        assert_eq!(w.state.active_modal, ActiveModal::None);
    });
    cx.run_until_parked();
    workspace.update(cx, |w, cx| {
        let names: Vec<String> = w
            .scenes
            .read(cx)
            .scenes
            .iter()
            .map(|s| s.name.clone())
            .collect();
        assert!(
            !names.iter().any(|n| n == "Main Camera"),
            "scene should be gone after remove: {names:?}"
        );
    });
    workspace.update(cx, |w, cx| w.route_event(ComponentEvent::Undo, cx));
    cx.run_until_parked();
    workspace.update(cx, |w, cx| {
        let names: Vec<String> = w
            .scenes
            .read(cx)
            .scenes
            .iter()
            .map(|s| s.name.clone())
            .collect();
        assert!(
            names.iter().any(|n| n == "Main Camera"),
            "undo must restore the scene in the panel: {names:?}"
        );
    });
}

#[gpui::test]
fn cancelling_the_confirm_dialog_drops_the_pending_command(cx: &mut TestAppContext) {
    use serde_json::json;
    let (workspace, cx) = cx.add_window_view(|_window, cx| Workspace::new(cx));
    workspace.update(cx, |w, _| {
        w.state.settings = Some(revo_core::settings::default_settings());
        w.state.settings.as_mut().unwrap().ui_profile =
            Some(json!({ "confirm_start_record": "true" }));
    });
    workspace.update(cx, |w, cx| {
        w.route_event(ComponentEvent::StartRecording, cx);
    });
    workspace.update(cx, |w, cx| w.close_active_modal(cx));
    workspace.update(cx, |w, _| {
        assert_eq!(w.state.active_modal, ActiveModal::None);
        assert!(w.state.pending_confirm.is_none());
        assert_eq!(w.state.last_command, None);
    });
}

#[test]
fn brand_click_asks_before_opening_the_website() {
    // Plan §24: no browser access without an explicit Yes.
    let mut state = WorkspaceState::default();
    state.route(ComponentEvent::OpenOfficialWebsite);
    assert_eq!(state.last_command, None);
    let pending = state.pending_confirm.clone().expect("confirm opens");
    assert_eq!(pending.command, None);
    assert_eq!(pending.accept_label.as_ref(), "Yes");
    assert_eq!(
        pending.cancel_label.as_deref().map(|l| l.as_ref()),
        Some("No")
    );
    assert!(pending.message.contains(OFFICIAL_WEBSITE_URL));
    assert_eq!(state.active_modal, ActiveModal::Confirm);
    // A second click while the dialog is up must not stack dialogs.
    state.route(ComponentEvent::OpenOfficialWebsite);
    assert_eq!(
        state.pending_confirm.as_ref().map(|p| p.title.clone()),
        Some(pending.title)
    );
}

#[gpui::test]
fn classic_style_opens_modals_on_the_workspace_palette(cx: &mut TestAppContext) {
    // Plan §4.1: every modal must render with the app theme, not a
    // palette hard-coded in its constructor.
    use serde_json::json;
    let (workspace, cx) = cx.add_window_view(|_window, cx| Workspace::new(cx));
    let classic_snapshot = {
        let mut snapshot = revo_core::service::BackendSnapshot::default();
        snapshot.settings = Some({
            let mut settings = revo_core::settings::default_settings();
            settings.ui_profile = Some(json!({ "interface_style": "classic" }));
            settings
        });
        snapshot
    };
    workspace.update(cx, |w, cx| w.apply_theme_style(&classic_snapshot, cx));
    workspace.update(cx, |w, _| assert_eq!(w.theme, RevoTheme::classic()));
    // A modal opened afterwards inherits the classic palette.
    workspace.update(cx, |w, cx| w.open_settings_modal(cx));
    workspace.update(cx, |w, cx| {
        let modal = w.settings_modal.clone().expect("settings modal");
        assert_eq!(modal.read(cx).theme, RevoTheme::classic());
    });
    // A live switch back to future re-seeds the open modal too.
    let mut future_snapshot = classic_snapshot.clone();
    future_snapshot.settings.as_mut().unwrap().ui_profile =
        Some(json!({ "interface_style": "future" }));
    workspace.update(cx, |w, cx| w.apply_theme_style(&future_snapshot, cx));
    workspace.update(cx, |w, cx| {
        let modal = w.settings_modal.clone().expect("settings modal");
        assert_eq!(modal.read(cx).theme, RevoTheme::future());
    });
}

#[gpui::test]
fn the_christmas_look_comes_and_goes_by_itself(cx: &mut TestAppContext) {
    use serde_json::json;
    let (workspace, cx) = cx.add_window_view(|_window, cx| Workspace::new(cx));
    let mut show = |today: fn() -> (u32, u32), profile| {
        let mut snapshot = revo_core::service::BackendSnapshot::default();
        let mut settings = revo_core::settings::default_settings();
        settings.ui_profile = Some(profile);
        snapshot.settings = Some(settings);
        workspace.update(cx, |w, cx| {
            w.today = today;
            w.apply_theme_style(&snapshot, cx);
            let lights = w.header.read(cx).lights.is_some();
            assert_eq!(lights, w.lights_task.is_some());
            (w.theme, lights)
        })
    };
    let classic = || json!({ "interface_style": "classic" });
    assert_eq!(show(|| (12, 23), classic()).0, RevoTheme::classic());
    let festive = (RevoTheme::christmas().background, true);
    let (theme, lights) = show(|| (12, 24), classic());
    assert_eq!((theme.background, lights), festive);
    // Reduced motion keeps the lights still, and high contrast needs none.
    let still = json!({ "a11y_reduce_motion": "true" });
    let (theme, lights) = show(|| (1, 6), still);
    assert_eq!((theme.festive, lights), (true, false));
    let contrast = json!({ "a11y_high_contrast": "true" });
    assert!(!show(|| (1, 6), contrast).0.festive);
    let off = json!({ "interface_style": "classic", "festive_look": "false" });
    assert_eq!(show(|| (1, 1), off).0, RevoTheme::classic());
    assert_eq!(show(|| (1, 7), classic()), (RevoTheme::classic(), false));
}

#[gpui::test]
fn shortcuts_run_what_they_are_bound_to(cx: &mut TestAppContext) {
    use serde_json::json;
    let (workspace, cx) = cx.add_window_view(|_window, cx| Workspace::new(cx));
    let keystroke = |text: &str| gpui::Keystroke::parse(text).unwrap();
    workspace.update(cx, |w, cx| {
        let mut snapshot = BackendSnapshot::default();
        let mut settings = revo_core::settings::default_settings();
        settings.ui_profile = Some(json!({
            "shortcut_start_record": "ctrl+shift+f9",
            "shortcut_hide_sources": "Shift+H",
            "shortcut_stop_record": ""
        }));
        snapshot.settings = Some(settings);
        w.apply_snapshot(snapshot, cx);
        assert_eq!(w.shortcuts.len(), 2);

        assert!(!w.shortcut_key(&keystroke("f9"), cx));
        assert!(w.shortcut_key(&keystroke("ctrl-shift-f9"), cx));
        assert_eq!(w.state.last_command, Some(BackendCommand::StartRecording));

        // Typing a capital letter into a dialog is not a shortcut.
        let mut capital = keystroke("shift-h");
        capital.key_char = Some("H".into());
        w.state.active_modal = ActiveModal::AddSource;
        assert!(!w.shortcut_key(&capital, cx));
        w.state.active_modal = ActiveModal::None;
        assert!(w.shortcut_key(&capital, cx));
        // Settings captures combinations instead of running them.
        w.state.active_modal = ActiveModal::Settings;
        assert!(!w.shortcut_key(&keystroke("ctrl-shift-f9"), cx));
    });
}

#[gpui::test]
fn replay_shortcuts_follow_the_buffer_and_run_once_per_press(cx: &mut TestAppContext) {
    use revo_core::service::OutputState;
    let (workspace, cx) = cx.add_window_view(|_window, cx| Workspace::new(cx));
    workspace.update(cx, |w, cx| {
        let mut snapshot = BackendSnapshot::default();
        w.apply_snapshot(snapshot.clone(), cx);
        assert!(w.shortcut_event("shortcut_save_replay", cx).is_none());
        w.run_shortcut("shortcut_start_replay", cx);
        assert_eq!(w.state.last_command, Some(BackendCommand::StartReplay));

        snapshot.replay_state = OutputState::Active;
        w.apply_snapshot(snapshot, cx);
        assert!(w.shortcut_event("shortcut_start_replay", cx).is_none());
        w.run_shortcut("shortcut_save_replay", cx);
        assert_eq!(w.state.last_command, Some(BackendCommand::SaveReplay));

        // The desktop and the window may both report one press.
        assert!(w.first_report("shortcut_save_replay", true));
        assert!(!w.first_report("shortcut_save_replay", false));
        assert!(w.first_report("shortcut_save_replay", true));
        assert!(w.first_report("shortcut_next_scene", false));
    });
}

#[gpui::test]
fn chapter_and_split_shortcuts_need_a_recording(cx: &mut TestAppContext) {
    let (workspace, cx) = cx.add_window_view(|_window, cx| Workspace::new(cx));
    workspace.update(cx, |w, cx| {
        let mut snapshot = BackendSnapshot::default();
        w.apply_snapshot(snapshot.clone(), cx);
        assert!(w.shortcut_event("shortcut_add_chapter", cx).is_none());
        assert!(w.shortcut_event("shortcut_split_record", cx).is_none());
        snapshot.recording = true;
        w.apply_snapshot(snapshot, cx);
        w.run_shortcut("shortcut_add_chapter", cx);
        let chapter = Some(BackendCommand::AddRecordingChapter);
        assert_eq!(w.state.last_command, chapter);
        w.run_shortcut("shortcut_split_record", cx);
        assert_eq!(w.state.last_command, Some(BackendCommand::SplitRecording));
    });
}

#[gpui::test]
fn outputs_that_do_not_start_show_an_error(cx: &mut TestAppContext) {
    use revo_core::service::OutputState;
    let (workspace, cx) = cx.add_window_view(|_window, cx| Workspace::new(cx));
    let text = |w: &Workspace| -> Vec<String> {
        w.output_errors.iter().map(|error| error.text()).collect()
    };
    let failed = |count: u32| BackendSnapshot {
        record_failures: count,
        record_state: OutputState::Failed("recording stopped: no codec".into()),
        ..BackendSnapshot::default()
    };
    workspace.update(cx, |w, cx| {
        w.state.booted = false;
        w.apply_snapshot(failed(1), cx);
        assert!(text(w).is_empty(), "failed before this window opened");
        w.apply_snapshot(failed(1), cx);
        assert!(text(w).is_empty());
        w.apply_snapshot(failed(2), cx);
        assert_eq!(text(w), ["No codec."], "the same failure again is news");

        let escape = gpui::Keystroke::parse("escape").unwrap();
        assert!(w.shortcut_key(&escape, cx));
        assert!(text(w).is_empty());

        let refused = BackendError::Runtime("no streaming service is configured".into());
        w.header
            .update(cx, |header, _| header.state.streaming = true);
        w.report_output_error(&BackendCommand::StopStreaming, &refused, cx);
        assert!(text(w).is_empty());
        w.report_output_error(&BackendCommand::StartStreaming, &refused, cx);
        assert_eq!(text(w), ["No streaming service is configured."]);
        assert!(!w.header.read(cx).state.streaming);
        assert_eq!(w.output_errors[0].stream, Some(true));
    });
}

#[test]
fn outputs_tell_when_they_begin_and_end() {
    use revo_core::service::OutputState::{Active, Failed, Idle, Reconnecting, Starting};
    let with = |stream, record, file: Option<&str>| BackendSnapshot {
        stream_state: stream,
        record_state: record,
        recorded_file: file.map(Into::into),
        ..BackendSnapshot::default()
    };
    let texts = |before: &BackendSnapshot, after: &BackendSnapshot| {
        let toasts = output_toasts(before, after);
        toasts
            .into_iter()
            .map(|toast| toast.text)
            .collect::<Vec<_>>()
    };
    let idle = with(Idle, Idle, None);
    let both = with(Active, Active, None);
    assert!(texts(&idle, &with(Starting, Idle, None)).is_empty());
    assert_eq!(
        texts(&idle, &both),
        ["Streaming started", "Recording started"]
    );
    assert!(texts(&both, &with(Reconnecting, Active, None)).is_empty());
    let done = with(Active, Idle, Some("/v/a.mkv"));
    assert_eq!(texts(&both, &done), ["Recording saved: /v/a.mkv"]);
    let toast = output_toasts(&both, &done).remove(0);
    assert_eq!(
        toast.file.as_deref(),
        Some(std::path::Path::new("/v/a.mkv"))
    );
    assert_eq!(texts(&done, &idle), ["Streaming ended"]);
    // A failure has a dialog.
    assert!(texts(&both, &with(Failed("x".into()), Active, None)).is_empty());
}

#[test]
fn statuses_worth_reading_become_toasts() {
    for silent in [
        "",
        "Backend state synced",
        "Preview window opened",
        "Program: A",
    ] {
        assert_eq!(toast_for(silent), None, "{silent}");
    }
    let error = toast_for("Backend error: failed to read").unwrap();
    assert_eq!(error.text, "Failed to read");
    assert!(error.problem);
    let undo = toast_for("Undo: Move").unwrap();
    assert_eq!(undo.text, "Undo: Move");
    assert!(!undo.problem);
}

#[gpui::test]
fn escape_closes_dialogs_and_undo_has_its_usual_keys(cx: &mut TestAppContext) {
    let (workspace, cx) = cx.add_window_view(|_window, cx| Workspace::new(cx));
    let keystroke = |text: &str| gpui::Keystroke::parse(text).unwrap();
    workspace.update(cx, |w, cx| {
        for modal in [
            ActiveModal::AudioMixer,
            ActiveModal::History,
            ActiveModal::Confirm,
        ] {
            w.state.active_modal = modal;
            assert!(w.fixed_key(&keystroke("escape"), cx));
            assert_eq!(w.state.active_modal, ActiveModal::None);
        }
        // Settings asks about unsaved changes itself.
        w.state.active_modal = ActiveModal::Settings;
        assert!(!w.fixed_key(&keystroke("escape"), cx));
        assert!(!w.fixed_key(&keystroke("ctrl-z"), cx));
        w.state.active_modal = ActiveModal::None;
        assert!(!w.fixed_key(&keystroke("z"), cx));
        assert!(w.fixed_key(&keystroke("ctrl-z"), cx));
        assert_eq!(w.state.status, "Nothing to undo");
        assert!(w.fixed_key(&keystroke("ctrl-shift-z"), cx));
        assert_eq!(w.state.status, "Nothing to redo");
    });
}

#[gpui::test]
fn the_microphone_follows_its_shortcuts(cx: &mut TestAppContext) {
    let (workspace, cx) = cx.add_window_view(|_, cx| Workspace::new(cx));
    cx.run_until_parked();
    let keystroke = |keys: &str| gpui::Keystroke::parse(keys).unwrap();
    let with = |shortcuts: serde_json::Value, mic_muted| BackendSnapshot {
        settings: Some(revo_core::models::AppSettings {
            ui_profile: Some(shortcuts),
            ..revo_core::settings::default_settings()
        }),
        mic_muted,
        ..BackendSnapshot::default()
    };
    let last = |w: &Workspace| w.state.last_command.clone();
    let muted = |muted| Some(BackendCommand::SetMicrophonesMuted(muted));
    workspace.update(cx, |w, cx| {
        let toggle = serde_json::json!({ "shortcut_toggle_mic": "F7" });
        w.apply_snapshot(with(toggle.clone(), None), cx);
        assert!(w.shortcut_event("shortcut_toggle_mic", cx).is_none());
        w.apply_snapshot(with(toggle, Some(false)), cx);
        assert!(w.shortcut_key(&keystroke("f7"), cx));
        assert_eq!(last(w), muted(true));

        let hold = serde_json::json!({ "shortcut_push_to_talk": "Ctrl+F8" });
        w.apply_snapshot(with(hold, Some(true)), cx);
        assert!(w.shortcut_key(&keystroke("ctrl-f8"), cx));
        assert_eq!(last(w), muted(false));
        // Another key does not end it, and the modifier may go up first.
        w.key_released(&keystroke("a"), cx);
        assert!(w.talking);
        w.key_released(&keystroke("f8"), cx);
        assert_eq!(last(w), muted(true));
        assert!(!w.talking);

        // New keys end it as well.
        w.shortcut_key(&keystroke("ctrl-f8"), cx);
        w.apply_snapshot(with(serde_json::json!({}), Some(false)), cx);
        assert!(!w.talking);
        assert_eq!(last(w), muted(true));
    });
}

#[gpui::test]
fn scenes_are_duplicated_and_filters_pasted(cx: &mut TestAppContext) {
    let (workspace, cx) = cx.add_window_view(|_, cx| Workspace::new(cx));
    cx.run_until_parked();
    let (scene, source) = workspace.update(cx, |w, cx| {
        let scene = w.last_snapshot.scenes[0].clone();
        w.route_event(ComponentEvent::DuplicateScene(scene.clone()), cx);
        (scene, w.last_snapshot.sources[0].clone())
    });
    cx.run_until_parked();
    workspace.update(cx, |w, cx| {
        let copy = crate::components::naming::copy_name(&[scene.clone()], &scene);
        assert_eq!(w.last_snapshot.scenes[1], copy);
        w.route_event(ComponentEvent::Undo, cx);
    });
    cx.run_until_parked();
    workspace.update(cx, |w, cx| {
        assert_ne!(w.last_snapshot.scenes.get(1), Some(&format!("{scene} 2")));
        w.route_event(ComponentEvent::CopyFilters("Mic".into()), cx);
        w.route_event(ComponentEvent::PasteFilters(source.clone()), cx);
    });
    cx.run_until_parked();
    workspace.update(cx, |w, _| {
        let paste = BackendCommand::PasteFilters {
            from: "Mic".into(),
            to: source.clone(),
        };
        assert_eq!(w.state.last_command, Some(paste));
    });
}

#[gpui::test]
fn the_virtual_camera_follows_its_tool_and_shortcut(cx: &mut TestAppContext) {
    let (workspace, cx) = cx.add_window_view(|_, cx| Workspace::new(cx));
    cx.run_until_parked();
    workspace.update(cx, |w, cx| {
        w.route_event(ComponentEvent::SetVirtualCamera(true), cx)
    });
    cx.run_until_parked();
    workspace.update(cx, |w, cx| {
        assert!(w.last_snapshot.virtual_camera.is_running());
        assert!(outputs_active(&w.last_snapshot));
        w.run_shortcut("shortcut_toggle_camera", cx);
    });
    cx.run_until_parked();
    workspace.update(cx, |w, cx| {
        assert!(!w.last_snapshot.virtual_camera.is_running());
        w.run_shortcut("shortcut_screenshot", cx);
        let picture = BackendCommand::TakeScreenshot { scene: None };
        assert_eq!(w.state.last_command, Some(picture));
    });
}

#[gpui::test]
fn an_older_version_is_asked_about_once_and_offered_in_the_settings(cx: &mut TestAppContext) {
    let (workspace, cx) = cx.add_window_view(|_, cx| Workspace::new(cx));
    cx.run_until_parked();
    workspace.update(cx, |w, cx| w.open_migration(Some("/old".into()), true, cx));
    let escape = gpui::Keystroke::parse("escape").unwrap();
    workspace.update(cx, |w, cx| {
        assert!(w.shortcut_key(&escape, cx));
        // The first question needs an answer.
        assert!(w.migration.is_some());
        let modal = w.migration.clone().unwrap();
        modal.update(cx, |_, cx| cx.emit(MigrationEvent::New));
    });
    cx.run_until_parked();
    workspace.update(cx, |w, cx| {
        assert!(w.migration.is_none());
        w.open_migration(None, false, cx);
        // Nothing can be moved before a folder is chosen.
        w.migration
            .clone()
            .unwrap()
            .update(cx, |m, cx| m.accept(cx));
        assert!(!w.migration.as_ref().unwrap().read(cx).moving);
        assert!(w.shortcut_key(&escape, cx));
    });
    cx.run_until_parked();
    workspace.update(cx, |w, cx| {
        assert!(w.migration.is_none());
        w.open_migration(Some("/old".into()), false, cx);
        let enter = gpui::Keystroke::parse("enter").unwrap();
        assert!(w.shortcut_key(&enter, cx));
    });
    cx.run_until_parked();
    workspace.update(cx, |w, _| assert!(w.migration.is_none()));
}

#[gpui::test]
fn the_question_before_a_removal_can_be_answered_with_the_mouse(cx: &mut TestAppContext) {
    let (workspace, cx) = cx.add_window_view(|_, cx| Workspace::new(cx));
    cx.run_until_parked();
    let scene = workspace.update(cx, |w, _| w.last_snapshot.scenes[0].clone());
    workspace.update(cx, |w, cx| {
        w.route_event(ComponentEvent::RemoveScene(scene), cx);
        cx.notify();
    });
    cx.run_until_parked();
    let sure = cx.debug_bounds("confirm-modal-sure").expect("a question");
    cx.simulate_click(sure.center(), gpui::Modifiers::default());
    workspace.update(cx, |w, _| {
        let pending = w.state.pending_confirm.as_ref().expect("still asked");
        assert_eq!(pending.sure, Some(true));
    });
    // Beside the card it is taken back.
    cx.simulate_click(gpui::point(px(5.), px(5.)), gpui::Modifiers::default());
    workspace.update(cx, |w, _| assert!(w.state.pending_confirm.is_none()));
}
