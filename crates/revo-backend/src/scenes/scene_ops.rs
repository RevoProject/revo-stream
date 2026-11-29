pub fn list_scenes(runtime: &crate::ObsRuntime) -> Result<Vec<crate::SceneInfo>, String> {
    let current = runtime.current_scene.clone().unwrap_or_default();
    let mut list = Vec::new();
    for name in runtime.scene_order.iter() {
        if !runtime.scenes.contains_key(name) {
            continue;
        }
        list.push(crate::SceneInfo {
            name: name.clone(),
            active: name == &current,
            locked: runtime.locked_scenes.contains(name),
        });
    }
    for name in runtime.scenes.keys() {
        if runtime.scene_order.iter().any(|n| n == name) {
            continue;
        }
        list.push(crate::SceneInfo {
            name: name.clone(),
            active: name == &current,
            locked: runtime.locked_scenes.contains(name),
        });
    }
    Ok(list)
}

const PROGRAM_TRANSITION_TYPES: &[(&str, &str)] = &[
    ("cut", "cut_transition"),
    ("fade", "fade_transition"),
    ("swipe", "swipe_transition"),
    ("slide", "slide_transition"),
    ("fade_to_color", "fade_to_color_transition"),
    ("luma_wipe", "luma_wipe_transition"),
    ("stinger", "stinger_transition"),
];

