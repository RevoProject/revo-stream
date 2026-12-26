use crate::utils::obs_data::{ObsData, ObsDataArray};
use revo_core::models::SCENE_TYPE;

pub fn reset_scenes(runtime: &mut crate::ObsRuntime) {
    let names: Vec<String> = runtime.scenes.keys().cloned().collect();
    for name in names {
        if let Some(state) = runtime.scenes.remove(&name) {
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
        }
    }
    // SAFETY: libobs is running, the graphics context is not held here, and both
    // objects belong to the runtime.
    unsafe {
        // The preview and the transition hold references of their own, and
        // libobs destroys sources later, on its own thread. Until all are gone
        // their names are taken and the new sources would be renamed "x 2".
        if !runtime.preview_view.is_null() {
            revo_lib::obs::obs_view_set_source(runtime.preview_view, 0, std::ptr::null_mut());
        }
        if !runtime.transition_source.is_null() {
            revo_lib::obs::obs_transition_clear(runtime.transition_source);
        }
        if runtime.initialized {
            while revo_lib::obs::obs_wait_for_destroy_queue() {}
        }
    }
    runtime.current_scene = None;
    runtime.locked_scenes.clear();
    runtime.scene_order.clear();
}

fn export_filter_kind_from_source_id(source_id: &str) -> String {
    match source_id.trim().to_ascii_lowercase().as_str() {
        "color_filter_v2" | "color_filter" => "color_correction".to_string(),
        "chroma_key_filter_v2" | "chroma_key_filter" => "chroma_key".to_string(),
        "crop_filter" => "crop_pad".to_string(),
        "gain_filter" => "gain".to_string(),
        "sharpness_filter_v2" | "sharpness_filter" => "sharpness".to_string(),
        "scroll_filter" => "scroll".to_string(),
        other => other.to_string(),
    }
}

/// Types that may implement a kind, best first. Kinds without a name of their
/// own are types.
fn import_filter_source_ids(kind: &str) -> Vec<&str> {
    match kind.trim() {
        "color_correction" => vec!["color_filter_v2", "color_filter"],
        "chroma_key" => vec!["chroma_key_filter_v2", "chroma_key_filter"],
        "crop_pad" => vec!["crop_filter"],
        "gain" => vec!["gain_filter"],
        "sharpness" => vec!["sharpness_filter_v2", "sharpness_filter"],
        "scroll" => vec!["scroll_filter"],
        "custom" | "" => Vec::new(),
        other => vec![other],
    }
}

unsafe extern "C" fn collect_source_filters_export_cb(
    _parent: *mut revo_lib::obs::obs_source_t,
    child: *mut revo_lib::obs::obs_source_t,
    param: *mut std::os::raw::c_void,
) {
    if child.is_null() || param.is_null() {
        return;
    }

    let out = &mut *(param as *mut Vec<serde_json::Value>);
    let name_ptr = revo_lib::obs::obs_source_get_name(child);
    if name_ptr.is_null() {
        return;
    }
    let filter_name = std::ffi::CStr::from_ptr(name_ptr)
        .to_string_lossy()
        .to_string();
    if filter_name.trim().is_empty() {
        return;
    }

    let id_ptr = revo_lib::obs::obs_source_get_id(child);
    let filter_source_id = if id_ptr.is_null() {
        "custom".to_string()
    } else {
        std::ffi::CStr::from_ptr(id_ptr)
            .to_string_lossy()
            .to_string()
    };

    out.push(serde_json::json!({
        "name": filter_name,
        "id": filter_source_id,
        "kind": export_filter_kind_from_source_id(&filter_source_id),
        "enabled": revo_lib::obs::obs_source_enabled(child),
        "settings": saved_settings(child)
    }));
}

/// The number under "format" in a collection. From 2 on, "settings" are what
/// libobs holds; before, they were flattened to text and nested ones were lost.
const COLLECTION_FORMAT: u64 = 2;

unsafe fn saved_settings(source: *mut revo_lib::obs::obs_source_t) -> serde_json::Value {
    ObsData::saved_settings(source)
        .and_then(|settings| settings.to_value())
        .unwrap_or_else(|error| {
            eprintln!("[scenes] settings not saved: {error}");
            serde_json::json!({})
        })
}

/// Settings of the first format, which are all text.
fn text_params(settings: Option<&serde_json::Value>) -> std::collections::HashMap<String, String> {
    let settings = settings.and_then(|v| v.as_object()).into_iter().flatten();
    settings
        .filter_map(|(key, value)| {
            let text = match value {
                serde_json::Value::String(text) => text.clone(),
                serde_json::Value::Number(number) => number.to_string(),
                serde_json::Value::Bool(flag) => flag.to_string(),
                _ => return None,
            };
            Some((key.clone(), text))
        })
        .collect()
}

