use std::sync::Arc;

use base64::Engine as _;

#[cfg(not(target_os = "windows"))]
unsafe fn reset_texrender(texrender: *mut revo_lib::obs::gs_texrender_t) {
    extern "C" {
        fn gs_texrender_reset(texrender: *mut revo_lib::obs::gs_texrender_t);
    }
    gs_texrender_reset(texrender);
}

#[cfg(target_os = "windows")]
unsafe fn reset_texrender(texrender: *mut revo_lib::obs::gs_texrender_t) {
    revo_lib::obs::gs_texrender_reset(texrender);
}

unsafe fn clear_current_render_target() {
    let transparent: revo_lib::obs::vec4 = std::mem::zeroed();
    revo_lib::obs::gs_clear(
        revo_lib::obs::GS_CLEAR_COLOR,
        &transparent as *const _,
        0.0,
        0,
    );
}

/// Hand-over file of the Graphic Planner, in the user's own data directory: a
/// fixed name in the temp directory could be planted by someone else.
pub fn planner_init_temp_path() -> Result<std::path::PathBuf, String> {
    let dir = crate::settings::core::runtime_data_dir()?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("failed to create planner dir: {e}"))?;
    Ok(dir.join("graphic_planner_init.json"))
}

/// Build the planner-init payload and stage it in the temp file. Runs before
/// the runtime lock is taken (mirrors the original command ordering).
pub fn build_planner_init(init: crate::PlannerInitInput) -> crate::PlannerInit {
    let planner_init = crate::PlannerInit {
        sources: init.sources,
        scene_resolution: init.scene_resolution,
        selected_source_id: init.selected_source_id,
        scene_name: init.scene_name,
    };

    if let Ok(path) = planner_init_temp_path() {
        if let Ok(raw) = serde_json::to_string_pretty(&planner_init) {
            let _ = crate::utils::atomic::write_private(path, raw);
        }
    }

    planner_init
}

pub fn set_graphic_planner_init(
    runtime: &mut crate::ObsRuntime,
    planner_init: crate::PlannerInit,
) -> Result<(), String> {
    runtime.planner_init = Some(planner_init);
    Ok(())
}

/// Freeze/unfreeze scene-level preview rendering (command body of
/// `obs_preview_set_freeze`; the command owns the runtime lock).
pub fn set_preview_freeze(
    runtime: &mut crate::ObsRuntime,
    freeze: bool,
    reason: Option<String>,
) -> Result<(), String> {
    runtime.preview_freeze = freeze;
    if freeze {
        runtime.preview_freeze_requests += 1;
        runtime.preview_freeze_since = Some(std::time::Instant::now());
        runtime.preview_freeze_reason = Some(
            reason
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| "unspecified".to_string()),
        );
    } else {
        runtime.preview_freeze_reason = None;
        runtime.preview_freeze_since = None;
    }
    Ok(())
}

pub fn get_graphic_planner_init(runtime: &crate::ObsRuntime) -> Result<crate::PlannerInit, String> {
    if let Some(init) = runtime.planner_init.clone() {
        return Ok(init);
    }

    if let Ok(path) = planner_init_temp_path() {
        if path.is_file() {
            if let Ok(raw) = std::fs::read_to_string(path) {
                if let Ok(parsed) = serde_json::from_str::<crate::PlannerInit>(&raw) {
                    return Ok(parsed);
                }
            }
        }
    }

    let scene_resolution = crate::live_scene_resolution().unwrap_or_else(|| {
        if runtime.scene_resolution.trim().is_empty() {
            "1920x1080".to_string()
        } else {
            runtime.scene_resolution.clone()
        }
    });
    Ok(crate::PlannerInit {
        sources: crate::collect_sources(runtime),
        scene_resolution,
        selected_source_id: None,
        scene_name: runtime.current_scene.clone(),
    })
}

pub fn get_current_scene_resolution(runtime: &crate::ObsRuntime) -> Result<String, String> {
    Ok(crate::live_scene_resolution().unwrap_or_else(|| {
        if runtime.scene_resolution.trim().is_empty() {
            "1920x1080".to_string()
        } else {
            runtime.scene_resolution.clone()
        }
    }))
}

