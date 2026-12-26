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
    ("luma_wipe", "wipe_transition"),
    ("stinger", "obs_stinger_transition"),
    // From the Move Transition plugin; there only while the plugin is loaded.
    ("move", "move_transition"),
];

/// Creates (or reuses) the live program transition source for `kind` and
/// puts the current scene on it. The configured transition is not changed.
fn ensure_transition_source(runtime: &mut crate::ObsRuntime, kind: &str) -> Result<(), String> {
    let trimmed = kind.trim();
    let type_id = PROGRAM_TRANSITION_TYPES
        .iter()
        .find(|(key, _)| *key == trimmed)
        .map(|(_, type_id)| *type_id)
        .ok_or_else(|| format!("unknown transition kind: {trimmed}"))?;

    unsafe {
        let needs_new =
            runtime.transition_source.is_null() || runtime.live_transition_kind != trimmed;
        if needs_new {
            // libobs makes a placeholder for a type nobody registered, such as
            // one from a plugin that is not loaded; that would show nothing.
            let type_c = std::ffi::CString::new(type_id)
                .map_err(|_| "transition type invalid".to_string())?;
            if revo_lib::obs::obs_source_get_display_name(type_c.as_ptr()).is_null() {
                return Err(format!("transition not available: {type_id}"));
            }
            if !runtime.transition_source.is_null() {
                crate::logging::trace::step("transition-replace", "obs_source_release:enter");
                revo_lib::obs::obs_set_output_source(0, std::ptr::null_mut());
                revo_lib::obs::obs_source_release(runtime.transition_source);
                runtime.transition_source = std::ptr::null_mut();
                crate::logging::trace::step("transition-replace", "obs_source_release:done");
            }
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
            runtime.live_transition_kind = trimmed.to_string();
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
    }
    Ok(())
}

/// Selects the transition between scenes.
pub fn set_program_transition(
    runtime: &mut crate::ObsRuntime,
    kind: &str,
    duration_ms: u32,
    params: std::collections::BTreeMap<String, String>,
) -> Result<String, String> {
    let kind = kind.trim();
    let duration = duration_ms.clamp(50, 20_000);
    let path = params.get("media_file").map(|path| path.trim());
    if kind == "stinger" && !path.is_some_and(|path| std::path::Path::new(path).is_file()) {
        return Err("a stinger needs an existing video file".to_string());
    }
    if !PROGRAM_TRANSITION_TYPES.iter().any(|(key, _)| *key == kind) {
        return Err(format!("unknown transition kind: {kind}"));
    }
    if runtime.initialized {
        ensure_transition_source(runtime, kind)?;
    }
    runtime.program_transition_kind = kind.to_string();
    runtime.program_transition_duration_ms = duration;
    runtime.program_transition_params = params;
    apply_transition_params(runtime);
    Ok(format!("program transition: {kind} ({duration}ms)"))
}

/// Replaces the named transitions.
pub fn set_transition_profiles(
    runtime: &mut crate::ObsRuntime,
    profiles: Vec<revo_core::models::TransitionProfile>,
) -> Result<String, String> {
    let mut names = std::collections::HashSet::new();
    for profile in &profiles {
        if profile.name.trim().is_empty() {
            return Err("every custom transition needs a name".to_string());
        }
        if !names.insert(profile.name.trim().to_lowercase()) {
            return Err(format!(
                "two custom transitions are called '{}'",
                profile.name
            ));
        }
        let known = PROGRAM_TRANSITION_TYPES
            .iter()
            .any(|(kind, _)| *kind == profile.kind);
        if !known {
            return Err(format!("unknown transition kind: {}", profile.kind));
        }
    }
    if profiles.len() > 200 {
        return Err("there are too many custom transitions".to_string());
    }
    // The transition in use stays, also when its profile is gone.
    if !profiles
        .iter()
        .any(|profile| profile.name == runtime.transition_profile)
    {
        runtime.transition_profile.clear();
    }
    runtime.transition_profiles = profiles;
    Ok("custom transitions saved".to_string())
}

/// Makes the live transition the configured one, after a one-off fade.
pub fn ensure_configured_transition(runtime: &mut crate::ObsRuntime) -> Result<(), String> {
    if runtime.transition_source.is_null()
        || runtime.live_transition_kind == runtime.program_transition_kind
    {
        return Ok(());
    }
    let kind = runtime.program_transition_kind.clone();
    if let Err(error) = ensure_transition_source(runtime, &kind) {
        if !error.starts_with("transition not available") {
            return Err(error);
        }
        // Its plugin is gone: a fade, instead of no scene switches at all.
        eprintln!("[scenes] {error}; using a fade");
        runtime.program_transition_kind = "fade".to_string();
        runtime.program_transition_params.clear();
        ensure_transition_source(runtime, "fade")?;
    }
    apply_transition_params(runtime);
    Ok(())
}

/// One setting of a transition, by the name libobs has for it.
#[derive(Debug, PartialEq)]
enum TransitionSetting {
    Text(&'static std::ffi::CStr, String),
    Int(&'static std::ffi::CStr, i64),
    Double(&'static std::ffi::CStr, f64),
    Bool(&'static std::ffi::CStr, bool),
}

fn transition_settings(
    kind: &str,
    params: &std::collections::BTreeMap<String, String>,
) -> Vec<TransitionSetting> {
    use TransitionSetting::*;
    let text = |key: &str| params.get(key).map(|value| value.trim().to_string());
    let number = |key: &str| text(key).and_then(|value| value.parse::<i64>().ok());
    let flag = |key: &str| text(key).map(|value| value == "true");
    let percent = |key: &str| number(key).map(|value| value.clamp(0, 100));
    let mut out = Vec::new();
    match kind {
        "slide" | "swipe" => {
            out.extend(text("direction").map(|value| Text(c"direction", value)));
            if kind == "swipe" {
                out.extend(flag("swipe_in").map(|value| Bool(c"swipe_in", value)));
            }
        }
        "fade_to_color" => {
            let color =
                text("color").and_then(|value| crate::sources::helpers::parse_color_abgr(&value));
            out.extend(color.map(|value| Int(c"color", value.into())));
            out.extend(percent("switch_point").map(|value| Int(c"switch_point", value)));
        }
        "luma_wipe" => {
            out.extend(text("luma_image").map(|value| Text(c"luma_image", value)));
            let softness = percent("softness_pct").map(|value| value as f64 / 100.0);
            out.extend(softness.map(|value| Double(c"luma_softness", value)));
            out.extend(flag("luma_invert").map(|value| Bool(c"luma_invert", value)));
        }
        "stinger" => {
            out.extend(text("media_file").map(|value| Text(c"path", value)));
            // By time, not by frame.
            out.push(Int(c"tp_type", 0));
            let point = number("transition_point_ms").map(|value| value.max(0));
            out.extend(point.map(|value| Int(c"transition_point", value)));
        }
        _ => {}
    }
    out
}

/// Gives the live transition the configured settings.
fn apply_transition_params(runtime: &crate::ObsRuntime) {
    if runtime.transition_source.is_null()
        || runtime.live_transition_kind != runtime.program_transition_kind
    {
        return;
    }
    let settings = transition_settings(
        &runtime.program_transition_kind,
        &runtime.program_transition_params,
    );
    // SAFETY: the source is alive while the runtime holds it, and libobs copies
    // the strings.
    unsafe {
        let data = revo_lib::obs::obs_data_create();
        for setting in settings {
            match setting {
                TransitionSetting::Text(key, value) => {
                    if let Ok(value) = std::ffi::CString::new(value) {
                        revo_lib::obs::obs_data_set_string(data, key.as_ptr(), value.as_ptr());
                    }
                }
                TransitionSetting::Int(key, value) => {
                    revo_lib::obs::obs_data_set_int(data, key.as_ptr(), value)
                }
                TransitionSetting::Double(key, value) => {
                    revo_lib::obs::obs_data_set_double(data, key.as_ptr(), value)
                }
                TransitionSetting::Bool(key, value) => {
                    revo_lib::obs::obs_data_set_bool(data, key.as_ptr(), value)
                }
            }
        }
        revo_lib::obs::obs_source_update(runtime.transition_source, data);
        revo_lib::obs::obs_data_release(data);
    }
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
/// program. `Cut` switches instantly, `Fade` fades at the requested duration,
/// and `Configured` uses the configured kind, re-timed for this switch only.
/// None of them changes the configured transition.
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
            // The next ordinary switch brings the configured kind back.
            ensure_transition_source(runtime, "fade")?;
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
            let fallback = runtime.program_transition_duration_ms;
            let duration = if duration_ms > 0 {
                duration_ms
            } else {
                fallback
            };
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

/// Makes a scene with the same sources, not copies of them, as OBS does. The
/// scene on air stays.
pub fn duplicate_scene(
    runtime: &mut crate::ObsRuntime,
    from: &str,
    to: &str,
) -> Result<String, String> {
    let to = to.trim();
    if to.is_empty() {
        return Err("scene name required".to_string());
    }
    if runtime.scenes.contains_key(to) {
        return Err("scene already exists".to_string());
    }
    let original = runtime.scenes.get(from).ok_or("scene not found")?;
    let name = std::ffi::CString::new(to).map_err(|_| "scene name invalid".to_string())?;
    let items = |scene| {
        let mut items: Vec<*mut revo_lib::obs::obs_scene_item> = Vec::new();
        // SAFETY: the scene is alive and the callback only fills the list.
        unsafe {
            revo_lib::obs::obs_scene_enum_items(
                scene,
                Some(crate::scenes::scene_items::collect_scene_items_cb),
                &mut items as *mut _ as *mut std::os::raw::c_void,
            );
        }
        items
    };
    // SAFETY: the original is alive; the new scene is owned by its state below.
    let (scene, source) = unsafe {
        let scene = revo_lib::obs::obs_scene_duplicate(
            original.scene,
            name.as_ptr(),
            revo_lib::obs::obs_scene_duplicate_type_OBS_SCENE_DUP_REFS,
        );
        if scene.is_null() {
            return Err("failed to duplicate the scene".to_string());
        }
        (scene, revo_lib::obs::obs_scene_get_source(scene))
    };
    let mut state = crate::SceneState::new(to.to_string(), scene, source);
    let (before, after) = (items(original.scene), items(scene));
    // The items keep their ids, by which the program knows them.
    if before.len() == after.len() {
        for (old, new) in before.into_iter().zip(after) {
            if old == original.item_accent {
                state.item_accent = new;
            } else if old == original.item_text {
                state.item_text = new;
            } else if let Some((id, _)) = original.custom_items.iter().find(|(_, i)| **i == old) {
                state.custom_items.insert(id.clone(), new);
            }
            // SAFETY: both items belong to scenes that are alive.
            unsafe {
                let locked = revo_lib::obs::obs_sceneitem_locked(old);
                revo_lib::obs::obs_sceneitem_set_locked(new, locked);
                let source = revo_lib::obs::obs_sceneitem_get_source(new);
                crate::devices::levels::attach_volmeter(source);
            }
        }
    }
    runtime.scenes.insert(to.to_string(), state);
    let place = runtime.scene_order.iter().position(|name| name == from);
    let place = place.map_or(runtime.scene_order.len(), |index| index + 1);
    runtime.scene_order.insert(place, to.to_string());
    Ok(format!("duplicated {from} as {to}"))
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
            for scene in runtime.scenes.values_mut() {
                crate::scenes::scene_items::take_out(scene, state.scene_source);
            }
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
    let index = to_index.min(runtime.scene_order.len());
    runtime.scene_order.insert(index, scene_name);
    Ok(())
}

#[cfg(test)]
mod transition_tests {
    use super::*;

    #[test]
    fn params_become_the_settings_libobs_knows() {
        use TransitionSetting::*;
        let params = std::collections::BTreeMap::from(
            [
                ("direction", "up"),
                ("color", "#ff0000"),
                ("softness_pct", "35"),
                ("luma_image", "clock.png"),
                ("media_file", "/a.webm"),
                ("transition_point_ms", "400"),
            ]
            .map(|(key, value)| (key.to_string(), value.to_string())),
        );
        assert_eq!(
            transition_settings("slide", &params),
            [Text(c"direction", "up".into())]
        );
        assert_eq!(
            transition_settings("fade_to_color", &params),
            [Int(c"color", 0xFF0000FF)]
        );
        assert_eq!(
            transition_settings("luma_wipe", &params),
            [
                Text(c"luma_image", "clock.png".into()),
                Double(c"luma_softness", 0.35)
            ]
        );
        assert_eq!(
            transition_settings("stinger", &params),
            [
                Text(c"path", "/a.webm".into()),
                Int(c"tp_type", 0),
                Int(c"transition_point", 400)
            ]
        );
        assert!(transition_settings("cut", &params).is_empty());
    }

    #[test]
    fn move_is_a_known_kind_and_others_are_not() {
        let mut runtime = crate::ObsRuntime::default();
        let none = std::collections::BTreeMap::new;
        assert!(set_program_transition(&mut runtime, "move", 700, none()).is_ok());
        assert_eq!(runtime.program_transition_kind, "move");
        let error = set_program_transition(&mut runtime, "spin", 700, none()).unwrap_err();
        assert_eq!(error, "unknown transition kind: spin");
        assert_eq!(runtime.program_transition_kind, "move");

        let profile = |kind: &str| revo_core::models::TransitionProfile {
            name: format!("A {kind}"),
            kind: kind.to_string(),
            duration_ms: 500,
            params: Default::default(),
        };
        assert!(set_transition_profiles(&mut runtime, vec![profile("move")]).is_ok());
        assert!(set_transition_profiles(&mut runtime, vec![profile("spin")]).is_err());
    }
}