unsafe fn apply_imported_filters_to_source(
    source: *mut revo_lib::obs::obs_source_t,
    raw_filters: &[serde_json::Value],
) {
    if source.is_null() {
        return;
    }

    for (index, filter_val) in raw_filters.iter().enumerate() {
        let Some(filter_obj) = filter_val.as_object() else {
            continue;
        };

        let filter_name = filter_obj
            .get("name")
            .and_then(|v| v.as_str())
            .map(|v| v.trim())
            .filter(|v| !v.is_empty())
            .map(|v| v.to_string())
            .unwrap_or_else(|| format!("Filter {}", index + 1));

        let filter_kind = filter_obj
            .get("kind")
            .and_then(|v| v.as_str())
            .unwrap_or("custom");

        let enabled = filter_obj
            .get("enabled")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);

        // The type it was, if it is still there, before others of its kind.
        let mut filter_source_ids = import_filter_source_ids(filter_kind);
        if let Some(id) = filter_obj.get("id").and_then(|v| v.as_str()) {
            filter_source_ids.retain(|known| *known != id);
            filter_source_ids.insert(0, id);
        }
        if filter_source_ids.is_empty() {
            continue;
        }
        let primary_filter_source_id = filter_source_ids[0];

        let saved = filter_obj.get("settings").filter(|v| v.is_object());
        let params = text_params(filter_obj.get("params"));

        let Ok(filter_name_c) = std::ffi::CString::new(filter_name.as_str()) else {
            continue;
        };

        let existing = revo_lib::obs::obs_source_get_filter_by_name(source, filter_name_c.as_ptr());
        if !existing.is_null() {
            let settings = revo_lib::obs::obs_source_get_settings(existing);
            if !settings.is_null() {
                crate::apply_source_params(settings, primary_filter_source_id, &params, None);
                let saved = saved.and_then(|v| ObsData::from_json(&v.to_string()).ok());
                if let Some(saved) = saved {
                    revo_lib::obs::obs_data_apply(settings, saved.as_ptr());
                }
                revo_lib::obs::obs_source_update(existing, settings);
                revo_lib::obs::obs_data_release(settings);
            }
            revo_lib::obs::obs_source_set_enabled(existing, enabled);
            revo_lib::obs::obs_source_release(existing);
            continue;
        }

        let settings = match saved {
            Some(saved) => ObsData::from_json(&saved.to_string()),
            None => ObsData::new(),
        };
        let Ok(settings) = settings else {
            continue;
        };
        if saved.is_none() {
            crate::apply_source_params(settings.as_ptr(), primary_filter_source_id, &params, None);
        }

        let mut created_filter: *mut revo_lib::obs::obs_source_t = std::ptr::null_mut();
        for source_id in filter_source_ids {
            let Ok(filter_id_c) = std::ffi::CString::new(source_id) else {
                continue;
            };
            // libobs would make a placeholder for a type it does not have.
            if revo_lib::obs::obs_source_get_display_name(filter_id_c.as_ptr()).is_null() {
                continue;
            }
            created_filter = revo_lib::obs::obs_source_create(
                filter_id_c.as_ptr(),
                filter_name_c.as_ptr(),
                settings.as_ptr(),
                std::ptr::null_mut(),
            );
            if !created_filter.is_null() {
                break;
            }
        }

        if created_filter.is_null() {
            continue;
        }

        revo_lib::obs::obs_source_filter_add(source, created_filter);
        if saved.is_some() {
            revo_lib::obs::obs_source_load(created_filter);
        }
        revo_lib::obs::obs_source_set_enabled(created_filter, enabled);
        revo_lib::obs::obs_source_release(created_filter);
    }
}

/// Applies the item state that is not part of the creation params.
fn apply_imported_item_state(
    runtime: &crate::ObsRuntime,
    id: &str,
    src: &serde_json::Value,
    hidden: bool,
) {
    let item = match crate::current_scene(runtime) {
        Ok(scene) => crate::resolve_scene_item(scene, id),
        Err(_) => None,
    };
    let Some(item) = item.filter(|item| !item.is_null()) else {
        return;
    };
    // SAFETY: the item was just created in the current scene and its source is
    // alive for as long as the item is.
    unsafe {
        if hidden {
            revo_lib::obs::obs_sceneitem_set_visible(item, false);
        } else if let Some(visible) = src.get("visible").and_then(|v| v.as_bool()) {
            revo_lib::obs::obs_sceneitem_set_visible(item, visible);
        }
        // OBS calls it "align".
        let alignment = src.pointer("/transform/alignment").or(src.get("align"));
        if let Some(alignment) = alignment.and_then(|v| v.as_u64()) {
            revo_lib::obs::obs_sceneitem_set_alignment(item, (alignment & 0xF) as u32);
        }
        let source = revo_lib::obs::obs_sceneitem_get_source(item);
        if source.is_null() {
            return;
        }
        if let Some(locked) = src.get("locked").and_then(|v| v.as_bool()) {
            revo_lib::obs::obs_sceneitem_set_locked(item, locked);
        }
        if let Some(locked) = src.get("volume_locked").and_then(|v| v.as_bool()) {
            crate::sources::source_flags::set_volume_locked(source, locked);
        }
        if let Some(volume) = src.get("volume").and_then(|v| v.as_f64()) {
            revo_lib::obs::obs_source_set_volume(source, volume as f32);
        }
        if let Some(muted) = src.get("muted").and_then(|v| v.as_bool()) {
            revo_lib::obs::obs_source_set_muted(source, muted);
        }
        if let Some(balance) = src.get("balance").and_then(|v| v.as_f64()) {
            revo_lib::obs::obs_source_set_balance_value(source, balance.clamp(0., 1.) as f32);
        }
        if let Some(sync) = src.get("sync").and_then(|v| v.as_i64()) {
            revo_lib::obs::obs_source_set_sync_offset(source, sync);
        }
        if let Some(mixers) = src.get("mixers").and_then(|v| v.as_u64()) {
            crate::sources::source_flags::set_tracks(source, (mixers & 0x3F) as u32);
        }
        if let Some(kind) = src.get("monitoring_type").and_then(|v| v.as_u64()) {
            crate::sources::source_flags::set_monitoring(source, kind.min(2) as i64);
        }
    }
}