pub fn get_source_size(
    runtime: &crate::ObsRuntime,
    source_id: String,
) -> Result<(u32, u32), String> {
    let scene = crate::current_scene(runtime)?;
    let item = crate::resolve_scene_item(scene, source_id.trim())
        .ok_or_else(|| format!("unknown source id: {source_id}"))?;
    unsafe {
        let source = revo_lib::obs::obs_sceneitem_get_source(item);
        if source.is_null() {
            return Err("source not available".to_string());
        }
        let width = revo_lib::obs::obs_source_get_width(source);
        let height = revo_lib::obs::obs_source_get_height(source);
        if width == 0 || height == 0 {
            return Err("source has no base size yet".to_string());
        }
        Ok((width.max(1), height.max(1)))
    }
}

/// Outcome of the lock-scoped capture phase of `take_screenshot`.
pub enum ScreenshotCapture {
    /// Serve a retained frame immediately (frozen preview or stale fallback).
    Serve(Arc<CapturedPreviewFrame>),
    /// Fresh capture: validate and publish outside the lock, then return.
    Fresh(CapturedScreenshot),
}

/// State carried from the lock-scoped capture phase to the publish phase.
pub struct CapturedScreenshot {
    pub frame: Arc<CapturedPreviewFrame>,
    pub capture_seq: u64,
    pub capture_generation: u64,
    pub capture_scene_output: bool,
}

/// Capture phase of `take_screenshot`: runs with the runtime lock held by
/// the command wrapper. `lock_wait_us` is the wrapper's measured lock wait,
/// recorded for scene-output requests as before the inversion.
pub fn capture_screenshot(
    runtime: &mut crate::ObsRuntime,
    width: Option<u32>,
    height: Option<u32>,
    source_id: Option<String>,
    lock_wait_us: u64,
) -> Result<ScreenshotCapture, String> {
    let capture_scene_output = source_id
        .as_ref()
        .map(|v| v.trim().is_empty())
        .unwrap_or(true);
    if capture_scene_output {
        crate::with_preview_stats(|stats| {
            stats.requests += 1;
            stats.lock_wait_us_max = stats.lock_wait_us_max.max(lock_wait_us);
        });
        crate::logging::trace::step("preview-loop", "request:enter");
    }

    // Preview freeze (Add Source workflow): serve the retained last good
    // frame without touching the graphics context, so source creation does
    // not contend with preview rendering. Only scene captures are frozen —
    // single-source screenshots (edit modal) keep rendering.
    if capture_scene_output && runtime.preview_freeze {
        if runtime.last_preview_frame_generation == runtime.scene_generation {
            if let Some(frame) = runtime.last_preview_frame.clone() {
                crate::with_preview_stats(|stats| stats.frozen_returns += 1);
                crate::logging::trace::step("preview-loop", "request:served-frozen");
                return Ok(ScreenshotCapture::Serve(frame));
            }
        }
    }

    // Kept alive until the capture is over.
    let existing = source_id
        .as_deref()
        .and_then(|id| id.strip_prefix(revo_core::ipc::EXISTING_SOURCE))
        .map(ExistingSource::find)
        .transpose()?;
    let render_source = if let Some(existing) = &existing {
        existing.0
    } else if let Some(raw_id) = source_id {
        let source_key = raw_id.trim().to_string();
        if source_key.is_empty() {
            program_source(runtime)?
        } else {
            // First try to resolve a scene with the requested name.
            if let Some(scene_state) = runtime.scenes.get(&source_key) {
                if scene_state.scene_source.is_null() {
                    return Err("scene source unavailable".to_string());
                }
                scene_state.scene_source
            } else {
                // Otherwise resolve it as an item in the current scene.
                let scene = crate::current_scene(runtime)?;
                let item = crate::resolve_scene_item(scene, source_key.as_str())
                    .ok_or_else(|| format!("unknown source id: {source_key}"))?;
                unsafe {
                    let source = revo_lib::obs::obs_sceneitem_get_source(item);
                    if source.is_null() {
                        return Err("source not available".to_string());
                    }
                    source
                }
            }
        }
    } else {
        program_source(runtime)?
    };
    ensure_preview_renderer(runtime, render_source)?;

    let (req_width, req_height) = if capture_scene_output {
        scene_output_size(runtime, width, height)
    } else {
        let requested = (
            width.unwrap_or(640).max(160).min(3840),
            height.unwrap_or(360).max(90).min(2160),
        );
        // A source fills its box as far as its own aspect ratio allows.
        match source_dimensions(render_source) {
            Some(base) => fit_box(base, requested),
            None => requested,
        }
    };
    let capture_seq = {
        runtime.preview_frame_seq = runtime.preview_frame_seq.wrapping_add(1);
        runtime.preview_frame_seq
    };
    let capture_generation = runtime.scene_generation;
    let capture_started = std::time::Instant::now();
    let captured = capture_view_pixels(runtime, req_width, req_height, render_source);
    let capture_us = capture_started.elapsed().as_micros() as u64;
    let captured = match captured {
        Ok(frame) => {
            crate::with_preview_stats(|stats| {
                stats.captures_ok += 1;
                stats.capture_us_max = stats.capture_us_max.max(capture_us);
                stats.last_error.clear();
            });
            crate::logging::trace::step("preview-loop", "request:captured");
            frame
        }
        Err(err) => {
            eprintln!("obs: preview render failed: {err}");
            runtime.last_preview_error_at = Some(std::time::Instant::now());
            crate::with_preview_stats(|stats| {
                stats.captures_err += 1;
                stats.capture_us_max = stats.capture_us_max.max(capture_us);
                stats.last_error = err.clone();
            });
            crate::logging::trace::step("preview-loop", "request:capture-failed");
            // Keep the last good frame instead of an error so the UI does not
            // flash or lose the preview on transient render failures.
            // The retained frame is the scene's: it must never stand in for a
            // single source.
            if capture_scene_output
                && runtime.last_preview_frame_generation == runtime.scene_generation
            {
                if let Some(frame) = runtime.last_preview_frame.clone() {
                    crate::with_preview_stats(|stats| stats.stale_returns += 1);
                    crate::logging::trace::step("preview-loop", "request:served-stale");
                    return Ok(ScreenshotCapture::Serve(frame));
                }
            }
            return Err(err);
        }
    };

    Ok(ScreenshotCapture::Fresh(CapturedScreenshot {
        frame: Arc::new(captured),
        capture_seq,
        capture_generation,
        capture_scene_output,
    }))
}

