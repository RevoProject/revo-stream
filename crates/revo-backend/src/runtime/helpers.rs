pub fn cstr_to_string(ptr: *const i8) -> String {
    if ptr.is_null() {
        return String::new();
    }
    unsafe { std::ffi::CStr::from_ptr(ptr).to_string_lossy().to_string() }
}

/// How long a stopping output may take to flush before it is forced.
const OUTPUT_STOP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
/// Grace period after a forced stop.
const OUTPUT_FORCE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

fn poll_until(timeout: std::time::Duration, mut done: impl FnMut() -> bool) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        if done() {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// Stops an output and waits for it to finish: releasing one that is still
/// flushing truncates the recording.
pub fn stop_output_and_wait(output: *mut revo_lib::obs::obs_output) {
    // SAFETY: the caller owns a reference to `output` for this whole call.
    let stopped = || unsafe { !revo_lib::obs::obs_output_active(output) };
    unsafe { revo_lib::obs::obs_output_stop(output) };
    if poll_until(OUTPUT_STOP_TIMEOUT, stopped) {
        return;
    }
    unsafe { revo_lib::obs::obs_output_force_stop(output) };
    if !poll_until(OUTPUT_FORCE_TIMEOUT, stopped) {
        use std::io::Write;
        let _ = writeln!(std::io::stderr(), "[shutdown] OBS output did not stop");
    }
}

/// Calls a procedure of a living output with at most one text argument. False
/// when the output does not have it.
pub fn call_output(
    output: *mut revo_lib::obs::obs_output,
    procedure: &std::ffi::CStr,
    argument: Option<(&std::ffi::CStr, &str)>,
) -> bool {
    use revo_lib::obs::*;
    // SAFETY: the caller keeps the output alive. libobs grows the zeroed call
    // data as it needs, copies the argument, and the buffer is freed here.
    unsafe {
        let mut data: calldata_t = std::mem::zeroed();
        if let Some((key, value)) = argument {
            let value = crate::utils::cstr::lossy(value);
            let bytes = value.as_bytes_with_nul();
            calldata_set_data(&mut data, key.as_ptr(), bytes.as_ptr().cast(), bytes.len());
        }
        let handler = obs_output_get_proc_handler(output);
        let called = proc_handler_call(handler, procedure.as_ptr(), &mut data);
        bfree(data.stack.cast());
        called
    }
}

pub fn stop_recording_internal(runtime: &mut crate::ObsRuntime) {
    unsafe {
        if !runtime.output_record.is_null() {
            super::recording::settle_pause(runtime);
            runtime.recorded_file = runtime.last_record_path.take();
            stop_output_and_wait(runtime.output_record);
            // Unsubscribe while the output still exists.
            runtime.record_monitor = None;
            revo_lib::obs::obs_output_release(runtime.output_record);
        }
        if !runtime.record_video_encoder.is_null() {
            revo_lib::obs::obs_encoder_release(runtime.record_video_encoder);
        }
        for encoder in runtime.record_audio_encoders.drain(..) {
            revo_lib::obs::obs_encoder_release(encoder);
        }
    }
    runtime.output_record = std::ptr::null_mut();
    runtime.record_video_encoder = std::ptr::null_mut();
    runtime.record_encoder_config = None;
    runtime.record_paused_at = None;
    runtime.last_record_path = None;
    runtime.record_splits = false;
    runtime.record_chapters = 0;
    release_free_memory();
}

/// Hands what an output freed back to the system. Encoders allocate from many
/// threads, and glibc keeps the holes they leave in each thread's heap, so the
/// process would grow with every recording.
pub fn release_free_memory() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: may be called at any time, from any thread.
    unsafe {
        libc::malloc_trim(0);
    }
}

pub fn stop_streaming_internal(runtime: &mut crate::ObsRuntime) {
    unsafe {
        if !runtime.output_stream.is_null() {
            stop_output_and_wait(runtime.output_stream);
            // Unsubscribe while the output still exists.
            runtime.stream_monitor = None;
            revo_lib::obs::obs_output_release(runtime.output_stream);
        }
        if !runtime.stream_service.is_null() {
            revo_lib::obs::obs_service_release(runtime.stream_service);
        }
        if !runtime.stream_video_encoder.is_null() {
            revo_lib::obs::obs_encoder_release(runtime.stream_video_encoder);
        }
        if !runtime.stream_audio_encoder.is_null() {
            revo_lib::obs::obs_encoder_release(runtime.stream_audio_encoder);
        }
    }
    runtime.output_stream = std::ptr::null_mut();
    runtime.stream_service = std::ptr::null_mut();
    runtime.stream_video_encoder = std::ptr::null_mut();
    runtime.stream_audio_encoder = std::ptr::null_mut();
    release_free_memory();
}