pub fn build_collection_json(runtime: &crate::ObsRuntime) -> Result<String, String> {
    let mut scenes_json = Vec::new();

    let names: Vec<String> = if runtime.scene_order.is_empty() {
        runtime.scenes.keys().cloned().collect()
    } else {
        runtime.scene_order.clone()
    };

    for name in names.iter() {
        let scene = match runtime.scenes.get(name) {
            Some(scene) => scene,
            None => continue,
        };
        if scene.scene.is_null() {
            continue;
        }
        let mut items: Vec<*mut revo_lib::obs::obs_scene_item> = Vec::new();
        unsafe {
            revo_lib::obs::obs_scene_enum_items(
                scene.scene,
                Some(crate::scenes::scene_items::collect_scene_items_cb),
                &mut items as *mut _ as *mut std::os::raw::c_void,
            );
        }
        let mut sources_json = Vec::new();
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
                let name = if name_ptr.is_null() {
                    "".to_string()
                } else {
                    std::ffi::CStr::from_ptr(name_ptr)
                        .to_string_lossy()
                        .to_string()
                };
                let type_ptr = revo_lib::obs::obs_source_get_id(source);
                let source_type = if type_ptr.is_null() {
                    "Unknown".to_string()
                } else {
                    std::ffi::CStr::from_ptr(type_ptr)
                        .to_string_lossy()
                        .to_string()
                };
                let mut filters_json: Vec<serde_json::Value> = Vec::new();
                revo_lib::obs::obs_source_enum_filters(
                    source,
                    Some(collect_source_filters_export_cb),
                    &mut filters_json as *mut _ as *mut std::os::raw::c_void,
                );
                let item_crop = {
                    let mut crop: revo_lib::obs::obs_sceneitem_crop = std::mem::zeroed();
                    revo_lib::obs::obs_sceneitem_get_crop(item, &mut crop as *mut _);
                    serde_json::json!({
                        "left": crop.left, "top": crop.top,
                        "right": crop.right, "bottom": crop.bottom
                    })
                };
                super::bounds::settle(item);
                let mut pos: revo_lib::obs::vec2 = std::mem::zeroed();
                let mut scale: revo_lib::obs::vec2 = std::mem::zeroed();
                revo_lib::obs::obs_sceneitem_get_pos(item, &mut pos as *mut _);
                revo_lib::obs::obs_sceneitem_get_scale(item, &mut scale as *mut _);
                let base_w = revo_lib::obs::obs_source_get_width(source) as f32;
                let base_h = revo_lib::obs::obs_source_get_height(source) as f32;
                let size = if base_w > 0.0 && base_h > 0.0 {
                    serde_json::json!({
                        "width": base_w * scale.__bindgen_anon_1.__bindgen_anon_1.x,
                        "height": base_h * scale.__bindgen_anon_1.__bindgen_anon_1.y
                    })
                } else {
                    serde_json::Value::Null
                };
                sources_json.push(serde_json::json!({
                    "name": name,
                    "id": source_type,
                    // Those of a scene are its items, which are saved with it.
                    "settings": match source_type == SCENE_TYPE {
                        true => serde_json::json!({}),
                        false => saved_settings(source),
                    },
                    "filters": filters_json,
                    "volume": revo_lib::obs::obs_source_get_volume(source),
                    "muted": revo_lib::obs::obs_source_muted(source),
                    "balance": revo_lib::obs::obs_source_get_balance_value(source),
                    "sync": revo_lib::obs::obs_source_get_sync_offset(source),
                    "mixers": crate::sources::source_flags::tracks(source),
                    "monitoring_type": crate::sources::source_flags::monitoring(source),
                    "visible": revo_lib::obs::obs_sceneitem_visible(item),
                    "locked": revo_lib::obs::obs_sceneitem_locked(item),
                    "volume_locked": crate::sources::source_flags::volume_locked(source),
                    "transform": {
                        "pos": {"x": pos.__bindgen_anon_1.__bindgen_anon_1.x, "y": pos.__bindgen_anon_1.__bindgen_anon_1.y},
                        "scale": {"x": scale.__bindgen_anon_1.__bindgen_anon_1.x, "y": scale.__bindgen_anon_1.__bindgen_anon_1.y},
                        "size": size,
                        "rot": revo_lib::obs::obs_sceneitem_get_rot(item),
                        "alignment": revo_lib::obs::obs_sceneitem_get_alignment(item),
                        "crop": item_crop
                    }
                }));
            }
        }
        scenes_json.push(serde_json::json!({
            "name": name,
            "locked": runtime.locked_scenes.contains(name),
            "sources": sources_json
        }));
    }

    let doc = serde_json::json!({
        "name": "RevoStream",
        "format": COLLECTION_FORMAT,
        "current_scene": runtime.current_scene,
        "transition": {
            "kind": runtime.program_transition_kind,
            "duration_ms": runtime.program_transition_duration_ms,
            "params": runtime.program_transition_params,
            "profile": runtime.transition_profile
        },
        "transition_profiles": runtime.transition_profiles,
        "scenes": scenes_json
    });
    serde_json::to_string_pretty(&doc).map_err(|e| format!("export failed: {e}"))
}