/// Creates (or reuses) the live program transition source for `kind` and
/// applies `duration`. Pure side effect on the runtime — it does not persist
/// the selection, so a one-off studio Fade cannot rewrite the configured
/// transition.
fn ensure_transition_source(
    runtime: &mut crate::ObsRuntime,
    kind: &str,
    duration: u32,
) -> Result<(), String> {
    let trimmed = kind.trim();
    let type_id = PROGRAM_TRANSITION_TYPES
        .iter()
        .find(|(key, _)| *key == trimmed)
        .map(|(_, type_id)| *type_id)
        .ok_or_else(|| format!("unknown transition kind: {trimmed}"))?;

    unsafe {
        let needs_new =
            runtime.transition_source.is_null() || runtime.program_transition_kind != trimmed;
        if needs_new {
            if !runtime.transition_source.is_null() {
                crate::logging::trace::step("transition-replace", "obs_source_release:enter");
                revo_lib::obs::obs_set_output_source(0, std::ptr::null_mut());
                revo_lib::obs::obs_source_release(runtime.transition_source);
                runtime.transition_source = std::ptr::null_mut();
                crate::logging::trace::step("transition-replace", "obs_source_release:done");
            }
            let type_c = std::ffi::CString::new(type_id)
                .map_err(|_| "transition type invalid".to_string())?;
            let name_c = std::ffi::CString::new("revo_program_transition")
                .map_err(|_| "transition name invalid".to_string())?;
            crate::logging::trace::step("transition-replace", "obs_source_create:enter");
            let transition = revo_lib::obs::obs_source_create(
                type_c.as_ptr(),
                name_c.as_ptr(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
            crate::logging::trace::step("transition-replace", "obs_source_create:done");
            if transition.is_null() {
                return Err(format!("failed to create transition source: {type_id}"));
            }
            revo_lib::obs::obs_set_output_source(0, transition);
            runtime.transition_source = transition;
        }

        if let Some(current) = runtime.current_scene.as_deref() {
            if let Some(current_state) = runtime.scenes.get(current) {
                if !current_state.scene_source.is_null() {
                    crate::logging::trace::step("transition-replace", "obs_transition_set:enter");
                    revo_lib::obs::obs_transition_set(
                        runtime.transition_source,
                        current_state.scene_source,
                    );
                    crate::logging::trace::step("transition-replace", "obs_transition_set:done");
                }
            }
        }
        // The duration lives on the transition source's settings ("duration"
        // in ms) — apply it here so kind switches keep the configured speed.
        unsafe {
            let duration_settings = revo_lib::obs::obs_data_create();
            revo_lib::obs::obs_data_set_int(
                duration_settings,
                c"duration".as_ptr(),
                duration as i64,
            );
            revo_lib::obs::obs_source_update(runtime.transition_source, duration_settings);
            revo_lib::obs::obs_data_release(duration_settings);
        }
    }

    Ok(())
}

/// Selects and applies the program transition, persisting the choice.
pub fn set_program_transition(
    runtime: &mut crate::ObsRuntime,
    kind: String,
    duration_ms: Option<u32>,
) -> Result<String, String> {
    let trimmed = kind.trim().to_string();
    let duration = duration_ms.unwrap_or(300).max(50).min(20_000);
    ensure_transition_source(runtime, &trimmed, duration)?;
    runtime.program_transition_kind = trimmed.clone();
    runtime.program_transition_duration_ms = duration;
    Ok(format!("program transition: {trimmed} ({duration}ms)"))
}

/// Applies per-kind transition settings to the live transition source
/// (duration, direction, color, softness, stinger files…). Values arrive as
/// strings from the UI; the known keys map to typed obs_data writes.
pub fn set_program_transition_params(
    runtime: &mut crate::ObsRuntime,
    params: &std::collections::BTreeMap<String, String>,
) -> Result<String, String> {
    if !runtime.initialized {
        return Ok("transition params stored (offline)".to_string());
    }
    if runtime.transition_source.is_null() {
        return Err("transition source unavailable".to_string());
    }
    unsafe {
        let settings = revo_lib::obs::obs_data_create();
        for (key, value) in params {
            let key_c = std::ffi::CString::new(key.as_str())
                .map_err(|_| "invalid transition param key".to_string())?;
            let wire_key = match key.as_str() {
                // libobs calls the fade/slide duration simply "duration".
                "duration_ms" => "duration",
                other => other,
            };
            let wire_c = std::ffi::CString::new(wire_key)
                .map_err(|_| "invalid transition param key".to_string())?;
            match key.as_str() {
                "duration_ms" | "sequence_fps" | "transition_point_ms" | "softness_pct" => {
                    if let Ok(number) = value.trim().parse::<i64>() {
                        revo_lib::obs::obs_data_set_int(settings, wire_c.as_ptr(), number);
                    }
                }
                "color" => {
                    if let Some(abgr) = crate::sources::helpers::parse_color_abgr(value) {
                        revo_lib::obs::obs_data_set_int(settings, wire_c.as_ptr(), abgr as i64);
                    }
                }
                // direction, source_mode, media_file, sequence_dir and
                // unknown string keys travel as strings.
                _ => {
                    let value_c = std::ffi::CString::new(value.as_str())
                        .map_err(|_| "invalid transition param value".to_string())?;
                    revo_lib::obs::obs_data_set_string(settings, wire_c.as_ptr(), value_c.as_ptr());
                }
            }
        }
        revo_lib::obs::obs_source_update(runtime.transition_source, settings);
        revo_lib::obs::obs_data_release(settings);
    }
    crate::logging::trace::step("transition-params", "applied");
    Ok("transition params applied".to_string())
}

/// Which studio-mode transition control takes the preview scene to program
/// (plan §19.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProgramSwitch {
    /// Immediate cut, whatever transition is configured.
    Cut,
    /// Forced fade of `duration_ms`.
    Fade { duration_ms: u32 },
    /// The configured program transition, optionally re-timed.
    Configured { duration_ms: u32 },
}

/// Studio-mode transition controls: take `scene` (the armed preview) to
/// program. `Cut` switches instantly without touching the configured
/// transition; `Fade` swaps in a fade source at the requested duration (the
/// configured kind follows, its duration does not); and `Configured` re-uses
/// the configured kind, re-timed for this switch only. The per-scene
/// transition assignment is never rewritten.
pub fn switch_program_scene(
    runtime: &mut crate::ObsRuntime,
    scene: &str,
    switch: ProgramSwitch,
) -> Result<String, String> {
    let scene = scene.trim();
    if scene.is_empty() {
        return Err("scene name required".to_string());
    }
    match switch {
        ProgramSwitch::Cut => {
            crate::set_current_scene_with(
                runtime,
                scene,
                crate::scenes::scene_state::SceneSwitch::Forced {
                    kind: "cut",
                    duration_ms: 0,
                },
            )?;
            Ok(format!("cut to program: {scene}"))
        }
        ProgramSwitch::Fade { duration_ms } => {
            let duration = duration_ms.clamp(1, 20_000);
            // A fade needs a fade source, so the live source is replaced and
            // the configured kind follows it (as OBS does when a transition is
            // taken); the configured duration is left alone.
            let configured_duration = runtime.program_transition_duration_ms;
            ensure_transition_source(runtime, "fade", duration)?;
            runtime.program_transition_kind = "fade".to_string();
            runtime.program_transition_duration_ms = configured_duration;
            crate::set_current_scene_with(
                runtime,
                scene,
                crate::scenes::scene_state::SceneSwitch::Forced {
                    kind: "fade",
                    duration_ms: duration,
                },
            )?;
            Ok(format!("fade to program: {scene} ({duration}ms)"))
        }
        ProgramSwitch::Configured { duration_ms } => {
            let kind = runtime.program_transition_kind.clone();
            let fallback = runtime.program_transition_duration_ms;
            let duration = if duration_ms > 0 {
                duration_ms
            } else {
                fallback
            };
            ensure_transition_source(runtime, &kind, duration)?;
            crate::set_current_scene_with(
                runtime,
                scene,
                crate::scenes::scene_state::SceneSwitch::Retimed {
                    duration_ms: duration,
                },
            )?;
            Ok(format!("transition to program: {scene} ({duration}ms)"))
        }
    }
}

pub fn set_current_scene(runtime: &mut crate::ObsRuntime, name: String) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("scene name required".to_string());
    }
    crate::set_current_scene_internal(runtime, trimmed)?;
    Ok(format!("active scene: {trimmed}"))
}