/// Whether one scene is turning into the next right now.
pub fn transitioning(runtime: &crate::ObsRuntime) -> bool {
    // SAFETY: the transition is alive while the runtime holds it.
    runtime.initialized
        && !runtime.transition_source.is_null()
        && unsafe { revo_lib::obs::obs_transition_is_active(runtime.transition_source) }
}

/// What viewers see: the transition while one runs, otherwise the scene.
fn program_source(runtime: &crate::ObsRuntime) -> Result<*mut revo_lib::obs::obs_source, String> {
    if transitioning(runtime) {
        return Ok(runtime.transition_source);
    }
    match crate::current_scene(runtime) {
        Ok(scene) if !scene.scene_source.is_null() => Ok(scene.scene_source),
        Ok(_) => Err("scene source unavailable".to_string()),
        Err(_) => Err("no active scene".to_string()),
    }
}

/// A source looked up by name, with the reference that lookup returns.
struct ExistingSource(*mut revo_lib::obs::obs_source);

impl ExistingSource {
    fn find(name: &str) -> Result<Self, String> {
        let name = std::ffi::CString::new(name).map_err(|_| "invalid source name".to_string())?;
        // SAFETY: the name outlives the call; the reference is released on drop.
        let source = unsafe { revo_lib::obs::obs_get_source_by_name(name.as_ptr()) };
        if source.is_null() {
            return Err("unknown source".into());
        }
        Ok(Self(source))
    }
}

impl Drop for ExistingSource {
    fn drop(&mut self) {
        // SAFETY: `find` took this reference.
        unsafe { revo_lib::obs::obs_source_release(self.0) };
    }
}

/// Size of a scene capture: the canvas scaled into the requested box.
fn scene_output_size(
    runtime: &crate::ObsRuntime,
    width: Option<u32>,
    height: Option<u32>,
) -> (u32, u32) {
    let live_resolution = crate::live_scene_resolution()
        .or_else(|| {
            if runtime.scene_resolution.trim().is_empty() {
                None
            } else {
                Some(runtime.scene_resolution.clone())
            }
        })
        .and_then(|raw| revo_core::planner::parse_resolution(&raw));

    let (canvas_w, canvas_h) = live_resolution.unwrap_or((640, 360));
    match (width, height) {
        // The frontend asks for its display box; render the canvas scaled
        // into that box while keeping the canvas aspect ratio, so the
        // frame never exceeds the requested preview size (and never
        // upscales past the real canvas resolution).
        (Some(w), Some(h)) => {
            let box_w = w.max(160).min(3840) as f32;
            let box_h = h.max(90).min(2160) as f32;
            let scale = (box_w / canvas_w as f32)
                .min(box_h / canvas_h as f32)
                .min(1.0);
            let out_w = ((canvas_w as f32 * scale).round() as u32)
                .max(160)
                .min(7680);
            let out_h = ((canvas_h as f32 * scale).round() as u32).max(90).min(4320);
            (out_w, out_h)
        }
        // No size requested: keep the previous full-canvas behavior.
        _ => (canvas_w.max(160).min(7680), canvas_h.max(90).min(4320)),
    }
}