pub fn export_scene_collection(runtime: &crate::ObsRuntime) -> Result<String, String> {
    build_collection_json(runtime)
}

/// Where the scene collection is autosaved.
pub fn autosave_path() -> Result<std::path::PathBuf, String> {
    Ok(crate::settings::core::runtime_data_dir()?
        .join("scenes")
        .join("collection.json"))
}

/// Filesystem part of `autosave_scene_collection`: receives the collection
/// JSON built by the command wrapper while it held the runtime lock; the
/// write itself runs with the lock released, as before the inversion.
pub fn autosave_scene_collection(json: String) -> Result<String, String> {
    let file = autosave_path()?;
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("failed to create scenes dir: {e}"))?;
    }
    crate::utils::atomic::write_if_changed(&file, json.as_bytes())
        .map_err(|e| format!("failed to write collection: {e}"))?;
    Ok(file.to_string_lossy().to_string())
}

pub fn export_scene_collection_obs(runtime: &crate::ObsRuntime) -> Result<String, String> {
    let mut scene_names: Vec<String> = runtime.scene_order.clone();
    if scene_names.is_empty() {
        scene_names = runtime.scenes.keys().cloned().collect();
    }
    let current_scene = runtime
        .current_scene
        .clone()
        .or_else(|| scene_names.first().cloned())
        .unwrap_or_else(|| "Scene".to_string());

    let order = ObsDataArray::new()?;
    for name in &scene_names {
        let scene = ObsData::new()?;
        scene.set_string(c"name", name);
        order.push(&scene);
    }
    let doc = ObsData::new()?;
    doc.set_array(c"sources", &ObsDataArray::saved_sources()?);
    doc.set_array(c"scene_order", &order);
    doc.set_string(c"current_scene", &current_scene);
    doc.set_string(c"current_program_scene", &current_scene);
    doc.set_string(c"name", "RevoStream");
    doc.set_int(c"version", 1);
    doc.to_json()
}

/// Filesystem part of `export_scene_collection_obs_to_file`: receives the
/// JSON exported by the command wrapper while it held the runtime lock;
/// parsing and writing run with the lock released, as before the inversion.
pub fn export_scene_collection_obs_to_file(
    json: String,
    path: String,
    ui_json: Option<String>,
) -> Result<String, String> {
    let mut exported: serde_json::Value = serde_json::from_str(&json)
        .map_err(|e| format!("failed to parse exported scene collection: {e}"))?;
    if let Some(raw_ui) = ui_json {
        let trimmed = raw_ui.trim();
        if !trimmed.is_empty() {
            let ui_value: serde_json::Value = serde_json::from_str(trimmed)
                .map_err(|e| format!("invalid ui_json payload: {e}"))?;
            if let Some(obj) = exported.as_object_mut() {
                obj.insert("revo_ui".to_string(), ui_value);
            }
        }
    }
    let json = serde_json::to_string_pretty(&exported)
        .map_err(|e| format!("failed to serialize scene collection: {e}"))?;
    let target = std::path::PathBuf::from(path);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("failed to create dir: {e}"))?;
    }
    crate::utils::atomic::write(&target, json).map_err(|e| format!("failed to write file: {e}"))?;
    Ok(format!(
        "OBS scenes exported to {}",
        target.to_string_lossy()
    ))
}

/// Filesystem part of `export_scene_collection_to_file`: receives the JSON
/// exported by the command wrapper while it held the runtime lock; parsing
/// and writing run with the lock released, as before the inversion.
pub fn export_scene_collection_to_file(
    json: String,
    path: String,
    ui_json: Option<String>,
) -> Result<String, String> {
    let mut exported: serde_json::Value = serde_json::from_str(&json)
        .map_err(|e| format!("failed to parse exported scene collection: {e}"))?;
    if let Some(raw_ui) = ui_json {
        let trimmed = raw_ui.trim();
        if !trimmed.is_empty() {
            let ui_value: serde_json::Value = serde_json::from_str(trimmed)
                .map_err(|e| format!("invalid ui_json payload: {e}"))?;
            if let Some(obj) = exported.as_object_mut() {
                obj.insert("revo_ui".to_string(), ui_value);
            }
        }
    }
    let json = serde_json::to_string_pretty(&exported)
        .map_err(|e| format!("failed to serialize scene collection: {e}"))?;
    let target = std::path::PathBuf::from(path);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("failed to create dir: {e}"))?;
    }
    crate::utils::atomic::write(&target, json).map_err(|e| format!("failed to write file: {e}"))?;
    Ok(format!("Scenes exported to {}", target.to_string_lossy()))
}