pub fn create_scene(runtime: &mut crate::ObsRuntime, name: String) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("scene name required".to_string());
    }
    if runtime.scenes.contains_key(trimmed) {
        return Err("scene already exists".to_string());
    }

    let scene_name =
        std::ffi::CString::new(trimmed).map_err(|_| "scene name invalid".to_string())?;
    let scene = unsafe { revo_lib::obs::obs_scene_create(scene_name.as_ptr()) };
    if scene.is_null() {
        return Err("failed to create scene".to_string());
    }
    let scene_source = unsafe { revo_lib::obs::obs_scene_get_source(scene) };
    let state = crate::SceneState::new(trimmed.to_string(), scene, scene_source);
    runtime.scenes.insert(trimmed.to_string(), state);
    if !runtime.scene_order.iter().any(|n| n == trimmed) {
        runtime.scene_order.push(trimmed.to_string());
    }
    crate::set_current_scene_internal(runtime, trimmed)?;
    Ok(format!("created {trimmed}"))
}

pub fn rename_scene(
    runtime: &mut crate::ObsRuntime,
    old_name: String,
    new_name: String,
) -> Result<String, String> {
    let old_trim = old_name.trim();
    let new_trim = new_name.trim();
    if old_trim.is_empty() || new_trim.is_empty() {
        return Err("scene name required".to_string());
    }
    if runtime.locked_scenes.contains(old_trim) {
        return Err("scene is locked".to_string());
    }
    if runtime.scenes.contains_key(new_trim) {
        return Err("scene name already exists".to_string());
    }
    let mut state = runtime
        .scenes
        .remove(old_trim)
        .ok_or_else(|| "scene not found".to_string())?;
    state.name = new_trim.to_string();
    unsafe {
        if !state.scene_source.is_null() {
            if let Ok(name_c) = std::ffi::CString::new(new_trim) {
                revo_lib::obs::obs_source_set_name(state.scene_source, name_c.as_ptr());
            }
        }
    }
    runtime.scenes.insert(new_trim.to_string(), state);
    if runtime.current_scene.as_deref() == Some(old_trim) {
        runtime.current_scene = Some(new_trim.to_string());
    }
    if runtime.locked_scenes.remove(old_trim) {
        runtime.locked_scenes.insert(new_trim.to_string());
    }
    for name in runtime.scene_order.iter_mut() {
        if name == old_trim {
            *name = new_trim.to_string();
        }
    }
    Ok(format!("renamed {old_trim} to {new_trim}"))
}

