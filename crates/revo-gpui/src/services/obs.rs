//! GPUI-side helpers for the real libobs backend, gated behind the
//! `obs-backend` feature so default builds (and `scripts/core/verify.sh`)
//! stay green without libobs/openssl host packages.
//!
//! The libobs runtime lives in the separate `revo-engine` process
//! (`revo_backend::engine` server + `revo_lib` bindings); this module keeps
//! only the typed call helpers the workspace and auxiliary windows use,
//! routing each one through [`crate::services::EngineClient`] on the
//! backend worker thread.

use revo_core::ipc::{DebugLogEntry, PreviewFrame};
use revo_core::service::{BackendError, BackendService};

use crate::services::engine::PagePicture;
pub use crate::services::engine::{EngineClient, EngineEvents};

/// Collects what the engine reported on its own and lets a crashed one be
/// restarted.
pub fn poll_engine(backend: &super::AnyBackend) -> Result<EngineEvents, BackendError> {
    match backend {
        super::AnyBackend::Obs(service) => service.call(|client: &mut EngineClient| client.poll()),
        super::AnyBackend::Mock(_) => Ok(EngineEvents::default()),
    }
}

/// Runs a call that may take long on the calling background thread instead of
/// the service worker, which has to stay free for stopping outputs.
fn detached<T>(
    service: &BackendService<EngineClient>,
    operation: impl FnOnce(&mut EngineClient) -> Result<T, BackendError>,
) -> Result<T, BackendError> {
    let mut client = service.call(|client: &mut EngineClient| Ok(client.clone()))?;
    operation(&mut client)
}

/// Newest scene frame for the workspace preview, as raw RGBA no larger than
/// `max_size`. Runs through [`revo_core::service::BackendService::call`] on the
/// backend worker thread: the engine round-trip never blocks the GPUI
/// foreground executor.
pub fn capture_scene_frame(
    backend: &super::AnyBackend,
    max_size: (u32, u32),
    interval_ms: u32,
) -> Result<PreviewFrame, BackendError> {
    match backend {
        super::AnyBackend::Obs(service) => service.call(move |client: &mut EngineClient| {
            client.capture_scene_frame(max_size, interval_ms)
        }),
        super::AnyBackend::Mock(_) => Err(mock_has_no_frames()),
    }
}

/// Captures one source or scene on request; `None` captures the scene output
/// independently of the workspace preview (auxiliary window).
pub fn capture_preview_frame(
    backend: &super::AnyBackend,
    source_id: Option<&str>,
    max_size: (u32, u32),
) -> Result<PreviewFrame, BackendError> {
    let source_id = source_id.map(str::to_owned);
    match backend {
        super::AnyBackend::Obs(service) => service.call(move |client: &mut EngineClient| {
            client.capture_preview_frame(source_id.as_deref(), max_size)
        }),
        super::AnyBackend::Mock(_) => Err(mock_has_no_frames()),
    }
}

fn mock_has_no_frames() -> BackendError {
    BackendError::Runtime("preview capture requires the obs backend".into())
}

/// Fetches the engine process's libobs debug-log history over IPC so the
/// debug console shows revo-lib entries (the registry lives in the engine,
/// not in the UI process). Runs on the backend worker thread.
pub fn debug_log_history(
    service: &BackendService<EngineClient>,
) -> Result<Vec<DebugLogEntry>, BackendError> {
    service.call(|client: &mut EngineClient| client.debug_log_history())
}

/// Fetches one source's full settings over IPC (params + typed property
/// specs) for the source editor and the undo history of settings edits.
/// Runs on the backend worker thread.
pub fn source_settings(
    service: &BackendService<EngineClient>,
    id: &str,
    draft: std::collections::HashMap<String, String>,
) -> Result<revo_core::models::SourceSettingsData, BackendError> {
    let id = id.to_owned();
    service.call(move |client: &mut EngineClient| client.source_settings(&id, draft))
}

