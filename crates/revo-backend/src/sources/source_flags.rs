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

const MONITORING: &std::ffi::CStr = c"revo_monitoring";
const TRACKS: &std::ffi::CStr = c"revo_tracks";
/// Heard by the user, but neither recorded nor streamed.
const MONITOR_ONLY: i64 = 1;

/// How a source is monitored: 0 not at all, 1 only there, 2 there as well.
/// libobs 33 knows only on and off, so the choice is kept with the source.
///
/// # Safety
/// `source` must be alive.
pub unsafe fn monitoring(source: *mut revo_lib::obs::obs_source) -> i64 {
    private_int(source, MONITORING)
}

/// # Safety
/// `source` must be alive.
pub unsafe fn set_monitoring(source: *mut revo_lib::obs::obs_source, kind: i64) {
    let (before, tracks) = (monitoring(source), tracks(source));
    if before == kind {
        return;
    }
    set_private_int(source, MONITORING, kind);
    revo_lib::obs::obs_source_set_monitoring_type(source, kind as _);
    set_tracks(source, tracks);
}

/// The tracks chosen for a source, as bits.
///
/// # Safety
/// `source` must be alive.
pub unsafe fn tracks(source: *mut revo_lib::obs::obs_source) -> u32 {
    match monitoring(source) {
        MONITOR_ONLY => private_int(source, TRACKS) as u32,
        _ => revo_lib::obs::obs_source_get_audio_mixers(source),
    }
}

/// # Safety
/// `source` must be alive.
pub unsafe fn set_tracks(source: *mut revo_lib::obs::obs_source, tracks: u32) {
    set_private_int(source, TRACKS, i64::from(tracks));
    // On no track is how libobs 33 keeps a source out of the output.
    let heard = match monitoring(source) {
        MONITOR_ONLY => 0,
        _ => tracks,
    };
    revo_lib::obs::obs_source_set_audio_mixers(source, heard);
}

unsafe fn private_int(source: *mut revo_lib::obs::obs_source, key: &std::ffi::CStr) -> i64 {
    let data = revo_lib::obs::obs_source_get_private_settings(source);
    let value = revo_lib::obs::obs_data_get_int(data, key.as_ptr());
    revo_lib::obs::obs_data_release(data);
    value
}

unsafe fn set_private_int(
    source: *mut revo_lib::obs::obs_source,
    key: &std::ffi::CStr,
    value: i64,
) {
    let data = revo_lib::obs::obs_source_get_private_settings(source);
    revo_lib::obs::obs_data_set_int(data, key.as_ptr(), value);
    revo_lib::obs::obs_data_release(data);
}

/// Mixer and lock state as libobs has it.
pub struct SourceFlags {
    pub id: String,
    pub volume_percent: u32,
    pub muted: bool,
    pub volume_locked: bool,
    pub locked: bool,
    pub audio: revo_core::service::AudioOptions,
}

/// # Safety
/// `source` must be alive.
unsafe fn audio_options(
    source: *mut revo_lib::obs::obs_source,
) -> revo_core::service::AudioOptions {
    let mixers = tracks(source);
    let balance = revo_lib::obs::obs_source_get_balance_value(source);
    revo_core::service::AudioOptions {
        monitoring: monitoring(source) as u8,
        balance_pan: (balance * 200. - 100.).round() as i32,
        tracks: (1..=6)
            .filter(|track| mixers & (1 << (track - 1)) != 0)
            .collect(),
        sync_ms: (revo_lib::obs::obs_source_get_sync_offset(source) / 1_000_000) as i32,
    }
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
                    audio: audio_options(source),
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
