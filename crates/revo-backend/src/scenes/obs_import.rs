//! Reads the scene collections OBS saves. libobs loads the sources itself, so
//! filters, lists, fonts and audio settings arrive the way OBS wrote them.

use std::collections::{HashMap, HashSet};

use revo_core::template::TemplateItem;
use serde_json::Value;

use super::collection_io::Loaded;
use super::templates::{place, unavailable_filters, Created};

/// A source type of Windows and what stands in for it elsewhere.
const WINDOWS_TEXT: &str = "text_gdiplus";

/// Whether this is a collection of OBS and not one of Revo.
pub fn recognizes(doc: &Value) -> bool {
    entries(doc, "sources").any(|source| source["id"] == "scene")
}

fn entries<'a>(doc: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    doc.get(key).and_then(Value::as_array).into_iter().flatten()
}

fn name(value: &Value) -> &str {
    value["name"].as_str().unwrap_or("")
}

/// Names of the scenes in the order OBS lists them.
pub fn scene_names(doc: &Value) -> Vec<String> {
    let saved: Vec<&str> = entries(doc, "sources")
        .filter(|source| source["id"] == "scene")
        .map(name)
        .collect();
    let mut names: Vec<String> = Vec::new();
    let ordered = entries(doc, "scene_order")
        .map(name)
        .filter(|name| saved.contains(name));
    for name in ordered.chain(saved.iter().copied()) {
        if !names.iter().any(|known| known == name) {
            names.push(name.to_string());
        }
    }
    names
}

fn pair(value: &Value, key: &str, default: f32) -> (f32, f32) {
    let member = |axis| match value[key][axis].as_f64() {
        Some(number) if number.is_finite() => number as f32,
        _ => default,
    };
    (member("x"), member("y"))
}

fn item(saved: &Value) -> TemplateItem {
    let bits = |key: &str| saved[key].as_u64().unwrap_or(0) as u32;
    let crop = |key: &str| saved[key].as_i64().unwrap_or(0).clamp(0, 1 << 16) as i32;
    TemplateItem {
        source: name(saved).to_string(),
        visible: saved["visible"].as_bool().unwrap_or(true),
        locked: saved["locked"].as_bool().unwrap_or(false),
        position: pair(saved, "pos", 0.),
        scale: pair(saved, "scale", 1.),
        rotation: saved["rot"].as_f64().unwrap_or(0.) as f32,
        // Top left is what OBS starts with.
        alignment: saved["align"].as_u64().unwrap_or(5) as u32,
        bounds_type: bits("bounds_type"),
        bounds_alignment: bits("bounds_align"),
        bounds: pair(saved, "bounds", 0.),
        crop: (
            crop("crop_left"),
            crop("crop_top"),
            crop("crop_right"),
            crop("crop_bottom"),
        ),
    }
}

/// Items of a scene, with groups dissolved. OBS saves the members of a group a
/// second time, placed as if there was no group.
fn items(scene: &Value, catalog: &HashMap<&str, &Value>) -> Vec<TemplateItem> {
    let saved = &scene["settings"];
    let is_group = |item: &&Value| {
        catalog
            .get(name(item))
            .is_some_and(|source| source["id"] == "group")
    };
    let hidden: HashSet<&str> = entries(saved, "items")
        .filter(is_group)
        .filter(|group| group["visible"] == false)
        .flat_map(|group| entries(&catalog[name(group)]["settings"], "items"))
        .map(name)
        .collect();
    entries(saved, "items")
        .filter(|item| !is_group(item))
        .map(|saved| {
            let mut placed = item(saved);
            if saved["group_item_backup"] == true && hidden.contains(name(saved)) {
                placed.visible = false;
            }
            placed
        })
        .collect()
}

/// The FreeType text source takes the place of the Windows one.
fn for_this_system(mut source: Value) -> Value {
    if cfg!(windows) || source["id"] != WINDOWS_TEXT {
        return source;
    }
    source["id"] = "text_ft2_source".into();
    source["versioned_id"] = "text_ft2_source_v2".into();
    settings_for_this_system(WINDOWS_TEXT, &mut source["settings"]);
    source
}

/// Settings of the Windows text source under the names its stand-in uses.
pub(super) fn settings_for_this_system(id: &str, settings: &mut Value) {
    if cfg!(windows) || !id.starts_with(WINDOWS_TEXT) {
        return;
    }
    if let Some(settings) = settings.as_object_mut() {
        if let Some(color) = settings.remove("color") {
            settings.insert("color1".into(), color.clone());
            settings.insert("color2".into(), color);
        }
    }
}

