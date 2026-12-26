//! Takes scenes and sources out of libobs for a template, and puts them back.

use std::collections::{BTreeMap, HashMap};
use std::ffi::{CStr, CString};

use revo_core::template::*;
use revo_lib::obs;

use crate::utils::obs_data::ObsData;

/// Settings that are credentials. A template is made to be given away.
fn is_secret(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    [
        "password",
        "passphrase",
        "token",
        "secret",
        "stream_key",
        "api_key",
    ]
    .iter()
    .any(|word| key.contains(word))
}

fn remove_secrets(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(map) => {
            map.retain(|key, _| !is_secret(key));
            map.values_mut().for_each(remove_secrets);
        }
        serde_json::Value::Array(list) => list.iter_mut().for_each(remove_secrets),
        _ => {}
    }
}

/// # Safety
/// `pointer` is null or a C string.
unsafe fn text(pointer: *const std::os::raw::c_char) -> String {
    if pointer.is_null() {
        return String::new();
    }
    CStr::from_ptr(pointer).to_string_lossy().into_owned()
}

/// Whether libobs can create sources or filters of this type.
pub fn type_available(id: &str) -> bool {
    let Ok(id) = CString::new(id) else {
        return false;
    };
    // SAFETY: the strings are only read here. Input types are asked for by
    // their unversioned id, which `get_display_name` does not know.
    unsafe {
        !obs::obs_source_get_display_name(id.as_ptr()).is_null()
            || !obs::obs_get_latest_input_type_id(id.as_ptr()).is_null()
    }
}

/// Filters have no function for it, but their versions follow a pattern.
fn newest_filter_type(id: &str) -> Option<String> {
    (2..=9)
        .rev()
        .map(|version| format!("{id}_v{version}"))
        .chain([id.to_string()])
        .find(|id| {
            let name = CString::new(id.as_str()).ok();
            // SAFETY: as above.
            name.is_some_and(|id| unsafe {
                !obs::obs_source_get_display_name(id.as_ptr()).is_null()
            })
        })
}

pub fn types_available(ids: &[String]) -> Vec<bool> {
    ids.iter()
        .map(|id| type_available(id) || newest_filter_type(id).is_some())
        .collect()
}

unsafe fn describe_type(saved: &serde_json::Value) -> TemplateType {
    let id = source_type(saved).to_string();
    let versioned = saved["versioned_id"].as_str().unwrap_or(&id);
    let versioned_c = crate::utils::cstr::lossy(versioned);
    let id_c = crate::utils::cstr::lossy(&id);
    let label = text(obs::obs_source_get_display_name(versioned_c.as_ptr()));
    let plugin = match crate::sources::source_ops::plugin_of(id_c.as_ptr()) {
        plugin if plugin.is_empty() => crate::sources::source_ops::plugin_of(versioned_c.as_ptr()),
        plugin => plugin,
    };
    TemplateType {
        label: if label.is_empty() { id.clone() } else { label },
        id,
        plugin,
    }
}

pub(super) fn canvas(runtime: &crate::ObsRuntime) -> Result<(u32, u32), String> {
    // Without libobs even asking for the resolution crashes.
    if !runtime.initialized {
        return Err("OBS is not running. Start it first.".into());
    }
    crate::live_scene_resolution()
        .and_then(|raw| revo_core::planner::parse_resolution(&raw))
        .ok_or_else(|| "OBS has no canvas".to_string())
}

