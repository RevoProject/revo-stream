use crate::settings::output_config::{CustomOutput, EncoderConfig, RecordingConfig};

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
    let settings = crate::settings::core::settings_get()?;
    let plan = Plan {
        encoders: EncoderConfig::recording(&settings),
        recording: RecordingConfig::from_settings(&settings),
    };
    if plan.recording.custom.is_none() {
        plan.encoders.check_available()?;
    }
    let url = plan
        .recording
        .custom
        .as_ref()
        .filter(|custom| custom.is_url);
    if let Some(custom) = url {
        return start_custom(runtime, custom, &custom.target, &plan)
            .map(|()| "Recording to URL started".to_string());
    }
    let path = plan.recording.path(&output_path);
    let resolved_path = super::helpers::resolve_record_path(&path)?;
    let started = match &plan.recording.custom {
        Some(custom) => check_free_space(&resolved_path)
            .and_then(|()| {
                let target = resolved_path.to_string_lossy();
                start_custom(runtime, custom, &target, &plan)
            })
            .map(|()| runtime.last_record_path = Some(resolved_path.clone())),
        None => start_recording_to(runtime, &resolved_path, &plan),
    };
    match started {
        Ok(()) => Ok(format!("Recording started: {}", resolved_path.display())),
        Err(error) => {
            super::helpers::release_reserved_file(&resolved_path);
            Err(error)
        }
    }
}

struct Plan {
    encoders: EncoderConfig,
    recording: RecordingConfig,
}

/// Mixers FFmpeg records, one bit each. A URL and FLV carry a single track.
fn mixers(custom: &CustomOutput, encoders: &EncoderConfig) -> usize {
    if custom.is_url || custom.container == "flv" {
        return 1;
    }
    let tracks = encoders.tracks.iter();
    tracks.fold(0, |mask, track| mask | 1 << track.mixer)
}

/// Records through FFmpeg's own encoders.
fn start_custom(
    runtime: &mut crate::ObsRuntime,
    custom: &CustomOutput,
    target: &str,
    plan: &Plan,
) -> Result<(), String> {
    if target.is_empty() {
        return Err("the custom recording output has no URL".to_string());
    }
    if custom.is_url && !target.contains("://") {
        return Err(format!("'{target}' is not a URL to record to"));
    }
    let muxer_settings = plan.recording.muxer_settings.as_deref();
    let output =
        super::encoders::create_custom_output(custom, target, &plan.encoders, muxer_settings);
    if output.is_null() {
        return Err("failed to create the custom recording output".to_string());
    }
    // SAFETY: the output was just created and is owned here; the monitor is
    // dropped before the output on failure.
    unsafe {
        revo_lib::obs::obs_output_set_mixers(output, mixers(custom, &plan.encoders));
        revo_lib::obs::obs_output_set_media(
            output,
            revo_lib::obs::obs_get_video(),
            revo_lib::obs::obs_get_audio(),
        );
        let monitor = super::output_monitor::OutputMonitor::attach(output);
        if !revo_lib::obs::obs_output_start(output) {
            let error =
                super::helpers::cstr_to_string(revo_lib::obs::obs_output_get_last_error(output));
            drop(monitor);
            revo_lib::obs::obs_output_release(output);
            return Err(format!("recording start failed: {error}"));
        }
        runtime.record_monitor = Some(monitor);
    }
    runtime.output_record = output;
    runtime.last_record_path = None;
    Ok(())
}

/// Space a recording may not eat into: the rest of the system needs it, and a
/// full disk truncates the file mid-write.
pub const MIN_FREE_BYTES: u64 = 256 * 1024 * 1024;

pub fn check_free_space(path: &std::path::Path) -> Result<(), String> {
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
    super::output_monitor::record_failed(runtime, message.clone());
    Some(message)
}

