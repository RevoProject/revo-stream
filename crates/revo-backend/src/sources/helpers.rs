pub fn extract_source_params(
    settings: *mut revo_lib::obs::obs_data,
    params: &mut std::collections::HashMap<String, String>,
) {
    if settings.is_null() {
        return;
    }
    unsafe {
        let mut item = revo_lib::obs::obs_data_first(settings);
        while !item.is_null() {
            let key_ptr = revo_lib::obs::obs_data_item_get_name(item);
            if !key_ptr.is_null() {
                let key = std::ffi::CStr::from_ptr(key_ptr)
                    .to_string_lossy()
                    .to_string();
                if !key.is_empty() {
                    let value = match revo_lib::obs::obs_data_item_gettype(item) {
                        t if t == revo_lib::obs::obs_data_type_OBS_DATA_STRING => {
                            let ptr = revo_lib::obs::obs_data_item_get_string(item);
                            if ptr.is_null() {
                                String::new()
                            } else {
                                std::ffi::CStr::from_ptr(ptr).to_string_lossy().to_string()
                            }
                        }
                        t if t == revo_lib::obs::obs_data_type_OBS_DATA_NUMBER => {
                            if revo_lib::obs::obs_data_item_numtype(item)
                                == revo_lib::obs::obs_data_number_type_OBS_DATA_NUM_DOUBLE
                            {
                                revo_lib::obs::obs_data_item_get_double(item).to_string()
                            } else {
                                revo_lib::obs::obs_data_item_get_int(item).to_string()
                            }
                        }
                        t if t == revo_lib::obs::obs_data_type_OBS_DATA_BOOLEAN => {
                            if revo_lib::obs::obs_data_item_get_bool(item) {
                                "true".to_string()
                            } else {
                                "false".to_string()
                            }
                        }
                        t if t == revo_lib::obs::obs_data_type_OBS_DATA_ARRAY => {
                            let arr = revo_lib::obs::obs_data_item_get_array(item);
                            if arr.is_null() {
                                String::new()
                            } else {
                                let out = obs_data_array_to_multiline(arr);
                                revo_lib::obs::obs_data_array_release(arr);
                                out
                            }
                        }
                        _ => String::new(),
                    };
                    if !value.is_empty() {
                        params.insert(key, value);
                    }
                }
            }

            if !revo_lib::obs::obs_data_item_next(&mut item as *mut _) {
                break;
            }
        }
        if !item.is_null() {
            revo_lib::obs::obs_data_item_release(&mut item as *mut _);
        }

        if let Ok(font_key) = std::ffi::CString::new("font") {
            let font_obj = revo_lib::obs::obs_data_get_obj(settings, font_key.as_ptr());
            if !font_obj.is_null() {
                // A source nobody has set the font of yet holds the face and
                // size only as defaults, which `has_user_value` ignores; the
                // getters return those, and the editor must show them.
                if let Ok(face_key) = std::ffi::CString::new("face") {
                    let face_ptr = revo_lib::obs::obs_data_get_string(font_obj, face_key.as_ptr());
                    if !face_ptr.is_null() {
                        let face = std::ffi::CStr::from_ptr(face_ptr)
                            .to_string_lossy()
                            .to_string();
                        if !face.is_empty() {
                            params.insert("font_face".to_string(), face);
                        }
                    }
                }
                if let Ok(size_key) = std::ffi::CString::new("size") {
                    let size = revo_lib::obs::obs_data_get_int(font_obj, size_key.as_ptr());
                    if size > 0 {
                        params.insert("font_size".to_string(), size.to_string());
                    }
                }
                // Flags (bold/italic/underline bitmask) and style live in the
                // same nested object; without flattening them the round-trip
                // through string params would reset the text weight.
                if let Ok(flags_key) = std::ffi::CString::new("flags") {
                    if revo_lib::obs::obs_data_has_user_value(font_obj, flags_key.as_ptr()) {
                        let flags = revo_lib::obs::obs_data_get_int(font_obj, flags_key.as_ptr());
                        params.insert("font_flags".to_string(), flags.to_string());
                    }
                }
                if let Ok(style_key) = std::ffi::CString::new("style") {
                    if revo_lib::obs::obs_data_has_user_value(font_obj, style_key.as_ptr()) {
                        let style_ptr =
                            revo_lib::obs::obs_data_get_string(font_obj, style_key.as_ptr());
                        if !style_ptr.is_null() {
                            let style = std::ffi::CStr::from_ptr(style_ptr)
                                .to_string_lossy()
                                .to_string();
                            if !style.is_empty() {
                                params.insert("font_style".to_string(), style);
                            }
                        }
                    }
                }
                revo_lib::obs::obs_data_release(font_obj);
            }
        }
    }
}

pub fn obs_data_object_primary_value(obj: *mut revo_lib::obs::obs_data_t) -> Option<String> {
    if obj.is_null() {
        return None;
    }

    unsafe {
        let mut preferred: Option<String> = None;
        let mut fallback: Option<String> = None;
        let mut item = revo_lib::obs::obs_data_first(obj);

        while !item.is_null() {
            let name_ptr = revo_lib::obs::obs_data_item_get_name(item);
            let key = if name_ptr.is_null() {
                String::new()
            } else {
                std::ffi::CStr::from_ptr(name_ptr)
                    .to_string_lossy()
                    .to_string()
            };

            let value = match revo_lib::obs::obs_data_item_gettype(item) {
                t if t == revo_lib::obs::obs_data_type_OBS_DATA_STRING => {
                    let ptr = revo_lib::obs::obs_data_item_get_string(item);
                    if ptr.is_null() {
                        None
                    } else {
                        Some(std::ffi::CStr::from_ptr(ptr).to_string_lossy().to_string())
                    }
                }
                t if t == revo_lib::obs::obs_data_type_OBS_DATA_NUMBER => {
                    if revo_lib::obs::obs_data_item_numtype(item)
                        == revo_lib::obs::obs_data_number_type_OBS_DATA_NUM_DOUBLE
                    {
                        Some(revo_lib::obs::obs_data_item_get_double(item).to_string())
                    } else {
                        Some(revo_lib::obs::obs_data_item_get_int(item).to_string())
                    }
                }
                t if t == revo_lib::obs::obs_data_type_OBS_DATA_BOOLEAN => {
                    Some(if revo_lib::obs::obs_data_item_get_bool(item) {
                        "true".to_string()
                    } else {
                        "false".to_string()
                    })
                }
                _ => None,
            };

            if let Some(v) = value {
                if !v.trim().is_empty() {
                    let normalized = key
                        .chars()
                        .filter(|c| c.is_ascii_alphanumeric())
                        .collect::<String>()
                        .to_ascii_lowercase();
                    if normalized == "value"
                        || normalized == "path"
                        || normalized == "url"
                        || normalized == "file"
                        || normalized == "localfile"
                    {
                        preferred = Some(v);
                    } else if fallback.is_none() {
                        fallback = Some(v);
                    }
                }
            }

            if preferred.is_some() {
                break;
            }

            if !revo_lib::obs::obs_data_item_next(&mut item as *mut _) {
                break;
            }
        }

        if !item.is_null() {
            revo_lib::obs::obs_data_item_release(&mut item as *mut _);
        }

        preferred.or(fallback)
    }
}