/// Validation phase of `take_screenshot`: raw RGBA frames need no encoding, so
/// this only rejects malformed dimensions (a zero-sized texture) and records the
/// timing counters that used to measure PNG+base64 work. Runs with the runtime
/// lock released. Consumes nothing.
pub fn validate_screenshot(frame: &CapturedPreviewFrame) -> Result<(), String> {
    let validate_started = std::time::Instant::now();
    let result = frame.validate();
    let validate_us = validate_started.elapsed().as_micros() as u64;

    // Mirrors the encode counters the PNG path used to record, so the debug
    // preview stats keep the same meaning (validation failure = encode failure).
    crate::with_preview_stats(|stats| {
        stats.encode_us_max = stats.encode_us_max.max(validate_us);
        match &result {
            Ok(()) => {
                stats.encoded_ok += 1;
                stats.last_error.clear();
            }
            Err(error) => {
                stats.encoded_err += 1;
                stats.last_error = error.clone();
            }
        }
    });
    result
}

/// Publish phase of `take_screenshot`: runs with the runtime lock
/// re-acquired by the command wrapper. Retains the raw frame for the freeze and
/// stale-fallback paths. Returns whether the frame was invalidated by a scene
/// change (the command must then return an error).
pub fn publish_screenshot(
    runtime: &mut crate::ObsRuntime,
    capture_seq: u64,
    capture_generation: u64,
    capture_scene_output: bool,
    frame: Option<&Arc<CapturedPreviewFrame>>,
) -> bool {
    let mut generation_invalidated = false;
    if frame.is_none() {
        runtime.last_preview_error_at = Some(std::time::Instant::now());
    }
    if let Some(frame) = frame {
        if capture_scene_output && capture_generation != runtime.scene_generation {
            generation_invalidated = true;
            crate::with_preview_stats(|stats| stats.stale_discards += 1);
            crate::logging::trace::step("preview-loop", "request:generation-discarded");
        } else if !capture_scene_output {
            // Single-source captures are not the scene; freezing or falling
            // back to one would show the wrong picture.
        } else if capture_seq >= runtime.last_preview_frame_seq {
            runtime.last_preview_frame = Some(Arc::clone(frame));
            runtime.last_preview_frame_generation = capture_generation;
            runtime.last_preview_frame_at = Some(std::time::Instant::now());
            runtime.last_preview_frame_seq = capture_seq;
            crate::logging::trace::step("preview-loop", "request:stored");
        } else {
            crate::with_preview_stats(|stats| stats.stale_discards += 1);
            crate::logging::trace::step("preview-loop", "request:stale-discarded");
        }
    }
    generation_invalidated
}

/// Capture phase of `take_source_thumbnail`: runs with the runtime lock held
/// by the command wrapper; the frame is encoded after the lock is released.
pub fn capture_source_thumbnail(
    runtime: &mut crate::ObsRuntime,
    source_name: &str,
    width: Option<u32>,
    height: Option<u32>,
) -> Result<CapturedPreviewFrame, String> {
    if !runtime.initialized || runtime.preview_view.is_null() {
        return Err("OBS not initialized".to_string());
    }
    let name = std::ffi::CString::new(source_name.trim())
        .map_err(|_| "invalid source name".to_string())?;
    unsafe {
        let source = revo_lib::obs::obs_get_source_by_name(name.as_ptr());
        if source.is_null() {
            return Err(format!("existing source not found: {source_name}"));
        }
        if revo_lib::obs::obs_source_get_output_flags(source) & revo_lib::obs::OBS_SOURCE_VIDEO == 0
        {
            revo_lib::obs::obs_source_release(source);
            return Err("source has no video output".to_string());
        }
        let box_w = width.unwrap_or(320).clamp(160, 1280);
        let box_h = height.unwrap_or(180).clamp(90, 720);
        let base_w = revo_lib::obs::obs_source_get_width(source);
        let base_h = revo_lib::obs::obs_source_get_height(source);
        let (out_w, out_h) = if base_w > 0 && base_h > 0 {
            let scale = (box_w as f32 / base_w as f32)
                .min(box_h as f32 / base_h as f32)
                .min(1.0);
            (
                ((base_w as f32 * scale).round() as u32).max(1),
                ((base_h as f32 * scale).round() as u32).max(1),
            )
        } else {
            (box_w, box_h)
        };
        let captured = capture_view_pixels(runtime, out_w, out_h, source);
        revo_lib::obs::obs_source_release(source);
        captured
    }
}