/// Describes whole scenes or, when there are none, these sources of the
/// current scene.
pub fn export(
    runtime: &crate::ObsRuntime,
    scenes: &[String],
    sources: &[String],
) -> Result<Template, String> {
    let mut template = Template {
        format: TEMPLATE_FORMAT,
        canvas: canvas(runtime)?,
        ..Default::default()
    };
    let mut chosen = Vec::new();
    if scenes.is_empty() {
        chosen.push((String::new(), crate::current_scene(runtime)?));
    }
    for name in scenes {
        let scene = runtime.scenes.get(name);
        chosen.push((
            name.clone(),
            scene.ok_or_else(|| format!("there is no scene '{name}'"))?,
        ));
    }
    let mut types = BTreeMap::new();
    for (name, scene) in chosen {
        let mut items: Vec<*mut obs::obs_scene_item> = Vec::new();
        // SAFETY: the scene keeps its items, and they their sources, alive.
        unsafe {
            obs::obs_scene_enum_items(
                scene.scene,
                Some(crate::scenes::scene_items::collect_scene_items_cb),
                &mut items as *mut _ as *mut std::os::raw::c_void,
            );
        }
        let mut described = TemplateScene {
            name: name.clone(),
            items: Vec::new(),
        };
        for item in items {
            let id = crate::scenes::scene_items::scene_item_id(scene, item);
            if name.is_empty() && !id.is_some_and(|id| sources.contains(&id)) {
                continue;
            }
            // SAFETY: as above.
            unsafe {
                let source = obs::obs_sceneitem_get_source(item);
                // Groups and nested scenes consist of others.
                if source.is_null()
                    || obs::obs_source_get_type(source)
                        != obs::obs_source_type_OBS_SOURCE_TYPE_INPUT
                {
                    continue;
                }
                let source_name = text(obs::obs_source_get_name(source));
                if !template.sources.contains_key(&source_name) {
                    let mut saved = save(source)?;
                    types
                        .entry(source_type(&saved).to_string())
                        .or_insert_with(|| describe_type(&saved));
                    for filter in source_filters(&saved) {
                        types
                            .entry(source_type(filter).to_string())
                            .or_insert_with(|| describe_type(filter));
                    }
                    remove_secrets(&mut saved);
                    template.sources.insert(source_name.clone(), saved);
                }
                described.items.push(describe_item(item, source_name));
            }
        }
        template.scenes.push(described);
    }
    template.types = types.into_values().collect();
    if template.sources.is_empty() {
        return Err("there is nothing to put into the template".into());
    }
    Ok(template)
}

unsafe fn save(source: *mut obs::obs_source_t) -> Result<serde_json::Value, String> {
    obs::obs_source_save(source);
    let data = ObsData::own(obs::obs_save_source(source))?;
    let saved: serde_json::Value = serde_json::from_str(&data.to_json()?)
        .map_err(|error| format!("a source cannot be read: {error}"))?;
    let keep = [
        "id",
        "versioned_id",
        "name",
        "settings",
        "filters",
        "volume",
        "balance",
        "muted",
        "enabled",
        "mixers",
        "sync",
        "flags",
        "monitoring_type",
        "deinterlace_mode",
        "deinterlace_field_order",
        "private_settings",
    ];
    Ok(reduced(saved, &keep))
}

/// Only these fields of a saved source and of its filters.
fn reduced(mut saved: serde_json::Value, keep: &[&str]) -> serde_json::Value {
    if let Some(fields) = saved.as_object_mut() {
        fields.retain(|key, _| keep.contains(&key.as_str()));
        if let Some(filters) = fields.get_mut("filters").and_then(|f| f.as_array_mut()) {
            for filter in filters.iter_mut() {
                *filter = reduced(filter.take(), keep);
            }
        }
    }
    saved
}

fn pair(vector: &obs::vec2) -> (f32, f32) {
    // SAFETY: both views of the union are plain floats.
    let vector = unsafe { vector.__bindgen_anon_1.__bindgen_anon_1 };
    (vector.x, vector.y)
}

fn vector(pair: (f32, f32)) -> obs::vec2 {
    // SAFETY: all-zero is a valid vector.
    let mut vector: obs::vec2 = unsafe { std::mem::zeroed() };
    vector.__bindgen_anon_1.__bindgen_anon_1.x = pair.0;
    vector.__bindgen_anon_1.__bindgen_anon_1.y = pair.1;
    vector
}

unsafe fn describe_item(item: *mut obs::obs_scene_item, source: String) -> TemplateItem {
    let mut info: obs::obs_transform_info = std::mem::zeroed();
    let mut crop: obs::obs_sceneitem_crop = std::mem::zeroed();
    obs::obs_sceneitem_get_info2(item, &mut info);
    obs::obs_sceneitem_get_crop(item, &mut crop);
    TemplateItem {
        source,
        visible: obs::obs_sceneitem_visible(item),
        locked: obs::obs_sceneitem_locked(item),
        position: pair(&info.pos),
        scale: pair(&info.scale),
        rotation: info.rot,
        alignment: info.alignment,
        bounds_type: info.bounds_type as u32,
        bounds_alignment: info.bounds_alignment,
        bounds: pair(&info.bounds),
        crop: (crop.left, crop.top, crop.right, crop.bottom),
    }
}