pub fn obs_data_array_to_multiline(arr: *mut revo_lib::obs::obs_data_array_t) -> String {
    if arr.is_null() {
        return String::new();
    }

    let mut lines: Vec<String> = Vec::new();
    unsafe {
        let count = revo_lib::obs::obs_data_array_count(arr);
        for i in 0..count {
            let obj = revo_lib::obs::obs_data_array_item(arr, i);
            if obj.is_null() {
                continue;
            }

            if let Some(v) = obs_data_object_primary_value(obj) {
                if !v.trim().is_empty() {
                    lines.push(v);
                }
            } else {
                let json_ptr = revo_lib::obs::obs_data_get_json(obj);
                if !json_ptr.is_null() {
                    let json = std::ffi::CStr::from_ptr(json_ptr)
                        .to_string_lossy()
                        .to_string();
                    if !json.trim().is_empty() {
                        lines.push(json);
                    }
                }
            }

            revo_lib::obs::obs_data_release(obj);
        }
    }

    lines.join("\n")
}

pub fn parse_list_entries(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    if trimmed.starts_with('[') {
        if let Ok(items) = serde_json::from_str::<Vec<String>>(trimmed) {
            return items
                .into_iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
        }
    }

    trimmed
        .lines()
        .map(|line| line.trim().to_string())
        .filter(|line| !line.is_empty())
        .collect()
}

pub fn build_obs_string_array(entries: &[String]) -> *mut revo_lib::obs::obs_data_array_t {
    unsafe {
        let arr = revo_lib::obs::obs_data_array_create();
        if arr.is_null() {
            return std::ptr::null_mut();
        }

        for entry in entries {
            let obj = revo_lib::obs::obs_data_create();
            if obj.is_null() {
                continue;
            }
            if let (Ok(value_key), Ok(value_val)) = (
                std::ffi::CString::new("value"),
                std::ffi::CString::new(entry.as_str()),
            ) {
                revo_lib::obs::obs_data_set_string(obj, value_key.as_ptr(), value_val.as_ptr());
                let _ = revo_lib::obs::obs_data_array_push_back(arr, obj);
            }
            revo_lib::obs::obs_data_release(obj);
        }

        arr
    }
}

pub fn collect_source_property_specs(
    props: *mut revo_lib::obs::obs_properties_t,
    out: &mut Vec<crate::SourcePropertySpec>,
) {
    collect_property_specs(props, true, out);
}

