pub mod mock;

#[cfg(feature = "obs-backend")]
pub mod engine;
pub mod hotkeys;
pub mod instance;
pub mod monitors;
#[cfg(feature = "obs-backend")]
pub mod obs;
pub mod tray;

use revo_core::service::BackendService;

#[cfg(feature = "obs-backend")]
pub use engine::EngineClient;
pub use mock::MockBackendRuntime;
#[cfg(feature = "obs-backend")]
pub use obs::{
    capture_preview_frame, capture_scene_frame, interact_close_session, interact_dispatch_key,
    interact_dispatch_mouse, interact_frame, interact_navigate, interact_reapply, interact_state,
    open_interaction_session,
};
pub use revo_core::service::{BackendCommand, BackendError, BackendRuntime, BackendSnapshot};

/// Wraps one raw BGRA frame, the order [`gpui::RenderImage`] uses, without
/// touching its pixels. Frames whose dimensions disagree with their payload are
/// rejected rather than uploaded as garbage.
pub fn preview_frame_image(
    frame: revo_core::ipc::PreviewFrame,
) -> Option<std::sync::Arc<gpui::RenderImage>> {
    // `RgbaImage` only names the container; GPUI reads the bytes as BGRA.
    let buffer = image::RgbaImage::from_raw(frame.width, frame.height, frame.pixels)?;
    Some(std::sync::Arc::new(gpui::RenderImage::new(vec![
        image::Frame::new(buffer),
    ])))
}

/// Drops a picture that is already shown: drawing the window again for it is
/// work for nothing.
pub fn unless_shown(
    image: std::sync::Arc<gpui::RenderImage>,
    shown: Option<&std::sync::Arc<gpui::RenderImage>>,
) -> Option<std::sync::Arc<gpui::RenderImage>> {
    let same = shown.is_some_and(|shown| {
        image.size(0) == shown.size(0) && image.as_bytes(0) == shown.as_bytes(0)
    });
    (!same).then_some(image)
}

#[cfg(test)]
#[test]
fn a_picture_is_shown_once() {
    let image = |shade, width| {
        preview_frame_image(revo_core::ipc::PreviewFrame::new(
            width,
            2 / width,
            vec![shade; 8],
        ))
        .unwrap()
    };
    assert!(unless_shown(image(1, 1), None).is_some());
    assert!(unless_shown(image(1, 1), Some(&image(1, 1))).is_none());
    assert!(unless_shown(image(2, 1), Some(&image(1, 1))).is_some());
    assert!(unless_shown(image(1, 2), Some(&image(1, 1))).is_some());
}

/// Time between preview frames, in milliseconds. `software` means there is no
/// usable GPU: every redraw then costs the CPU the whole window, so the picture
/// is shown less often (at most ten times a second, unless the quality is
/// "high"), and hardly at all behind a dialog that covers it.
pub fn preview_interval_ms(quality: Option<&str>, software: bool, covered: bool) -> u32 {
    let interval = match quality {
        Some("very_low") => 150,
        Some("low") => 100,
        Some("high") => 33,
        _ => 66,
    };
    match (software, covered) {
        (true, true) => 1000,
        // "High" is asked for on purpose, and moving pictures such as a camera
        // or scrolling text are unwatchable at five frames a second.
        (true, false) if quality == Some("high") => interval,
        (true, false) => interval.max(100),
        (false, true) => interval.max(100),
        (false, false) => interval,
    }
}

#[cfg(test)]
#[test]
fn rendering_on_the_cpu_shows_fewer_frames() {
    assert_eq!(preview_interval_ms(Some("high"), false, false), 33);
    assert_eq!(preview_interval_ms(Some("high"), true, false), 33);
    assert_eq!(preview_interval_ms(None, true, false), 100);
    assert_eq!(preview_interval_ms(Some("very_low"), true, false), 150);
    assert_eq!(preview_interval_ms(Some("high"), true, true), 1000);
    assert_eq!(preview_interval_ms(None, false, true), 100);
}