pub fn import_scene_collection(
    runtime: &mut crate::ObsRuntime,
    json: String,
) -> Result<String, String> {
    // Everything that can be checked is checked before the current scenes go,
    // and they come back if the rest fails.
    let plan = parse_collection(&json)?;
    let backup = build_collection_json(runtime)?;
    let imported = apply_collection(runtime, plan, true).and_then(|loaded| {
        if loaded.created == 0 {
            return Err("no sources imported (unsupported types?)".to_string());
        }
        Ok(loaded)
    });
    let Loaded {
        created: _,
        skipped,
        held_back,
    } = match imported {
        Ok(loaded) => loaded,
        Err(error) => {
            return Err(match load_collection(runtime, backup, false) {
                Ok(_) => format!("{error}; your scenes are unchanged"),
                Err(rollback) => format!("{error}; restoring your scenes failed too: {rollback}"),
            });
        }
    };
    // Kept in case the import turns out to be unwanted.
    if let Ok(path) = autosave_path() {
        let _ = crate::utils::atomic::write_private(path.with_extension("before-import"), backup);
    }
    let mut message = "Scene collection imported".to_string();
    if !skipped.is_empty() {
        message = format!("{message}, {INCOMPLETE}{}", listed(&skipped));
    }
    if held_back > 0 {
        message = format!(
            "{message}. Browser sources ({held_back}) are {HELD_BACK} their address and show them"
        );
    }
    Ok(message)
}

/// The first few names, so that they fit a status line.
pub fn listed(names: &[String]) -> String {
    const SHOWN: usize = 6;
    let mut text = names[..names.len().min(SHOWN)].join(", ");
    if names.len() > SHOWN {
        text += &format!(" and {} more", names.len() - SHOWN);
    }
    text
}

/// Phrases of an import's message when it needs the user's attention.
pub const INCOMPLETE: &str = "but without: ";
pub const HELD_BACK: &str = "hidden until you check";

/// Loads an autosaved collection, which unlike an import may legitimately hold
/// no sources. Returns the sources that could not be recreated.
pub fn restore_scene_collection(
    runtime: &mut crate::ObsRuntime,
    json: String,
) -> Result<Vec<String>, String> {
    load_collection(runtime, json, false).map(|loaded| loaded.skipped)
}

/// Sources handled while loading a collection.
#[derive(Default)]
pub(super) struct Loaded {
    pub(super) created: usize,
    /// What could not be loaded, for the user.
    pub(super) skipped: Vec<String>,
    /// Browser sources left hidden.
    pub(super) held_back: usize,
}

/// Replaces all scenes with the ones in `json`. An `untrusted` collection comes
/// from someone else: its browser sources stay hidden, because showing one
/// loads its address and runs its script.
fn load_collection(
    runtime: &mut crate::ObsRuntime,
    json: String,
    untrusted: bool,
) -> Result<Loaded, String> {
    let plan = parse_collection(&json)?;
    apply_collection(runtime, plan, untrusted)
}

/// A collection that was read completely and can be applied.
struct Plan {
    doc: serde_json::Value,
    scenes: Vec<serde_json::Value>,
}

/// Reads and checks a collection without touching anything.
/// The transition of the collection. One that cannot be used any more, such as
/// a stinger without its file, leaves the one there is.
fn apply_transition(runtime: &mut crate::ObsRuntime, saved: Option<&serde_json::Value>) {
    let Some(saved) = saved else { return };
    let kind = saved.get("kind").and_then(|v| v.as_str()).unwrap_or("cut");
    let duration = saved.get("duration_ms").and_then(|v| v.as_u64());
    let params = saved.get("params").cloned().unwrap_or_default();
    let result = crate::scenes::scene_ops::set_program_transition(
        runtime,
        kind,
        duration.unwrap_or(300).min(20_000) as u32,
        serde_json::from_value(params).unwrap_or_default(),
    );
    if let Err(error) = result {
        eprintln!("[scenes] transition not restored: {error}");
        // A plugin transition whose plugin is gone falls back to a fade.
        if error.starts_with("transition not available") {
            let fade = crate::scenes::scene_ops::set_program_transition(
                runtime,
                "fade",
                duration.unwrap_or(300).min(20_000) as u32,
                Default::default(),
            );
            if let Err(error) = fade {
                eprintln!("[scenes] fade fallback failed: {error}");
            }
        }
        return;
    }
    let profile = saved.get("profile").and_then(|v| v.as_str()).unwrap_or("");
    let known = runtime
        .transition_profiles
        .iter()
        .any(|known| known.name == profile);
    runtime.transition_profile = if known {
        profile.to_string()
    } else {
        String::new()
    };
}

fn parse_collection(json: &str) -> Result<Plan, String> {
    let doc: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("invalid JSON: {e}"))?;
    let mut scenes: Vec<serde_json::Value> = Vec::new();

    if super::obs_import::recognizes(&doc) {
        // Its sources are read when it is applied; here only the names matter.
        let names = super::obs_import::scene_names(&doc);
        scenes = names
            .iter()
            .map(|name| serde_json::json!({ "name": name }))
            .collect();
    }

    if scenes.is_empty() {
        if let Some(arr) = doc.get("scenes").and_then(|v| v.as_array()) {
            scenes = arr.clone();
        } else if let Some(arr) = doc.as_array() {
            scenes = arr.clone();
        }
    }

    if scenes.is_empty() {
        return Err("missing scenes array".to_string());
    }

    let mut names = std::collections::HashSet::new();
    for scene in &scenes {
        let name = scene
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("Scene");
        if name.trim().is_empty() || name.contains('\0') {
            return Err("a scene has no usable name".to_string());
        }
        if !names.insert(name.to_string()) {
            return Err(format!("two scenes are called '{name}'"));
        }
    }
    Ok(Plan { doc, scenes })
}