/// `shown` is false inside a hidden group.
fn collect_property_specs(
    props: *mut revo_lib::obs::obs_properties_t,
    shown: bool,
    out: &mut Vec<crate::SourcePropertySpec>,
) {
    if props.is_null() {
        return;
    }

    unsafe {
        let mut prop = revo_lib::obs::obs_properties_first(props);
        while !prop.is_null() {
            let prop_type = revo_lib::obs::obs_property_get_type(prop);

            if prop_type == revo_lib::obs::obs_property_type_OBS_PROPERTY_GROUP {
                let group = revo_lib::obs::obs_property_group_content(prop);
                if !group.is_null() {
                    let shown = shown && revo_lib::obs::obs_property_visible(prop);
                    collect_property_specs(group, shown, out);
                }
            } else if prop_type != revo_lib::obs::obs_property_type_OBS_PROPERTY_BUTTON
                && prop_type != revo_lib::obs::obs_property_type_OBS_PROPERTY_INVALID
            {
                let key_ptr = revo_lib::obs::obs_property_name(prop);
                let mut key = if key_ptr.is_null() {
                    String::new()
                } else {
                    std::ffi::CStr::from_ptr(key_ptr)
                        .to_string_lossy()
                        .to_string()
                };

                let label_ptr = revo_lib::obs::obs_property_description(prop);
                let label = if !label_ptr.is_null() {
                    std::ffi::CStr::from_ptr(label_ptr)
                        .to_string_lossy()
                        .to_string()
                } else {
                    key.clone()
                };

                let long_desc_ptr = revo_lib::obs::obs_property_long_description(prop);
                let hint = if !long_desc_ptr.is_null() {
                    std::ffi::CStr::from_ptr(long_desc_ptr)
                        .to_string_lossy()
                        .to_string()
                } else {
                    String::new()
                };

                let mut options: Vec<crate::SourcePropertyOption> = Vec::new();
                let kind = if prop_type == revo_lib::obs::obs_property_type_OBS_PROPERTY_BOOL {
                    "bool".to_string()
                } else if prop_type == revo_lib::obs::obs_property_type_OBS_PROPERTY_INT {
                    "int".to_string()
                } else if prop_type == revo_lib::obs::obs_property_type_OBS_PROPERTY_FLOAT {
                    "float".to_string()
                } else if prop_type == revo_lib::obs::obs_property_type_OBS_PROPERTY_COLOR
                    || prop_type == revo_lib::obs::obs_property_type_OBS_PROPERTY_COLOR_ALPHA
                {
                    "color".to_string()
                } else if prop_type == revo_lib::obs::obs_property_type_OBS_PROPERTY_PATH {
                    "path".to_string()
                } else if prop_type == revo_lib::obs::obs_property_type_OBS_PROPERTY_EDITABLE_LIST {
                    "editable_list".to_string()
                } else if prop_type == revo_lib::obs::obs_property_type_OBS_PROPERTY_LIST {
                    let format = revo_lib::obs::obs_property_list_format(prop);
                    let count = revo_lib::obs::obs_property_list_item_count(prop);
                    for i in 0..count {
                        let name_ptr = revo_lib::obs::obs_property_list_item_name(prop, i);
                        let label_item = if name_ptr.is_null() {
                            String::new()
                        } else {
                            std::ffi::CStr::from_ptr(name_ptr)
                                .to_string_lossy()
                                .to_string()
                        };
                        let value_item = if format
                            == revo_lib::obs::obs_combo_format_OBS_COMBO_FORMAT_STRING
                        {
                            let value_ptr = revo_lib::obs::obs_property_list_item_string(prop, i);
                            if value_ptr.is_null() {
                                String::new()
                            } else {
                                std::ffi::CStr::from_ptr(value_ptr)
                                    .to_string_lossy()
                                    .to_string()
                            }
                        } else if format == revo_lib::obs::obs_combo_format_OBS_COMBO_FORMAT_FLOAT {
                            revo_lib::obs::obs_property_list_item_float(prop, i).to_string()
                        } else if format == revo_lib::obs::obs_combo_format_OBS_COMBO_FORMAT_BOOL {
                            if revo_lib::obs::obs_property_list_item_bool(prop, i) {
                                "true".to_string()
                            } else {
                                "false".to_string()
                            }
                        } else {
                            revo_lib::obs::obs_property_list_item_int(prop, i).to_string()
                        };

                        options.push(crate::SourcePropertyOption {
                            value: value_item,
                            label: if label_item.is_empty() {
                                key.clone()
                            } else {
                                label_item
                            },
                        });
                    }
                    "list".to_string()
                } else if prop_type == revo_lib::obs::obs_property_type_OBS_PROPERTY_TEXT
                    && revo_lib::obs::obs_property_text_type(prop)
                        == revo_lib::obs::obs_text_type_OBS_TEXT_INFO
                {
                    "info".to_string()
                } else if prop_type == revo_lib::obs::obs_property_type_OBS_PROPERTY_TEXT
                    && revo_lib::obs::obs_property_text_type(prop)
                        == revo_lib::obs::obs_text_type_OBS_TEXT_MULTILINE
                {
                    "multiline".to_string()
                } else {
                    "text".to_string()
                };

                let range = if prop_type == revo_lib::obs::obs_property_type_OBS_PROPERTY_INT {
                    Some(revo_core::models::PropertyRange {
                        min: revo_lib::obs::obs_property_int_min(prop) as f64,
                        max: revo_lib::obs::obs_property_int_max(prop) as f64,
                        step: revo_lib::obs::obs_property_int_step(prop) as f64,
                        slider: revo_lib::obs::obs_property_int_type(prop)
                            == revo_lib::obs::obs_number_type_OBS_NUMBER_SLIDER,
                    })
                } else if prop_type == revo_lib::obs::obs_property_type_OBS_PROPERTY_FLOAT {
                    Some(revo_core::models::PropertyRange {
                        min: revo_lib::obs::obs_property_float_min(prop),
                        max: revo_lib::obs::obs_property_float_max(prop),
                        step: revo_lib::obs::obs_property_float_step(prop),
                        slider: revo_lib::obs::obs_property_float_type(prop)
                            == revo_lib::obs::obs_number_type_OBS_NUMBER_SLIDER,
                    })
                } else {
                    None
                };

                if kind == "info" && key.is_empty() {
                    key = format!("__info_{}", out.len());
                }

                if !key.is_empty() {
                    out.push(crate::SourcePropertySpec {
                        key,
                        label,
                        kind,
                        hint,
                        options,
                        range,
                        visible: shown && revo_lib::obs::obs_property_visible(prop),
                    });
                }
            }

            if !revo_lib::obs::obs_property_next(&mut prop as *mut _) {
                break;
            }
        }
    }
}

/// The settings a source would have with these params, as a copy to release.
///
/// # Safety
/// `source` and its `settings` must be alive.
pub unsafe fn draft_settings(
    source: *mut revo_lib::obs::obs_source_t,
    settings: *mut revo_lib::obs::obs_data_t,
    draft: &std::collections::HashMap<String, String>,
) -> *mut revo_lib::obs::obs_data_t {
    let id = revo_lib::obs::obs_source_get_id(source);
    // Copying takes what is set, but not the defaults.
    let mut copy = revo_lib::obs::obs_get_source_defaults(id);
    if copy.is_null() {
        copy = revo_lib::obs::obs_data_create();
    }
    revo_lib::obs::obs_data_apply(copy, settings);
    let source_type = if id.is_null() {
        String::new()
    } else {
        std::ffi::CStr::from_ptr(id).to_string_lossy().to_string()
    };
    let lists = source_editable_list_keys(source);
    apply_source_params(copy, &source_type, &setting_params(draft), Some(&lists));
    copy
}

pub fn refresh_source_properties_with_settings(
    props: *mut revo_lib::obs::obs_properties_t,
    settings: *mut revo_lib::obs::obs_data_t,
) {
    if props.is_null() || settings.is_null() {
        return;
    }

    unsafe {
        let mut prop = revo_lib::obs::obs_properties_first(props);
        while !prop.is_null() {
            let prop_type = revo_lib::obs::obs_property_get_type(prop);
            if prop_type == revo_lib::obs::obs_property_type_OBS_PROPERTY_GROUP {
                let group = revo_lib::obs::obs_property_group_content(prop);
                if !group.is_null() {
                    refresh_source_properties_with_settings(group, settings);
                }
            } else {
                let _ = revo_lib::obs::obs_property_modified(prop, settings);
            }

            if !revo_lib::obs::obs_property_next(&mut prop as *mut _) {
                break;
            }
        }
    }
}

pub fn collect_editable_list_keys_from_properties(
    props: *mut revo_lib::obs::obs_properties_t,
    out: &mut std::collections::HashSet<String>,
) {
    if props.is_null() {
        return;
    }

    unsafe {
        let mut prop = revo_lib::obs::obs_properties_first(props);
        while !prop.is_null() {
            let prop_type = revo_lib::obs::obs_property_get_type(prop);
            if prop_type == revo_lib::obs::obs_property_type_OBS_PROPERTY_GROUP {
                let group = revo_lib::obs::obs_property_group_content(prop);
                if !group.is_null() {
                    collect_editable_list_keys_from_properties(group, out);
                }
            } else if prop_type == revo_lib::obs::obs_property_type_OBS_PROPERTY_EDITABLE_LIST {
                let key_ptr = revo_lib::obs::obs_property_name(prop);
                if !key_ptr.is_null() {
                    let key = std::ffi::CStr::from_ptr(key_ptr)
                        .to_string_lossy()
                        .to_string();
                    if !key.is_empty() {
                        out.insert(key);
                    }
                }
            }

            if !revo_lib::obs::obs_property_next(&mut prop as *mut _) {
                break;
            }
        }
    }
}