fn rgba_pixels(bgra: &[u8]) -> Vec<u8> {
    let mut rgba = bgra.to_vec();
    for pixel in rgba.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    rgba
}

/// PNG-encode + base64 a captured frame into a data URI. Used by the legacy
/// Tauri adapter, whose commands return data URIs; the native UI consumes raw
/// RGBA. Pure function — no OBS state, no locks.
pub fn encode_screenshot(frame: &CapturedPreviewFrame) -> Result<String, String> {
    let CapturedPreviewFrame {
        width,
        height,
        pixels,
    } = frame;
    let image =
        image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(*width, *height, rgba_pixels(pixels))
            .ok_or_else(|| "failed to build image buffer".to_string())?;

    let mut png_bytes = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut png_bytes);
    image::ImageEncoder::write_image(
        encoder,
        image.as_raw(),
        *width,
        *height,
        image::ColorType::Rgba8.into(),
    )
    .map_err(|e| format!("failed to encode screenshot: {e}"))?;

    let b64 = base64::engine::general_purpose::STANDARD.encode(png_bytes);
    Ok(format!("data:image/png;base64,{b64}"))
}

/// Raw BGRA frame read back from the preview texrender. GPU-side work and the
/// pixel copy run while the runtime lock is held; validation and publishing
/// happen later, so no expensive work is done under the lock.
pub struct CapturedPreviewFrame {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

impl CapturedPreviewFrame {
    #[cfg(test)]
    pub fn new(width: u32, height: u32, pixels: Vec<u8>) -> Self {
        Self {
            width,
            height,
            pixels,
        }
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// Consume the frame into its raw parts (the wire encoder uses this).
    pub fn into_parts(self) -> (u32, u32, Vec<u8>) {
        (self.width, self.height, self.pixels)
    }

    /// Reject zero-sized or truncated frames, which have no representable
    /// texture.
    pub fn validate(&self) -> Result<(), String> {
        if self.width == 0 || self.height == 0 {
            return Err(format!(
                "captured frame has no pixels ({}x{})",
                self.width, self.height
            ));
        }
        let expected = self.width as usize * self.height as usize * 4;
        if self.pixels.len() != expected {
            return Err(format!(
                "captured frame payload is {} bytes, expected {expected}",
                self.pixels.len()
            ));
        }
        Ok(())
    }

    pub fn from_parts(width: u32, height: u32, pixels: Vec<u8>) -> Self {
        Self {
            width,
            height,
            pixels,
        }
    }
}

#[cfg(test)]
mod preview_tests {
    use base64::Engine as _;
    use image::GenericImageView;

    use super::{encode_screenshot, fit_box, publish_screenshot, CapturedPreviewFrame};

    #[test]
    fn encoded_preview_frame_is_a_png_data_uri() {
        // 2x2 solid red frame, in BGRA.
        let frame = CapturedPreviewFrame::from_parts(
            2,
            2,
            vec![
                0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255,
            ],
        );
        let uri = encode_screenshot(&frame).expect("encoding must succeed");
        assert!(uri.starts_with("data:image/png;base64,"));

        // The payload must decode back to the same pixels.
        let raw = base64::engine::general_purpose::STANDARD
            .decode(uri.trim_start_matches("data:image/png;base64,"))
            .expect("valid base64");
        let decoded =
            image::load_from_memory_with_format(&raw, image::ImageFormat::Png).expect("valid png");
        assert_eq!(decoded.dimensions(), (2, 2));
        assert_eq!(
            decoded.to_rgba8().into_raw(),
            vec![255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255]
        );
    }

    #[test]
    fn zero_sized_frame_fails_gracefully() {
        let frame = CapturedPreviewFrame::from_parts(0, 0, vec![]);
        assert!(frame.validate().is_err());
        assert!(encode_screenshot(&frame).is_err());
    }

