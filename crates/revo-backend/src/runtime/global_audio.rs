//! Audio the whole session shares: the desktop and microphone devices from the
//! settings, captured independently of scenes, and the monitoring device.

use std::ffi::{CStr, CString};

use revo_core::models::AppSettings;

use crate::settings::output_config::text;

/// Output channel of each device, the ones OBS uses for them, and its setting.
const DEVICES: [(u32, &str, bool, &CStr); 2] = [
    (1, "audio_desktop_device", true, c"Desktop Audio"),
    (3, "audio_mic_device", false, c"Mic/Aux"),
];

/// Source type that captures speakers or microphones here.
fn source_type(desktop: bool) -> &'static CStr {
    match (std::env::consts::OS, desktop) {
        ("windows", true) => c"wasapi_output_capture",
        ("windows", false) => c"wasapi_input_capture",
        ("macos", true) => c"coreaudio_output_capture",
        ("macos", false) => c"coreaudio_input_capture",
        (_, true) => c"pulse_output_capture",
        (_, false) => c"pulse_input_capture",
    }
}

/// Device a setting names; none when it is off, which is also the default:
/// nothing is recorded that was not chosen.
fn device<'a>(settings: &'a AppSettings, key: &str) -> Option<&'a str> {
    text(settings, key).filter(|id| !id.eq_ignore_ascii_case("disabled"))
}

/// Brings the running session in line with the settings. Devices that did not
/// change keep capturing without a gap.
pub fn apply(runtime: &mut crate::ObsRuntime, settings: &AppSettings) {
    if !runtime.initialized {
        return;
    }
    for (channel, key, desktop, name) in DEVICES {
        let wanted = device(settings, key).map(str::to_owned);
        if runtime.global_audio.get(&channel) == wanted.as_ref() {
            continue;
        }
        let muted = !desktop && microphones_muted() == Some(true);
        // SAFETY: libobs is running; the channel holds its own reference.
        unsafe {
            let source = wanted.as_deref().map_or(std::ptr::null_mut(), |id| {
                create(source_type(desktop), name, id)
            });
            revo_lib::obs::obs_set_output_source(channel, source);
            if !source.is_null() {
                revo_lib::obs::obs_source_release(source);
            }
        }
        // Another microphone does not go live because the last one was muted.
        if muted {
            each_microphone(|source| {
                // SAFETY: the source is alive for this call.
                unsafe { revo_lib::obs::obs_source_set_muted(source, true) }
            });
        }
        match wanted {
            Some(id) => runtime.global_audio.insert(channel, id),
            None => runtime.global_audio.remove(&channel),
        };
    }
    let monitor = device(settings, "audio_monitor_device").unwrap_or("default");
    let name = CString::new(if monitor == "default" {
        "Default"
    } else {
        monitor
    });
    if let (Ok(name), Ok(id)) = (name, CString::new(monitor)) {
        // SAFETY: libobs copies both strings.
        unsafe { revo_lib::obs::obs_set_audio_monitoring_device(name.as_ptr(), id.as_ptr()) };
    }
}

unsafe fn create(kind: &CStr, name: &CStr, device: &str) -> *mut revo_lib::obs::obs_source {
    let Ok(device) = CString::new(device) else {
        return std::ptr::null_mut();
    };
    let settings = revo_lib::obs::obs_data_create();
    revo_lib::obs::obs_data_set_string(settings, c"device_id".as_ptr(), device.as_ptr());
    // Private, so it neither takes a name a scene source may want nor is saved
    // with the collection.
    let source = revo_lib::obs::obs_source_create_private(kind.as_ptr(), name.as_ptr(), settings);
    revo_lib::obs::obs_data_release(settings);
    source
}

/// Whether a source type records a microphone or another audio input.
fn is_microphone(kind: &str) -> bool {
    kind.contains("input_capture") && !kind.contains("video")
}

/// Runs `visit` for the microphone of the settings and those in any scene.
/// libobs has to be running.
fn each_microphone(mut visit: impl FnMut(*mut revo_lib::obs::obs_source)) {
    unsafe extern "C" fn collect(
        list: *mut std::os::raw::c_void,
        source: *mut revo_lib::obs::obs_source,
    ) -> bool {
        let id = revo_lib::obs::obs_source_get_unversioned_id(source);
        if !id.is_null() && is_microphone(&CStr::from_ptr(id).to_string_lossy()) {
            let source = revo_lib::obs::obs_source_get_ref(source);
            if !source.is_null() {
                (*list.cast::<Vec<*mut revo_lib::obs::obs_source>>()).push(source);
            }
        }
        true
    }
    let mut sources: Vec<*mut revo_lib::obs::obs_source> = Vec::new();
    // SAFETY: every collected source has a reference of its own until released.
    unsafe {
        revo_lib::obs::obs_enum_sources(Some(collect), &mut sources as *mut _ as *mut _);
        for (channel, _, desktop, _) in DEVICES {
            // Private sources are not in the list above.
            let source = match desktop {
                true => std::ptr::null_mut(),
                false => revo_lib::obs::obs_get_output_source(channel),
            };
            if !source.is_null() {
                sources.push(source);
            }
        }
        for source in sources {
            visit(source);
            revo_lib::obs::obs_source_release(source);
        }
    }
}

/// Whether every microphone is muted; `None` without one.
pub fn microphones_muted() -> Option<bool> {
    let mut muted = None;
    each_microphone(|source| {
        // SAFETY: the source is alive for this call.
        let this = unsafe { revo_lib::obs::obs_source_muted(source) };
        muted = Some(muted.unwrap_or(true) && this);
    });
    muted
}

pub fn mute_microphones(muted: bool) -> Result<String, String> {
    let mut count = 0;
    each_microphone(|source| {
        // SAFETY: the source is alive for this call.
        unsafe { revo_lib::obs::obs_source_set_muted(source, muted) };
        count += 1;
    });
    match count {
        0 => Err("there is no microphone; choose one in Settings > Audio".into()),
        _ => Ok(format!("microphones muted: {muted} ({count})")),
    }
}

/// Must run before OBS shuts down.
pub fn release(runtime: &mut crate::ObsRuntime) {
    for (channel, ..) in DEVICES {
        // SAFETY: libobs is running.
        unsafe { revo_lib::obs::obs_set_output_source(channel, std::ptr::null_mut()) };
    }
    runtime.global_audio.clear();
}

#[cfg(test)]
#[test]
fn nothing_is_captured_unless_chosen() {
    let settings = |value: &str| AppSettings {
        ui_profile: Some(serde_json::json!({ "audio_mic_device": value })),
        ..revo_core::settings::default_settings()
    };
    for off in ["", "  ", "disabled", "Disabled"] {
        assert_eq!(device(&settings(off), "audio_mic_device"), None);
    }
    assert_eq!(
        device(&settings("alsa_input.x"), "audio_mic_device"),
        Some("alsa_input.x")
    );
    assert_eq!(device(&settings("x"), "audio_desktop_device"), None);
}

#[cfg(test)]
#[test]
fn only_audio_inputs_are_microphones() {
    for kind in [
        "pulse_input_capture",
        "wasapi_input_capture",
        "alsa_input_capture",
    ] {
        assert!(is_microphone(kind), "{kind}");
    }
    for kind in [
        "pulse_output_capture",
        "v4l2_input",
        "xshm_input",
        "wasapi_process_output_capture",
    ] {
        assert!(!is_microphone(kind), "{kind}");
    }
}
