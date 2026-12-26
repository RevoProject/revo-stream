// Scene-item helper bridge module.

pub unsafe extern "C" fn remove_scene_item_cb(
    _scene: *mut revo_lib::obs::obs_scene,
    item: *mut revo_lib::obs::obs_scene_item,
    _param: *mut std::os::raw::c_void,
) -> bool {
    if !item.is_null() {
        let source = revo_lib::obs::obs_sceneitem_get_source(item);
        crate::devices::levels::detach_volmeters_for_source(source);
        revo_lib::obs::obs_sceneitem_remove(item);
    }
    true
}

pub unsafe extern "C" fn collect_scene_items_cb(
    _scene: *mut revo_lib::obs::obs_scene,
    item: *mut revo_lib::obs::obs_scene_item,
    param: *mut std::os::raw::c_void,
) -> bool {
    if !param.is_null() {
        let list = &mut *(param as *mut Vec<*mut revo_lib::obs::obs_scene_item>);
        list.push(item);
    }
    true
}

/// Items of a scene, lowest first.
pub fn items_of(scene: &crate::SceneState) -> Vec<*mut revo_lib::obs::obs_scene_item> {
    let mut items = Vec::new();
    if !scene.scene.is_null() {
        // SAFETY: the scene is alive while its state is; the callback only
        // fills the list.
        unsafe {
            revo_lib::obs::obs_scene_enum_items(
                scene.scene,
                Some(collect_scene_items_cb),
                &mut items as *mut _ as *mut std::os::raw::c_void,
            );
        }
    }
    items
}

/// Names of the scenes that show this one, also through others.
pub fn scenes_showing(
    runtime: &crate::ObsRuntime,
    name: &str,
) -> std::collections::HashSet<String> {
    let mut found = std::collections::HashSet::new();
    let mut open = vec![name.to_string()];
    while let Some(name) = open.pop() {
        let Some(wanted) = runtime.scenes.get(&name).map(|scene| scene.scene_source) else {
            continue;
        };
        for (other, scene) in &runtime.scenes {
            // SAFETY: the items were just listed from a living scene.
            let shows = items_of(scene)
                .into_iter()
                .any(|item| unsafe { revo_lib::obs::obs_sceneitem_get_source(item) } == wanted);
            if shows && found.insert(other.clone()) {
                open.push(other.clone());
            }
        }
    }
    found
}

/// Takes a source out of a scene, wherever it is in there.
///
/// # Safety
/// `source` must be alive.
pub unsafe fn take_out(scene: &mut crate::SceneState, source: *mut revo_lib::obs::obs_source) {
    for item in items_of(scene) {
        if revo_lib::obs::obs_sceneitem_get_source(item) != source {
            continue;
        }
        let known = scene.custom_items.len();
        scene.custom_items.retain(|_, held| *held != item);
        revo_lib::obs::obs_sceneitem_remove(item);
        if scene.custom_items.len() < known {
            // The reference `custom_items` held.
            revo_lib::obs::obs_sceneitem_release(item);
        }
    }
}

pub fn resolve_scene_item(
    scene: &crate::SceneState,
    id: &str,
) -> Option<*mut revo_lib::obs::obs_scene_item> {
    match id {
        "accent" => Some(scene.item_accent),
        "title" => Some(scene.item_text),
        _ => scene
            .custom_items
            .get(id)
            .copied()
            .or_else(|| find_scene_item_by_name(scene, id)),
    }
}

pub fn scene_item_id(
    scene: &crate::SceneState,
    item: *mut revo_lib::obs::obs_scene_item,
) -> Option<String> {
    if item.is_null() {
        return None;
    }
    if item == scene.item_accent {
        return Some("accent".to_string());
    }
    if item == scene.item_text {
        return Some("title".to_string());
    }
    if let Some((custom_id, _)) = scene.custom_items.iter().find(|(_, v)| **v == item) {
        return Some(custom_id.clone());
    }
    unsafe {
        let source = revo_lib::obs::obs_sceneitem_get_source(item);
        if source.is_null() {
            return None;
        }
        let name_ptr = revo_lib::obs::obs_source_get_name(source);
        if name_ptr.is_null() {
            return None;
        }
        let name = std::ffi::CStr::from_ptr(name_ptr)
            .to_string_lossy()
            .to_string();
        if name.is_empty() {
            None
        } else {
            Some(name)
        }
    }
}