/// What an import created.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Imported {
    pub scenes: usize,
    pub items: usize,
    /// Sources that could not be created.
    pub failed: Vec<String>,
    /// Browser sources, hidden until their address was looked at.
    pub hidden: usize,
}

/// Adds the template to what there is. Nothing existing is changed or shared,
/// also where names are the same.
pub fn import(runtime: &mut crate::ObsRuntime, template: Template) -> Result<Imported, String> {
    template.check()?;
    let canvas = canvas(runtime)?;
    let factor = (
        canvas.0 as f32 / template.canvas.0 as f32,
        canvas.1 as f32 / template.canvas.1 as f32,
    );
    let mut result = Imported::default();
    let mut created: HashMap<String, Created> = HashMap::new();
    let before = runtime.current_scene.clone();
    for scene in &template.scenes {
        if !scene.name.is_empty() {
            let name = free_scene_name(runtime, &scene.name);
            crate::scenes::scene_ops::create_scene(runtime, name)?;
            result.scenes += 1;
        } else if let Some(before) = &before {
            crate::set_current_scene_internal(runtime, before)?;
        }
        for item in &scene.items {
            if !created.contains_key(&item.source) {
                let saved = &template.sources[&item.source];
                match Created::load(saved, &item.source) {
                    Ok(source) => {
                        created.insert(item.source.clone(), source);
                    }
                    Err(error) => {
                        eprintln!("[template] {}: {error}", item.source);
                        if !result.failed.contains(&item.source) {
                            result.failed.push(item.source.clone());
                        }
                        continue;
                    }
                }
            }
            place(runtime, &created[&item.source], item, factor)?;
            result.items += 1;
            result.hidden += usize::from(created[&item.source].browser);
        }
    }
    if result.items == 0 {
        return Err("none of the sources could be created".into());
    }
    Ok(result)
}

fn free_scene_name(runtime: &crate::ObsRuntime, wanted: &str) -> String {
    let wanted: String = wanted.chars().filter(|c| !c.is_control()).collect();
    let wanted = match wanted.trim() {
        "" => "Scene",
        wanted => wanted,
    };
    free_name(wanted, |name| {
        runtime.scenes.contains_key(name) || source_exists(name)
    })
}

fn free_name(wanted: &str, taken: impl Fn(&str) -> bool) -> String {
    (1..)
        .map(|number| match number {
            1 => wanted.to_string(),
            number => format!("{wanted} {number}"),
        })
        .find(|name| !taken(name))
        .unwrap_or_default()
}

fn source_exists(name: &str) -> bool {
    let Ok(name) = CString::new(name) else {
        return true;
    };
    // SAFETY: the reference the lookup returns is released at once.
    unsafe {
        let source = obs::obs_get_source_by_name(name.as_ptr());
        if !source.is_null() {
            obs::obs_source_release(source);
        }
        !source.is_null()
    }
}

/// Names of the filters `Created::load` leaves out for lack of a plugin.
pub(super) fn unavailable_filters(saved: &serde_json::Value) -> Vec<String> {
    let filters = saved["filters"].as_array().into_iter().flatten();
    filters
        .filter(|filter| {
            !filter["versioned_id"].as_str().is_some_and(type_available)
                && newest_filter_type(source_type(filter)).is_none()
        })
        .map(|filter| filter["name"].as_str().unwrap_or("").to_string())
        .collect()
}

/// A source this import created, with the reference creation returns.
pub(super) struct Created {
    source: *mut obs::obs_source_t,
    name: String,
    pub(super) browser: bool,
}

impl Drop for Created {
    fn drop(&mut self) {
        // SAFETY: this is the reference from `load`; scenes hold their own.
        unsafe { obs::obs_source_release(self.source) };
    }
}

impl Created {
    /// A scene there is, to be shown in another.
    pub(super) fn scene(runtime: &crate::ObsRuntime, name: &str) -> Option<Self> {
        // SAFETY: the runtime keeps the scene alive; this takes a reference of
        // its own.
        let source = unsafe { obs::obs_source_get_ref(runtime.scenes.get(name)?.scene_source) };
        (!source.is_null()).then(|| Self {
            source,
            name: name.to_string(),
            browser: false,
        })
    }

