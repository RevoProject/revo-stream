//! What a `.revotemplate` describes. The engine writes and reads this; packing,
//! encryption, and assets are the interface's business.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub const TEMPLATE_FORMAT: u32 = 1;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Template {
    pub format: u32,
    /// Canvas the positions are for.
    pub canvas: (u32, u32),
    pub scenes: Vec<TemplateScene>,
    /// Sources as libobs saves them, by name.
    pub sources: BTreeMap<String, serde_json::Value>,
    /// The types of sources and filters used, so that they can be named where
    /// they are missing.
    pub types: Vec<TemplateType>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TemplateScene {
    /// Empty for items that go into the current scene.
    pub name: String,
    /// Bottom to top.
    pub items: Vec<TemplateItem>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TemplateItem {
    pub source: String,
    pub visible: bool,
    pub locked: bool,
    pub position: (f32, f32),
    pub scale: (f32, f32),
    pub rotation: f32,
    pub alignment: u32,
    pub bounds_type: u32,
    pub bounds_alignment: u32,
    pub bounds: (f32, f32),
    /// Left, top, right, bottom.
    pub crop: (i32, i32, i32, i32),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateType {
    /// Without the version some types have.
    pub id: String,
    pub label: String,
    /// The plugin that provides it.
    pub plugin: String,
}

/// Text of one field of a saved source.
fn field<'a>(source: &'a serde_json::Value, key: &str) -> &'a str {
    source
        .get(key)
        .and_then(|value| value.as_str())
        .unwrap_or("")
}

/// Type of a saved source or filter.
pub fn source_type(source: &serde_json::Value) -> &str {
    field(source, "id")
}

/// Filters of a saved source.
pub fn source_filters(source: &serde_json::Value) -> &[serde_json::Value] {
    let filters = source.get("filters").and_then(|value| value.as_array());
    filters.map_or(&[], Vec::as_slice)
}

impl Template {
    /// Refuses what this version cannot read, or what is not consistent.
    pub fn check(&self) -> Result<(), String> {
        if self.format != TEMPLATE_FORMAT {
            return Err("the template was made by a newer RevoStream".into());
        }
        if self.canvas.0 == 0 || self.canvas.1 == 0 || self.canvas.0.max(self.canvas.1) > 16_384 {
            return Err("the template has an impossible canvas".into());
        }
        let items = || self.scenes.iter().flat_map(|scene| &scene.items);
        if self.scenes.len() > 500 || self.sources.len() > 2000 || items().count() > 5000 {
            return Err("the template is too large".into());
        }
        for item in items() {
            let numbers = [
                item.position.0,
                item.position.1,
                item.scale.0,
                item.scale.1,
                item.rotation,
                item.bounds.0,
                item.bounds.1,
            ];
            if numbers.iter().any(|number| !number.is_finite()) {
                return Err("the template has an impossible position".into());
            }
            if !self.sources.contains_key(&item.source) {
                return Err(format!("the template lacks its source '{}'", item.source));
            }
        }
        Ok(())
    }

    /// Reduces the template to the chosen items, given by scene and position,
    /// and to the filter types that can be created.
    pub fn select(&mut self, chosen: &[(usize, usize)], has_type: impl Fn(&str) -> bool) {
        for (index, scene) in self.scenes.iter_mut().enumerate() {
            let mut position = 0;
            scene.items.retain(|_| {
                position += 1;
                chosen.contains(&(index, position - 1))
            });
        }
        // A scene that was empty to begin with has nothing to choose.
        self.scenes.retain(|scene| !scene.items.is_empty());
        let scenes = &self.scenes;
        self.sources.retain(|name, _| {
            let mut items = scenes.iter().flat_map(|scene| &scene.items);
            items.any(|item| item.source == *name)
        });
        for source in self.sources.values_mut() {
            if let Some(filters) = source.get_mut("filters").and_then(|f| f.as_array_mut()) {
                filters.retain(|filter| has_type(source_type(filter)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn template() -> Template {
        let item = |source: &str| TemplateItem {
            source: source.into(),
            scale: (1., 1.),
            ..Default::default()
        };
        let scene = |name: &str, items: &[&str]| TemplateScene {
            name: name.into(),
            items: items.iter().map(|source| item(source)).collect(),
        };
        let filters = json!([{"id": "gain_filter"}, {"id": "vst_filter"}]);
        Template {
            format: TEMPLATE_FORMAT,
            canvas: (1920, 1080),
            scenes: vec![scene("A", &["x", "y"]), scene("B", &["x"])],
            sources: [
                (
                    "x".to_string(),
                    json!({"id": "image_source", "filters": filters}),
                ),
                ("y".to_string(), json!({"id": "strange_source"})),
            ]
            .into(),
            types: Vec::new(),
        }
    }

    #[test]
    fn only_what_is_chosen_and_possible_remains() {
        let mut template = template();
        assert!(template.check().is_ok());
        template.select(&[(0, 0)], |kind| kind != "vst_filter");
        assert_eq!(template.scenes.len(), 1);
        assert_eq!(template.scenes[0].items.len(), 1);
        assert_eq!(template.sources.len(), 1);
        assert_eq!(source_filters(&template.sources["x"]).len(), 1);
    }

    #[test]
    fn broken_templates_are_refused() {
        let broken = |change: fn(&mut Template)| {
            let mut template = template();
            change(&mut template);
            assert!(template.check().is_err());
        };
        broken(|t| t.format = 2);
        broken(|t| t.canvas = (0, 1080));
        broken(|t| t.sources.clear());
        broken(|t| t.scenes[0].items[0].position.0 = f32::NAN);
    }
}