    #[test]
    fn frame_payload_length_must_match_dimensions() {
        let frame = CapturedPreviewFrame::from_parts(2, 2, vec![0; 4]);
        assert!(frame.validate().is_err());
    }

    #[test]
    fn fitting_keeps_the_aspect_ratio_and_never_upscales() {
        assert_eq!(fit_box((1920, 1080), (640, 640)), (640, 360));
        assert_eq!(fit_box((7680, 4320), (1280, 720)), (1280, 720));
        assert_eq!(fit_box((320, 240), (1920, 1080)), (320, 240));
        assert_eq!(fit_box((1, 4000), (160, 90)), (1, 90));
    }

    #[test]
    fn single_source_captures_never_replace_the_retained_scene_frame() {
        let mut runtime = crate::ObsRuntime::default();
        let frame =
            |value| std::sync::Arc::new(CapturedPreviewFrame::from_parts(1, 1, vec![value; 4]));
        publish_screenshot(&mut runtime, 1, 0, true, Some(&frame(1)));
        publish_screenshot(&mut runtime, 2, 0, false, Some(&frame(2)));
        let retained = runtime.last_preview_frame.clone().unwrap();
        assert_eq!(retained.pixels(), &[1; 4]);
        publish_screenshot(&mut runtime, 3, 0, true, Some(&frame(3)));
        assert_eq!(runtime.last_preview_frame.unwrap().pixels(), &[3; 4]);
    }