/// Clears the engine process's libobs debug-log registry over IPC.
/// Fetches one source's filter list over IPC for the editor's Filters tab.
pub fn source_filters(
    service: &BackendService<EngineClient>,
    id: &str,
) -> Result<Vec<revo_core::models::SourceFilterItem>, BackendError> {
    let id = id.to_owned();
    service.call(move |client: &mut EngineClient| client.source_filters(&id))
}

/// Fetches one filter's full settings over IPC (typed property specs from
/// the filter's libobs property API) for the editor's per-filter settings.
/// Runs on the backend worker thread.
pub fn filter_settings(
    service: &BackendService<EngineClient>,
    source_id: &str,
    filter_name: &str,
    kind: &str,
    draft: std::collections::HashMap<String, String>,
) -> Result<Option<revo_core::models::SourceSettingsData>, BackendError> {
    let (source_id, filter_name, kind) = (
        source_id.to_owned(),
        filter_name.to_owned(),
        kind.to_owned(),
    );
    service.call(move |client: &mut EngineClient| {
        client.filter_settings(&source_id, &filter_name, &kind, draft)
    })
}

/// The stored stream key, for the settings editor only.
pub fn stream_key(service: &BackendService<EngineClient>) -> Result<String, BackendError> {
    detached(service, |client| client.stream_key())
}

/// Enumerates the engine's system font families over IPC (engine-side
/// `fc-list`). Runs on the backend worker thread.
pub fn system_fonts(
    service: &BackendService<EngineClient>,
) -> Result<Vec<revo_core::models::SourceTypeItem>, BackendError> {
    detached(service, |client| client.system_fonts())
}

/// Enumerates the engine's device catalog for one source type over IPC
/// (engine-side pulse/video/window listers). Runs on the backend worker
/// thread.
pub fn source_devices(
    service: &BackendService<EngineClient>,
    source_type: &str,
) -> Result<Vec<revo_core::models::SourceTypeItem>, BackendError> {
    let source_type = source_type.to_owned();
    detached(service, move |client| client.source_devices(&source_type))
}

pub fn clear_debug_logs(service: &BackendService<EngineClient>) -> Result<(), BackendError> {
    service.call(|client: &mut EngineClient| client.debug_log_clear())
}

/// Decodes a `data:image/png;base64,...` reply into a GPU-ready image. Runs on
/// a background thread. Interaction frames stay PNG: they come from a CDP
/// screencast, not from libobs, and are not on the preview path.
fn decode_png_data_uri(data_uri: &str) -> Option<std::sync::Arc<gpui::RenderImage>> {
    use base64::Engine as _;
    const PREFIX: &str = "data:image/png;base64,";
    let payload = data_uri.strip_prefix(PREFIX)?;
    let png = base64::engine::general_purpose::STANDARD
        .decode(payload)
        .ok()?;
    let mut pixels = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
        .ok()?
        .into_rgba8();
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    super::preview_frame_image(PreviewFrame::new(
        pixels.width(),
        pixels.height(),
        pixels.into_raw(),
    ))
}

/// Resolves the browser source's interaction settings and opens a persistent
/// headless-Chromium CDP session for it (engine-side; this call blocks the
/// backend worker until the session is up).
pub fn open_interaction_session(
    backend: &super::AnyBackend,
    source_id: &str,
) -> Result<(), BackendError> {
    let source_id = source_id.to_owned();
    match backend {
        super::AnyBackend::Obs(service) => {
            detached(service, move |client| client.interact_open(&source_id))
        }
        super::AnyBackend::Mock(_) => Err(BackendError::Runtime(
            "interaction sessions require the obs backend".into(),
        )),
    }
}

