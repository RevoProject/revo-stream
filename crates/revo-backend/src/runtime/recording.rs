pub fn start_recording(
    runtime: &mut crate::ObsRuntime,
    output_path: String,
) -> Result<String, String> {
    if output_path.contains('\0') {
        return Err("recording path contains a NUL character".to_string());
    }
    // One that ended on its own must not block a new recording.
    super::output_monitor::poll(runtime);
    if !runtime.output_record.is_null() {
        return Ok("Recording already active".to_string());
    }

    runtime.record_failure = None;
    let config = crate::settings::output_config::EncoderConfig::recording(
        &crate::settings::core::settings_get()?,
    );
    let resolved_path = super::helpers::resolve_record_path(&output_path)?;
    let started = start_recording_to(runtime, &resolved_path, config);
    if started.is_err() {
        super::helpers::release_reserved_file(&resolved_path);
    }
    started
}

/// Space a recording may not eat into: the rest of the system needs it, and a
/// full disk truncates the file mid-write.
pub const MIN_FREE_BYTES: u64 = 256 * 1024 * 1024;

fn check_free_space(path: &std::path::Path) -> Result<(), String> {
    match crate::utils::fs::free_space(path) {
        Some(free) if free < MIN_FREE_BYTES => Err(format!(
            "only {} MiB are free on the recording disk",
            free / (1024 * 1024)
        )),
        _ => Ok(()),
    }
}

/// Stops a recording that is about to fill the disk, while it can still be
/// finalized. Returns the reason when it did.
pub fn stop_if_disk_full(runtime: &mut crate::ObsRuntime) -> Option<String> {
    let path = runtime
        .last_record_path
        .clone()
        .filter(|_| !runtime.output_record.is_null())?;
    let error = check_free_space(&path).err()?;
    super::helpers::stop_recording_internal(runtime);
    let message = format!("recording stopped: {error}");
    runtime.record_failure = Some(message.clone());
    Some(message)
}

