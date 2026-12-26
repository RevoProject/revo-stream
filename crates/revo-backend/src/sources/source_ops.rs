use revo_core::planner::{centered_position, fit_scale, stretch_scale};

use crate::utils::obs_data::ObsData;

const OBS_SOURCE_CAP_DISABLED: u32 = 1 << 10;

fn should_expose_source_type(output_flags: u32, debug_build: bool) -> bool {
    debug_build || output_flags & OBS_SOURCE_CAP_DISABLED == 0
}

pub fn list_external_source_types(
    _runtime: &crate::ObsRuntime,
) -> Result<Vec<crate::SourceTypeItem>, String> {
    let mut out: Vec<crate::SourceTypeItem> = Vec::new();
    let mut idx: usize = 0;

    unsafe {
        loop {
            let mut id_ptr: *const std::os::raw::c_char = std::ptr::null();
            let mut unversioned: *const std::os::raw::c_char = std::ptr::null();
            let ok = revo_lib::obs::obs_enum_input_types2(idx, &mut id_ptr, &mut unversioned);
            if !ok {
                break;
            }

            if !id_ptr.is_null() {
                let id = std::ffi::CStr::from_ptr(id_ptr)
                    .to_string_lossy()
                    .to_string();
                // Older versions of a type exist for collections made with them.
                let latest = revo_lib::obs::obs_get_latest_input_type_id(unversioned);
                let outdated =
                    !latest.is_null() && std::ffi::CStr::from_ptr(latest).to_string_lossy() != id;
                if !id.trim().is_empty() && !outdated {
                    let output_flags = revo_lib::obs::obs_get_source_output_flags(id_ptr);
                    if !should_expose_source_type(output_flags, cfg!(debug_assertions)) {
                        idx += 1;
                        continue;
                    }
                    if id == "browser_source"
                        && crate::sources::browser::is_enabled()
                        && crate::sources::browser::chromium_binary().is_none()
                    {
                        // Custom snapshot browser requested but unavailable;
                        // when disabled, allow a native obs-browser module to
                        // expose the same source id for coexistence.
                        idx += 1;
                        continue;
                    }
                    let display_ptr = revo_lib::obs::obs_source_get_display_name(id_ptr);
                    let label = if display_ptr.is_null() {
                        id.clone()
                    } else {
                        std::ffi::CStr::from_ptr(display_ptr)
                            .to_string_lossy()
                            .to_string()
                    };

                    out.push(crate::SourceTypeItem {
                        id,
                        label,
                        audio_capable: output_flags & revo_lib::obs::OBS_SOURCE_AUDIO != 0,
                        plugin: plugin_of(unversioned),
                    });
                }
            }

            idx += 1;
        }
    }

    // Not an input type, but added like one.
    out.push(crate::SourceTypeItem {
        id: revo_core::models::SCENE_TYPE.to_string(),
        label: "Scene".to_string(),
        audio_capable: false,
        plugin: "RevoStream".to_string(),
    });
    out.sort_by(|a, b| a.label.cmp(&b.label).then(a.id.cmp(&b.id)));
    out.dedup_by(|a, b| a.id == b.id);
    Ok(out)
}

/// Name of the module that registered this source type.
pub unsafe fn plugin_of(type_id: *const std::os::raw::c_char) -> String {
    let module = revo_lib::obs::obs_source_get_module(type_id);
    if module.is_null() {
        return String::new();
    }
    let text = |pointer: *const std::os::raw::c_char| {
        if pointer.is_null() {
            return String::new();
        }
        let text = std::ffi::CStr::from_ptr(pointer);
        text.to_string_lossy().trim().to_string()
    };
    let name = text(revo_lib::obs::obs_get_module_name(module));
    if !name.is_empty() {
        return name;
    }
    let file = text(revo_lib::obs::obs_get_module_file_name(module));
    match file.rsplit_once('.') {
        Some((stem, _)) => stem.to_string(),
        None => file,
    }
}

struct ReusableSourceContext {
    wanted_type: String,
    items: Vec<crate::ReusableSourceInfo>,
}

fn reusable_source_type_matches(wanted: &str, actual: &str, unversioned: &str) -> bool {
    let wanted_unversioned = wanted
        .rsplit_once("_v")
        .filter(|(_, version)| !version.is_empty() && version.chars().all(|ch| ch.is_ascii_digit()))
        .map(|(base, _)| base)
        .unwrap_or(wanted);
    actual == wanted
        || unversioned == wanted
        || unversioned == wanted_unversioned
        || matches!(
            (wanted, actual),
            ("window_capture", "xcomposite_input") | ("xcomposite_input", "window_capture")
        )
        || matches!(
            (wanted, unversioned),
            ("window_capture", "xcomposite_input") | ("xcomposite_input", "window_capture")
        )
}

unsafe extern "C" fn collect_reusable_source(
    param: *mut std::os::raw::c_void,
    source: *mut revo_lib::obs::obs_source_t,
) -> bool {
    if param.is_null() || source.is_null() {
        return true;
    }
    if revo_lib::obs::obs_source_get_type(source)
        != revo_lib::obs::obs_source_type_OBS_SOURCE_TYPE_INPUT
    {
        return true;
    }
    let type_ptr = revo_lib::obs::obs_source_get_unversioned_id(source);
    let actual_type_ptr = revo_lib::obs::obs_source_get_id(source);
    let name_ptr = revo_lib::obs::obs_source_get_name(source);
    if type_ptr.is_null() || actual_type_ptr.is_null() || name_ptr.is_null() {
        return true;
    }
    let unversioned_type = std::ffi::CStr::from_ptr(type_ptr)
        .to_string_lossy()
        .to_string();
    let actual_type = std::ffi::CStr::from_ptr(actual_type_ptr)
        .to_string_lossy()
        .to_string();
    let name = std::ffi::CStr::from_ptr(name_ptr)
        .to_string_lossy()
        .to_string();
    let context = &mut *(param as *mut ReusableSourceContext);
    if reusable_source_type_matches(&context.wanted_type, &actual_type, &unversioned_type)
        && !name.trim().is_empty()
    {
        context.items.push(crate::ReusableSourceInfo {
            name,
            source_type: actual_type,
            scenes: Vec::new(),
        });
    }
    true
}

pub fn list_reusable_sources(
    runtime: &crate::ObsRuntime,
    source_type: String,
) -> Result<Vec<crate::ReusableSourceInfo>, String> {
    if source_type == revo_core::models::SCENE_TYPE {
        return Ok(list_usable_scenes(runtime));
    }
    let mut context = ReusableSourceContext {
        wanted_type: source_type,
        items: Vec::new(),
    };
    unsafe {
        revo_lib::obs::obs_enum_sources(
            Some(collect_reusable_source),
            &mut context as *mut _ as *mut std::os::raw::c_void,
        );
    }
    context
        .items
        .sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    context.items.dedup_by(|a, b| a.name == b.name);
    for item in &mut context.items {
        let Ok(name) = std::ffi::CString::new(item.name.as_str()) else {
            continue;
        };
        item.scenes = runtime
            .scenes
            .iter()
            // SAFETY: the scene is alive while the runtime holds it.
            .filter(|(_, scene)| unsafe {
                !revo_lib::obs::obs_scene_find_source(scene.scene, name.as_ptr()).is_null()
            })
            .map(|(scene, _)| scene.clone())
            .collect();
        item.scenes.sort();
    }
    // What no scene shows is being destroyed.
    context.items.retain(|item| !item.scenes.is_empty());
    Ok(context.items)
}

/// Scenes the current one can show: neither itself nor one it is part of.
fn list_usable_scenes(runtime: &crate::ObsRuntime) -> Vec<crate::ReusableSourceInfo> {
    use crate::scenes::scene_items::scenes_showing;
    let current = runtime.current_scene.as_deref().unwrap_or_default();
    let around = scenes_showing(runtime, current);
    let names = runtime.scene_order.iter();
    names
        .filter(|name| *name != current && !around.contains(*name))
        .map(|name| {
            let mut scenes: Vec<String> = scenes_showing(runtime, name).into_iter().collect();
            scenes.sort();
            crate::ReusableSourceInfo {
                name: name.clone(),
                source_type: revo_core::models::SCENE_TYPE.to_string(),
                scenes,
            }
        })
        .collect()
}

/// Shows a scene in the current one.
pub fn place_scene(
    runtime: &mut crate::ObsRuntime,
    id: &str,
    name: &str,
    params: &std::collections::HashMap<String, String>,
) -> Result<(), String> {
    let source = runtime
        .scenes
        .get(name)
        .map(|scene| scene.scene_source)
        .filter(|source| !source.is_null())
        .ok_or_else(|| format!("there is no scene '{name}'"))?;
    let current = runtime.current_scene.clone().unwrap_or_default();
    if current == name
        || crate::scenes::scene_items::scenes_showing(runtime, &current).contains(name)
    {
        return Err(format!(
            "'{name}' already shows this scene, so it cannot be put into it"
        ));
    }
    // SAFETY: the runtime keeps the scene alive.
    unsafe { place_source(runtime, id, source, params) }
}