pub fn graphics_module() -> std::ffi::CString {
    let candidates = graphics_module_candidates();
    candidates
        .into_iter()
        .next()
        .unwrap_or_else(|| std::ffi::CString::new("libobs-opengl").unwrap())
}

pub fn graphics_module_candidates() -> Vec<std::ffi::CString> {
    if cfg!(windows) {
        return vec![std::ffi::CString::new("libobs-d3d11").unwrap()];
    }
    let mut names: Vec<String> = Vec::new();
    if cfg!(target_os = "macos") {
        // The winning module from a previous successful reset is tried
        // first; init records the staged Metal/OpenGL paths after it.
        if let Ok(module) = std::env::var("REVO_GRAPHICS_MODULE") {
            if !module.trim().is_empty() {
                names.push(module);
            }
        }
        if let Ok(candidates) = std::env::var("REVO_GRAPHICS_MODULE_CANDIDATES") {
            for candidate in candidates.split('\n') {
                if !candidate.trim().is_empty() && !names.contains(&candidate.to_string()) {
                    names.push(candidate.to_string());
                }
            }
        }
    }
    if names.is_empty() {
        names.push("libobs-opengl".to_string());
    }
    names
        .into_iter()
        .map(|name| std::ffi::CString::new(name).unwrap())
        .collect()
}

#[cfg(test)]
#[test]
fn graphics_backend_matches_platform() {
    let expected = if cfg!(windows) {
        "libobs-d3d11"
    } else {
        "libobs-opengl"
    };
    let candidates = graphics_module_candidates();
    assert_eq!(
        candidates.first().map(|c| c.to_str().unwrap().to_string()),
        Some(expected.to_string())
    );
}

/// Video parameters for `config`; the caller fills in the graphics module.
pub fn video_info(
    config: &crate::settings::output_config::VideoConfig,
) -> revo_lib::obs::obs_video_info {
    use crate::settings::output_config::ScaleFilter;
    // SAFETY: a C struct of integers and pointers, valid when zeroed.
    let mut ovi: revo_lib::obs::obs_video_info = unsafe { std::mem::zeroed() };
    (ovi.fps_num, ovi.fps_den) = config.fps;
    (ovi.base_width, ovi.base_height) = config.base;
    (ovi.output_width, ovi.output_height) = config.output;
    ovi.output_format = revo_lib::obs::video_format_VIDEO_FORMAT_NV12;
    ovi.adapter = 0;
    ovi.gpu_conversion = true;
    ovi.colorspace = revo_lib::obs::video_colorspace_VIDEO_CS_709;
    ovi.range = revo_lib::obs::video_range_type_VIDEO_RANGE_PARTIAL;
    ovi.scale_type = match config.scale {
        ScaleFilter::Bilinear => revo_lib::obs::obs_scale_type_OBS_SCALE_BILINEAR,
        ScaleFilter::Area => revo_lib::obs::obs_scale_type_OBS_SCALE_AREA,
        ScaleFilter::Bicubic => revo_lib::obs::obs_scale_type_OBS_SCALE_BICUBIC,
        ScaleFilter::Lanczos => revo_lib::obs::obs_scale_type_OBS_SCALE_LANCZOS,
    };
    ovi
}

/// Reconfigures libobs. Not while an output runs, and only after the preview
/// renderer is gone: the reset frees graphics resources.
pub fn reset_video(config: &crate::settings::output_config::VideoConfig) -> bool {
    let graphics_module = graphics_module();
    let mut ovi = video_info(config);
    ovi.graphics_module = graphics_module.as_ptr();
    // SAFETY: `ovi` and the module name outlive the call.
    unsafe {
        revo_lib::obs::obs_reset_video(&mut ovi as *mut _)
            == revo_lib::obs::OBS_VIDEO_SUCCESS as i32
    }
}