/// Starts the muxer with the configured encoder; if it does not start, once more
/// with x264, which always works.
fn start_recording_to(
    runtime: &mut crate::ObsRuntime,
    path: &std::path::Path,
    plan: &Plan,
) -> Result<(), String> {
    check_free_space(path)?;
    let preference = runtime.video_encoder_preference;
    // Options for FFmpeg's muxer only mean something to that muxer.
    let crash_safe = super::encoders::crash_safe_output(path)
        .filter(|_| plan.recording.muxer_settings.is_none());
    if crash_safe.is_some() {
        match try_start(runtime, path, plan, &plan.encoders, preference, crash_safe) {
            Ok(()) => return Ok(()),
            Err(error) => eprintln!("[record] crash-safe file not possible: {error}"),
        }
    }
    let error = match try_start(runtime, path, plan, &plan.encoders, preference, None) {
        Ok(()) => return Ok(()),
        Err(error) => error,
    };
    eprintln!("[record] start failed ({error}); retrying with x264");
    let software = EncoderConfig {
        video_encoder: None,
        ..plan.encoders.clone()
    };
    let preference = crate::VideoEncoderPreference::Software;
    if try_start(runtime, path, plan, &software, preference, None).is_ok() {
        return Ok(());
    }
    // The muxer cannot run at all. Better a recording without the chosen encoder
    // than none.
    eprintln!("[record] the muxer does not start; recording through FFmpeg");
    let fallback = CustomOutput {
        target: String::new(),
        is_url: false,
        container: path
            .extension()
            .map(|extension| extension.to_string_lossy().to_lowercase())
            .unwrap_or_default(),
        video_encoder: "libx264".into(),
        video_settings: String::new(),
        audio_encoder: "aac".into(),
        audio_settings: String::new(),
    };
    start_custom(runtime, &fallback, &path.to_string_lossy(), plan)
        .map_err(|_| format!("recording start failed: {error}"))?;
    runtime.last_record_path = Some(path.to_path_buf());
    Ok(())
}

pub type Encoders = (
    *mut revo_lib::obs::obs_encoder,
    Vec<*mut revo_lib::obs::obs_encoder>,
);

/// Encoders for the first `count` tracks, not started yet. The caller owns them.
pub fn create_encoders(
    config: &EncoderConfig,
    preference: crate::VideoEncoderPreference,
    count: usize,
    codec: Option<&str>,
) -> Result<Encoders, String> {
    use revo_lib::obs::*;
    let video = super::encoders::create_configured_video_encoder(config, preference);
    if video.is_null() {
        return Err("failed to create the video encoder".to_string());
    }
    let mut audio = Vec::new();
    // SAFETY: the encoders were created here; on failure they are released here.
    unsafe {
        config.apply(video);
        obs_encoder_set_video(video, obs_get_video());
        for track in &config.tracks[..count] {
            let encoder = super::encoders::create_track_encoder(config, track, codec);
            if encoder.is_null() {
                release_encoders((video, audio));
                return Err("failed to create an audio encoder".to_string());
            }
            obs_encoder_set_audio(encoder, obs_get_audio());
            audio.push(encoder);
        }
    }
    Ok((video, audio))
}

/// # Safety
/// The output and the encoders must be alive.
pub unsafe fn attach_encoders(
    output: *mut revo_lib::obs::obs_output,
    video: *mut revo_lib::obs::obs_encoder,
    audio: &[*mut revo_lib::obs::obs_encoder],
) {
    revo_lib::obs::obs_output_set_video_encoder(output, video);
    for (index, encoder) in audio.iter().enumerate() {
        revo_lib::obs::obs_output_set_audio_encoder(output, *encoder, index);
    }
}

/// # Safety
/// The caller gives up its references.
pub unsafe fn release_encoders((video, audio): Encoders) {
    for encoder in audio.into_iter().chain([video]) {
        if !encoder.is_null() {
            revo_lib::obs::obs_encoder_release(encoder);
        }
    }
}

/// Further references to running encoders, so two outputs encode once.
///
/// # Safety
/// The encoders must be alive.
pub unsafe fn reference_encoders(
    video: *mut revo_lib::obs::obs_encoder,
    audio: &[*mut revo_lib::obs::obs_encoder],
) -> Option<Encoders> {
    let get = |encoder| revo_lib::obs::obs_encoder_get_ref(encoder);
    let encoders = (
        get(video),
        audio.iter().map(|e| get(*e)).collect::<Vec<_>>(),
    );
    if encoders.0.is_null() || encoders.1.iter().any(|encoder| encoder.is_null()) {
        release_encoders(encoders);
        return None;
    }
    Some(encoders)
}