pub fn add_existing_source(
    runtime: &mut crate::ObsRuntime,
    id: String,
    source_name: String,
) -> Result<String, String> {
    place_existing_source(runtime, &id, &source_name, &Default::default())?;
    Ok(format!("added existing source {source_name}"))
}

/// Shows a source that exists already in the current scene as well.
pub fn place_existing_source(
    runtime: &mut crate::ObsRuntime,
    id: &str,
    source_name: &str,
    params: &std::collections::HashMap<String, String>,
) -> Result<(), String> {
    let name = std::ffi::CString::new(source_name.trim())
        .map_err(|_| "invalid source name".to_string())?;
    // SAFETY: the lookup returns a reference, released here.
    unsafe {
        let source = revo_lib::obs::obs_get_source_by_name(name.as_ptr());
        if source.is_null() {
            return Err(format!("existing source not found: {source_name}"));
        }
        let placed = place_source(runtime, id, source, params);
        revo_lib::obs::obs_source_release(source);
        placed
    }
}

/// # Safety
/// `source` must be alive.
unsafe fn place_source(
    runtime: &mut crate::ObsRuntime,
    id: &str,
    source: *mut revo_lib::obs::obs_source,
    params: &std::collections::HashMap<String, String>,
) -> Result<(), String> {
    let scene = crate::current_scene_mut(runtime)?;
    if crate::resolve_scene_item(scene, id.trim()).is_some_and(|item| !item.is_null()) {
        return Err("source item id already exists".to_string());
    }
    let item = revo_lib::obs::obs_scene_add(scene.scene, source);
    if item.is_null() {
        return Err("failed to add existing source to scene".to_string());
    }
    revo_lib::obs::obs_sceneitem_set_visible(item, true);
    if !params.is_empty() {
        let transform = without_unknown_item_dims(params);
        crate::apply_scene_item_transform(item, source, &transform);
    }
    scene.custom_items.insert(id.to_string(), item);
    crate::devices::levels::attach_volmeter(source);
    Ok(())
}

#[cfg(test)]
mod source_type_visibility_tests {
    use super::{
        resolve_filter_source_ids, reusable_source_type_matches, should_expose_source_type,
        OBS_SOURCE_CAP_DISABLED,
    };
    use revo_core::planner::{centered_position, fit_scale, stretch_scale};

    #[test]
    fn internal_source_types_are_debug_only() {
        assert!(should_expose_source_type(OBS_SOURCE_CAP_DISABLED, true));
        assert!(!should_expose_source_type(OBS_SOURCE_CAP_DISABLED, false));
        assert!(should_expose_source_type(0, false));
    }

    #[test]
    fn reusable_sources_match_versioned_ids_and_capture_aliases() {
        assert!(reusable_source_type_matches(
            "text_ft2_source_v2",
            "text_ft2_source_v2",
            "text_ft2_source"
        ));
        assert!(reusable_source_type_matches(
            "window_capture",
            "xcomposite_input",
            "xcomposite_input"
        ));
        assert!(!reusable_source_type_matches(
            "image_source",
            "ffmpeg_source",
            "ffmpeg_source"
        ));
    }

    #[test]
    fn every_filter_kind_offered_by_the_ui_maps_to_libobs() {
        for kind in [
            "color_correction",
            "chroma_key",
            "crop_pad",
            "gain",
            "sharpness",
            "scroll",
            "noise_suppression",
            "noise_gate",
            "compressor",
            "limiter",
            "expander",
        ] {
            assert!(
                !resolve_filter_source_ids(kind).is_empty(),
                "unmapped filter kind: {kind}"
            );
        }
    }

    #[test]
    fn source_fit_preserves_aspect_ratio_and_never_upscales() {
        assert_eq!(fit_scale(3840, 2160, 1920, 1080), Some(0.5));
        assert_eq!(fit_scale(2560, 1080, 1920, 1080), Some(0.75));
        assert_eq!(fit_scale(640, 480, 1920, 1080), Some(1.0));
        assert_eq!(fit_scale(0, 480, 1920, 1080), None);
    }

    #[test]
    fn fit_centers_a_partially_filled_box() {
        let scale = fit_scale(1920, 1440, 1920, 1080).unwrap();
        assert_eq!(scale, 0.75);
        assert_eq!(
            centered_position(1920, 1080, 1920.0 * scale, 1440.0 * scale),
            (240.0, 0.0)
        );
    }

    #[test]
    fn stretch_fills_canvas_with_independent_axes() {
        assert_eq!(stretch_scale(640, 480, 1920, 1080), Some((3.0, 2.25)));
        assert_eq!(stretch_scale(0, 480, 1920, 1080), None);
    }
}

pub fn list_sources(runtime: &crate::ObsRuntime) -> Result<Vec<crate::SourceInfo>, String> {
    Ok(collect_sources(runtime))
}

/// Scene-item dimensions (item_width/item_height) and a dims_ready flag.
/// dims_ready is "1" when the size is known and "0" while an asynchronous
/// source has not reported its dimensions yet.
fn resolve_item_dims(
    item: *mut revo_lib::obs::obs_scene_item,
    source: *mut revo_lib::obs::obs_source,
    scale: &revo_lib::obs::vec2,
) -> (f32, f32, bool) {
    unsafe {
        let base_w = revo_lib::obs::obs_source_get_width(source) as f32;
        let base_h = revo_lib::obs::obs_source_get_height(source) as f32;
        if base_w > 0.0 && base_h > 0.0 {
            return (
                base_w * scale.__bindgen_anon_1.__bindgen_anon_1.x,
                base_h * scale.__bindgen_anon_1.__bindgen_anon_1.y,
                true,
            );
        }

        // A source may not have dimensions yet. Use scene-item bounds when they
        // are available because those represent its current on-scene size.
        let mut info: revo_lib::obs::obs_transform_info = std::mem::zeroed();
        revo_lib::obs::obs_sceneitem_get_info2(item, &mut info as *mut _);
        let mut bounds: revo_lib::obs::vec2 = std::mem::zeroed();
        revo_lib::obs::obs_sceneitem_get_bounds(item, &mut bounds as *mut _);
        let bounds_w = bounds.__bindgen_anon_1.__bindgen_anon_1.x;
        let bounds_h = bounds.__bindgen_anon_1.__bindgen_anon_1.y;
        if info.bounds_type != revo_lib::obs::obs_bounds_type_OBS_BOUNDS_NONE
            && bounds_w > 0.0
            && bounds_h > 0.0
        {
            return (bounds_w, bounds_h, true);
        }

        (0.0, 0.0, false)
    }
}

/// Remove non-positive item dimensions. The transform helpers would otherwise
/// treat them as real values and calculate a zero scale.
fn without_unknown_item_dims(
    params: &std::collections::HashMap<String, String>,
) -> std::collections::HashMap<String, String> {
    let mut out = params.clone();
    for key in ["item_width", "item_height"] {
        if out
            .get(key)
            .and_then(|v| v.parse::<f32>().ok())
            .is_some_and(|v| v <= 0.0)
        {
            out.remove(key);
        }
    }
    out
}