/// Fills the runtime, whose scenes are gone already.
pub(super) fn apply(runtime: &mut crate::ObsRuntime, doc: &Value) -> Result<Loaded, String> {
    let catalog: HashMap<&str, &Value> = entries(doc, "sources")
        .chain(entries(doc, "groups"))
        .map(|source| (name(source), source))
        .collect();
    let factor = canvas_factor(runtime, doc);
    let mut result = Loaded::default();
    let mut created: HashMap<String, Created> = HashMap::new();
    let skip = |loaded: &mut Loaded, what: String| {
        if !loaded.skipped.contains(&what) {
            loaded.skipped.push(what);
        }
    };
    let scenes = scene_names(doc);
    // All of them first: one may show another that comes later.
    for scene in &scenes {
        super::collection_io::add_empty_scene(runtime, scene)?;
    }
    for scene in scenes {
        crate::set_current_scene_internal(runtime, &scene)?;
        for item in items(catalog[scene.as_str()], &catalog) {
            let Some(saved) = catalog.get(item.source.as_str()) else {
                skip(&mut result, item.source);
                continue;
            };
            if saved["id"] == "scene" {
                match Created::scene(runtime, &item.source) {
                    Some(nested) => {
                        place(runtime, &nested, &item, factor)?;
                        result.created += 1;
                    }
                    None => skip(&mut result, item.source),
                }
                continue;
            }
            if !created.contains_key(&item.source) {
                let source = for_this_system((*saved).clone());
                match Created::load(&source, &item.source) {
                    Ok(loaded) => {
                        for filter in unavailable_filters(&source) {
                            let what = format!("filter {filter} of {}", item.source);
                            skip(&mut result, what);
                        }
                        created.insert(item.source.clone(), loaded);
                    }
                    Err(error) => {
                        eprintln!("[import] {}: {error}", item.source);
                        skip(&mut result, item.source);
                        continue;
                    }
                }
            }
            let source = &created[&item.source];
            place(runtime, source, &item, factor)?;
            result.created += 1;
            result.held_back += usize::from(source.browser);
        }
    }
    if entries(doc, "groups")
        .chain(entries(doc, "sources"))
        .any(|source| source["id"] == "group" && entries(source, "filters").next().is_some())
    {
        skip(&mut result, "filters of groups".into());
    }
    let global = doc.as_object().is_some_and(|doc| {
        doc.keys()
            .any(|key| key.starts_with("DesktopAudioDevice") || key.starts_with("AuxAudioDevice"))
    });
    if global {
        let what = "desktop and microphone devices (choose them in Settings, Audio)";
        skip(&mut result, what.into());
    }
    Ok(result)
}

/// OBS notes the canvas its positions belong to.
fn canvas_factor(runtime: &crate::ObsRuntime, doc: &Value) -> (f32, f32) {
    let made_for = pair(doc, "resolution", 0.);
    match super::templates::canvas(runtime) {
        Ok(canvas) if made_for.0 > 0. && made_for.1 > 0. => {
            (canvas.0 as f32 / made_for.0, canvas.1 as f32 / made_for.1)
        }
        _ => (1., 1.),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn scenes_follow_the_order_of_obs() {
        let doc = json!({
            "sources": [{"id": "scene", "name": "B"}, {"id": "image_source", "name": "x"},
                {"id": "scene", "name": "A"}, {"id": "scene", "name": "C"}],
            "scene_order": [{"name": "A"}, {"name": "gone"}, {"name": "B"}]
        });
        assert!(recognizes(&doc));
        assert_eq!(scene_names(&doc), ["A", "B", "C"]);
        assert!(!recognizes(
            &json!({"scenes": [{"name": "A", "sources": []}]})
        ));
    }

    #[test]
    fn groups_are_dissolved_and_stay_hidden() {
        let group = json!({"id": "group", "name": "G",
            "settings": {"items": [{"name": "in"}]}});
        let text = json!({"id": "text_ft2_source", "name": "in"});
        let catalog = HashMap::from([("G", &group), ("in", &text)]);
        let scene = json!({"settings": {"items": [
            {"name": "in", "group_item_backup": true, "visible": true, "rot": 45.0,
             "crop_left": 3, "pos": {"x": 1.0, "y": 2.0}},
            {"name": "G", "visible": false}
        ]}});
        let items = items(&scene, &catalog);
        assert_eq!(items.len(), 1);
        assert!(!items[0].visible);
        assert_eq!(items[0].rotation, 45.);
        assert_eq!(items[0].position, (1., 2.));
        assert_eq!(items[0].scale, (1., 1.));
        assert_eq!(items[0].crop, (3, 0, 0, 0));
    }

    #[cfg(not(windows))]
    #[test]
    fn windows_text_becomes_freetype_text() {
        let text = for_this_system(
            json!({"id": "text_gdiplus", "versioned_id": "text_gdiplus_v3",
            "settings": {"color": 5, "font": {"size": 88}}}),
        );
        assert_eq!(text["versioned_id"], "text_ft2_source_v2");
        assert_eq!(text["settings"]["color1"], 5);
        assert_eq!(text["settings"]["font"]["size"], 88);
    }
}