/// Pixels to request for a preview shown in a `width` x `height` box (logical
/// pixels) at the configured quality. Rounded up to a multiple of 16 so dragging
/// a splitter does not reallocate render targets on every pixel.
pub fn preview_request_size(
    (width, height): (f32, f32),
    scale: f32,
    quality: Option<&str>,
) -> (u32, u32) {
    let (max_width, max_height) = match quality {
        Some("very_low") => (640, 360),
        Some("low") => (854, 480),
        Some("high") => (3840, 2160),
        _ => (1280, 720),
    };
    let pixels = |logical: f32, limit: u32| {
        let wanted = (logical * scale).ceil().clamp(16.0, 8192.0) as u32;
        (wanted.div_ceil(16) * 16).min(limit)
    };
    (pixels(width, max_width), pixels(height, max_height))
}

/// One forwarded mouse interaction for a browser source, mirroring the
/// Svelte `obs_interact_mouse` invoke payload fields exactly.
#[derive(Clone, Debug, PartialEq)]
pub struct InteractMousePayload {
    pub source_id: String,
    /// CDP mouse-event kind: `mousePressed`, `mouseReleased`,
    /// `mouseMoved`, or `mouseWheel`.
    pub kind: &'static str,
    pub x: f64,
    pub y: f64,
    /// CDP button label: `left`, `middle`, `right`, or `none`.
    pub button: &'static str,
    pub buttons: i64,
    pub click_count: i64,
    pub delta_x: f64,
    pub delta_y: f64,
}

/// One forwarded key interaction for a browser source, mirroring the
/// Svelte `obs_interact_key` invoke payload fields exactly.
#[derive(Clone, Debug, PartialEq)]
pub struct InteractKeyPayload {
    pub source_id: String,
    pub kind: &'static str,
    pub key: String,
    pub code: String,
    pub key_code: i64,
    pub text: String,
}

/// Deep enough that bursts of slider edits do not displace a start or stop.
#[cfg(feature = "obs-backend")]
const OBS_QUEUE_CAPACITY: usize = 128;

/// Single backend handle for the GPUI application so `app.rs` can hold one
/// type regardless of which runtime is linked in. The `Obs` variant only
/// exists with the `obs-backend` feature and hosts no libobs code in this
/// process — the runtime runs in the separate `revo-engine` process and is
/// reached through [`EngineClient`].
#[derive(Clone)]
#[cfg(feature = "obs-backend")]
pub enum AnyBackend {
    Mock(BackendService<MockBackendRuntime>),
    Obs(BackendService<EngineClient>),
}

#[derive(Clone)]
#[cfg(not(feature = "obs-backend"))]
pub enum AnyBackend {
    Mock(BackendService<MockBackendRuntime>),
}

impl AnyBackend {
    pub fn mock() -> Self {
        Self::Mock(
            BackendService::new(32, MockBackendRuntime::default)
                .expect("failed to start mock backend service"),
        )
    }

    #[cfg(feature = "obs-backend")]
    pub fn obs() -> Self {
        // The engine is spawned by the first request, on the backend worker
        // thread; failures are that request's error.
        Self::Obs(
            BackendService::new(OBS_QUEUE_CAPACITY, move || EngineClient::new())
                .expect("failed to start engine backend service"),
        )
    }

    #[cfg(feature = "obs-backend")]
    pub fn is_obs(&self) -> bool {
        matches!(self, Self::Obs(_))
    }

    pub fn try_dispatch(&self, command: BackendCommand) -> Result<(), BackendError> {
        match self {
            Self::Mock(service) => service.try_dispatch(command),
            #[cfg(feature = "obs-backend")]
            Self::Obs(service) => service.try_dispatch(command),
        }
    }