pub fn collect_sources(runtime: &crate::ObsRuntime) -> Vec<crate::SourceInfo> {
    if !runtime.initialized {
        return vec![];
    }
    let scene = match crate::current_scene(runtime) {
        Ok(scene) => scene,
        Err(_) => return vec![],
    };
    unsafe {
        let mut list = Vec::new();
        let mut items: Vec<*mut revo_lib::obs::obs_scene_item> = Vec::new();
        revo_lib::obs::obs_scene_enum_items(
            scene.scene,
            Some(crate::scenes::scene_items::collect_scene_items_cb),
            &mut items as *mut _ as *mut std::os::raw::c_void,
        );

        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        for item in items {
            if item.is_null() {
                continue;
            }
            crate::scenes::bounds::settle(item);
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

            let id = if item == scene.item_accent {
                "accent".to_string()
            } else if item == scene.item_text {
                "title".to_string()
            } else if let Some((custom_id, _)) =
                scene.custom_items.iter().find(|(_, v)| **v == item)
            {
                custom_id.clone()
            } else if !name.is_empty() {
                name.clone()
            } else {
                format!("item-{:p}", item)
            };

            if seen.contains(&id) {
                continue;
            }
            seen.insert(id.clone());

            let settings = revo_lib::obs::obs_source_get_settings(source);
            let mut params = std::collections::HashMap::new();
            if !settings.is_null() {
                crate::extract_source_params(settings, &mut params);
                revo_lib::obs::obs_data_release(settings);
            }
            if source_type == "browser_source" {
                if let Some(status) = crate::sources::browser::status(source) {
                    params.insert("browser_render_status".into(), status);
                }
            }

            if let Some(color1) = params.get("color1").and_then(|v| v.parse::<u32>().ok()) {
                let hex = crate::abgr_to_hex(color1);
                params.insert("color1".to_string(), hex.clone());
                params.entry("color".to_string()).or_insert(hex);
            } else if let Some(color) = params.get("color").and_then(|v| v.parse::<u32>().ok()) {
                let hex = crate::abgr_to_hex(color);
                params.insert("color".to_string(), hex);
            }

            let mut pos: revo_lib::obs::vec2 = std::mem::zeroed();
            let mut scale: revo_lib::obs::vec2 = std::mem::zeroed();
            revo_lib::obs::obs_sceneitem_get_pos(item, &mut pos as *mut _);
            revo_lib::obs::obs_sceneitem_get_scale(item, &mut scale as *mut _);
            params.insert(
                "pos_x".to_string(),
                pos.__bindgen_anon_1.__bindgen_anon_1.x.to_string(),
            );
            params.insert(
                "pos_y".to_string(),
                pos.__bindgen_anon_1.__bindgen_anon_1.y.to_string(),
            );
            // Always expose dimensions and readiness so the frontend can distinguish
            // an unknown asynchronous size from a missing transform.
            let (item_w, item_h, dims_ready) = resolve_item_dims(item, source, &scale);
            params.insert("item_width".to_string(), item_w.to_string());
            params.insert("item_height".to_string(), item_h.to_string());
            params.insert(
                "dims_ready".to_string(),
                if dims_ready { "1" } else { "0" }.to_string(),
            );

            params.insert(
                "scale_x".to_string(),
                scale.__bindgen_anon_1.__bindgen_anon_1.x.to_string(),
            );
            params.insert(
                "scale_y".to_string(),
                scale.__bindgen_anon_1.__bindgen_anon_1.y.to_string(),
            );
            params.insert(
                "rot".to_string(),
                revo_lib::obs::obs_sceneitem_get_rot(item).to_string(),
            );
            let mut crop: revo_lib::obs::obs_sceneitem_crop = std::mem::zeroed();
            revo_lib::obs::obs_sceneitem_get_crop(item, &mut crop as *mut _);
            params.insert("crop_left".to_string(), crop.left.to_string());
            params.insert("crop_right".to_string(), crop.right.to_string());
            params.insert("crop_top".to_string(), crop.top.to_string());
            params.insert("crop_bottom".to_string(), crop.bottom.to_string());

            list.push(crate::SourceInfo {
                id,
                name: if name.is_empty() {
                    "Source".to_string()
                } else {
                    name
                },
                visible: revo_lib::obs::obs_sceneitem_visible(item),
                source_type,
                audio_capable: revo_lib::obs::obs_source_get_output_flags(source)
                    & revo_lib::obs::OBS_SOURCE_AUDIO
                    != 0,
                params,
            });
        }

        list
    }
}

/// Whether a scene shows this source.
unsafe fn in_any_scene(
    scenes: &[*mut revo_lib::obs::obs_scene],
    source: *mut revo_lib::obs::obs_source_t,
) -> bool {
    scenes.iter().any(|scene| {
        let mut items: Vec<*mut revo_lib::obs::obs_scene_item> = Vec::new();
        revo_lib::obs::obs_scene_enum_items(
            *scene,
            Some(crate::scenes::scene_items::collect_scene_items_cb),
            &mut items as *mut _ as *mut std::os::raw::c_void,
        );
        items
            .iter()
            .any(|item| revo_lib::obs::obs_sceneitem_get_source(*item) == source)
    })
}

pub fn remove_source(runtime: &mut crate::ObsRuntime, id: String) -> Result<String, String> {
    let scenes: Vec<_> = runtime.scenes.values().map(|scene| scene.scene).collect();
    let scenes = scenes.as_slice();
    let scene = crate::current_scene_mut(runtime)?;
    let (item_ptr, is_custom) = match id.as_str() {
        "accent" => (scene.item_accent, false),
        "title" => (scene.item_text, false),
        _ => match scene.custom_items.remove(&id) {
            Some(item) => (item, true),
            None => return Err("unknown source id".to_string()),
        },
    };
    if item_ptr.is_null() {
        return Err("source not available".to_string());
    }
    unsafe {
        // Kept alive until it is known whether another scene shows it.
        let source =
            revo_lib::obs::obs_source_get_ref(revo_lib::obs::obs_sceneitem_get_source(item_ptr));
        revo_lib::obs::obs_sceneitem_remove(item_ptr);
        // Elsewhere the source lives on and stays metered.
        if !in_any_scene(scenes, source) {
            crate::devices::levels::detach_volmeters_for_source(source);
        }
        revo_lib::obs::obs_source_release(source);
        // Both custom and built-in scene items came from `obs_scene_add`,
        // which hands ownership of one reference to the caller (stored in
        // `custom_items` / the item fields). Releasing it lets the OBS source
        // object actually die, so recreating the same id cannot collide with
        // a stale instance.
        revo_lib::obs::obs_sceneitem_release(item_ptr);
    }
    if !is_custom {
        match id.as_str() {
            "accent" => scene.item_accent = std::ptr::null_mut(),
            "title" => scene.item_text = std::ptr::null_mut(),
            _ => {}
        }
    }
    Ok(format!("removed {id}"))
}