fn start_recording_to(
    runtime: &mut crate::ObsRuntime,
    resolved_path: &std::path::Path,
    config: crate::settings::output_config::EncoderConfig,
) -> Result<String, String> {
    check_free_space(resolved_path)?;
    eprintln!("[record] path={:?}", resolved_path);
    let output = super::encoders::create_muxer_output_with_path(
        resolved_path.to_string_lossy().as_ref(),
        true,
    );
    if output.is_null() {
        eprintln!("[record] FAILED to create output");
        return Err("failed to create recording output".to_string());
    }

    let flags = unsafe { revo_lib::obs::obs_output_get_flags(output) };
    eprintln!("[record] output flags={}", flags);
    unsafe {
        // Ensure recording uses at least mix 1 (bit 0), otherwise some outputs may start with video-only.
        revo_lib::obs::obs_output_set_mixers(output, 1);
    }
    let mut pending_video_encoder: *mut revo_lib::obs::obs_encoder = std::ptr::null_mut();
    let mut pending_audio_encoder: *mut revo_lib::obs::obs_encoder = std::ptr::null_mut();
    if (flags & revo_lib::obs::OBS_OUTPUT_ENCODED) != 0 {
        let video_encoder = super::encoders::create_video_encoder(runtime.video_encoder_preference);
        let audio_encoder = super::encoders::create_audio_encoder();
        if video_encoder.is_null() || audio_encoder.is_null() {
            unsafe {
                if !video_encoder.is_null() {
                    revo_lib::obs::obs_encoder_release(video_encoder);
                }
                if !audio_encoder.is_null() {
                    revo_lib::obs::obs_encoder_release(audio_encoder);
                }
                revo_lib::obs::obs_output_release(output);
            }
            return Err("failed to create encoders".to_string());
        }
        config.apply(video_encoder, audio_encoder);
        unsafe {
            revo_lib::obs::obs_encoder_set_video(video_encoder, revo_lib::obs::obs_get_video());
            revo_lib::obs::obs_encoder_set_audio(audio_encoder, revo_lib::obs::obs_get_audio());
            revo_lib::obs::obs_output_set_video_encoder(output, video_encoder);
            revo_lib::obs::obs_output_set_audio_encoder(output, audio_encoder, 0);
        }
        // Publish to runtime only after a successful start (see below).
        pending_video_encoder = video_encoder;
        pending_audio_encoder = audio_encoder;
    } else {
        unsafe {
            revo_lib::obs::obs_output_set_media(
                output,
                revo_lib::obs::obs_get_video(),
                revo_lib::obs::obs_get_audio(),
            );
        }
    }

    // SAFETY: dropped before the output is released on every path.
    let monitor = unsafe { super::output_monitor::OutputMonitor::attach(output) };
    let started = unsafe { revo_lib::obs::obs_output_start(output) };
    if !started {
        let last_error = unsafe {
            super::helpers::cstr_to_string(revo_lib::obs::obs_output_get_last_error(output))
        };
        drop(monitor);
        unsafe {
            revo_lib::obs::obs_output_release(output);
            if !pending_video_encoder.is_null() {
                revo_lib::obs::obs_encoder_release(pending_video_encoder);
            }
            if !pending_audio_encoder.is_null() {
                revo_lib::obs::obs_encoder_release(pending_audio_encoder);
            }
        }
        pending_video_encoder = std::ptr::null_mut();
        pending_audio_encoder = std::ptr::null_mut();
        let fallback = super::encoders::create_muxer_output_with_path(
            resolved_path.to_string_lossy().as_ref(),
            false,
        );
        if fallback.is_null() {
            return Err(format!("recording start failed: {last_error}"));
        }
        let flags = unsafe { revo_lib::obs::obs_output_get_flags(fallback) };
        unsafe {
            // Ensure fallback recording output uses at least mix 1 as well.
            revo_lib::obs::obs_output_set_mixers(fallback, 1);
        }
        if (flags & revo_lib::obs::OBS_OUTPUT_ENCODED) != 0 {
            let video_encoder =
                super::encoders::create_video_encoder(crate::VideoEncoderPreference::Software);
            let audio_encoder = super::encoders::create_audio_encoder();
            if video_encoder.is_null() || audio_encoder.is_null() {
                unsafe {
                    if !video_encoder.is_null() {
                        revo_lib::obs::obs_encoder_release(video_encoder);
                    }
                    if !audio_encoder.is_null() {
                        revo_lib::obs::obs_encoder_release(audio_encoder);
                    }
                    revo_lib::obs::obs_output_release(fallback);
                }
                return Err("failed to create encoders".to_string());
            }
            config.apply(video_encoder, audio_encoder);
            unsafe {
                revo_lib::obs::obs_encoder_set_video(video_encoder, revo_lib::obs::obs_get_video());
                revo_lib::obs::obs_encoder_set_audio(audio_encoder, revo_lib::obs::obs_get_audio());
                revo_lib::obs::obs_output_set_video_encoder(fallback, video_encoder);
                revo_lib::obs::obs_output_set_audio_encoder(fallback, audio_encoder, 0);
            }
            pending_video_encoder = video_encoder;
            pending_audio_encoder = audio_encoder;
        } else {
            unsafe {
                revo_lib::obs::obs_output_set_media(
                    fallback,
                    revo_lib::obs::obs_get_video(),
                    revo_lib::obs::obs_get_audio(),
                );
            }
        }

        // SAFETY: dropped before the output is released on every path.
        let monitor = unsafe { super::output_monitor::OutputMonitor::attach(fallback) };
        let started_fallback = unsafe { revo_lib::obs::obs_output_start(fallback) };
        if !started_fallback {
            let last_error = unsafe {
                super::helpers::cstr_to_string(revo_lib::obs::obs_output_get_last_error(fallback))
            };
            drop(monitor);
            unsafe {
                revo_lib::obs::obs_output_release(fallback);
                if !pending_video_encoder.is_null() {
                    revo_lib::obs::obs_encoder_release(pending_video_encoder);
                }
                if !pending_audio_encoder.is_null() {
                    revo_lib::obs::obs_encoder_release(pending_audio_encoder);
                }
            }
            return Err(format!("recording start failed: {last_error}"));
        }
        runtime.output_record = fallback;
        runtime.record_monitor = Some(monitor);
        runtime.record_video_encoder = pending_video_encoder;
        runtime.record_audio_encoder = pending_audio_encoder;
        runtime.last_record_path = Some(resolved_path.to_path_buf());
        return Ok(format!(
            "Recording started: {}",
            resolved_path.to_string_lossy()
        ));
    }

    runtime.output_record = output;
    runtime.record_monitor = Some(monitor);
    runtime.record_video_encoder = pending_video_encoder;
    runtime.record_audio_encoder = pending_audio_encoder;
    runtime.last_record_path = Some(resolved_path.to_path_buf());
    Ok(format!(
        "Recording started: {}",
        resolved_path.to_string_lossy()
    ))
}

pub fn stop_recording(runtime: &mut crate::ObsRuntime) -> Result<String, String> {
    if runtime.output_record.is_null() {
        return Ok("Recording not active".to_string());
    }
    let last_path = runtime.last_record_path.clone();
    super::helpers::stop_recording_internal(runtime);
    if let Some(path) = last_path {
        Ok(format!("Recording stopped: {}", path.to_string_lossy()))
    } else {
        Ok("Recording stopped".to_string())
    }
}
