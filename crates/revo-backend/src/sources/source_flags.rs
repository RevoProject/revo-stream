//! Mixer and lock state, read from and written to libobs.

const VOLUME_LOCKED: &std::ffi::CStr = c"revo_volume_locked";

/// Whether the mixer protects this source's volume. Kept with the source, where
/// the collection can save it.
///
/// # Safety
/// `source` must be alive.
pub unsafe fn volume_locked(source: *mut revo_lib::obs::obs_source) -> bool {
    let data = revo_lib::obs::obs_source_get_private_settings(source);
    let locked = revo_lib::obs::obs_data_get_bool(data, VOLUME_LOCKED.as_ptr());
    revo_lib::obs::obs_data_release(data);
    locked
}

/// # Safety
/// `source` must be alive.
pub unsafe fn set_volume_locked(source: *mut revo_lib::obs::obs_source, locked: bool) {
    let data = revo_lib::obs::obs_source_get_private_settings(source);
    revo_lib::obs::obs_data_set_bool(data, VOLUME_LOCKED.as_ptr(), locked);
    revo_lib::obs::obs_data_release(data);
}

/// Mixer and lock state as libobs has it.
pub struct SourceFlags {
    pub id: String,
    pub volume_percent: u32,
    pub muted: bool,
    pub volume_locked: bool,
    pub locked: bool,
}

pub fn source_flags(
    runtime: &crate::ObsRuntime,
    sources: &[crate::SourceInfo],
) -> Vec<SourceFlags> {
    let Ok(scene) = crate::current_scene(runtime) else {
        return Vec::new();
    };
    sources
        .iter()
        .filter_map(|info| {
            let item = crate::resolve_scene_item(scene, &info.id).filter(|i| !i.is_null())?;
            // SAFETY: the item belongs to the current scene, which keeps it and
            // its source alive.
            unsafe {
                let source = revo_lib::obs::obs_sceneitem_get_source(item);
                if source.is_null() {
                    return None;
                }
                let volume = f64::from(revo_lib::obs::obs_source_get_volume(source)) * 100.0;
                Some(SourceFlags {
                    id: info.id.clone(),
                    volume_percent: revo_core::service::clamp_volume_percent(volume),
                    muted: revo_lib::obs::obs_source_muted(source),
                    volume_locked: volume_locked(source),
                    locked: revo_lib::obs::obs_sceneitem_locked(item),
                })
            }
        })
        .collect()
}

/// Runs `change` on one item of the current scene.
pub fn with_scene_item<T>(
    runtime: &crate::ObsRuntime,
    id: &str,
    change: impl FnOnce(*mut revo_lib::obs::obs_scene_item, *mut revo_lib::obs::obs_source) -> T,
) -> Result<T, String> {
    let item = crate::resolve_scene_item(crate::current_scene(runtime)?, id)
        .filter(|item| !item.is_null())
        .ok_or_else(|| format!("unknown source id: {id}"))?;
    // SAFETY: as in `source_flags`.
    let source = unsafe { revo_lib::obs::obs_sceneitem_get_source(item) };
    if source.is_null() {
        return Err(format!("source not available: {id}"));
    }
    Ok(change(item, source))
}