/// Creates a scene without making it the current one.
pub(super) fn add_empty_scene(runtime: &mut crate::ObsRuntime, name: &str) -> Result<(), String> {
    let name_c = std::ffi::CString::new(name).map_err(|_| "scene name invalid".to_string())?;
    // SAFETY: libobs copies the name; the scene state takes over the reference.
    let scene = unsafe { revo_lib::obs::obs_scene_create(name_c.as_ptr()) };
    if scene.is_null() {
        return Err("failed to create scene".to_string());
    }
    // SAFETY: just created.
    let source = unsafe { revo_lib::obs::obs_scene_get_source(scene) };
    let state = crate::SceneState::new(name.to_string(), scene, source);
    runtime.scenes.insert(name.to_string(), state);
    runtime.scene_order.push(name.to_string());
    Ok(())
}

/// Shows the scene that was current when the collection was saved.
fn select_scene(runtime: &mut crate::ObsRuntime, doc: &serde_json::Value, first: Option<String>) {
    let selected = doc
        .get("current_scene")
        .and_then(|v| v.as_str())
        .filter(|name| runtime.scenes.contains_key(*name))
        .map(str::to_string)
        .or(first);
    if let Some(selected) = selected {
        let _ = crate::set_current_scene_internal(runtime, selected.as_str());
    }
}