    pub(super) fn load(saved: &serde_json::Value, name: &str) -> Result<Self, String> {
        let id = source_type(saved).to_string();
        // A template may have been made with a newer OBS.
        let latest = CString::new(id.as_str())
            .map_err(|_| "unusable type".to_string())
            // SAFETY: the string is copied right away.
            .map(|id| unsafe { text(obs::obs_get_latest_input_type_id(id.as_ptr())) })?;
        if latest.is_empty() {
            return Err(format!("there is no source type '{id}'"));
        }
        let clean: String = name.chars().filter(|c| !c.is_control()).collect();
        let name = free_name(&clean, source_exists);
        let mut saved = saved.clone();
        let saved_version = saved["versioned_id"].as_str().unwrap_or("").to_string();
        if saved_version != id && !type_available(&saved_version) || saved_version.is_empty() {
            saved["versioned_id"] = latest.into();
        }
        saved["name"] = name.clone().into();
        if let Some(filters) = saved.get_mut("filters").and_then(|f| f.as_array_mut()) {
            filters.retain_mut(|filter| {
                let version = filter["versioned_id"].as_str().unwrap_or("").to_string();
                if !version.is_empty() && type_available(&version) {
                    return true;
                }
                match newest_filter_type(source_type(filter)) {
                    Some(newest) => {
                        filter["versioned_id"] = newest.into();
                        true
                    }
                    None => false,
                }
            });
        }
        let data = ObsData::from_json(&saved.to_string())?;
        // SAFETY: the data is alive; the reference is released on drop.
        let source = unsafe { obs::obs_load_source(data.as_ptr()) };
        if source.is_null() {
            return Err("libobs refused it".into());
        }
        let browser = id == "browser_source";
        let created = Self {
            source,
            name,
            browser,
        };
        // SAFETY: just created.
        unsafe { obs::obs_source_load2(source) };
        Ok(created)
    }
}

pub(super) fn place(
    runtime: &mut crate::ObsRuntime,
    created: &Created,
    item: &TemplateItem,
    factor: (f32, f32),
) -> Result<(), String> {
    let scene = crate::current_scene_mut(runtime)?;
    let id = free_name(&created.name, |id| {
        crate::resolve_scene_item(scene, id).is_some_and(|item| !item.is_null())
    });
    let scaled = |pair: (f32, f32)| (pair.0 * factor.0, pair.1 * factor.1);
    // SAFETY: scene and source are alive; libobs copies the structs.
    unsafe {
        let placed = obs::obs_scene_add(scene.scene, created.source);
        if placed.is_null() {
            return Err("a source could not be added to its scene".into());
        }
        let mut info: obs::obs_transform_info = std::mem::zeroed();
        info.pos = vector(scaled(item.position));
        info.scale = vector(scaled(item.scale));
        info.rot = item.rotation;
        info.alignment = item.alignment & 0xF;
        info.bounds_type = item.bounds_type.min(6) as _;
        info.bounds_alignment = item.bounds_alignment & 0xF;
        info.bounds = vector(scaled(item.bounds));
        let crop = obs::obs_sceneitem_crop {
            left: item.crop.0,
            top: item.crop.1,
            right: item.crop.2,
            bottom: item.crop.3,
        };
        obs::obs_sceneitem_defer_update_begin(placed);
        obs::obs_sceneitem_set_info2(placed, &info);
        obs::obs_sceneitem_set_crop(placed, &crop);
        obs::obs_sceneitem_set_visible(placed, item.visible && !created.browser);
        obs::obs_sceneitem_set_locked(placed, item.locked);
        obs::obs_sceneitem_defer_update_end(placed);
        super::bounds::settle(placed);
        scene.custom_items.insert(id, placed);
        crate::devices::levels::attach_volmeter(created.source);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn credentials_stay_out_of_templates() {
        let mut saved = json!({"settings": {"url": "https://a", "Password": "x",
            "nested": [{"api_key": "y", "keep": 1}]}, "filters": [{"settings": {"token": "z"}}]});
        remove_secrets(&mut saved);
        assert_eq!(
            saved,
            json!({"settings": {"url": "https://a", "nested": [{"keep": 1}]},
                "filters": [{"settings": {}}]})
        );
    }

    #[test]
    fn saved_sources_are_reduced_with_their_filters() {
        let saved = json!({"id": "a", "uuid": "1", "filters": [{"id": "b", "uuid": "2"}]});
        assert_eq!(
            reduced(saved, &["id", "filters"]),
            json!({"id": "a", "filters": [{"id": "b"}]})
        );
        assert_eq!(free_name("A", |name| name == "A" || name == "A 2"), "A 3");
    }
}