pub fn source_editable_list_keys(
    source: *mut revo_lib::obs::obs_source_t,
) -> std::collections::HashSet<String> {
    let mut keys = std::collections::HashSet::new();
    if source.is_null() {
        return keys;
    }

    unsafe {
        let props = revo_lib::obs::obs_source_properties(source as *const _);
        if !props.is_null() {
            collect_editable_list_keys_from_properties(props, &mut keys);
            revo_lib::obs::obs_properties_destroy(props);
        }
    }
    keys
}

pub fn parse_f32_param(
    params: &std::collections::HashMap<String, String>,
    key: &str,
) -> Option<f32> {
    params.get(key)?.trim().parse::<f32>().ok()
}

pub fn parse_i32_param(
    params: &std::collections::HashMap<String, String>,
    key: &str,
) -> Option<i32> {
    let raw = params.get(key)?.trim();
    if let Ok(v) = raw.parse::<i32>() {
        return Some(v);
    }
    raw.parse::<f32>().ok().map(|v| v.round() as i32)
}

pub fn live_scene_resolution() -> Option<String> {
    unsafe {
        let mut ovi: revo_lib::obs::obs_video_info = std::mem::zeroed();
        if !revo_lib::obs::obs_get_video_info(&mut ovi as *mut _) {
            return None;
        }
        if ovi.base_width == 0 || ovi.base_height == 0 {
            return None;
        }
        Some(format!("{}x{}", ovi.base_width, ovi.base_height))
    }
}

pub use revo_core::planner::parse_resolution;

pub fn current_canvas_size(cached: &str) -> (u32, u32) {
    live_scene_resolution()
        .as_deref()
        .and_then(parse_resolution)
        .or_else(|| parse_resolution(cached))
        .unwrap_or(revo_core::planner::DEFAULT_SCENE_RESOLUTION)
}

pub fn apply_scene_item_transform(
    item: *mut revo_lib::obs::obs_scene_item,
    source: *mut revo_lib::obs::obs_source,
    params: &std::collections::HashMap<String, String>,
) {
    apply_scene_item_transform_with_base(item, source, params, 0.0, 0.0)
}

pub fn apply_scene_item_transform_with_base(
    item: *mut revo_lib::obs::obs_scene_item,
    source: *mut revo_lib::obs::obs_source,
    params: &std::collections::HashMap<String, String>,
    base_w_before: f32,
    base_h_before: f32,
) {
    if item.is_null() || source.is_null() {
        return;
    }
    unsafe {
        let mut pos: revo_lib::obs::vec2 = std::mem::zeroed();
        revo_lib::obs::obs_sceneitem_get_pos(item, &mut pos as *mut _);
        if let Some(x) = parse_f32_param(params, "pos_x") {
            pos.__bindgen_anon_1.__bindgen_anon_1.x = x;
        }
        if let Some(y) = parse_f32_param(params, "pos_y") {
            pos.__bindgen_anon_1.__bindgen_anon_1.y = y;
        }
        revo_lib::obs::obs_sceneitem_set_pos(item, &pos as *const _);

        // Prefer dimensions captured before the source update when available.
        let base_w = if base_w_before > 0.0 {
            base_w_before
        } else {
            revo_lib::obs::obs_source_get_width(source) as f32
        };
        let base_h = if base_h_before > 0.0 {
            base_h_before
        } else {
            revo_lib::obs::obs_source_get_height(source) as f32
        };
        let mut scale: revo_lib::obs::vec2 = std::mem::zeroed();
        revo_lib::obs::obs_sceneitem_get_scale(item, &mut scale as *mut _);

        let has_item_dims = parse_f32_param(params, "item_width").is_some()
            && parse_f32_param(params, "item_height").is_some();

        if has_item_dims && base_w > 0.0 && base_h > 0.0 {
            let w = parse_f32_param(params, "item_width").unwrap();
            let h = parse_f32_param(params, "item_height").unwrap();
            scale.__bindgen_anon_1.__bindgen_anon_1.x = w / base_w;
            scale.__bindgen_anon_1.__bindgen_anon_1.y = h / base_h;
            revo_lib::obs::obs_sceneitem_set_scale(item, &scale as *const _);
        } else {
            if let Some(sx) = parse_f32_param(params, "scale_x") {
                scale.__bindgen_anon_1.__bindgen_anon_1.x = sx;
            }
            if let Some(sy) = parse_f32_param(params, "scale_y") {
                scale.__bindgen_anon_1.__bindgen_anon_1.y = sy;
            }
            revo_lib::obs::obs_sceneitem_set_scale(item, &scale as *const _);
        }

        if let Some(rot) =
            parse_f32_param(params, "rot").or_else(|| parse_f32_param(params, "rotation"))
        {
            revo_lib::obs::obs_sceneitem_set_rot(item, rot);
        }

        let mut crop: revo_lib::obs::obs_sceneitem_crop = std::mem::zeroed();
        revo_lib::obs::obs_sceneitem_get_crop(item, &mut crop as *mut _);
        if let Some(left) = parse_i32_param(params, "crop_left") {
            crop.left = left.max(0);
        }
        if let Some(top) = parse_i32_param(params, "crop_top") {
            crop.top = top.max(0);
        }
        if let Some(right) = parse_i32_param(params, "crop_right") {
            crop.right = right.max(0);
        }
        if let Some(bottom) = parse_i32_param(params, "crop_bottom") {
            crop.bottom = bottom.max(0);
        }
        revo_lib::obs::obs_sceneitem_set_crop(item, &crop as *const _);
    }
}