    #[test]
    fn raw_frame_parts_round_trip() {
        let frame = CapturedPreviewFrame::from_parts(2, 1, vec![1, 2, 3, 4, 5, 6, 7, 8]);
        let (width, height, pixels) = frame.into_parts();
        assert_eq!((width, height), (2, 1));
        assert_eq!(pixels, vec![1, 2, 3, 4, 5, 6, 7, 8]);
    }
}

/// Destroy the preview texrender inside the graphics context and clear the
/// pointer. Safe to call when nothing is allocated. Must be called before
/// `obs_reset_video` — the reset frees graphics resources behind our back.
pub fn destroy_preview_renderer(runtime: &mut crate::ObsRuntime) {
    let stages = std::mem::take(&mut runtime.preview_stage);
    let texrender = std::mem::replace(&mut runtime.preview_texrender, std::ptr::null_mut());
    if texrender.is_null() && stages.iter().all(|stage| stage.surface.is_null()) {
        return;
    }
    // SAFETY: both kinds are owned by the runtime and no longer reachable.
    unsafe {
        revo_lib::obs::obs_enter_graphics();
        for stage in stages {
            if !stage.surface.is_null() {
                revo_lib::obs::gs_stagesurface_destroy(stage.surface);
            }
        }
        if !texrender.is_null() {
            revo_lib::obs::gs_texrender_destroy(texrender);
        }
        revo_lib::obs::obs_leave_graphics();
    }
}

pub fn ensure_preview_renderer(
    runtime: &mut crate::ObsRuntime,
    render_source: *mut revo_lib::obs::obs_source,
) -> Result<(), String> {
    if runtime.preview_view.is_null() {
        unsafe {
            runtime.preview_view = revo_lib::obs::obs_view_create();
        }
        if runtime.preview_view.is_null() {
            return Err("failed to create obs view".to_string());
        }
    }

    if runtime.preview_texrender.is_null() {
        unsafe {
            revo_lib::obs::obs_enter_graphics();
            runtime.preview_texrender = revo_lib::obs::gs_texrender_create(
                revo_lib::obs::gs_color_format_GS_BGRA,
                revo_lib::obs::gs_zstencil_format_GS_ZS_NONE,
            );
            revo_lib::obs::obs_leave_graphics();
        }
        if runtime.preview_texrender.is_null() {
            return Err("failed to create texrender".to_string());
        }
    }

    unsafe {
        revo_lib::obs::obs_view_set_source(runtime.preview_view, 0, render_source);
    }

    Ok(())
}

fn source_dimensions(source: *mut revo_lib::obs::obs_source) -> Option<(u32, u32)> {
    if source.is_null() {
        return None;
    }
    // SAFETY: callers pass a source they keep alive for the capture.
    let (width, height) = unsafe {
        (
            revo_lib::obs::obs_source_get_width(source),
            revo_lib::obs::obs_source_get_height(source),
        )
    };
    (width > 0 && height > 0).then_some((width, height))
}

/// Largest size with the aspect ratio of `base` inside `limit`, never upscaled.
fn fit_box(base: (u32, u32), limit: (u32, u32)) -> (u32, u32) {
    let scale = (limit.0 as f64 / base.0 as f64)
        .min(limit.1 as f64 / base.1 as f64)
        .min(1.0);
    (
        ((base.0 as f64 * scale).round() as u32).max(1),
        ((base.1 as f64 * scale).round() as u32).max(1),
    )
}

/// Staging surfaces are kept and reused. Pushed frames and one-shot requests
/// have one each, because a push waits between staging and reading.
#[derive(Clone, Copy)]
pub enum StageSlot {
    Push,
    OneShot,
}

#[derive(Clone, Copy)]
pub struct StageSurface {
    surface: *mut revo_lib::obs::gs_stagesurf_t,
    width: u32,
    height: u32,
}

impl Default for StageSurface {
    fn default() -> Self {
        Self {
            surface: std::ptr::null_mut(),
            width: 0,
            height: 0,
        }
    }
}

/// A scene, or what viewers see, as large as the canvas.
pub fn capture_full_size(
    runtime: &mut crate::ObsRuntime,
    scene: Option<&str>,
) -> Result<CapturedPreviewFrame, String> {
    let source = match scene {
        Some(name) => runtime
            .scenes
            .get(name)
            .map(|scene| scene.scene_source)
            .filter(|source| !source.is_null())
            .ok_or_else(|| format!("there is no scene '{name}'"))?,
        None => program_source(runtime)?,
    };
    ensure_preview_renderer(runtime, source)?;
    let (width, height) = scene_output_size(runtime, None, None);
    capture_view_pixels(runtime, width, height, source)
}

pub fn capture_view_pixels(
    runtime: &mut crate::ObsRuntime,
    width: u32,
    height: u32,
    render_source: *mut revo_lib::obs::obs_source,
) -> Result<CapturedPreviewFrame, String> {
    render_and_stage(runtime, width, height, render_source, StageSlot::OneShot)?;
    read_staged(runtime, StageSlot::OneShot)
}

const PREVIEW_FORMAT: revo_lib::obs::gs_color_format = revo_lib::obs::gs_color_format_GS_BGRA;

/// Draws the source and starts the copy into a staging surface. Reading it
/// right away waits for the GPU; a few milliseconds later it does not.
pub fn render_and_stage(
    runtime: &mut crate::ObsRuntime,
    width: u32,
    height: u32,
    render_source: *mut revo_lib::obs::obs_source,
    slot: StageSlot,
) -> Result<(), String> {
    // The view draws in source coordinates: projecting them, instead of the
    // output size, is what scales the picture rather than cropping it.
    let (base_width, base_height) = source_dimensions(render_source).unwrap_or((width, height));
    let (base_width, base_height) = (base_width as f32, base_height as f32);

    unsafe {
        revo_lib::obs::obs_view_set_source(runtime.preview_view, 0, render_source);
        crate::logging::trace::step("preview-capture", "obs_enter_graphics:enter");
        revo_lib::obs::obs_enter_graphics();
        let result = (|| {
            // Never fall back to obs_get_main_texture() here: the main/output
            // texture is the composed output channel (base canvas, with
            // transition), not the preview view — using it makes the preview
            // show a cropped/zoomed frame after Record/Go Live start. Retry on
            // a fresh texrender instead; on failure keep the last good frame
            // (handled by caller).
            let mut rendered = false;
            for attempt in 0..2 {
                if runtime.preview_texrender.is_null() {
                    runtime.preview_texrender = revo_lib::obs::gs_texrender_create(
                        PREVIEW_FORMAT,
                        revo_lib::obs::gs_zstencil_format_GS_ZS_NONE,
                    );
                }
                let texrender = runtime.preview_texrender;
                if texrender.is_null() {
                    break;
                }
                reset_texrender(texrender);
                if revo_lib::obs::gs_texrender_begin(texrender, width, height) {
                    clear_current_render_target();
                    revo_lib::obs::gs_ortho(0.0, base_width, 0.0, base_height, -100.0, 100.0);
                    revo_lib::obs::obs_view_render(runtime.preview_view);
                    revo_lib::obs::gs_texrender_end(texrender);
                    crate::logging::trace::step("preview-capture", "obs_view_render:done");
                    rendered = true;
                    break;
                }
                if attempt == 0 {
                    revo_lib::obs::gs_texrender_destroy(texrender);
                    runtime.preview_texrender = std::ptr::null_mut();
                }
            }
            if !rendered {
                return Err("preview texrender failed".to_string());
            }

            let texture = revo_lib::obs::gs_texrender_get_texture(runtime.preview_texrender);
            if texture.is_null() {
                return Err("preview texture unavailable".to_string());
            }
            let size = (
                revo_lib::obs::gs_texture_get_width(texture),
                revo_lib::obs::gs_texture_get_height(texture),
            );
            if size.0 == 0 || size.1 == 0 {
                return Err("invalid preview texture size".to_string());
            }
            let stage = &mut runtime.preview_stage[slot as usize];
            if stage.surface.is_null() || (stage.width, stage.height) != size {
                if !stage.surface.is_null() {
                    revo_lib::obs::gs_stagesurface_destroy(stage.surface);
                }
                *stage = StageSurface {
                    surface: revo_lib::obs::gs_stagesurface_create(size.0, size.1, PREVIEW_FORMAT),
                    width: size.0,
                    height: size.1,
                };
            }
            if stage.surface.is_null() {
                return Err("failed to create stagesurface".to_string());
            }
            revo_lib::obs::gs_stage_texture(stage.surface, texture);
            revo_lib::obs::gs_flush();
            Ok(())
        })();
        revo_lib::obs::obs_leave_graphics();
        result
    }
}

/// Copies the staged picture out.
pub fn read_staged(
    runtime: &mut crate::ObsRuntime,
    slot: StageSlot,
) -> Result<CapturedPreviewFrame, String> {
    let stage = runtime.preview_stage[slot as usize];
    if stage.surface.is_null() {
        return Err("no preview frame was staged".to_string());
    }
    let row_bytes = stage.width as usize * 4;
    let mut pixels = Vec::with_capacity(row_bytes * stage.height as usize);
    // SAFETY: the surface is ours and, while mapped, holds `height` rows of at
    // least `row_bytes`, `linesize` apart.
    unsafe {
        revo_lib::obs::obs_enter_graphics();
        let mut data: *mut u8 = std::ptr::null_mut();
        let mut linesize: u32 = 0;
        let mapped = revo_lib::obs::gs_stagesurface_map(stage.surface, &mut data, &mut linesize);
        if mapped {
            let linesize = linesize as usize;
            if linesize == row_bytes {
                let size = row_bytes * stage.height as usize;
                pixels.extend_from_slice(std::slice::from_raw_parts(data, size));
            } else {
                for row in 0..stage.height as usize {
                    let start = data.add(row * linesize);
                    pixels.extend_from_slice(std::slice::from_raw_parts(start, row_bytes));
                }
            }
            revo_lib::obs::gs_stagesurface_unmap(stage.surface);
        }
        revo_lib::obs::obs_leave_graphics();
        if !mapped {
            return Err("failed to map stagesurface".to_string());
        }
    }
    Ok(CapturedPreviewFrame {
        width: stage.width,
        height: stage.height,
        pixels,
    })
}

/// A pushed scene frame between staging and reading.
pub struct PendingSceneFrame {
    generation: u64,
    seq: u64,
}

pub fn begin_scene_frame(
    runtime: &mut crate::ObsRuntime,
    (width, height): (u32, u32),
) -> Result<PendingSceneFrame, String> {
    let source = program_source(runtime)?;
    if source.is_null() {
        return Err("scene source unavailable".to_string());
    }
    ensure_preview_renderer(runtime, source)?;
    let (width, height) = scene_output_size(runtime, Some(width), Some(height));
    render_and_stage(runtime, width, height, source, StageSlot::Push)?;
    runtime.preview_frame_seq = runtime.preview_frame_seq.wrapping_add(1);
    Ok(PendingSceneFrame {
        generation: runtime.scene_generation,
        seq: runtime.preview_frame_seq,
    })
}

/// Reads the frame begun earlier; `Err` when the scene changed meanwhile.
pub fn finish_scene_frame(
    runtime: &mut crate::ObsRuntime,
    pending: PendingSceneFrame,
) -> Result<Arc<CapturedPreviewFrame>, String> {
    let frame = Arc::new(read_staged(runtime, StageSlot::Push)?);
    if publish_screenshot(runtime, pending.seq, pending.generation, true, Some(&frame)) {
        return Err("preview frame invalidated by scene change".to_string());
    }
    Ok(frame)
}