pub fn find_scene_item_by_name(
    scene: &crate::SceneState,
    name: &str,
) -> Option<*mut revo_lib::obs::obs_scene_item> {
    if scene.scene.is_null() {
        return None;
    }
    let mut items: Vec<*mut revo_lib::obs::obs_scene_item> = Vec::new();
    unsafe {
        revo_lib::obs::obs_scene_enum_items(
            scene.scene,
            Some(collect_scene_items_cb),
            &mut items as *mut _ as *mut std::os::raw::c_void,
        );
    }
    for item in items {
        if item.is_null() {
            continue;
        }
        unsafe {
            let source = revo_lib::obs::obs_sceneitem_get_source(item);
            if source.is_null() {
                continue;
            }
            let name_ptr = revo_lib::obs::obs_source_get_name(source);
            if name_ptr.is_null() {
                continue;
            }
            let item_name = std::ffi::CStr::from_ptr(name_ptr).to_string_lossy();
            if item_name == name {
                return Some(item);
            }
        }
    }
    None
}

/// Where one item is, in canvas pixels.
pub struct Placement {
    item: *mut revo_lib::obs::obs_scene_item,
    pos: revo_lib::obs::vec2,
    scale: revo_lib::obs::vec2,
    bounds: revo_lib::obs::vec2,
}

/// Placement of every item of every scene. Valid until items are removed.
pub fn placements(runtime: &crate::ObsRuntime) -> Vec<Placement> {
    let mut out = Vec::new();
    for scene in runtime.scenes.values() {
        let mut items: Vec<*mut revo_lib::obs::obs_scene_item> = Vec::new();
        // SAFETY: the scene is alive and keeps its items alive.
        unsafe {
            revo_lib::obs::obs_scene_enum_items(
                scene.scene,
                Some(collect_scene_items_cb),
                &mut items as *mut _ as *mut std::os::raw::c_void,
            );
            for item in items {
                let mut placement = Placement {
                    item,
                    pos: std::mem::zeroed(),
                    scale: std::mem::zeroed(),
                    bounds: std::mem::zeroed(),
                };
                revo_lib::obs::obs_sceneitem_get_pos(item, &mut placement.pos);
                revo_lib::obs::obs_sceneitem_get_scale(item, &mut placement.scale);
                revo_lib::obs::obs_sceneitem_get_bounds(item, &mut placement.bounds);
                out.push(placement);
            }
        }
    }
    out
}

/// Puts items back after the canvas changed, scaled by this factor. Set
/// explicitly because whether libobs does it on its own depends on its version.
pub fn place(placements: Vec<Placement>, factor: (f32, f32)) {
    for mut placement in placements {
        // SAFETY: no item was removed since `placements`.
        unsafe {
            for vector in [
                &mut placement.pos,
                &mut placement.scale,
                &mut placement.bounds,
            ] {
                vector.__bindgen_anon_1.__bindgen_anon_1.x *= factor.0;
                vector.__bindgen_anon_1.__bindgen_anon_1.y *= factor.1;
            }
            revo_lib::obs::obs_sceneitem_set_pos(placement.item, &placement.pos);
            revo_lib::obs::obs_sceneitem_set_scale(placement.item, &placement.scale);
            revo_lib::obs::obs_sceneitem_set_bounds(placement.item, &placement.bounds);
        }
    }
}

/// Shows or hides every source of the current scene, or of all scenes.
pub fn set_all_visible(
    runtime: &crate::ObsRuntime,
    visible: bool,
    all_scenes: bool,
) -> Result<usize, String> {
    let scenes: Vec<_> = if all_scenes {
        runtime.scenes.values().collect()
    } else {
        vec![crate::current_scene(runtime)?]
    };
    let mut count = 0;
    for scene in scenes {
        let mut items: Vec<*mut revo_lib::obs::obs_scene_item> = Vec::new();
        // SAFETY: the scene is alive and keeps its items alive.
        unsafe {
            revo_lib::obs::obs_scene_enum_items(
                scene.scene,
                Some(collect_scene_items_cb),
                &mut items as *mut _ as *mut std::os::raw::c_void,
            );
            for item in &items {
                revo_lib::obs::obs_sceneitem_set_visible(*item, visible);
            }
        }
        count += items.len();
    }
    Ok(count)
}