pub fn parse_color_abgr(value: &str) -> Option<u32> {
    let hex = value.trim().trim_start_matches('#');
    if !value.contains('#') && (7..=10).contains(&hex.len()) {
        // Collections store the number itself, alpha included.
        return hex.parse().ok();
    }
    if hex.len() != 6 || !hex.is_ascii() {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()? as u32;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()? as u32;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()? as u32;
    Some((0xFF << 24) | (b << 16) | (g << 8) | r)
}

pub fn abgr_to_hex(abgr: u32) -> String {
    let r = (abgr & 0xFF) as u8;
    let g = ((abgr >> 8) & 0xFF) as u8;
    let b = ((abgr >> 16) & 0xFF) as u8;
    format!("#{:02x}{:02x}{:02x}", r, g, b)
}

/// The members of a source's `font` object, as they travel in the flat params.
const FONT_PARAMS: [&str; 4] = ["font_face", "font_size", "font_flags", "font_style"];

/// Whether a type reads its font from a nested `font` object. A plugin may also
/// have a plain setting that happens to be called `font_size`.
unsafe fn keeps_font_object(settings: *mut revo_lib::obs::obs_data, source_type: &str) -> bool {
    if source_type.starts_with("text_") || has_font_object(settings) {
        return true;
    }
    let Ok(id) = std::ffi::CString::new(source_type) else {
        return false;
    };
    if !revo_lib::obs::obs_initialized() {
        return false;
    }
    let defaults = revo_lib::obs::obs_get_source_defaults(id.as_ptr());
    if defaults.is_null() {
        return false;
    }
    let nested = has_font_object(defaults);
    revo_lib::obs::obs_data_release(defaults);
    nested
}

unsafe fn has_font_object(settings: *mut revo_lib::obs::obs_data) -> bool {
    let font = revo_lib::obs::obs_data_get_obj(settings, c"font".as_ptr());
    if font.is_null() {
        return false;
    }
    revo_lib::obs::obs_data_release(font);
    true
}

/// Rebuilds the `font` object. Members without a param keep their value, so a
/// new size does not reset the face or the weight. `aliases` also accepts the
/// short names older collections used for the text source.
unsafe fn apply_font_params(
    settings: *mut revo_lib::obs::obs_data,
    params: &std::collections::HashMap<String, String>,
    aliases: bool,
) {
    let param = |key: &str, alias: &str| {
        params
            .get(key)
            .or_else(|| params.get(alias).filter(|_| aliases))
            .map(|value| value.trim())
            .filter(|value| !value.is_empty())
    };
    let face = param("font_face", "face");
    let size = param("font_size", "size")
        .and_then(|value| value.parse::<f64>().ok())
        .map(|value| value.round() as i64)
        .filter(|size| *size > 0);
    let flags = param("font_flags", "font_flags").and_then(|value| value.parse::<i64>().ok());
    let style = param("font_style", "font_style");
    if face.is_none() && size.is_none() && flags.is_none() && style.is_none() {
        return;
    }

    let mut current = std::collections::HashMap::new();
    extract_source_params(settings, &mut current);
    let kept = |key: &str| current.get(key).map(String::as_str);
    let font = revo_lib::obs::obs_data_create();
    if font.is_null() {
        return;
    }
    let face = crate::utils::cstr::lossy(face.or(kept("font_face")).unwrap_or("DejaVu Sans"));
    revo_lib::obs::obs_data_set_string(font, c"face".as_ptr(), face.as_ptr());
    let size = size.or_else(|| kept("font_size")?.parse().ok());
    revo_lib::obs::obs_data_set_int(font, c"size".as_ptr(), size.unwrap_or(24));
    if let Some(flags) = flags.or_else(|| kept("font_flags")?.parse().ok()) {
        revo_lib::obs::obs_data_set_int(font, c"flags".as_ptr(), flags);
    }
    if let Some(style) = style.or(kept("font_style")) {
        let style = crate::utils::cstr::lossy(style);
        revo_lib::obs::obs_data_set_string(font, c"style".as_ptr(), style.as_ptr());
    }
    revo_lib::obs::obs_data_set_obj(settings, c"font".as_ptr(), font);
    revo_lib::obs::obs_data_release(font);
}

pub fn apply_source_params(
    settings: *mut revo_lib::obs::obs_data,
    source_type: &str,
    params: &std::collections::HashMap<String, String>,
    editable_list_keys: Option<&std::collections::HashSet<String>>,
) {
    if settings.is_null() {
        return;
    }
    // SAFETY: the settings are alive, which is the caller's part.
    let params = &unsafe { without_flattened(settings, source_type, params, editable_list_keys) };
    unsafe {
        match source_type {
            "color_source" | "color_source_v2" => {
                if let Some(color) = params.get("color").and_then(|v| parse_color_abgr(v)) {
                    let key = std::ffi::CString::new("color").unwrap();
                    revo_lib::obs::obs_data_set_int(settings, key.as_ptr(), color as i64);
                }
                if let Some(width) = params.get("width").and_then(|v| v.parse::<i64>().ok()) {
                    let key = std::ffi::CString::new("width").unwrap();
                    revo_lib::obs::obs_data_set_int(settings, key.as_ptr(), width);
                }
                if let Some(height) = params.get("height").and_then(|v| v.parse::<i64>().ok()) {
                    let key = std::ffi::CString::new("height").unwrap();
                    revo_lib::obs::obs_data_set_int(settings, key.as_ptr(), height);
                }
            }
            "text_ft2_source" | "text_ft2_source_v2" => {
                if let Some(text) = params.get("text") {
                    let key = std::ffi::CString::new("text").unwrap();
                    let val = crate::utils::cstr::lossy(text);
                    revo_lib::obs::obs_data_set_string(settings, key.as_ptr(), val.as_ptr());
                }
                if let Some(color) = params
                    .get("color1")
                    .or_else(|| params.get("color"))
                    .and_then(|v| parse_color_abgr(v))
                {
                    let key = std::ffi::CString::new("color1").unwrap();
                    revo_lib::obs::obs_data_set_int(settings, key.as_ptr(), color as i64);
                }
                apply_font_params(settings, params, true);

                for (key, value) in params {
                    let normalized_key = key
                        .chars()
                        .filter(|c| c.is_ascii_alphanumeric())
                        .collect::<String>()
                        .to_ascii_lowercase();

                    if normalized_key == "text"
                        || normalized_key == "color"
                        || normalized_key == "color1"
                        || normalized_key == "font"
                        || normalized_key == "fontface"
                        || normalized_key == "fontsize"
                        || normalized_key == "fontflags"
                        || normalized_key == "fontstyle"
                    {
                        continue;
                    }

                    if let Ok(key_c) = std::ffi::CString::new(key.as_str()) {
                        if editable_list_keys.is_some_and(|keys| keys.contains(key)) {
                            let items = parse_list_entries(value);
                            let arr = build_obs_string_array(&items);
                            if !arr.is_null() {
                                revo_lib::obs::obs_data_set_array(settings, key_c.as_ptr(), arr);
                                revo_lib::obs::obs_data_array_release(arr);
                                continue;
                            }
                        }

                        let normalized = value.trim().to_ascii_lowercase();
                        let is_color_like = normalized_key.contains("color");

                        if is_color_like {
                            if let Some(color) = parse_color_abgr(value) {
                                revo_lib::obs::obs_data_set_int(
                                    settings,
                                    key_c.as_ptr(),
                                    color as i64,
                                );
                                continue;
                            }
                        }

                        if normalized == "true" || normalized == "false" {
                            revo_lib::obs::obs_data_set_bool(
                                settings,
                                key_c.as_ptr(),
                                normalized == "true",
                            );
                        } else if is_text(settings, &key_c) {
                            let val_c = crate::utils::cstr::lossy(value);
                            revo_lib::obs::obs_data_set_string(
                                settings,
                                key_c.as_ptr(),
                                val_c.as_ptr(),
                            );
                        } else if let Ok(int_val) = value.parse::<i64>() {
                            revo_lib::obs::obs_data_set_int(settings, key_c.as_ptr(), int_val);
                        } else if let Ok(float_val) = value.parse::<f64>() {
                            revo_lib::obs::obs_data_set_double(settings, key_c.as_ptr(), float_val);
                        } else if let Ok(val_c) = std::ffi::CString::new(value.as_str()) {
                            revo_lib::obs::obs_data_set_string(
                                settings,
                                key_c.as_ptr(),
                                val_c.as_ptr(),
                            );
                        }
                    }
                }
            }
            "image_source" => {
                if let Some(file) = params.get("file") {
                    let key = std::ffi::CString::new("file").unwrap();
                    let val = crate::utils::cstr::lossy(file);
                    revo_lib::obs::obs_data_set_string(settings, key.as_ptr(), val.as_ptr());
                }
            }
            "ffmpeg_source" => {
                if let Some(file) = params.get("local_file").or_else(|| params.get("file")) {
                    let key = std::ffi::CString::new("local_file").unwrap();
                    let val = crate::utils::cstr::lossy(file);
                    revo_lib::obs::obs_data_set_string(settings, key.as_ptr(), val.as_ptr());
                }

                if let Some(input) = params.get("input").or_else(|| params.get("url")) {
                    if let Ok(key) = std::ffi::CString::new("input") {
                        if let Ok(val) = std::ffi::CString::new(input.as_str()) {
                            revo_lib::obs::obs_data_set_string(
                                settings,
                                key.as_ptr(),
                                val.as_ptr(),
                            );
                        }
                    }
                }

                if let Some(is_local_file) = params.get("is_local_file") {
                    if let Ok(key) = std::ffi::CString::new("is_local_file") {
                        let normalized = is_local_file.trim().to_ascii_lowercase();
                        let as_bool = normalized == "true"
                            || normalized == "1"
                            || normalized == "yes"
                            || normalized == "on";
                        revo_lib::obs::obs_data_set_bool(settings, key.as_ptr(), as_bool);
                    }
                }

                for (key, value) in params {
                    if key == "file" || key == "url" {
                        continue;
                    }

                    if let Ok(key_c) = std::ffi::CString::new(key.as_str()) {
                        if editable_list_keys.is_some_and(|keys| keys.contains(key)) {
                            let items = parse_list_entries(value);
                            let arr = build_obs_string_array(&items);
                            if !arr.is_null() {
                                revo_lib::obs::obs_data_set_array(settings, key_c.as_ptr(), arr);
                                revo_lib::obs::obs_data_array_release(arr);
                                continue;
                            }
                        }

                        let normalized = value.trim().to_ascii_lowercase();
                        if normalized == "true" || normalized == "false" {
                            revo_lib::obs::obs_data_set_bool(
                                settings,
                                key_c.as_ptr(),
                                normalized == "true",
                            );
                        } else if is_text(settings, &key_c) {
                            let val_c = crate::utils::cstr::lossy(value);
                            revo_lib::obs::obs_data_set_string(
                                settings,
                                key_c.as_ptr(),
                                val_c.as_ptr(),
                            );
                        } else if let Ok(int_val) = value.parse::<i64>() {
                            revo_lib::obs::obs_data_set_int(settings, key_c.as_ptr(), int_val);
                        } else if let Ok(float_val) = value.parse::<f64>() {
                            revo_lib::obs::obs_data_set_double(settings, key_c.as_ptr(), float_val);
                        } else if let Ok(val_c) = std::ffi::CString::new(value.as_str()) {
                            revo_lib::obs::obs_data_set_string(
                                settings,
                                key_c.as_ptr(),
                                val_c.as_ptr(),
                            );
                        }
                    }
                }
            }
            "window_capture" | "xcomposite_input" => {
                if let Some(window) = params
                    .get("window")
                    .or_else(|| params.get("capture_window"))
                {
                    let val = crate::utils::cstr::lossy(window);

                    let key_window = std::ffi::CString::new("window").unwrap();
                    revo_lib::obs::obs_data_set_string(settings, key_window.as_ptr(), val.as_ptr());

                    let key_capture_window = std::ffi::CString::new("capture_window").unwrap();
                    revo_lib::obs::obs_data_set_string(
                        settings,
                        key_capture_window.as_ptr(),
                        val.as_ptr(),
                    );
                }
            }
            "slideshow" => {
                // Slideshow przechowuje liste plikow jako tablice obiektow {value:"/path"}.
                if let Some(files_json) = params.get("files") {
                    let arr = build_obs_string_array(&parse_list_entries(files_json));
                    if !arr.is_null() {
                        let key = std::ffi::CString::new("files").unwrap();
                        revo_lib::obs::obs_data_set_array(settings, key.as_ptr(), arr);
                        revo_lib::obs::obs_data_array_release(arr);
                    }
                } else if let Some(file) = params.get("file") {
                    // Dodaj pojedynczy plik do istniejacej listy
                    let key = std::ffi::CString::new("files").unwrap();
                    let existing = revo_lib::obs::obs_data_get_array(settings, key.as_ptr());
                    let arr = if !existing.is_null() {
                        existing
                    } else {
                        revo_lib::obs::obs_data_array_create()
                    };
                    let item = revo_lib::obs::obs_data_create();
                    let val_key = std::ffi::CString::new("value").unwrap();
                    let val = crate::utils::cstr::lossy(file);
                    revo_lib::obs::obs_data_set_string(item, val_key.as_ptr(), val.as_ptr());
                    revo_lib::obs::obs_data_array_push_back(arr, item);
                    revo_lib::obs::obs_data_release(item);
                    revo_lib::obs::obs_data_set_array(settings, key.as_ptr(), arr);
                    revo_lib::obs::obs_data_array_release(arr);
                }
            }
            "pulse_input_capture"
            | "pulse_output_capture"
            | "pipewire_input_capture"
            | "pipewire_output_capture"
            | "alsa_input_capture" => {
                if let Some(device) = params.get("device") {
                    let key = std::ffi::CString::new("device_id").unwrap();
                    let val = crate::utils::cstr::lossy(device);
                    revo_lib::obs::obs_data_set_string(settings, key.as_ptr(), val.as_ptr());
                }
            }
            _ => {
                let nested_font = keeps_font_object(settings, source_type);
                if nested_font {
                    apply_font_params(settings, params, false);
                }
                for (key, value) in params {
                    if nested_font && FONT_PARAMS.contains(&key.as_str()) {
                        continue;
                    }
                    if let Ok(key_c) = std::ffi::CString::new(key.as_str()) {
                        if editable_list_keys.is_some_and(|keys| keys.contains(key)) {
                            let items = parse_list_entries(value);
                            let arr = build_obs_string_array(&items);
                            if !arr.is_null() {
                                revo_lib::obs::obs_data_set_array(settings, key_c.as_ptr(), arr);
                                revo_lib::obs::obs_data_array_release(arr);
                                continue;
                            }
                        }

                        let normalized = value.trim().to_ascii_lowercase();
                        let is_color_like = key
                            .chars()
                            .filter(|c| c.is_ascii_alphanumeric())
                            .collect::<String>()
                            .to_ascii_lowercase()
                            .contains("color");

                        if is_color_like {
                            if let Some(color) = parse_color_abgr(value) {
                                revo_lib::obs::obs_data_set_int(
                                    settings,
                                    key_c.as_ptr(),
                                    color as i64,
                                );
                                continue;
                            }
                        }

                        if normalized == "true" || normalized == "false" {
                            revo_lib::obs::obs_data_set_bool(
                                settings,
                                key_c.as_ptr(),
                                normalized == "true",
                            );
                        } else if is_text(settings, &key_c) {
                            let val_c = crate::utils::cstr::lossy(value);
                            revo_lib::obs::obs_data_set_string(
                                settings,
                                key_c.as_ptr(),
                                val_c.as_ptr(),
                            );
                        } else if let Ok(int_val) = value.parse::<i64>() {
                            revo_lib::obs::obs_data_set_int(settings, key_c.as_ptr(), int_val);
                        } else if let Ok(float_val) = value.parse::<f64>() {
                            revo_lib::obs::obs_data_set_double(settings, key_c.as_ptr(), float_val);
                        } else if let Ok(val_c) = std::ffi::CString::new(value.as_str()) {
                            revo_lib::obs::obs_data_set_string(
                                settings,
                                key_c.as_ptr(),
                                val_c.as_ptr(),
                            );
                        }
                    }
                }
            }
        }
        apply_remaining_params(settings, source_type, params, editable_list_keys);
    }
}

/// Leaves out nested settings that text cannot replace, and lists nobody
/// changed: their entries may hold more than the text shows.
unsafe fn without_flattened(
    settings: *mut revo_lib::obs::obs_data,
    source_type: &str,
    params: &std::collections::HashMap<String, String>,
    editable_list_keys: Option<&std::collections::HashSet<String>>,
) -> std::collections::HashMap<String, String> {
    let mut kept = params.clone();
    kept.retain(|key, value| {
        let Ok(key_c) = std::ffi::CString::new(key.as_str()) else {
            return true;
        };
        let kind = setting_type(settings, &key_c);
        if kind == Some(revo_lib::obs::obs_data_type_OBS_DATA_OBJECT) {
            return false;
        }
        if kind != Some(revo_lib::obs::obs_data_type_OBS_DATA_ARRAY)
            || (source_type == "slideshow" && key == "files")
        {
            return true;
        }
        if !editable_list_keys.is_some_and(|keys| keys.contains(key)) {
            return false;
        }
        let list = revo_lib::obs::obs_data_get_array(settings, key_c.as_ptr());
        let shown = obs_data_array_to_multiline(list);
        revo_lib::obs::obs_data_array_release(list);
        parse_list_entries(&shown) != parse_list_entries(value)
    });
    kept
}

/// Whether a param places the item in its scene. Those travel in the same map
/// as the settings but are none.
pub fn is_placement(key: &str) -> bool {
    [
        "pos_x",
        "pos_y",
        "scale_x",
        "scale_y",
        "rot",
        "item_width",
        "item_height",
        "dims_ready",
        "crop_left",
        "crop_top",
        "crop_right",
        "crop_bottom",
    ]
    .contains(&key)
}

/// The params that are settings of the source.
pub fn setting_params(
    params: &std::collections::HashMap<String, String>,
) -> std::collections::HashMap<String, String> {
    let settings = params.iter().filter(|(key, _)| !is_placement(key));
    settings.map(|(k, v)| (k.clone(), v.clone())).collect()
}

/// Settings of the types above that need no special care.
unsafe fn apply_remaining_params(
    settings: *mut revo_lib::obs::obs_data,
    source_type: &str,
    params: &std::collections::HashMap<String, String>,
    editable_list_keys: Option<&std::collections::HashSet<String>>,
) {
    let handled: &[&str] = match source_type {
        "image_source" => &["file"],
        "window_capture" | "xcomposite_input" => &["window", "capture_window"],
        "slideshow" => &["files", "file"],
        "pulse_input_capture"
        | "pulse_output_capture"
        | "pipewire_input_capture"
        | "pipewire_output_capture"
        | "alsa_input_capture" => &["device"],
        _ => return,
    };
    for (key, value) in params {
        // Audio travels in the same map.
        if handled.contains(&key.as_str()) || ["volume", "muted"].contains(&key.as_str()) {
            continue;
        }
        let Ok(key_c) = std::ffi::CString::new(key.as_str()) else {
            continue;
        };
        let text = crate::utils::cstr::lossy(value);
        if editable_list_keys.is_some_and(|keys| keys.contains(key)) {
            let items = build_obs_string_array(&parse_list_entries(value));
            if !items.is_null() {
                revo_lib::obs::obs_data_set_array(settings, key_c.as_ptr(), items);
                revo_lib::obs::obs_data_array_release(items);
            }
        } else if is_text(settings, &key_c) || key.ends_with("device_id") {
            revo_lib::obs::obs_data_set_string(settings, key_c.as_ptr(), text.as_ptr());
        } else if let Some(flag) = match value.trim() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        } {
            revo_lib::obs::obs_data_set_bool(settings, key_c.as_ptr(), flag);
        } else if let Some(color) = parse_color_abgr(value).filter(|_| value.starts_with('#')) {
            revo_lib::obs::obs_data_set_int(settings, key_c.as_ptr(), color.into());
        } else if let Ok(number) = value.parse::<i64>() {
            revo_lib::obs::obs_data_set_int(settings, key_c.as_ptr(), number);
        } else if let Ok(number) = value.parse::<f64>() {
            revo_lib::obs::obs_data_set_double(settings, key_c.as_ptr(), number);
        } else {
            revo_lib::obs::obs_data_set_string(settings, key_c.as_ptr(), text.as_ptr());
        }
    }
}