    /// Failures of dispatched commands since the last call.
    pub fn take_dispatch_errors(&self) -> Vec<revo_core::service::DispatchError> {
        match self {
            Self::Mock(service) => service.take_dispatch_errors(),
            #[cfg(feature = "obs-backend")]
            Self::Obs(service) => service.take_dispatch_errors(),
        }
    }

    pub fn execute(&self, command: BackendCommand) -> Result<(), BackendError> {
        match self {
            Self::Mock(service) => service.execute(command),
            #[cfg(feature = "obs-backend")]
            Self::Obs(service) => service.execute(command),
        }
    }

    pub fn snapshot(&self) -> Result<BackendSnapshot, BackendError> {
        match self {
            Self::Mock(service) => service.snapshot(),
            #[cfg(feature = "obs-backend")]
            Self::Obs(service) => service.snapshot(),
        }
    }

    pub fn shutdown(&self) -> Result<(), BackendError> {
        match self {
            Self::Mock(service) => service.shutdown(),
            #[cfg(feature = "obs-backend")]
            Self::Obs(service) => service.shutdown(),
        }
    }

    /// Blocking call site for tests and background threads only; the runtime
    /// type is bound by the caller's closure signature.
    #[cfg(not(feature = "obs-backend"))]
    pub fn call<T, F>(&self, operation: F) -> Result<T, BackendError>
    where
        T: Send + 'static,
        F: FnOnce(&mut MockBackendRuntime) -> Result<T, BackendError> + Send + 'static,
    {
        match self {
            Self::Mock(service) => service.call(operation),
        }
    }

    #[cfg(feature = "obs-backend")]
    pub fn call_obs<T, F>(&self, operation: F) -> Result<T, BackendError>
    where
        T: Send + 'static,
        F: FnOnce(&mut EngineClient) -> Result<T, BackendError> + Send + 'static,
    {
        match self {
            Self::Mock(_) => Err(BackendError::Runtime(
                "obs runtime call requires the obs backend".into(),
            )),
            Self::Obs(service) => service.call(operation),
        }
    }
}

/// Fetches one source's filter list on whichever backend is available;
/// empty for mock builds, `None` when the engine could not read it (which is
/// not the same as having no filters: saving an empty list removes them all).
pub fn fetch_source_filters(
    backend: &AnyBackend,
    id: &str,
) -> Option<Vec<revo_core::models::SourceFilterItem>> {
    #[cfg(feature = "obs-backend")]
    if let AnyBackend::Obs(service) = backend {
        return crate::services::obs::source_filters(service, id).ok();
    }
    #[cfg(not(feature = "obs-backend"))]
    {
        let _ = (backend, id);
    }
    Some(Vec::new())
}

/// Describes scenes, or sources of the current one, for a template. Callers
/// should background this.
pub fn template_export(
    backend: &AnyBackend,
    scenes: Vec<String>,
    sources: Vec<String>,
) -> Result<revo_core::template::Template, BackendError> {
    #[cfg(feature = "obs-backend")]
    if let AnyBackend::Obs(service) = backend {
        return service
            .call(move |client: &mut EngineClient| client.template_export(scenes, sources));
    }
    let _ = (backend, scenes, sources);
    Err(BackendError::Runtime("this needs the engine".into()))
}

/// Which types exist, and where the files of templates belong. Callers should
/// background this.
pub fn template_check(
    backend: &AnyBackend,
    types: Vec<String>,
) -> Result<(Vec<bool>, String), BackendError> {
    #[cfg(feature = "obs-backend")]
    if let AnyBackend::Obs(service) = backend {
        return service.call(move |client: &mut EngineClient| client.template_check(types));
    }
    let _ = (backend, types);
    Err(BackendError::Runtime("this needs the engine".into()))
}