fn try_start(
    runtime: &mut crate::ObsRuntime,
    path: &std::path::Path,
    plan: &Plan,
    encoders: &EncoderConfig,
    preference: crate::VideoEncoderPreference,
    crash_safe: Option<&str>,
) -> Result<(), String> {
    use revo_lib::obs::*;
    let output =
        super::encoders::create_muxer_output_with_path(path.to_string_lossy().as_ref(), crash_safe);
    if output.is_null() {
        return Err("failed to create recording output".to_string());
    }
    let mut video = std::ptr::null_mut();
    let mut audio = Vec::new();
    let multi_track;
    // SAFETY: everything used here was created here and is released on failure;
    // the monitor is dropped before the output.
    unsafe {
        if let Some(muxer_settings) = &plan.recording.muxer_settings {
            let data = obs_data_create();
            let value = crate::utils::cstr::lossy(muxer_settings);
            obs_data_set_string(data, c"muxer_settings".as_ptr(), value.as_ptr());
            obs_output_update(output, data);
            obs_data_release(data);
        }
        multi_track = obs_output_get_flags(output) & OBS_OUTPUT_MULTI_TRACK != 0;
        let count = if multi_track {
            encoders.tracks.len()
        } else {
            1
        };
        let started = (|| {
            if obs_output_get_flags(output) & OBS_OUTPUT_ENCODED == 0 {
                obs_output_set_mixers(output, 1);
                obs_output_set_media(output, obs_get_video(), obs_get_audio());
            } else {
                // FLV carries nothing but AAC.
                let flv = path.extension().is_some_and(|extension| extension == "flv");
                let shared = runtime
                    .replay
                    .as_ref()
                    .filter(|_| !flv && multi_track)
                    .and_then(|replay| replay.share_encoders(encoders));
                (video, audio) = match shared {
                    Some(encoders) => encoders,
                    None => create_encoders(encoders, preference, count, flv.then_some("aac"))?,
                };
                attach_encoders(output, video, &audio);
            }
            let monitor = super::output_monitor::OutputMonitor::attach(output);
            if obs_output_start(output) {
                return Ok(monitor);
            }
            let error = super::helpers::cstr_to_string(obs_output_get_last_error(output));
            Err(if error.is_empty() {
                "the output did not start".to_string()
            } else {
                error
            })
        })();
        match started {
            Ok(monitor) => runtime.record_monitor = Some(monitor),
            Err(error) => {
                obs_output_release(output);
                release_encoders((video, audio));
                return Err(error);
            }
        }
    }
    runtime.output_record = output;
    runtime.record_video_encoder = video;
    runtime.record_audio_encoders = audio;
    runtime.record_encoder_config = multi_track.then(|| encoders.clone());
    runtime.last_record_path = Some(path.to_path_buf());
    Ok(())
}

/// Shortest pause libobs survives. One that ends within the block of sound it
/// began in never ends for the audio encoders, and the output hangs.
const MIN_PAUSE: std::time::Duration = std::time::Duration::from_millis(100);

/// Waits until a pause that has just begun may end.
pub fn settle_pause(runtime: &crate::ObsRuntime) {
    if let Some(since) = runtime.record_paused_at {
        std::thread::sleep(MIN_PAUSE.saturating_sub(since.elapsed()));
    }
}

pub fn set_paused(runtime: &mut crate::ObsRuntime, paused: bool) -> Result<String, String> {
    let output = runtime.output_record;
    if output.is_null() {
        return Err("no recording is running".into());
    }
    if !paused {
        settle_pause(runtime);
    }
    // SAFETY: the output is alive while the runtime holds it.
    unsafe {
        if !revo_lib::obs::obs_output_can_pause(output) {
            return Err("this recording cannot be paused".into());
        }
        if revo_lib::obs::obs_output_paused(output) != paused
            && !revo_lib::obs::obs_output_pause(output, paused)
        {
            return Err("the recording shares its encoder with the stream".into());
        }
    }
    runtime.record_paused_at = paused.then(std::time::Instant::now);
    Ok(if paused {
        "Recording paused"
    } else {
        "Recording resumed"
    }
    .into())
}

pub fn is_paused(runtime: &crate::ObsRuntime) -> bool {
    let output = runtime.output_record;
    // SAFETY: as above.
    !output.is_null() && unsafe { revo_lib::obs::obs_output_paused(output) }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ffmpeg_records_every_track_a_file_can_hold() {
        let settings = revo_core::models::AppSettings {
            ui_profile: Some(serde_json::json!({
                "record_custom_output": "true",
                "audio_channel_3_name": "Mic",
            })),
            ..revo_core::settings::default_settings()
        };
        let encoders = EncoderConfig::recording(&settings);
        let mut custom = RecordingConfig::from_settings(&settings).custom.unwrap();
        assert_eq!(mixers(&custom, &encoders), 0b101);
        custom.is_url = true;
        assert_eq!(mixers(&custom, &encoders), 1);
        custom.is_url = false;
        custom.container = "flv".into();
        assert_eq!(mixers(&custom, &encoders), 1);
    }
}