/// Whether a setting is text, which may look like a number.
unsafe fn is_text(settings: *mut revo_lib::obs::obs_data, key: &std::ffi::CStr) -> bool {
    setting_type(settings, key) == Some(revo_lib::obs::obs_data_type_OBS_DATA_STRING)
}

unsafe fn setting_type(
    settings: *mut revo_lib::obs::obs_data,
    key: &std::ffi::CStr,
) -> Option<revo_lib::obs::obs_data_type> {
    let mut item = revo_lib::obs::obs_data_item_byname(settings, key.as_ptr());
    if item.is_null() {
        return None;
    }
    let kind = revo_lib::obs::obs_data_item_gettype(item);
    revo_lib::obs::obs_data_item_release(&mut item);
    Some(kind)
}

#[cfg(test)]
mod color_tests {
    use super::parse_color_abgr;

    #[test]
    fn stored_numbers_and_typed_colors_are_both_understood() {
        assert_eq!(parse_color_abgr("#1e90ff"), Some(0xFFFF_901E));
        assert_eq!(parse_color_abgr("1e90ff"), Some(0xFFFF_901E));
        assert_eq!(parse_color_abgr("4280193279"), Some(0xFF1E_90FF));
        assert_eq!(parse_color_abgr("2149486847"), Some(2_149_486_847));
        for bad in ["", "#12345", "9999999999", "żółć", "#1234567"] {
            assert_eq!(parse_color_abgr(bad), None, "{bad}");
        }
    }
}