/// Sources of one type that exist already; none for mock builds. Callers
/// should background this.
pub fn fetch_existing_sources(
    backend: &AnyBackend,
    source_type: &str,
) -> Vec<revo_core::models::ReusableSourceInfo> {
    #[cfg(feature = "obs-backend")]
    if let AnyBackend::Obs(service) = backend {
        let source_type = source_type.to_owned();
        return service
            .call(move |client: &mut EngineClient| client.existing_sources(&source_type))
            .unwrap_or_default();
    }
    let _ = (backend, source_type);
    Vec::new()
}

/// Fetches one source's full settings on whichever backend is available;
/// the mock runtime serves typed defaults per source type so the native
/// editor renders the same typeable fields as engine builds. Runs on the
/// calling context — callers should background this.
pub fn fetch_source_settings(
    backend: &AnyBackend,
    id: &str,
) -> Option<revo_core::models::SourceSettingsData> {
    draft_source_settings(backend, id, Default::default())
}

/// The settings the source would have with these values, which it does not get.
pub fn draft_source_settings(
    backend: &AnyBackend,
    id: &str,
    draft: std::collections::HashMap<String, String>,
) -> Option<revo_core::models::SourceSettingsData> {
    match backend {
        #[cfg(feature = "obs-backend")]
        AnyBackend::Obs(service) => crate::services::obs::source_settings(service, id, draft).ok(),
        AnyBackend::Mock(service) => {
            let id = id.to_owned();
            service
                .call(move |runtime| runtime.draft_settings(&id, &draft))
                .ok()
                .flatten()
        }
    }
}

/// Fetches one filter's full settings (typed property specs) on whichever
/// backend is available; `None` for mock builds and when the engine cannot
/// resolve the filter (or build defaults for its kind). Runs on the calling
/// context — callers should background this.
pub fn fetch_filter_settings(
    backend: &AnyBackend,
    source_id: &str,
    filter_name: &str,
    kind: &str,
    draft: std::collections::HashMap<String, String>,
) -> Option<revo_core::models::SourceSettingsData> {
    #[cfg(feature = "obs-backend")]
    if let AnyBackend::Obs(service) = backend {
        return crate::services::obs::filter_settings(service, source_id, filter_name, kind, draft)
            .ok()
            .flatten();
    }
    #[cfg(not(feature = "obs-backend"))]
    {
        let _ = (backend, source_id, filter_name, kind, draft);
    }
    None
}

/// Static fallback font list for mock builds (no engine to run `fc-list`);
/// real builds enumerate the host through the engine instead.
pub const MOCK_SYSTEM_FONTS: [&str; 14] = [
    "Arial",
    "Courier New",
    "DejaVu Sans",
    "DejaVu Sans Mono",
    "DejaVu Serif",
    "FreeSans",
    "Helvetica",
    "Liberation Mono",
    "Liberation Sans",
    "Liberation Serif",
    "Noto Sans",
    "Space Grotesk",
    "Times New Roman",
    "Verdana",
];

/// Fetches the system font family list on whichever backend is available;
/// the static [`MOCK_SYSTEM_FONTS`] list for mock builds. Runs on the
/// calling context — callers should background this.
pub fn fetch_system_fonts(backend: &AnyBackend) -> Vec<String> {
    #[cfg(feature = "obs-backend")]
    if let AnyBackend::Obs(service) = backend {
        return crate::services::obs::system_fonts(service)
            .map(|items| {
                let mut labels: Vec<String> = items.into_iter().map(|item| item.label).collect();
                labels.sort_by(|a, b| a.to_lowercase().cmp(&b.to_lowercase()));
                labels.dedup();
                labels
            })
            .unwrap_or_default();
    }
    #[cfg(not(feature = "obs-backend"))]
    {
        let _ = backend;
    }
    MOCK_SYSTEM_FONTS
        .iter()
        .map(|font| (*font).to_string())
        .collect()
}