pub fn remove_scene(runtime: &mut crate::ObsRuntime, name: String) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("scene name required".to_string());
    }
    if runtime.locked_scenes.contains(trimmed) {
        return Err("scene is locked".to_string());
    }
    if runtime.scenes.len() <= 1 {
        return Err("cannot remove last scene".to_string());
    }
    let state = runtime
        .scenes
        .remove(trimmed)
        .ok_or_else(|| "scene not found".to_string())?;
    unsafe {
        if !state.scene_source.is_null() {
            revo_lib::obs::obs_source_dec_showing(state.scene_source);
        }
        if !state.scene.is_null() {
            revo_lib::obs::obs_scene_enum_items(
                state.scene,
                Some(crate::scenes::scene_items::remove_scene_item_cb),
                std::ptr::null_mut(),
            );
            // Since OBS 31 the canvas keeps its own reference until this.
            revo_lib::obs::obs_source_remove(state.scene_source);
            revo_lib::obs::obs_scene_release(state.scene);
        }
    }
    // Removing the items stopped the metering of sources other scenes share.
    for scene in runtime.scenes.values() {
        let mut items: Vec<*mut revo_lib::obs::obs_scene_item> = Vec::new();
        // SAFETY: the scene is alive and keeps its items and their sources alive.
        unsafe {
            revo_lib::obs::obs_scene_enum_items(
                scene.scene,
                Some(crate::scenes::scene_items::collect_scene_items_cb),
                &mut items as *mut _ as *mut std::os::raw::c_void,
            );
            for item in items {
                let source = revo_lib::obs::obs_sceneitem_get_source(item);
                crate::devices::levels::attach_volmeter(source);
            }
        }
    }

    if runtime.current_scene.as_deref() == Some(trimmed) {
        if let Some((next_name, _)) = runtime.scenes.iter().next() {
            let next = next_name.clone();
            crate::set_current_scene_internal(runtime, &next)?;
        } else {
            runtime.current_scene = None;
        }
    }
    runtime.locked_scenes.remove(trimmed);
    runtime.scene_order.retain(|n| n != trimmed);
    Ok(format!("removed {trimmed}"))
}

pub fn set_scene_lock(
    runtime: &mut crate::ObsRuntime,
    name: String,
    locked: bool,
) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("scene name required".to_string());
    }
    if !runtime.scenes.contains_key(trimmed) {
        return Err("scene not found".to_string());
    }
    if locked {
        runtime.locked_scenes.insert(trimmed.to_string());
    } else {
        runtime.locked_scenes.remove(trimmed);
    }
    Ok(format!("scene {trimmed} lock={locked}"))
}

pub fn reorder_scene(
    runtime: &mut crate::ObsRuntime,
    name: String,
    to_index: usize,
) -> Result<(), String> {
    if !runtime.scenes.contains_key(name.as_str()) {
        return Err("scene not found".to_string());
    }
    let from_index = runtime
        .scene_order
        .iter()
        .position(|n| n == &name)
        .ok_or_else(|| "scene not found".to_string())?;
    let scene_name = runtime.scene_order.remove(from_index);
    let mut index = if to_index > from_index {
        to_index.saturating_sub(1)
    } else {
        to_index
    };
    index = std::cmp::min(index, runtime.scene_order.len());
    runtime.scene_order.insert(index, scene_name);
    Ok(())
}