#[cfg(test)]
mod font_tests {
    use super::{apply_source_params, extract_source_params};
    use std::collections::HashMap;

    fn params(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect()
    }

    #[test]
    fn every_text_type_stores_its_font_where_libobs_reads_it() {
        for kind in ["text_ft2_source_v2", "text_gdiplus_v3", "text_pango_source"] {
            // SAFETY: obs_data needs no running libobs; the object is ours.
            unsafe {
                let settings = revo_lib::obs::obs_data_create();
                let first = params(&[
                    ("font_face", "Arial"),
                    ("font_size", "40"),
                    ("font_flags", "1"),
                    ("font_style", "Bold"),
                ]);
                apply_source_params(settings, kind, &first, None);
                apply_source_params(settings, kind, &params(&[("font_size", "72")]), None);
                apply_source_params(settings, kind, &params(&[("font_size", "0")]), None);
                apply_source_params(settings, kind, &params(&[("font_face", "A\0b")]), None);

                let flat = revo_lib::obs::obs_data_has_user_value(settings, c"font_size".as_ptr());
                assert!(!flat, "{kind}");
                let mut read = HashMap::new();
                extract_source_params(settings, &mut read);
                revo_lib::obs::obs_data_release(settings);
                assert_eq!(read["font_size"], "72", "{kind}");
                assert_eq!(read["font_flags"], "1", "{kind}");
                assert_eq!(read["font_style"], "Bold", "{kind}");
            }
        }
    }