pub fn resolve_record_path(output_path: &str) -> Result<std::path::PathBuf, String> {
    let raw_input = output_path.trim();
    let mut base_path = std::path::PathBuf::from(raw_input);
    if base_path.as_os_str().is_empty() {
        return Err("Output path required".to_string());
    }
    if base_path.is_relative() {
        let base = std::env::current_dir().map_err(|e| format!("failed to resolve cwd: {e}"))?;
        base_path = base.join(base_path);
    }

    // Default recording file name (plan §23): RevoRecord_<YYYYMMDD>_<HHMM>.<ext>
    let stamp = crate::utils::time::local_record_stamp();

    let looks_like_dir =
        raw_input.ends_with('/') || raw_input.ends_with('\\') || base_path.is_dir();

    let path = if looks_like_dir {
        base_path.join(format!("RevoRecord_{stamp}.mp4"))
    } else {
        let parent = base_path
            .parent()
            .map(std::path::PathBuf::from)
            .unwrap_or_else(std::path::PathBuf::new);
        let stem = base_path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("record");
        let ext = base_path
            .extension()
            .and_then(|e| e.to_str())
            .filter(|e| !e.trim().is_empty())
            .unwrap_or("mp4");
        parent.join(format!("{stem}_{stamp}.{ext}"))
    };

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            format!(
                "the recording folder {} cannot be used: {e}",
                parent.display()
            )
        })?;
    }

    super::encoders::recording_format(&path)?;
    reserve_file(&path)
}

/// Creates the file, numbering it when the name is taken. Claiming it now means
/// nothing else can take the name before the recording does.
fn reserve_file(path: &std::path::Path) -> Result<std::path::PathBuf, String> {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("record");
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("mp4");
    for index in 0..10_000 {
        let candidate = if index == 0 {
            path.to_path_buf()
        } else {
            path.with_file_name(format!("{stem}_{index}.{ext}"))
        };
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(_) => return Ok(candidate),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("cannot record to {}: {e}", candidate.display())),
        }
    }
    Err(format!("every file name like {} is taken", path.display()))
}

/// Drops the reserved file of a recording that did not start.
pub fn release_reserved_file(path: &std::path::Path) {
    if std::fs::metadata(path).is_ok_and(|meta| meta.len() == 0) {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
mod stop_wait_tests {
    use super::poll_until;
    use std::time::Duration;

    #[test]
    fn polling_reports_completion_and_timeout() {
        let mut calls = 0;
        assert!(poll_until(Duration::from_secs(5), || {
            calls += 1;
            calls == 3
        }));
        assert!(!poll_until(Duration::from_millis(1), || false));
    }
}

#[cfg(test)]
mod record_name_tests {
    use super::resolve_record_path;

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "revo-record-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        dir
    }

    #[test]
    fn default_record_name_uses_revo_record_stamp() {
        let dir = temp_dir("default");
        let path = resolve_record_path(&format!("{}/", dir.display())).unwrap();
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        assert!(name.starts_with("RevoRecord_"), "unexpected name {name}");
        assert!(name.ends_with(".mp4"), "unexpected extension {name}");
        let core = &name["RevoRecord_".len()..name.len() - ".mp4".len()];
        let (date, time) = core.split_once('_').unwrap_or_default();
        assert_eq!(date.len(), 8, "date part {date}");
        assert!(date.chars().all(|c| c.is_ascii_digit()));
        assert_eq!(time.len(), 4, "time part {time}");
        assert!(time.chars().all(|c| c.is_ascii_digit()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_existing_recording_is_never_reused() {
        let dir = temp_dir("reserve");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.mkv");
        let first = super::reserve_file(&path).unwrap();
        std::fs::write(&first, "recorded").unwrap();
        let second = super::reserve_file(&path).unwrap();
        assert_eq!(second, dir.join("a_1.mkv"));
        super::release_reserved_file(&first);
        super::release_reserved_file(&second);
        assert_eq!(std::fs::read_to_string(&first).unwrap(), "recorded");
        assert!(!second.exists());
        assert!(resolve_record_path(&format!("{}/x.webm", dir.display())).is_err());
        assert!(super::reserve_file(&dir.join("missing/x.mkv")).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn custom_record_stem_keeps_its_name() {
        let dir = temp_dir("custom");
        let path = resolve_record_path(&format!("{}/clip.mkv", dir.display())).unwrap();
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        assert!(name.starts_with("clip_"), "unexpected name {name}");
        assert!(name.ends_with(".mkv"), "unexpected extension {name}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