pub fn get_source_settings(
    runtime: &crate::ObsRuntime,
    id: String,
    draft: &std::collections::HashMap<String, String>,
) -> Result<serde_json::Value, String> {
    let scene = crate::current_scene(runtime)?;
    let item = crate::resolve_scene_item(scene, id.as_str())
        .ok_or_else(|| "unknown source id".to_string())?;
    if item.is_null() {
        return Err("source not available".to_string());
    }
    unsafe {
        let source = revo_lib::obs::obs_sceneitem_get_source(item);
        if source.is_null() {
            return Err("source not available".to_string());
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
        let settings = revo_lib::obs::obs_source_get_settings(source);
        if settings.is_null() {
            return Err("failed to get source settings".to_string());
        }
        let settings = if draft.is_empty() {
            settings
        } else {
            let copy = crate::sources::helpers::draft_settings(source, settings, draft);
            revo_lib::obs::obs_data_release(settings);
            copy
        };

        let mut params = std::collections::HashMap::new();
        crate::extract_source_params(settings, &mut params);
        if source_type == "browser_source" {
            if let Some(status) = crate::sources::browser::status(source) {
                params.insert("browser_render_status".into(), status);
            }
        }

        let mut source_properties: Vec<crate::SourcePropertySpec> = Vec::new();
        revo_lib::obs::obs_source_update_properties(source);
        let properties = revo_lib::obs::obs_source_properties(source as *const _);
        if !properties.is_null() {
            crate::refresh_source_properties_with_settings(properties, settings);
            crate::collect_source_property_specs(properties, &mut source_properties);
            revo_lib::obs::obs_properties_destroy(properties);
        }

        revo_lib::obs::obs_data_release(settings);

        for spec in &source_properties {
            if spec.kind == "color" {
                if let Some(raw) = params.get(&spec.key).cloned() {
                    if let Ok(v) = raw.parse::<u32>() {
                        params.insert(spec.key.clone(), crate::abgr_to_hex(v));
                    } else if let Ok(v) = raw.parse::<i64>() {
                        params.insert(spec.key.clone(), crate::abgr_to_hex(v as u32));
                    }
                }
            }
        }

        let mut pos: revo_lib::obs::vec2 = std::mem::zeroed();
        let mut scale: revo_lib::obs::vec2 = std::mem::zeroed();
        revo_lib::obs::obs_sceneitem_get_pos(item, &mut pos as *mut _);
        revo_lib::obs::obs_sceneitem_get_scale(item, &mut scale as *mut _);
        params.insert(
            "pos_x".to_string(),
            pos.__bindgen_anon_1.__bindgen_anon_1.x.to_string(),
        );
        params.insert(
            "pos_y".to_string(),
            pos.__bindgen_anon_1.__bindgen_anon_1.y.to_string(),
        );
        // Always expose dimensions and readiness so the frontend can distinguish
        // an unknown asynchronous size from a missing transform.
        let (item_w, item_h, dims_ready) = resolve_item_dims(item, source, &scale);
        params.insert("item_width".to_string(), item_w.to_string());
        params.insert("item_height".to_string(), item_h.to_string());
        params.insert(
            "dims_ready".to_string(),
            if dims_ready { "1" } else { "0" }.to_string(),
        );
        // Always expose scale_x/scale_y so the planner knows the intended scale
        // independently of the source's current base dimensions.
        params.insert(
            "scale_x".to_string(),
            scale.__bindgen_anon_1.__bindgen_anon_1.x.to_string(),
        );
        params.insert(
            "scale_y".to_string(),
            scale.__bindgen_anon_1.__bindgen_anon_1.y.to_string(),
        );
        params.insert(
            "rot".to_string(),
            revo_lib::obs::obs_sceneitem_get_rot(item).to_string(),
        );
        let mut crop: revo_lib::obs::obs_sceneitem_crop = std::mem::zeroed();
        revo_lib::obs::obs_sceneitem_get_crop(item, &mut crop as *mut _);
        params.insert("crop_left".to_string(), crop.left.to_string());
        params.insert("crop_right".to_string(), crop.right.to_string());
        params.insert("crop_top".to_string(), crop.top.to_string());
        params.insert("crop_bottom".to_string(), crop.bottom.to_string());
        let result = serde_json::json!({
            "id": id,
            "name": name,
            "source_type": source_type,
            "params": params,
            "source_properties": source_properties
        });
        crate::logging::trace::step("source-settings", "get:done");
        Ok(result)
    }
}

pub fn set_source_visible(
    runtime: &crate::ObsRuntime,
    id: String,
    visible: bool,
) -> Result<(), String> {
    let scene = crate::current_scene(runtime)?;
    let item = crate::resolve_scene_item(scene, id.as_str())
        .ok_or_else(|| "unknown source id".to_string())?;
    if item.is_null() {
        return Err("source not available".to_string());
    }
    unsafe {
        revo_lib::obs::obs_sceneitem_set_visible(item, visible);
    }
    crate::push_debug_log_entry(
        "obs_set_source_visible".to_string(),
        Some(serde_json::json!({ "id": id, "visible": visible })),
    );
    Ok(())
}

pub fn move_source(
    runtime: &crate::ObsRuntime,
    id: String,
    direction: String,
) -> Result<(), String> {
    let scene = crate::current_scene(runtime)?;
    let item = crate::resolve_scene_item(scene, id.as_str())
        .ok_or_else(|| "unknown source id".to_string())?;
    if item.is_null() {
        return Err("source not available".to_string());
    }
    unsafe {
        let movement = match direction.as_str() {
            "up" => revo_lib::obs::obs_order_movement_OBS_ORDER_MOVE_UP,
            "down" => revo_lib::obs::obs_order_movement_OBS_ORDER_MOVE_DOWN,
            "top" => revo_lib::obs::obs_order_movement_OBS_ORDER_MOVE_TOP,
            "bottom" => revo_lib::obs::obs_order_movement_OBS_ORDER_MOVE_BOTTOM,
            _ => return Err("invalid direction".to_string()),
        };
        revo_lib::obs::obs_sceneitem_set_order(item, movement);
    }
    Ok(())
}

pub fn reorder_source(
    runtime: &crate::ObsRuntime,
    id: String,
    to_index: usize,
) -> Result<(), String> {
    let scene = crate::current_scene(runtime)?;
    if scene.scene.is_null() {
        return Err("scene unavailable".to_string());
    }

    let mut items: Vec<*mut revo_lib::obs::obs_scene_item> = Vec::new();
    unsafe {
        revo_lib::obs::obs_scene_enum_items(
            scene.scene,
            Some(crate::scenes::scene_items::collect_scene_items_cb),
            &mut items as *mut _ as *mut std::os::raw::c_void,
        );
    }
    let mut ordered_items: Vec<*mut revo_lib::obs::obs_scene_item> = Vec::new();
    for item in items {
        if !item.is_null() {
            ordered_items.push(item);
        }
    }
    let mut ids: Vec<String> = Vec::new();
    for item in ordered_items.iter() {
        if let Some(item_id) = crate::scene_item_id(scene, *item) {
            ids.push(item_id);
        } else {
            ids.push(format!("item-{:p}", item));
        }
    }
    let from_index = ids
        .iter()
        .position(|item_id| item_id == &id)
        .ok_or_else(|| "unknown source id".to_string())?;

    let item = ordered_items.remove(from_index);
    let index = to_index.min(ordered_items.len());
    ordered_items.insert(index, item);

    unsafe {
        let ok = revo_lib::obs::obs_scene_reorder_items(
            scene.scene,
            ordered_items.as_mut_ptr(),
            ordered_items.len(),
        );
        if !ok {
            return Err("failed to reorder sources".to_string());
        }
    }
    Ok(())
}

pub fn create_source_in_scene(
    runtime: &mut crate::ObsRuntime,
    create: &crate::SourceCreate,
) -> Result<String, String> {
    create_source_with_settings(runtime, create, None)
}

/// With `saved`, the settings of a source as `ObsData::saved_settings` gave
/// them, the params only place the source.
pub fn create_source_with_settings(
    runtime: &mut crate::ObsRuntime,
    create: &crate::SourceCreate,
    saved: Option<&serde_json::Value>,
) -> Result<String, String> {
    fn input_type_exists(type_id: &str) -> bool {
        let mut idx: usize = 0;
        unsafe {
            loop {
                let mut id_ptr: *const std::os::raw::c_char = std::ptr::null();
                let ok = revo_lib::obs::obs_enum_input_types(
                    idx,
                    &mut id_ptr as *mut *const std::os::raw::c_char,
                );
                if !ok {
                    break;
                }
                if !id_ptr.is_null() {
                    let id = std::ffi::CStr::from_ptr(id_ptr).to_string_lossy();
                    if id.as_ref() == type_id {
                        return true;
                    }
                }
                idx += 1;
            }
        }
        false
    }

    fn resolve_creatable_source_type(requested: &str) -> String {
        let req = requested.trim();
        if req.is_empty() {
            return String::new();
        }
        if input_type_exists(req) {
            return req.to_string();
        }

        match req {
            "window_capture" if input_type_exists("xcomposite_input") => {
                "xcomposite_input".to_string()
            }
            "xcomposite_input" if input_type_exists("window_capture") => {
                "window_capture".to_string()
            }
            _ => req.to_string(),
        }
    }

    let scene = crate::current_scene_mut(runtime)?;
    let id = create.id.trim();
    if id.is_empty() {
        return Err("source id required".to_string());
    }
    if let Some(existing) = crate::resolve_scene_item(scene, id) {
        if !existing.is_null() {
            // Recreate (undo of a removal, redo of an add) must stay
            // idempotent: detach any stale scene-item still holding this id
            // instead of failing with "source id already exists".
            unsafe {
                revo_lib::obs::obs_sceneitem_remove(existing);
            }
            if id == "accent" {
                scene.item_accent = std::ptr::null_mut();
            } else if id == "title" {
                scene.item_text = std::ptr::null_mut();
            } else if scene.custom_items.get(id).copied() == Some(existing) {
                scene.custom_items.remove(id);
                unsafe {
                    revo_lib::obs::obs_sceneitem_release(existing);
                }
            }
        }
    }

    let name = if create.name.trim().is_empty() {
        id
    } else {
        create.name.as_str()
    };
    let requested_type = create.source_type.trim();
    if requested_type.is_empty() {
        return Err("source type required".to_string());
    }
    let create_type = resolve_creatable_source_type(requested_type);
    if !input_type_exists(create_type.as_str()) {
        return Err(format!(
            "source type '{}' is not registered by an OBS module",
            requested_type
        ));
    }
    if create_type == "browser_source" && crate::sources::browser::is_enabled() {
        if crate::sources::browser::chromium_binary().is_none() {
            return Err("Browser snapshots unavailable: install Chromium, Brave or Chrome".into());
        }
        if !input_type_exists("browser_source") {
            return Err("Browser snapshots unavailable: no registered browser backend".into());
        }
        let url = match saved {
            Some(saved) => saved["url"].as_str(),
            None => create.params.get("url").map(String::as_str),
        };
        if let Some(url) = url {
            crate::sources::browser::validate_url(url)?;
        }
    }
    let settings = match saved {
        Some(saved) => ObsData::from_json(&saved.to_string())?,
        None => ObsData::new()?,
    };
    let setting_params = match saved {
        Some(_) => Default::default(),
        None => crate::sources::helpers::setting_params(&create.params),
    };

    unsafe {
        crate::apply_source_params(settings.as_ptr(), &create_type, &setting_params, None);

        let source_id = std::ffi::CString::new(create_type.as_str())
            .map_err(|_| "source type invalid".to_string())?;
        let source_name =
            std::ffi::CString::new(name).map_err(|_| "source name invalid".to_string())?;
        let source = revo_lib::obs::obs_source_create(
            source_id.as_ptr(),
            source_name.as_ptr(),
            settings.as_ptr(),
            std::ptr::null_mut(),
        );
        if source.is_null() {
            return Err(format!("failed to create source '{}'", requested_type));
        }
        if create_type == "browser_source"
            && crate::sources::browser::is_enabled()
            && crate::sources::browser::status(source).is_none()
        {
            revo_lib::obs::obs_source_release(source);
            return Err("Failed to start browser snapshot worker".into());
        }

        let editable_list_keys = crate::source_editable_list_keys(source);
        if setting_params
            .keys()
            .any(|key| editable_list_keys.contains(key))
        {
            let live_settings = revo_lib::obs::obs_source_get_settings(source);
            if !live_settings.is_null() {
                crate::apply_source_params(
                    live_settings,
                    create_type.as_str(),
                    &setting_params,
                    Some(&editable_list_keys),
                );
                revo_lib::obs::obs_source_update(source, live_settings);
                revo_lib::obs::obs_data_release(live_settings);
            }
        }

        if saved.is_some() {
            // The counterpart of the call in `saved_settings`.
            revo_lib::obs::obs_source_load(source);
        }

        let item = revo_lib::obs::obs_scene_add(scene.scene, source);
        if item.is_null() {
            revo_lib::obs::obs_source_release(source);
            return Err("failed to add source to scene".to_string());
        }
        revo_lib::obs::obs_sceneitem_set_visible(item, true);
        let transform_params = without_unknown_item_dims(&create.params);
        crate::apply_scene_item_transform(item, source, &transform_params);
        // If OBS has not reported an asynchronous source size yet, initialize scale
        // only when no explicit scale intent was supplied by create/clone params.
        let base_w = revo_lib::obs::obs_source_get_width(source) as f32;
        let has_scale_intent =
            transform_params.contains_key("scale_x") || transform_params.contains_key("scale_y");
        if base_w <= 0.0 && !has_scale_intent {
            let mut scale: revo_lib::obs::vec2 = std::mem::zeroed();
            scale.__bindgen_anon_1.__bindgen_anon_1.x = 1.0;
            scale.__bindgen_anon_1.__bindgen_anon_1.y = 1.0;
            revo_lib::obs::obs_sceneitem_set_scale(item, &scale as *const _);
        }
        // Built-in items (accent/title) must be stored back into their
        // dedicated fields — resolve_scene_item checks those FIRST, so leaving
        // a recreated built-in only in custom_items would keep returning a
        // null item ("source not available") for every later operation.
        match id {
            "accent" => {
                scene.item_accent = item;
                if let Some(stale) = scene.custom_items.remove(id) {
                    if stale != item {
                        revo_lib::obs::obs_sceneitem_release(stale);
                    }
                }
            }
            "title" => {
                scene.item_text = item;
                if let Some(stale) = scene.custom_items.remove(id) {
                    if stale != item {
                        revo_lib::obs::obs_sceneitem_release(stale);
                    }
                }
            }
            _ => {
                scene.custom_items.insert(id.to_string(), item);
            }
        }
        crate::devices::levels::attach_volmeter(source);
        revo_lib::obs::obs_source_release(source);
    }

    Ok(format!("created {id}"))
}

pub fn create_source(
    runtime: &mut crate::ObsRuntime,
    create: crate::SourceCreate,
) -> Result<String, String> {
    create_source_in_scene(runtime, &create)
}

fn wait_for_source_size(source: *mut revo_lib::obs::obs_source) -> Option<(u32, u32)> {
    if source.is_null() {
        return None;
    }
    unsafe {
        for attempt in 0..20 {
            let width = revo_lib::obs::obs_source_get_width(source);
            let height = revo_lib::obs::obs_source_get_height(source);
            if width > 0 && height > 0 {
                return Some((width, height));
            }
            if attempt < 19 {
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
        }
    }
    None
}

pub fn fit_source_to_canvas(
    runtime: &crate::ObsRuntime,
    source_id: String,
) -> Result<String, String> {
    let scene = crate::current_scene(runtime)?;
    let item = crate::resolve_scene_item(scene, source_id.trim())
        .ok_or_else(|| format!("unknown source id: {source_id}"))?;

    let (canvas_width, canvas_height) =
        crate::sources::helpers::current_canvas_size(&runtime.scene_resolution);

    unsafe {
        let source = revo_lib::obs::obs_sceneitem_get_source(item);
        if source.is_null() {
            return Err("source not available".to_string());
        }
        let flags = revo_lib::obs::obs_source_get_output_flags(source);
        if flags & revo_lib::obs::OBS_SOURCE_VIDEO == 0 {
            return Ok(format!("source {source_id} has no video output"));
        }

        let (base_width, base_height) = wait_for_source_size(source)
            .ok_or_else(|| format!("source {source_id} has no video size yet"))?;
        let scale_value = fit_scale(base_width, base_height, canvas_width, canvas_height)
            .ok_or_else(|| format!("source {source_id} has no video size yet"))?;
        let mut scale: revo_lib::obs::vec2 = std::mem::zeroed();
        scale.__bindgen_anon_1.__bindgen_anon_1.x = scale_value;
        scale.__bindgen_anon_1.__bindgen_anon_1.y = scale_value;
        revo_lib::obs::obs_sceneitem_set_scale(item, &scale as *const _);
        let item_width = base_width as f32 * scale_value;
        let item_height = base_height as f32 * scale_value;
        let (pos_x, pos_y) =
            centered_position(canvas_width, canvas_height, item_width, item_height);
        let mut pos: revo_lib::obs::vec2 = std::mem::zeroed();
        pos.__bindgen_anon_1.__bindgen_anon_1.x = pos_x;
        pos.__bindgen_anon_1.__bindgen_anon_1.y = pos_y;
        revo_lib::obs::obs_sceneitem_set_pos(item, &pos as *const _);
    }

    Ok(format!(
        "fitted {source_id} to {canvas_width}x{canvas_height}"
    ))
}

pub fn stretch_source_to_canvas(
    runtime: &crate::ObsRuntime,
    source_id: String,
) -> Result<String, String> {
    let scene = crate::current_scene(runtime)?;
    let item = crate::resolve_scene_item(scene, source_id.trim())
        .ok_or_else(|| format!("unknown source id: {source_id}"))?;
    let (canvas_width, canvas_height) =
        crate::sources::helpers::current_canvas_size(&runtime.scene_resolution);

    unsafe {
        let source = revo_lib::obs::obs_sceneitem_get_source(item);
        if source.is_null() {
            return Err("source not available".to_string());
        }
        if revo_lib::obs::obs_source_get_output_flags(source) & revo_lib::obs::OBS_SOURCE_VIDEO == 0
        {
            return Ok(format!("source {source_id} has no video output"));
        }
        let (base_width, base_height) = wait_for_source_size(source)
            .ok_or_else(|| format!("source {source_id} has no video size yet"))?;
        let (scale_x, scale_y) =
            stretch_scale(base_width, base_height, canvas_width, canvas_height)
                .ok_or_else(|| format!("source {source_id} has no video size yet"))?;
        let mut scale: revo_lib::obs::vec2 = std::mem::zeroed();
        scale.__bindgen_anon_1.__bindgen_anon_1.x = scale_x;
        scale.__bindgen_anon_1.__bindgen_anon_1.y = scale_y;
        revo_lib::obs::obs_sceneitem_set_scale(item, &scale as *const _);
        let mut pos: revo_lib::obs::vec2 = std::mem::zeroed();
        pos.__bindgen_anon_1.__bindgen_anon_1.x = 0.0;
        pos.__bindgen_anon_1.__bindgen_anon_1.y = 0.0;
        revo_lib::obs::obs_sceneitem_set_pos(item, &pos as *const _);
    }
    Ok(format!(
        "stretched {source_id} to {canvas_width}x{canvas_height}"
    ))
}

/// Authoritative scene-item transform read straight from libobs (scale/pos/
/// rot/crop as stored on the item, plus base and on-canvas dimensions).
/// Unlike the params copy, these values can never drift from the real state.
pub fn get_sceneitem_transforms(runtime: &crate::ObsRuntime) -> Result<serde_json::Value, String> {
    let scene = crate::current_scene(runtime)?;
    let mut out = serde_json::Map::new();

    let mut capture_item = |id: &str, item: *mut revo_lib::obs::obs_scene_item| {
        if item.is_null() {
            return;
        }
        unsafe {
            let mut scale: revo_lib::obs::vec2 = std::mem::zeroed();
            revo_lib::obs::obs_sceneitem_get_scale(item, &mut scale as *mut _);
            let mut pos: revo_lib::obs::vec2 = std::mem::zeroed();
            revo_lib::obs::obs_sceneitem_get_pos(item, &mut pos as *mut _);
            let rot = revo_lib::obs::obs_sceneitem_get_rot(item);
            let mut crop: revo_lib::obs::obs_sceneitem_crop = std::mem::zeroed();
            revo_lib::obs::obs_sceneitem_get_crop(item, &mut crop as *mut _);
            let source = revo_lib::obs::obs_sceneitem_get_source(item);
            let base_width = if source.is_null() {
                0
            } else {
                revo_lib::obs::obs_source_get_width(source)
            };
            let base_height = if source.is_null() {
                0
            } else {
                revo_lib::obs::obs_source_get_height(source)
            };
            let alignment = revo_lib::obs::obs_sceneitem_get_alignment(item);
            let anchor = |start: u32, end: u32| match (alignment & start, alignment & end) {
                (0, 0) => "1",
                (0, _) => "2",
                _ => "0",
            };
            let scale_x = scale.__bindgen_anon_1.__bindgen_anon_1.x;
            let scale_y = scale.__bindgen_anon_1.__bindgen_anon_1.y;
            out.insert(
                id.to_string(),
                serde_json::json!({
                    "pos_x": pos.__bindgen_anon_1.__bindgen_anon_1.x.to_string(),
                    "pos_y": pos.__bindgen_anon_1.__bindgen_anon_1.y.to_string(),
                    "scale_x": scale_x.to_string(),
                    "scale_y": scale_y.to_string(),
                    "rot": rot.to_string(),
                    "anchor_x": anchor(revo_lib::obs::OBS_ALIGN_LEFT, revo_lib::obs::OBS_ALIGN_RIGHT),
                    "anchor_y": anchor(revo_lib::obs::OBS_ALIGN_TOP, revo_lib::obs::OBS_ALIGN_BOTTOM),
                    "crop_left": crop.left.to_string(),
                    "crop_right": crop.right.to_string(),
                    "crop_top": crop.top.to_string(),
                    "crop_bottom": crop.bottom.to_string(),
                    "base_width": base_width.to_string(),
                    "base_height": base_height.to_string(),
                    "item_width": (base_width as f32 * scale_x).round().to_string(),
                    "item_height": (base_height as f32 * scale_y).round().to_string(),
                }),
            );
        }
    };

    capture_item("accent", scene.item_accent);
    capture_item("title", scene.item_text);
    for (id, item) in scene.custom_items.iter() {
        capture_item(id, *item);
    }
    Ok(serde_json::Value::Object(out))
}

/// Applies a scene-item transform directly (set_scale/set_pos/set_rot/
/// set_crop) — no recomputation from the source's current base size, so a
/// restored transform is exact even when the native size drifted.
pub fn apply_sceneitem_transform(
    runtime: &crate::ObsRuntime,
    id: String,
    transform: std::collections::HashMap<String, String>,
) -> Result<String, String> {
    let scene = crate::current_scene(runtime)?;
    let item = crate::resolve_scene_item(scene, id.trim())
        .ok_or_else(|| format!("unknown source id: {id}"))?;

    unsafe {
        let parse_f = |key: &str| {
            transform
                .get(key)
                .and_then(|v| v.trim().parse::<f32>().ok())
        };
        if let (Some(x), Some(y)) = (parse_f("pos_x"), parse_f("pos_y")) {
            let mut pos: revo_lib::obs::vec2 = std::mem::zeroed();
            pos.__bindgen_anon_1.__bindgen_anon_1.x = x;
            pos.__bindgen_anon_1.__bindgen_anon_1.y = y;
            revo_lib::obs::obs_sceneitem_set_pos(item, &pos as *const _);
        }
        if let (Some(x), Some(y)) = (parse_f("scale_x"), parse_f("scale_y")) {
            let mut scale: revo_lib::obs::vec2 = std::mem::zeroed();
            scale.__bindgen_anon_1.__bindgen_anon_1.x = x;
            scale.__bindgen_anon_1.__bindgen_anon_1.y = y;
            revo_lib::obs::obs_sceneitem_set_scale(item, &scale as *const _);
        }
        if let Some(rot) = parse_f("rot") {
            revo_lib::obs::obs_sceneitem_set_rot(item, rot);
        }
        let crop_keys = ["crop_left", "crop_right", "crop_top", "crop_bottom"];
        if crop_keys.iter().any(|key| transform.contains_key(*key)) {
            let mut crop: revo_lib::obs::obs_sceneitem_crop = std::mem::zeroed();
            revo_lib::obs::obs_sceneitem_get_crop(item, &mut crop as *mut _);
            if let Some(v) = transform
                .get("crop_left")
                .and_then(|v| v.trim().parse::<i32>().ok())
            {
                crop.left = v;
            }
            if let Some(v) = transform
                .get("crop_right")
                .and_then(|v| v.trim().parse::<i32>().ok())
            {
                crop.right = v;
            }
            if let Some(v) = transform
                .get("crop_top")
                .and_then(|v| v.trim().parse::<i32>().ok())
            {
                crop.top = v;
            }
            if let Some(v) = transform
                .get("crop_bottom")
                .and_then(|v| v.trim().parse::<i32>().ok())
            {
                crop.bottom = v;
            }
            revo_lib::obs::obs_sceneitem_set_crop(item, &crop as *const _);
        }
    }
    Ok(format!("transform applied to {id}"))
}

fn parse_boolish(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

fn apply_audio_runtime_params(
    source: *mut revo_lib::obs::obs_source_t,
    params: &std::collections::HashMap<String, String>,
) {
    if source.is_null() {
        return;
    }

    unsafe {
        if let Some(volume_db) = params.get("volume_db").and_then(|v| v.parse::<f32>().ok()) {
            let linear = 10_f32.powf(volume_db / 20.0).max(0.0);
            revo_lib::obs::obs_source_set_volume(source, linear);
        } else if let Some(volume_percent) = params
            .get("volume_percent")
            .and_then(|v| v.parse::<f32>().ok())
        {
            let linear = (volume_percent / 100.0).max(0.0);
            revo_lib::obs::obs_source_set_volume(source, linear);
        }

        if let Some(monitoring) = params.get("monitoring") {
            let monitoring_type = match monitoring.trim().to_ascii_lowercase().as_str() {
                "monitor_only" | "monitor" => 1,
                "on" | "monitor_and_output" | "output" => 2,
                _ => 0,
            };
            crate::sources::source_flags::set_monitoring(source, monitoring_type);
        }

        // -100 (left) to 100 (right); libobs takes 0 to 1 with 0.5 in the middle.
        if let Some(pan) = params
            .get("balance_pan")
            .and_then(|v| v.parse::<f32>().ok())
        {
            let balance = ((pan.clamp(-100., 100.) + 100.) / 200.).clamp(0., 1.);
            revo_lib::obs::obs_source_set_balance_value(source, balance);
        }

        if let Some(sync) = params.get("sync_ms").and_then(|v| v.parse::<i32>().ok()) {
            let (shortest, longest) = revo_core::service::SYNC_RANGE_MS;
            let nanoseconds = i64::from(sync.clamp(shortest, longest)) * 1_000_000;
            revo_lib::obs::obs_source_set_sync_offset(source, nanoseconds);
        }

        if let Some(tracks_raw) = params.get("audio_tracks") {
            let mut mixers_mask: u32 = 0;
            for token in tracks_raw
                .split(',')
                .map(|t| t.trim())
                .filter(|t| !t.is_empty())
            {
                if let Ok(track_index) = token.parse::<u32>() {
                    if (1..=6).contains(&track_index) {
                        mixers_mask |= 1_u32 << (track_index - 1);
                    }
                }
            }
            if mixers_mask == 0 {
                mixers_mask = 1;
            }
            crate::sources::source_flags::set_tracks(source, mixers_mask);
        }

        if let Some(muted) = params.get("muted") {
            revo_lib::obs::obs_source_set_muted(source, parse_boolish(muted));
        }
    }
}

pub fn update_source(
    runtime: &crate::ObsRuntime,
    update: crate::SourceUpdate,
) -> Result<String, String> {
    let scene = crate::current_scene(runtime)?;
    let item = crate::resolve_scene_item(scene, update.id.as_str())
        .ok_or_else(|| "unknown source id".to_string())?;
    if item.is_null() {
        crate::push_debug_log_entry(
            "obs_update_source:error source-not-available".to_string(),
            Some(serde_json::json!({ "id": update.id })),
        );
        return Err("source not available".to_string());
    }
    unsafe {
        let source = revo_lib::obs::obs_sceneitem_get_source(item);
        if source.is_null() {
            return Err("source not available".to_string());
        }
        if !update.name.trim().is_empty() {
            if let Ok(name_c) = std::ffi::CString::new(update.name.as_bytes()) {
                revo_lib::obs::obs_source_set_name(source, name_c.as_ptr());
            }
        }

        let settings = revo_lib::obs::obs_source_get_settings(source);
        if settings.is_null() {
            return Err("failed to get source settings".to_string());
        }

        let type_ptr = revo_lib::obs::obs_source_get_id(source);
        let actual_type = if type_ptr.is_null() {
            "Unknown".to_string()
        } else {
            std::ffi::CStr::from_ptr(type_ptr)
                .to_string_lossy()
                .to_string()
        };
        let chosen_type = if update.source_type.trim().is_empty() || update.source_type == "Unknown"
        {
            actual_type.as_str()
        } else {
            update.source_type.as_str()
        };
        if actual_type == "browser_source" && crate::sources::browser::is_enabled() {
            if let Some(url) = update.params.get("url") {
                if let Err(error) = crate::sources::browser::validate_url(url) {
                    revo_lib::obs::obs_data_release(settings);
                    return Err(error);
                }
            }
        }
        // Capture base dimensions before updating the source. Text or image updates
        // may change its natural size while item_width/item_height are absolute
        // pixel values selected by the user.
        let base_w_before = revo_lib::obs::obs_source_get_width(source) as f32;
        let base_h_before = revo_lib::obs::obs_source_get_height(source) as f32;
        let editable_list_keys = crate::source_editable_list_keys(source);
        crate::apply_source_params(
            settings,
            chosen_type,
            &crate::sources::helpers::setting_params(&update.params),
            Some(&editable_list_keys),
        );

        revo_lib::obs::obs_source_update(source, settings);
        revo_lib::obs::obs_data_release(settings);
        let transform_params = without_unknown_item_dims(&update.params);
        crate::sources::helpers::apply_scene_item_transform_with_base(
            item,
            source,
            &transform_params,
            base_w_before,
            base_h_before,
        );
        apply_audio_runtime_params(source, &update.params);
        // No visibility toggle here: deactivating and reactivating a capture
        // source destroys and recreates its backend (on Windows the DXGI
        // duplicator of monitor_capture), which flashes the preview black on
        // every settings/transform update. `obs_source_update` is the
        // supported path — libobs input sources apply new settings live.
    }
    Ok("updated".to_string())
}

/// Types that may implement a kind, best first. Kinds without a name of their
/// own, such as those of plugins, are types.
fn resolve_filter_source_ids(kind: &str) -> Vec<&str> {
    let ids: &[&str] = match kind.trim() {
        "color_correction" => &["color_filter_v2", "color_filter"],
        "chroma_key" => &["chroma_key_filter_v2", "chroma_key_filter"],
        "crop_pad" => &["crop_filter"],
        "gain" => &["gain_filter"],
        "sharpness" => &["sharpness_filter_v2", "sharpness_filter"],
        "scroll" => &["scroll_filter"],
        "noise_suppression" => &["noise_suppress_filter"],
        "noise_gate" => &["noise_gate_filter"],
        "compressor" => &["compressor_filter"],
        "limiter" => &["limiter_filter"],
        "expander" => &["expander_filter"],
        "custom" | "" => &[],
        other => return vec![other],
    };
    ids.to_vec()
}

unsafe extern "C" fn collect_filter_names_cb(
    _parent: *mut revo_lib::obs::obs_source_t,
    child: *mut revo_lib::obs::obs_source_t,
    param: *mut std::os::raw::c_void,
) {
    if param.is_null() || child.is_null() {
        return;
    }
    let out = &mut *(param as *mut Vec<String>);
    let name_ptr = revo_lib::obs::obs_source_get_name(child);
    if name_ptr.is_null() {
        return;
    }
    let name = std::ffi::CStr::from_ptr(name_ptr)
        .to_string_lossy()
        .to_string();
    if !name.trim().is_empty() {
        out.push(name);
    }
}

/// Collects one source's filter list (name, kind from the filter's id,
/// enabled state, current settings as strings).
/// Adds copies of the filters of the source named `from` to those of the item
/// `to`. libobs copies them, so settings of any plugin stay complete.
pub fn paste_filters(runtime: &crate::ObsRuntime, from: &str, to: &str) -> Result<String, String> {
    let name = std::ffi::CString::new(from).map_err(|_| "invalid source name".to_string())?;
    crate::sources::source_flags::with_scene_item(runtime, to, |_, target| {
        // SAFETY: the target is alive for this call, and `source` is released.
        unsafe {
            let source = revo_lib::obs::obs_get_source_by_name(name.as_ptr());
            if source.is_null() {
                return Err(format!("there is no source '{from}' any more"));
            }
            let before = revo_lib::obs::obs_source_filter_count(target);
            let copied = match source == target {
                true => Err("these are the filters of this source".to_string()),
                false => {
                    revo_lib::obs::obs_source_copy_filters(target, source);
                    Ok(revo_lib::obs::obs_source_filter_count(target) - before)
                }
            };
            revo_lib::obs::obs_source_release(source);
            match copied? {
                0 => Err("none of these filters fits this source".to_string()),
                count => Ok(format!("filters pasted: {count}")),
            }
        }
    })?
}

pub fn get_source_filters(
    runtime: &crate::ObsRuntime,
    source_id: String,
) -> Result<Vec<crate::SourceFilterItem>, String> {
    let scene = crate::current_scene(runtime)?;
    let item = crate::resolve_scene_item(scene, source_id.as_str())
        .ok_or_else(|| "unknown source id".to_string())?;
    if item.is_null() {
        return Err("source not available".to_string());
    }
    let mut filters: Vec<crate::SourceFilterItem> = Vec::new();
    unsafe {
        let source = revo_lib::obs::obs_sceneitem_get_source(item);
        if source.is_null() {
            return Err("source not available".to_string());
        }
        revo_lib::obs::obs_source_enum_filters(
            source,
            Some(collect_filter_cb),
            &mut filters as *mut _ as *mut std::os::raw::c_void,
        );
    }
    Ok(filters)
}

unsafe extern "C" fn collect_filter_cb(
    _parent: *mut revo_lib::obs::obs_source_t,
    child: *mut revo_lib::obs::obs_source_t,
    param: *mut std::os::raw::c_void,
) {
    if param.is_null() || child.is_null() {
        return;
    }
    let out = &mut *(param as *mut Vec<crate::SourceFilterItem>);
    let name_ptr = revo_lib::obs::obs_source_get_name(child);
    if name_ptr.is_null() {
        return;
    }
    let name = std::ffi::CStr::from_ptr(name_ptr)
        .to_string_lossy()
        .to_string();
    let id_ptr = revo_lib::obs::obs_source_get_id(child);
    let source_id = if id_ptr.is_null() {
        String::new()
    } else {
        std::ffi::CStr::from_ptr(id_ptr)
            .to_string_lossy()
            .to_string()
    };
    let kind = revo_core::models::filter_kind_from_libobs_id(&source_id);
    let enabled = revo_lib::obs::obs_source_enabled(child);
    let mut params = std::collections::HashMap::new();
    let settings = revo_lib::obs::obs_source_get_settings(child);
    if !settings.is_null() {
        let json_ptr = revo_lib::obs::obs_data_get_json(settings);
        if !json_ptr.is_null() {
            let json = std::ffi::CStr::from_ptr(json_ptr)
                .to_string_lossy()
                .to_string();
            if let Ok(serde_json::Value::Object(map)) =
                serde_json::from_str::<serde_json::Value>(&json)
            {
                for (key, value) in map {
                    let text = match value {
                        serde_json::Value::String(text) => text,
                        serde_json::Value::Bool(flag) => flag.to_string(),
                        serde_json::Value::Number(number) => number.to_string(),
                        _ => continue,
                    };
                    // Color-like numeric values travel as ABGR ints
                    // from libobs; normalize to `#RRGGBB` so the
                    // editor shows and saves the same form
                    // `apply_source_params` parses back.
                    let normalized = key.to_ascii_lowercase();
                    if normalized.contains("color") {
                        if let Ok(abgr) = text.parse::<u32>() {
                            params.insert(key, crate::abgr_to_hex(abgr));
                            continue;
                        }
                        if let Ok(abgr) = text.parse::<i64>() {
                            params.insert(key, crate::abgr_to_hex(abgr as u32));
                            continue;
                        }
                    }
                    params.insert(key, text);
                }
            }
        }
        revo_lib::obs::obs_data_release(settings);
    }
    out.push(crate::SourceFilterItem {
        id: source_id,
        name,
        kind,
        enabled,
        locked: false,
        params,
    });
}

pub fn set_source_filters(
    runtime: &crate::ObsRuntime,
    source_id: String,
    filters: Vec<crate::SourceFilterItem>,
) -> Result<String, String> {
    let scene = crate::current_scene(runtime)?;
    let item = crate::resolve_scene_item(scene, source_id.as_str())
        .ok_or_else(|| "unknown source id".to_string())?;
    if item.is_null() {
        return Err("source not available".to_string());
    }

    unsafe {
        let source = revo_lib::obs::obs_sceneitem_get_source(item);
        if source.is_null() {
            return Err("source not available".to_string());
        }

        let mut desired_names: std::collections::HashSet<String> = std::collections::HashSet::new();

        for (index, filter) in filters.iter().enumerate() {
            let filter_name = if filter.name.trim().is_empty() {
                format!("Filter {}", index + 1)
            } else {
                filter.name.trim().to_string()
            };
            desired_names.insert(filter_name.clone());

            let filter_source_ids = resolve_filter_source_ids(filter.kind.as_str());
            if filter_source_ids.is_empty() {
                continue;
            }
            let primary_filter_source_id = filter_source_ids[0];

            let filter_name_c = std::ffi::CString::new(filter_name.as_str())
                .map_err(|_| "invalid filter name".to_string())?;
            let existing_filter =
                revo_lib::obs::obs_source_get_filter_by_name(source, filter_name_c.as_ptr());

            if !existing_filter.is_null() {
                let settings = revo_lib::obs::obs_source_get_settings(existing_filter);
                if !settings.is_null() {
                    crate::apply_source_params(
                        settings,
                        primary_filter_source_id,
                        &filter.params,
                        None,
                    );
                    revo_lib::obs::obs_source_update(existing_filter, settings);
                    revo_lib::obs::obs_data_release(settings);
                }
                revo_lib::obs::obs_source_set_enabled(existing_filter, filter.enabled);
                revo_lib::obs::obs_source_release(existing_filter);
                continue;
            }
            let settings = revo_lib::obs::obs_data_create();
            if settings.is_null() {
                continue;
            }
            crate::apply_source_params(settings, primary_filter_source_id, &filter.params, None);

            let mut filter_source: *mut revo_lib::obs::obs_source_t = std::ptr::null_mut();
            for source_id in filter_source_ids.iter().copied() {
                // libobs would make a placeholder for a type it does not have.
                if !crate::scenes::templates::type_available(source_id) {
                    continue;
                }
                let Ok(filter_id_c) = std::ffi::CString::new(source_id) else {
                    continue;
                };
                filter_source = revo_lib::obs::obs_source_create(
                    filter_id_c.as_ptr(),
                    filter_name_c.as_ptr(),
                    settings,
                    std::ptr::null_mut(),
                );
                if !filter_source.is_null() {
                    break;
                }
            }
            revo_lib::obs::obs_data_release(settings);

            if filter_source.is_null() {
                return Err(format!(
                    "failed to create '{}' filter '{}' (tried: {})",
                    filter.kind,
                    filter_name,
                    filter_source_ids.join(", ")
                ));
            }

            revo_lib::obs::obs_source_filter_add(source, filter_source);
            revo_lib::obs::obs_source_set_enabled(filter_source, filter.enabled);
            revo_lib::obs::obs_source_release(filter_source);
        }

        let mut existing_names: Vec<String> = Vec::new();
        revo_lib::obs::obs_source_enum_filters(
            source,
            Some(collect_filter_names_cb),
            &mut existing_names as *mut _ as *mut std::os::raw::c_void,
        );

        for name in existing_names {
            if desired_names.contains(&name) {
                continue;
            }
            let Ok(name_c) = std::ffi::CString::new(name.as_str()) else {
                continue;
            };
            let existing = revo_lib::obs::obs_source_get_filter_by_name(source, name_c.as_ptr());
            if existing.is_null() {
                continue;
            }
            revo_lib::obs::obs_source_filter_remove(source, existing);
            revo_lib::obs::obs_source_release(existing);
        }
    }

    Ok("filters-updated".to_string())
}

/// Collects one filter's full settings (typed property specs from the
/// filter's libobs property API plus the flat params map). An unknown
/// `filter_name` falls back to a temporary source built from `kind` so
/// locally added (not yet saved) filters still show default properties.
pub fn get_filter_settings(
    runtime: &crate::ObsRuntime,
    source_id: String,
    filter_name: String,
    kind: String,
    draft: &std::collections::HashMap<String, String>,
) -> Result<serde_json::Value, String> {
    let scene = crate::current_scene(runtime)?;
    let item = crate::resolve_scene_item(scene, source_id.as_str())
        .ok_or_else(|| "unknown source id".to_string())?;
    if item.is_null() {
        return Err("source not available".to_string());
    }

    unsafe {
        let source = revo_lib::obs::obs_sceneitem_get_source(item);
        if source.is_null() {
            return Err("source not available".to_string());
        }

        let Ok(name_c) = std::ffi::CString::new(filter_name.as_str()) else {
            return Err("invalid filter name".to_string());
        };
        let mut filter_source =
            revo_lib::obs::obs_source_get_filter_by_name(source, name_c.as_ptr());
        let mut temporary = false;
        if filter_source.is_null() {
            // Locally added filter: build defaults from the kind so the
            // editor can already show typed properties.
            let default_ids = resolve_filter_source_ids(kind.as_str());
            if default_ids.is_empty() {
                return Err(format!("unknown filter kind '{kind}'"));
            }
            for candidate in default_ids {
                // libobs would make a placeholder for a type it does not have.
                if !crate::scenes::templates::type_available(candidate) {
                    continue;
                }
                let Ok(candidate_c) = std::ffi::CString::new(candidate) else {
                    continue;
                };
                filter_source = revo_lib::obs::obs_source_create(
                    candidate_c.as_ptr(),
                    name_c.as_ptr(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                );
                if !filter_source.is_null() {
                    temporary = true;
                    break;
                }
            }
            if filter_source.is_null() {
                return Err(format!(
                    "failed to build defaults for filter '{filter_name}'"
                ));
            }
        }

        let settings = revo_lib::obs::obs_source_get_settings(filter_source);
        if settings.is_null() {
            if temporary {
                revo_lib::obs::obs_source_release(filter_source);
            } else {
                revo_lib::obs::obs_source_release(filter_source);
            }
            return Err("failed to get filter settings".to_string());
        }

        let settings = if draft.is_empty() {
            settings
        } else {
            let copy = crate::sources::helpers::draft_settings(filter_source, settings, draft);
            revo_lib::obs::obs_data_release(settings);
            copy
        };

        let mut params = std::collections::HashMap::new();
        crate::extract_source_params(settings, &mut params);

        let mut source_properties: Vec<crate::SourcePropertySpec> = Vec::new();
        revo_lib::obs::obs_source_update_properties(filter_source);
        let properties = revo_lib::obs::obs_source_properties(filter_source as *const _);
        if !properties.is_null() {
            crate::refresh_source_properties_with_settings(properties, settings);
            crate::collect_source_property_specs(properties, &mut source_properties);
            revo_lib::obs::obs_properties_destroy(properties);
        }

        revo_lib::obs::obs_data_release(settings);
        if temporary {
            revo_lib::obs::obs_source_release(filter_source);
        } else {
            revo_lib::obs::obs_source_release(filter_source);
        }

        for spec in &source_properties {
            if spec.kind == "color" {
                if let Some(raw) = params.get(&spec.key).cloned() {
                    if let Ok(v) = raw.parse::<u32>() {
                        params.insert(spec.key.clone(), crate::abgr_to_hex(v));
                    } else if let Ok(v) = raw.parse::<i64>() {
                        params.insert(spec.key.clone(), crate::abgr_to_hex(v as u32));
                    }
                }
            }
        }

        crate::logging::trace::step("filter-settings", "get:done");
        Ok(serde_json::json!({
            "id": filter_name,
            "name": filter_name,
            "source_type": kind,
            "params": params,
            "source_properties": source_properties
        }))
    }
}

/// Lock-scoped part of `open_source_interaction`: resolves the browser
/// source and reads its interaction settings while the caller holds the
/// runtime lock. The session/window work runs after the caller releases it.
pub fn read_interaction_source(
    runtime: &crate::ObsRuntime,
    id: &str,
) -> Result<(String, String, String, String, i64, i64), String> {
    let scene = crate::current_scene(runtime)?;
    let item = crate::resolve_scene_item(scene, id.trim())
        .ok_or_else(|| format!("unknown source id: {id}"))?;
    let (url, custom_css, custom_js, user_agent, width, height) = unsafe {
        let source = revo_lib::obs::obs_sceneitem_get_source(item);
        if source.is_null() {
            return Err("source not available".to_string());
        }
        let type_ptr = revo_lib::obs::obs_source_get_id(source);
        let source_type = if type_ptr.is_null() {
            String::new()
        } else {
            std::ffi::CStr::from_ptr(type_ptr)
                .to_string_lossy()
                .into_owned()
        };
        if source_type != "browser_source" {
            return Err(format!(
                "interaction is only available for browser sources (this is {source_type})"
            ));
        }
        if !crate::sources::browser::is_enabled() {
            return Err("this version of RevoStream comes without the browser of OBS".into());
        }
        let settings = revo_lib::obs::obs_source_get_settings(source);
        let read = |key: &std::ffi::CStr| -> String {
            if settings.is_null() {
                String::new()
            } else {
                let value = revo_lib::obs::obs_data_get_string(settings, key.as_ptr());
                if value.is_null() {
                    String::new()
                } else {
                    std::ffi::CStr::from_ptr(value)
                        .to_string_lossy()
                        .into_owned()
                }
            }
        };
        let read_int = |key: &std::ffi::CStr| -> i64 {
            if settings.is_null() {
                0
            } else {
                revo_lib::obs::obs_data_get_int(settings, key.as_ptr())
            }
        };
        let values = (
            read(c"url"),
            read(c"custom_css"),
            read(c"custom_js"),
            read(c"user_agent"),
            read_int(c"width"),
            read_int(c"height"),
        );
        if !settings.is_null() {
            revo_lib::obs::obs_data_release(settings);
        }
        values
    };
    Ok((url, custom_css, custom_js, user_agent, width, height))
}