    #[test]
    fn editing_one_setting_keeps_the_nested_ones() {
        use crate::utils::obs_data::ObsData;
        let saved = serde_json::json!({
            "look": {"face": {"size": 3}}, "steps": [{"at": 1, "to": 2}],
            "playlist": [{"value": "/a", "hidden": true}, {"value": "/b"}], "speed": 1
        });
        let settings = ObsData::from_json(&saved.to_string()).unwrap();
        let lists = std::collections::HashSet::from(["playlist".to_string()]);
        let mut shown = HashMap::new();
        extract_source_params(settings.as_ptr(), &mut shown);
        shown.insert("speed".into(), "5".into());
        shown.insert("look".into(), "flat".into());
        apply_source_params(settings.as_ptr(), "some_plugin", &shown, Some(&lists));
        let mut expected = saved;
        expected["speed"] = 5.into();
        assert_eq!(settings.to_value().unwrap(), expected);

        shown.insert("playlist".into(), "/b".into());
        apply_source_params(settings.as_ptr(), "some_plugin", &shown, Some(&lists));
        expected["playlist"] = serde_json::json!([{"value": "/b"}]);
        assert_eq!(settings.to_value().unwrap(), expected);
    }

    #[test]
    fn a_browser_keeps_all_its_settings() {
        use crate::utils::obs_data::ObsData;
        let settings = ObsData::from_json(r#"{"css": ""}"#).unwrap();
        let edited = params(&[
            ("url", "https://example.com"),
            ("width", "1920"),
            ("css", "a {\n}"),
            ("reroute_audio", "true"),
            ("webpage_control_level", "3"),
        ]);
        apply_source_params(settings.as_ptr(), "browser_source", &edited, None);
        assert_eq!(
            settings.to_value().unwrap(),
            serde_json::json!({
                "url": "https://example.com", "width": 1920, "css": "a {\n}",
                "reroute_audio": true, "webpage_control_level": 3,
            })
        );
    }

    #[test]
    fn placement_is_no_setting() {
        let all = params(&[("pos_x", "1"), ("crop_left", "2"), ("crop_mode", "3")]);
        assert_eq!(super::setting_params(&all), params(&[("crop_mode", "3")]));
    }

    #[test]
    fn a_plain_font_size_setting_stays_plain() {
        // SAFETY: as above.
        unsafe {
            let settings = revo_lib::obs::obs_data_create();
            let size = params(&[("font_size", "18")]);
            apply_source_params(settings, "some_plugin_clock", &size, None);
            let flat = revo_lib::obs::obs_data_get_int(settings, c"font_size".as_ptr());
            revo_lib::obs::obs_data_release(settings);
            assert_eq!(flat, 18);
        }
    }
}