/// Newest picture of the page the user is working in; `None` when it looks the
/// same as last time. Background threads only.
pub fn interact_frame(
    backend: &super::AnyBackend,
    source_id: &str,
) -> Result<Option<std::sync::Arc<gpui::RenderImage>>, BackendError> {
    let source_id = source_id.to_owned();
    match backend {
        super::AnyBackend::Obs(service) => {
            let picture = detached(service, move |client| client.interact_frame(&source_id))?;
            Ok(picture.and_then(|picture| match picture {
                PagePicture::Raw(frame) => super::preview_frame_image(frame),
                PagePicture::Png(uri) => decode_png_data_uri(&uri),
            }))
        }
        super::AnyBackend::Mock(_) => Err(BackendError::Runtime(
            "interaction frames require the obs backend".into(),
        )),
    }
}

/// Forwards one typed mouse interaction to the browser source's CDP session
/// with the Svelte `obs_interact_mouse` invoke payload fields.
pub fn interact_dispatch_mouse(
    backend: &super::AnyBackend,
    payload: super::InteractMousePayload,
) -> Result<(), BackendError> {
    match backend {
        super::AnyBackend::Obs(service) => detached(service, move |client| {
            client.interact_mouse(
                &payload.source_id,
                payload.kind,
                payload.x,
                payload.y,
                payload.button,
                payload.buttons,
                payload.click_count,
                payload.delta_x,
                payload.delta_y,
            )
        }),
        super::AnyBackend::Mock(_) => Err(BackendError::Runtime(
            "interaction input requires the obs backend".into(),
        )),
    }
}

/// Forwards one typed key interaction to the browser source's CDP session
/// with the Svelte `obs_interact_key` invoke payload fields.
pub fn interact_dispatch_key(
    backend: &super::AnyBackend,
    payload: super::InteractKeyPayload,
) -> Result<(), BackendError> {
    match backend {
        super::AnyBackend::Obs(service) => detached(service, move |client| {
            client.interact_key(
                &payload.source_id,
                payload.kind,
                &payload.key,
                &payload.code,
                payload.key_code,
                &payload.text,
            )
        }),
        super::AnyBackend::Mock(_) => Err(BackendError::Runtime(
            "interaction input requires the obs backend".into(),
        )),
    }
}

/// Re-runs the session's custom CSS/JS injection (Svelte
/// `obs_interact_reapply`).
pub fn interact_reapply(backend: &super::AnyBackend, source_id: &str) -> Result<(), BackendError> {
    let source_id = source_id.to_owned();
    match backend {
        super::AnyBackend::Obs(service) => {
            detached(service, move |client| client.interact_reapply(&source_id))
        }
        super::AnyBackend::Mock(_) => Err(BackendError::Runtime(
            "interaction sessions require the obs backend".into(),
        )),
    }
}

/// The pointer and the history of the page. Background threads only.
pub fn interact_state(
    backend: &super::AnyBackend,
    source_id: &str,
) -> Result<revo_core::ipc::PageState, BackendError> {
    let source_id = source_id.to_owned();
    match backend {
        super::AnyBackend::Obs(service) => {
            detached(service, move |client| client.interact_state(&source_id))
        }
        super::AnyBackend::Mock(_) => Ok(Default::default()),
    }
}

/// Goes one page back or forward. Background threads only.
pub fn interact_navigate(
    backend: &super::AnyBackend,
    source_id: &str,
    forward: bool,
) -> Result<(), BackendError> {
    let source_id = source_id.to_owned();
    match backend {
        super::AnyBackend::Obs(service) => detached(service, move |client| {
            client.interact_navigate(&source_id, forward)
        }),
        super::AnyBackend::Mock(_) => Ok(()),
    }
}

/// Closes the source's CDP session and its headless browser (Svelte
/// `obs_interact_close`). Fire-and-forget: errors cannot reach the UI once
/// the window is gone.
pub fn interact_close_session(backend: &super::AnyBackend, source_id: &str) {
    if let super::AnyBackend::Obs(service) = backend {
        let source_id = source_id.to_owned();
        let _ = detached(service, move |client| {
            client.interact_close(&source_id);
            Ok::<(), BackendError>(())
        });
    }
}