/// Settings keys a "Select device" pick writes for one source type (Svelte
/// `quickDeviceParamKeysFor` parity). The first key is the primary one the
/// picker prefills and displays.
pub fn device_param_keys(source_type: &str) -> &'static [&'static str] {
    let t = source_type.to_ascii_lowercase();
    if t.contains("window") || t.contains("xcomposite") {
        &["window", "capture_window"]
    } else if t.contains("xshm")
        || t.contains("display")
        || t.contains("screen")
        || t.contains("monitor_capture")
    {
        &["device"]
    } else if t.contains("pulse")
        || t.contains("wasapi")
        || t.contains("coreaudio")
        || t.contains("audio_input")
        || t.contains("audio_output")
        || t.contains("audio_capture")
        || t.contains("audio_line")
    {
        &["device", "device_id"]
    } else {
        &["device_id", "device"]
    }
}

/// Enumerates selectable devices for one capture source: the backend device
/// catalog first (engine-side pulse/video/window listers, static mock lists
/// for mock builds), falling back to the source's own OBS property options
/// when the catalog is empty (Svelte `obs_get_source_settings` parity).
/// Runs on the calling context — callers should background this.
pub fn fetch_source_devices(
    backend: &AnyBackend,
    source_type: &str,
    id: &str,
) -> Vec<(String, String)> {
    let items: Vec<revo_core::models::SourceTypeItem> = {
        #[cfg(feature = "obs-backend")]
        if let AnyBackend::Obs(service) = backend {
            crate::services::obs::source_devices(service, source_type).unwrap_or_default()
        } else if let AnyBackend::Mock(service) = backend {
            let st = source_type.to_owned();
            service
                .call(move |runtime| runtime.source_devices(&st))
                .unwrap_or_default()
        } else {
            Vec::new()
        }
        #[cfg(not(feature = "obs-backend"))]
        {
            let st = source_type.to_owned();
            let AnyBackend::Mock(service) = backend;
            service
                .call(move |runtime| runtime.source_devices(&st))
                .unwrap_or_default()
        }
    };
    if !items.is_empty() {
        return items
            .into_iter()
            .map(|item| (item.id, item.label))
            .collect();
    }
    // Property-list fallback: a select-typed source property whose key looks
    // like a device chooser and carries options.
    fetch_source_settings(backend, id)
        .map(|data| {
            data.source_properties
                .iter()
                .find(|spec| {
                    let key = spec.key.to_ascii_lowercase();
                    !spec.options.is_empty()
                        && (key.contains("device")
                            || key.contains("window")
                            || key.contains("input")
                            || key.contains("output")
                            || key.contains("display")
                            || key.contains("screen"))
                })
                .map(|spec| {
                    spec.options
                        .iter()
                        .map(|option| (option.value.clone(), option.label.clone()))
                        .collect()
                })
                .unwrap_or_default()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_requests_follow_the_display_and_the_quality_limit() {
        assert_eq!(preview_request_size((600., 337.), 1., None), (608, 352));
        assert_eq!(preview_request_size((600., 337.), 2., None), (1200, 688));
        assert_eq!(preview_request_size((1920., 1080.), 1., None), (1280, 720));
        assert_eq!(
            preview_request_size((1920., 1080.), 1., Some("very_low")),
            (640, 360)
        );
        assert_eq!(
            preview_request_size((1920., 1080.), 2., Some("high")),
            (3840, 2160)
        );
        assert_eq!(preview_request_size((0., 0.), 1., None), (16, 16));
    }

    #[test]
    fn device_param_keys_mirror_the_svelte_source_type_mapping() {
        assert_eq!(
            device_param_keys("v4l2_input"),
            &["device_id", "device"],
            "video capture prefers device_id"
        );
        assert_eq!(
            device_param_keys("pulse_input_capture"),
            &["device", "device_id"],
            "audio devices prefer the pulse device name"
        );
        assert_eq!(
            device_param_keys("xcomposite_input"),
            &["window", "capture_window"]
        );
        assert_eq!(device_param_keys("monitor_capture"), &["device"]);
    }
}