/// Puts saved items into a scene. `known` holds the names of the sources that
/// exist already and are used again.
fn load_items(
    runtime: &mut crate::ObsRuntime,
    scene_name: &str,
    sources: &[serde_json::Value],
    (typed, untrusted): (bool, bool),
    known: &mut std::collections::HashSet<String>,
    loaded: &mut Loaded,
) -> Result<(), String> {
    if sources.is_empty() {
        return Ok(());
    }
    // Sources are created in the current scene.
    if runtime.current_scene.as_deref() != Some(scene_name) {
        crate::set_current_scene_internal(runtime, scene_name)?;
    }
    for src in sources {
        let item_name = src
            .get("name")
            .or_else(|| src.get("source_name"))
            .and_then(|v| v.as_str())
            .unwrap_or("Source")
            .to_string();

        let source_type = src
            .get("id")
            .and_then(|v| v.as_str())
            .or_else(|| src.get("source_type").and_then(|v| v.as_str()))
            .or_else(|| src.get("type").and_then(|v| v.as_str()))
            .unwrap_or("color_source")
            .to_string();
        let settings = src
            .get("settings")
            .cloned()
            .or_else(|| src.get("params").cloned())
            .unwrap_or(serde_json::Value::Null);
        let mut params = match typed {
            true => Default::default(),
            false => text_params(Some(&settings)),
        };
        let mut saved = settings.is_object().then_some(settings).filter(|_| typed);
        if let Some(settings) = &mut saved {
            super::obs_import::settings_for_this_system(&source_type, settings);
        }
        let source_type = match source_type.as_str() {
            "color_source" => "color_source_v2".to_string(),
            "text_ft2_source" => "text_ft2_source_v2".to_string(),
            // The Windows text source; elsewhere this is its counterpart.
            "text_gdiplus" | "text_gdiplus_v2" | "text_gdiplus_v3" if !cfg!(windows) => {
                "text_ft2_source_v2".to_string()
            }
            other => other.to_string(),
        };

        if let Some(pos) = src.get("pos") {
            if let Some(x) = pos.get("x").and_then(|v| v.as_f64()) {
                params.insert("pos_x".to_string(), x.to_string());
            }
            if let Some(y) = pos.get("y").and_then(|v| v.as_f64()) {
                params.insert("pos_y".to_string(), y.to_string());
            }
        }
        if let Some(scale) = src.get("scale") {
            if let Some(x) = scale.get("x").and_then(|v| v.as_f64()) {
                params.insert("scale_x".to_string(), x.to_string());
            }
            if let Some(y) = scale.get("y").and_then(|v| v.as_f64()) {
                params.insert("scale_y".to_string(), y.to_string());
            }
        }
        if let Some(bounds) = src.get("bounds") {
            if let Some(x) = bounds.get("x").and_then(|v| v.as_f64()) {
                if x > 0.0 {
                    params.insert("item_width".to_string(), x.to_string());
                }
            }
            if let Some(y) = bounds.get("y").and_then(|v| v.as_f64()) {
                if y > 0.0 {
                    params.insert("item_height".to_string(), y.to_string());
                }
            }
        }
        if let Some(transform) = src.get("transform") {
            if let Some(pos) = transform.get("pos") {
                if let Some(x) = pos.get("x").and_then(|v| v.as_f64()) {
                    params.insert("pos_x".to_string(), x.to_string());
                }
                if let Some(y) = pos.get("y").and_then(|v| v.as_f64()) {
                    params.insert("pos_y".to_string(), y.to_string());
                }
            }
            if let Some(size) = transform.get("size") {
                if let Some(w) = size.get("width").and_then(|v| v.as_f64()) {
                    params.insert("item_width".to_string(), w.to_string());
                }
                if let Some(h) = size.get("height").and_then(|v| v.as_f64()) {
                    params.insert("item_height".to_string(), h.to_string());
                }
            }
            if let Some(rot) = transform.get("rot").and_then(|v| v.as_f64()) {
                params.insert("rot".to_string(), rot.to_string());
            }
            for side in ["left", "top", "right", "bottom"] {
                if let Some(value) = transform
                    .pointer(&format!("/crop/{side}"))
                    .and_then(|v| v.as_i64())
                {
                    params.insert(format!("crop_{side}"), value.to_string());
                }
            }
            if let Some(scale) = transform.get("scale") {
                if let Some(x) = scale.get("x").and_then(|v| v.as_f64()) {
                    params.insert("scale_x".to_string(), x.to_string());
                }
                if let Some(y) = scale.get("y").and_then(|v| v.as_f64()) {
                    params.insert("scale_y".to_string(), y.to_string());
                }
            }
        }

        let name = item_name;
        let mut id = name.clone();
        let is_scene = source_type == SCENE_TYPE;
        if is_scene || known.contains(&name) {
            let mut counter = 1;
            while crate::resolve_scene_item(crate::current_scene(runtime)?, &id)
                .is_some_and(|item| !item.is_null())
            {
                counter += 1;
                id = format!("{name}-{counter}");
            }
            let hold_back = untrusted && source_type == "browser_source";
            let placed = match is_scene {
                true => crate::sources::source_ops::place_scene(runtime, &id, &name, &params),
                false => {
                    crate::sources::source_ops::place_existing_source(runtime, &id, &name, &params)
                }
            };
            match placed {
                Ok(()) => {
                    let filters = src.get("filters").and_then(|v| v.as_array());
                    if let Some(filters) = filters.filter(|_| is_scene) {
                        let source = runtime.scenes[&name].scene_source;
                        // SAFETY: the runtime keeps the scene alive.
                        unsafe { apply_imported_filters_to_source(source, filters) };
                    }
                    loaded.created += 1;
                    loaded.held_back += usize::from(hold_back);
                    apply_imported_item_state(runtime, &id, &src, hold_back);
                }
                Err(_) => loaded.skipped.push(name),
            }
            continue;
        }
        let create = crate::SourceCreate {
            id,
            name,
            source_type,
            params,
        };

        match crate::sources::source_ops::create_source_with_settings(
            runtime,
            &create,
            saved.as_ref(),
        ) {
            Ok(_) => {
                loaded.created += 1;
                known.insert(create.name.clone());
                let imported_filters = src
                    .get("filters")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                let hold_back = untrusted && create.source_type == "browser_source";
                loaded.held_back += usize::from(hold_back);
                apply_imported_item_state(runtime, create.id.as_str(), &src, hold_back);
                if !imported_filters.is_empty() {
                    let current_scene = crate::current_scene(runtime)?;
                    if let Some(item) = crate::resolve_scene_item(current_scene, create.id.as_str())
                    {
                        if !item.is_null() {
                            unsafe {
                                let source = revo_lib::obs::obs_sceneitem_get_source(item);
                                apply_imported_filters_to_source(source, &imported_filters);
                            }
                        }
                    }
                }
            }
            Err(error) => {
                eprintln!("[scenes] {}: {error}", create.name);
                loaded.skipped.push(create.name);
            }
        }
    }
    Ok(())
}

/// Brings back one scene of a saved collection, with its place in the list and
/// in the scenes that showed it. What is on air stays, unless it was this one.
pub fn restore_scene(
    runtime: &mut crate::ObsRuntime,
    json: &str,
    name: &str,
) -> Result<String, String> {
    if runtime.scenes.contains_key(name) {
        return Err("scene already exists".into());
    }
    let Plan { doc, scenes } = parse_collection(json)?;
    let place = scenes.iter().position(|scene| scene["name"] == name);
    let place = place.ok_or("the removed scene is not known any more")?;
    let sources = |scene: &serde_json::Value| scene["sources"].as_array().cloned();
    // Those that other scenes still use.
    let mut known: std::collections::HashSet<String> = runtime
        .scenes
        .values()
        .flat_map(super::scene_items::items_of)
        .map(|item| {
            // SAFETY: the scenes keep their items and the sources in them alive.
            unsafe {
                super::super::runtime::helpers::cstr_to_string(revo_lib::obs::obs_source_get_name(
                    revo_lib::obs::obs_sceneitem_get_source(item),
                ))
            }
        })
        .collect();
    let current = runtime.current_scene.clone();
    add_empty_scene(runtime, name)?;
    runtime.scene_order.pop();
    let end = runtime.scene_order.len();
    runtime.scene_order.insert(place.min(end), name.to_string());

    let mut loaded = Loaded::default();
    let trusted = (true, false);
    // Named directly: switching to it would show it to the viewers.
    runtime.current_scene = Some(name.to_string());
    let items = sources(&scenes[place]).unwrap_or_default();
    let mut result = load_items(runtime, name, &items, trusted, &mut known, &mut loaded);
    for scene in &scenes {
        let other = scene["name"].as_str().unwrap_or_default();
        if other == name || !runtime.scenes.contains_key(other) {
            continue;
        }
        runtime.current_scene = Some(other.to_string());
        for (index, item) in sources(scene).unwrap_or_default().iter().enumerate() {
            if item["id"] != SCENE_TYPE || item["name"] != name {
                continue;
            }
            let item = std::slice::from_ref(item);
            let placed = load_items(runtime, other, item, trusted, &mut known, &mut loaded);
            result = result.and(placed);
            if let Some(item) = super::scene_items::items_of(&runtime.scenes[other]).last() {
                // SAFETY: an item of a scene that is alive.
                unsafe {
                    revo_lib::obs::obs_sceneitem_set_order_position(*item, index as i32);
                }
            }
        }
    }
    runtime.current_scene = current;
    result?;
    if scenes[place]["locked"] == true {
        runtime.locked_scenes.insert(name.to_string());
    }
    if doc["current_scene"] == name {
        crate::set_current_scene_internal(runtime, name)?;
    }
    if !loaded.skipped.is_empty() {
        return Ok(format!(
            "restored {name}, {INCOMPLETE}{}",
            listed(&loaded.skipped)
        ));
    }
    Ok(format!("restored {name}"))
}

/// Replaces all scenes. A failure leaves a partial state for the caller to roll
/// back.
fn apply_collection(
    runtime: &mut crate::ObsRuntime,
    plan: Plan,
    untrusted: bool,
) -> Result<Loaded, String> {
    let Plan { doc, scenes } = plan;
    reset_scenes(runtime);
    runtime.scene_order.clear();
    if super::obs_import::recognizes(&doc) {
        let loaded = super::obs_import::apply(runtime, &doc)?;
        let first = runtime.scene_order.first().cloned();
        select_scene(runtime, &doc, first);
        return Ok(loaded);
    }

    let typed = doc["format"].as_u64().unwrap_or(1) >= COLLECTION_FORMAT;
    let mut first_scene_name: Option<String> = None;
    let mut loaded = Loaded::default();
    // Sources of this collection by the name libobs gave them, so that one used
    // in several places stays one source.
    let mut known = std::collections::HashSet::new();
    // All of them first: one may show another that comes later.
    for scene in &scenes {
        let name = scene.get("name").and_then(|v| v.as_str());
        add_empty_scene(runtime, name.unwrap_or("Scene"))?;
    }
    for scene_val in scenes {
        let scene_name = scene_val
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("Scene")
            .to_string();

        if first_scene_name.is_none() {
            first_scene_name = Some(scene_name.clone());
        }

        if scene_val.get("locked").and_then(|v| v.as_bool()) == Some(true) {
            runtime.locked_scenes.insert(scene_name.clone());
        }

        let sources = scene_val
            .get("sources")
            .and_then(|v| v.as_array())
            .cloned()
            .or_else(|| scene_val.get("items").and_then(|v| v.as_array()).cloned())
            .unwrap_or_default();
        load_items(
            runtime,
            &scene_name,
            &sources,
            (typed, untrusted),
            &mut known,
            &mut loaded,
        )?;
    }

    select_scene(runtime, &doc, first_scene_name);

    let profiles = doc.get("transition_profiles").cloned().unwrap_or_default();
    let profiles: Vec<revo_core::models::TransitionProfile> =
        serde_json::from_value(profiles).unwrap_or_default();
    // Imported ones are added to those there are.
    let mut all = runtime.transition_profiles.clone();
    for profile in profiles {
        let name = profile.name.to_lowercase();
        if !all.iter().any(|known| known.name.to_lowercase() == name) {
            all.push(profile);
        }
    }
    if let Err(error) = crate::scenes::scene_ops::set_transition_profiles(runtime, all) {
        eprintln!("[scenes] custom transitions not restored: {error}");
    }
    apply_transition(runtime, doc.get("transition"));

    Ok(loaded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_of_the_first_format_are_read_as_text() {
        let old = serde_json::json!({"a": "x", "b": 2, "c": 1.5, "d": true, "e": {"f": 1}});
        let read = text_params(Some(&old));
        assert_eq!(read.len(), 4);
        assert_eq!((&*read["a"], &*read["b"]), ("x", "2"));
        assert_eq!((&*read["c"], &*read["d"]), ("1.5", "true"));
        assert!(text_params(None).is_empty());
    }

    #[test]
    fn broken_collections_are_refused_before_anything_changes() {
        let mut runtime = crate::ObsRuntime::default();
        runtime.scene_order.push("mine".into());
        for (json, reason) in [
            ("{", "invalid JSON"),
            ("{}", "missing scenes"),
            (r#"{"scenes":[]}"#, "missing scenes"),
            (r#"{"scenes":[{"name":"a"},{"name":"a"}]}"#, "two scenes"),
            (r#"{"scenes":[{"name":" "}]}"#, "no usable name"),
            (r#"{"scenes":[{"name":"a\u0000"}]}"#, "no usable name"),
        ] {
            let error = import_scene_collection(&mut runtime, json.to_string()).unwrap_err();
            assert!(error.contains(reason), "{json}: {error}");
            assert_eq!(runtime.scene_order, ["mine"]);
        }
    }
}
