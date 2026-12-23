// Encoder/output-related runtime bridge module.

use crate::settings::output_config::{AudioTrack, CustomOutput, EncoderConfig};

const NVENC_TEXTURE_IDS: &[&str] = &["obs_nvenc_h264_tex"];
const NVENC_LEGACY_IDS: &[&str] = &["obs_nvenc_h264", "h264_nvenc", "ffmpeg_nvenc"];

pub fn set_encoder_preference(
    runtime: &mut crate::ObsRuntime,
    preference: String,
) -> Result<String, String> {
    let normalized = preference.trim().to_lowercase();
    runtime.video_encoder_preference = match normalized.as_str() {
        "nvenc_legacy" | "nvenc-legacy" | "nvenclegacy" | "nvidia_legacy" => {
            crate::VideoEncoderPreference::NvencLegacy
        }
        "nvenc" | "nvidia" | "obs_nvenc_h264" | "obs_nvenc_h264_tex" => {
            crate::VideoEncoderPreference::Nvenc
        }
        "software" | "x264" | "obs_x264" | "legacy" | "legacy_x264" => {
            crate::VideoEncoderPreference::Software
        }
        _ => crate::VideoEncoderPreference::Hardware,
    };
    Ok(format!("Encoder preference set to {}", normalized))
}

pub fn create_video_encoder(
    preference: crate::VideoEncoderPreference,
) -> *mut revo_lib::obs::obs_encoder {
    match preference {
        crate::VideoEncoderPreference::Software => create_x264_encoder(),
        crate::VideoEncoderPreference::Nvenc => {
            let nvenc = create_nvenc_encoder();
            if !nvenc.is_null() {
                nvenc
            } else {
                eprintln!("[encoder] NVENC unavailable; falling back to x264");
                create_x264_encoder()
            }
        }
        crate::VideoEncoderPreference::NvencLegacy => {
            let nvenc = create_nvenc_legacy_encoder();
            if !nvenc.is_null() {
                nvenc
            } else {
                eprintln!("[encoder] legacy NVENC unavailable; falling back to x264");
                create_x264_encoder()
            }
        }
        crate::VideoEncoderPreference::Hardware => {
            let hw = create_hardware_encoder();
            if !hw.is_null() {
                hw
            } else {
                create_x264_encoder()
            }
        }
    }
}

pub fn create_hardware_encoder() -> *mut revo_lib::obs::obs_encoder {
    let nvenc = create_nvenc_encoder();
    if !nvenc.is_null() {
        return nvenc;
    }
    let candidates = [
        "com.apple.videotoolbox.videoencoder.ave.avc",
        "com.apple.videotoolbox.videoencoder.h264",
        "h264_qsv",
        "h264_vaapi",
        "h264_amf",
    ];
    for id in candidates.iter() {
        if !encoder_id_available(id) {
            continue;
        }
        let enc = try_create_encoder(id, "revo_video_hw");
        if !enc.is_null() {
            return enc;
        }
    }
    std::ptr::null_mut()
}

fn create_nvenc_encoder() -> *mut revo_lib::obs::obs_encoder {
    let texture = create_first_nvenc_encoder(NVENC_TEXTURE_IDS, "revo_video_nvenc");
    if !texture.is_null() {
        return texture;
    }
    create_nvenc_legacy_encoder()
}

fn create_nvenc_legacy_encoder() -> *mut revo_lib::obs::obs_encoder {
    create_first_nvenc_encoder(NVENC_LEGACY_IDS, "revo_video_nvenc_legacy")
}

fn create_first_nvenc_encoder(ids: &[&str], name: &str) -> *mut revo_lib::obs::obs_encoder {
    for id in ids {
        if !encoder_id_available(id) {
            continue;
        }
        let enc = try_create_encoder(id, name);
        if !enc.is_null() {
            eprintln!("[encoder] using NVENC encoder id {id} ({name})");
            return enc;
        }
    }
    std::ptr::null_mut()
}

pub fn is_hardware_video_encoder(encoder: *mut revo_lib::obs::obs_encoder) -> bool {
    if encoder.is_null() {
        return false;
    }
    let id_ptr = unsafe { revo_lib::obs::obs_encoder_get_id(encoder) };
    let id = super::helpers::cstr_to_string(id_ptr).to_ascii_lowercase();
    [
        "nvenc",
        "qsv",
        "vaapi",
        "amf",
        "videotoolbox",
        "ave.avc",
        "apple.",
    ]
    .iter()
    .any(|needle| id.contains(needle))
}

pub fn is_texture_nvenc_encoder(encoder: *mut revo_lib::obs::obs_encoder) -> bool {
    if encoder.is_null() {
        return false;
    }
    let id_ptr = unsafe { revo_lib::obs::obs_encoder_get_id(encoder) };
    super::helpers::cstr_to_string(id_ptr)
        .to_ascii_lowercase()
        .ends_with("_tex")
}

pub fn encoder_id_available(id: &str) -> bool {
    let mut idx: usize = 0;
    unsafe {
        loop {
            let mut id_ptr: *const std::os::raw::c_char = std::ptr::null();
            if !revo_lib::obs::obs_enum_encoder_types(
                idx,
                &mut id_ptr as *mut *const std::os::raw::c_char,
            ) {
                break;
            }
            if !id_ptr.is_null() {
                let value = std::ffi::CStr::from_ptr(id_ptr).to_string_lossy();
                if value.eq_ignore_ascii_case(id) {
                    return true;
                }
            }
            idx += 1;
        }
    }
    false
}

pub fn try_create_encoder(id: &str, name: &str) -> *mut revo_lib::obs::obs_encoder {
    unsafe {
        let settings = revo_lib::obs::obs_data_create();
        if !settings.is_null() {
            let bitrate_key = std::ffi::CString::new("bitrate").unwrap();
            revo_lib::obs::obs_data_set_int(settings, bitrate_key.as_ptr(), 2500);

            let rc_key = std::ffi::CString::new("rate_control").unwrap();
            let rc_val = std::ffi::CString::new("CBR").unwrap();
            revo_lib::obs::obs_data_set_string(settings, rc_key.as_ptr(), rc_val.as_ptr());

            let keyint_key = std::ffi::CString::new("keyint_sec").unwrap();
            revo_lib::obs::obs_data_set_int(settings, keyint_key.as_ptr(), 2);
        }
        let id_c = std::ffi::CString::new(id).unwrap();
        let name_c = std::ffi::CString::new(name).unwrap();
        let enc = revo_lib::obs::obs_video_encoder_create(
            id_c.as_ptr(),
            name_c.as_ptr(),
            settings,
            std::ptr::null_mut(),
        );
        if !settings.is_null() {
            revo_lib::obs::obs_data_release(settings);
        }
        enc
    }
}

pub fn create_x264_encoder() -> *mut revo_lib::obs::obs_encoder {
    unsafe {
        let settings = revo_lib::obs::obs_data_create();
        if !settings.is_null() {
            let key = std::ffi::CString::new("bitrate").unwrap();
            revo_lib::obs::obs_data_set_int(settings, key.as_ptr(), 2500);

            let rc_key = std::ffi::CString::new("rate_control").unwrap();
            let rc_val = std::ffi::CString::new("CBR").unwrap();
            revo_lib::obs::obs_data_set_string(settings, rc_key.as_ptr(), rc_val.as_ptr());

            let buf_key = std::ffi::CString::new("buffer_size").unwrap();
            revo_lib::obs::obs_data_set_int(settings, buf_key.as_ptr(), 2500);

            let keyint_key = std::ffi::CString::new("keyint_sec").unwrap();
            revo_lib::obs::obs_data_set_int(settings, keyint_key.as_ptr(), 2);

            let bframes_key = std::ffi::CString::new("bframes").unwrap();
            revo_lib::obs::obs_data_set_int(settings, bframes_key.as_ptr(), 0);

            let profile_key = std::ffi::CString::new("profile").unwrap();
            let profile_val = std::ffi::CString::new("baseline").unwrap();
            revo_lib::obs::obs_data_set_string(
                settings,
                profile_key.as_ptr(),
                profile_val.as_ptr(),
            );

            let tune_key = std::ffi::CString::new("tune").unwrap();
            let tune_val = std::ffi::CString::new("zerolatency").unwrap();
            revo_lib::obs::obs_data_set_string(settings, tune_key.as_ptr(), tune_val.as_ptr());

            let repeat_key = std::ffi::CString::new("repeat_headers").unwrap();
            revo_lib::obs::obs_data_set_bool(settings, repeat_key.as_ptr(), true);

            let opts_key = std::ffi::CString::new("x264opts").unwrap();
            let opts_val =
                std::ffi::CString::new("nal-hrd=cbr:force-cfr=1:open-gop=0:aud=1").unwrap();
            revo_lib::obs::obs_data_set_string(settings, opts_key.as_ptr(), opts_val.as_ptr());
        }
        let mut enc = std::ptr::null_mut();
        for encoder_id in ["obs_x264", "x264"] {
            if !encoder_id_available(encoder_id) {
                continue;
            }
            let id = std::ffi::CString::new(encoder_id).unwrap();
            let name = std::ffi::CString::new("revo_video").unwrap();
            enc = revo_lib::obs::obs_video_encoder_create(
                id.as_ptr(),
                name.as_ptr(),
                settings,
                std::ptr::null_mut(),
            );
            if !enc.is_null() {
                break;
            }
        }
        if !settings.is_null() {
            revo_lib::obs::obs_data_release(settings);
        }
        enc
    }
}

/// The configured video encoder if this build has it, otherwise the one the
/// general preference leads to.
pub fn create_configured_video_encoder(
    config: &EncoderConfig,
    preference: crate::VideoEncoderPreference,
) -> *mut revo_lib::obs::obs_encoder {
    let encoder = match config.video_encoder.as_deref() {
        Some("obs_x264") => create_x264_encoder(),
        Some(id) if encoder_id_available(id) => try_create_encoder(id, "revo_video_custom"),
        Some(id) => {
            eprintln!("[encoder] {id} is not available; using the general preference");
            std::ptr::null_mut()
        }
        None => std::ptr::null_mut(),
    };
    if encoder.is_null() {
        create_video_encoder(preference)
    } else {
        encoder
    }
}

/// Encoder for one track. `codec` is what the container or protocol carries; a
/// configured encoder for another codec is not used.
pub fn create_track_encoder(
    config: &EncoderConfig,
    track: &AudioTrack,
    codec: Option<&str>,
) -> *mut revo_lib::obs::obs_encoder {
    let fits = |id: &str| {
        let Ok(id) = std::ffi::CString::new(id) else {
            return false;
        };
        // SAFETY: libobs returns a static string or null.
        let found = unsafe { revo_lib::obs::obs_get_encoder_codec(id.as_ptr()) };
        !found.is_null()
            && codec.map_or(true, |codec| {
                // SAFETY: checked above.
                unsafe { std::ffi::CStr::from_ptr(found) }.to_bytes() == codec.as_bytes()
            })
    };
    let default = match codec {
        Some("opus") => "ffmpeg_opus",
        _ => "ffmpeg_aac",
    };
    let id = config
        .audio_encoder
        .as_deref()
        .filter(|id| encoder_id_available(id) && fits(id))
        .unwrap_or(default);
    create_audio_encoder_with(&crate::utils::cstr::lossy(id), track)
}

fn create_audio_encoder_with(
    id: &std::ffi::CStr,
    track: &AudioTrack,
) -> *mut revo_lib::obs::obs_encoder {
    unsafe {
        let settings = revo_lib::obs::obs_data_create();
        if !settings.is_null() {
            let key = std::ffi::CString::new("bitrate").unwrap();
            revo_lib::obs::obs_data_set_int(settings, key.as_ptr(), track.kbps.into());
        }
        // Becomes the title of the track in the file.
        let name = crate::utils::cstr::lossy(&track.name);
        let enc = revo_lib::obs::obs_audio_encoder_create(
            id.as_ptr(),
            name.as_ptr(),
            settings,
            track.mixer,
            std::ptr::null_mut(),
        );
        if !settings.is_null() {
            revo_lib::obs::obs_data_release(settings);
        }
        enc
    }
}

#[cfg(test)]
mod nvenc_tests {
    use super::{NVENC_LEGACY_IDS, NVENC_TEXTURE_IDS};

    #[test]
    fn legacy_nvenc_candidates_never_use_texture_encoder() {
        assert_eq!(NVENC_TEXTURE_IDS, &["obs_nvenc_h264_tex"]);
        assert_eq!(NVENC_LEGACY_IDS[0], "obs_nvenc_h264");
        assert!(NVENC_LEGACY_IDS.iter().all(|id| !id.ends_with("_tex")));
    }
}

/// Output of libobs that writes MP4 and MOV so that a crash leaves a playable
/// file. FFmpeg's muxer writes the index last, and without it nothing plays.
pub fn crash_safe_output(path: &std::path::Path) -> Option<&'static str> {
    let id = crash_safe_output_id(path)?;
    output_id_available(id).then_some(id)
}

fn crash_safe_output_id(path: &std::path::Path) -> Option<&'static str> {
    match recording_format(path).ok()? {
        "mp4" => Some("mp4_output"),
        "mov" => Some("mov_output"),
        _ => None,
    }
}

pub fn create_muxer_output_with_path(
    output_path: &str,
    crash_safe: Option<&str>,
) -> *mut revo_lib::obs::obs_output {
    unsafe {
        let name = std::ffi::CString::new("revo_record").unwrap();

        if let Some(id) = crash_safe {
            return create_output_with_id(id, output_path, true, &name);
        }
        {
            let out_muxer = create_output_with_id("ffmpeg_muxer", output_path, true, &name);
            if !out_muxer.is_null() {
                return out_muxer;
            }
        }

        let out_ffmpeg = create_output_with_id("ffmpeg_output", output_path, false, &name);
        if !out_ffmpeg.is_null() {
            return out_ffmpeg;
        }

        std::ptr::null_mut()
    }
}

pub unsafe fn create_output_with_id(
    id: &str,
    output_path: &str,
    prefer_ffmpeg_muxer: bool,
    name: &std::ffi::CString,
) -> *mut revo_lib::obs::obs_output {
    let id_c = std::ffi::CString::new(id).unwrap();
    let settings = revo_lib::obs::obs_output_defaults(id_c.as_ptr());
    let settings = if settings.is_null() {
        revo_lib::obs::obs_data_create()
    } else {
        settings
    };

    if !settings.is_null() {
        let path_key = std::ffi::CString::new("path").unwrap();
        let path_val = crate::utils::cstr::lossy(output_path);
        revo_lib::obs::obs_data_set_string(settings, path_key.as_ptr(), path_val.as_ptr());

        let url_key = std::ffi::CString::new("url").unwrap();
        revo_lib::obs::obs_data_set_string(settings, url_key.as_ptr(), path_val.as_ptr());

        let format_key = std::ffi::CString::new("format").unwrap();
        let format = recording_format(std::path::Path::new(output_path)).unwrap_or("mp4");
        let format_val = crate::utils::cstr::lossy(format);
        revo_lib::obs::obs_data_set_string(settings, format_key.as_ptr(), format_val.as_ptr());

        let format_name_key = std::ffi::CString::new("format_name").unwrap();
        revo_lib::obs::obs_data_set_string(settings, format_name_key.as_ptr(), format_val.as_ptr());

        if !prefer_ffmpeg_muxer {
            let venc_key = std::ffi::CString::new("video_encoder").unwrap();
            let venc_val = std::ffi::CString::new("libx264").unwrap();
            revo_lib::obs::obs_data_set_string(settings, venc_key.as_ptr(), venc_val.as_ptr());

            let aenc_key = std::ffi::CString::new("audio_encoder").unwrap();
            let aenc_val = std::ffi::CString::new("aac").unwrap();
            revo_lib::obs::obs_data_set_string(settings, aenc_key.as_ptr(), aenc_val.as_ptr());

            let vbit_key = std::ffi::CString::new("video_bitrate").unwrap();
            revo_lib::obs::obs_data_set_int(settings, vbit_key.as_ptr(), 2500);

            let abit_key = std::ffi::CString::new("audio_bitrate").unwrap();
            revo_lib::obs::obs_data_set_int(settings, abit_key.as_ptr(), 160);

            let gop_key = std::ffi::CString::new("gop_size").unwrap();
            revo_lib::obs::obs_data_set_int(settings, gop_key.as_ptr(), 250);
        }
    }

    let out = revo_lib::obs::obs_output_create(
        id_c.as_ptr(),
        name.as_ptr(),
        settings,
        std::ptr::null_mut(),
    );
    if !settings.is_null() {
        revo_lib::obs::obs_data_release(settings);
    }
    out
}

pub fn create_ffmpeg_stream_output(rtmp_url: &str) -> *mut revo_lib::obs::obs_output {
    unsafe {
        let settings = revo_lib::obs::obs_data_create();
        if !settings.is_null() {
            let path_key = std::ffi::CString::new("path").unwrap();
            let url_key = std::ffi::CString::new("url").unwrap();
            let path_val = crate::utils::cstr::lossy(rtmp_url);
            revo_lib::obs::obs_data_set_string(settings, path_key.as_ptr(), path_val.as_ptr());
            revo_lib::obs::obs_data_set_string(settings, url_key.as_ptr(), path_val.as_ptr());

            let format_key = std::ffi::CString::new("format").unwrap();
            let format_val = std::ffi::CString::new("flv").unwrap();
            revo_lib::obs::obs_data_set_string(settings, format_key.as_ptr(), format_val.as_ptr());

            let format_name_key = std::ffi::CString::new("format_name").unwrap();
            revo_lib::obs::obs_data_set_string(
                settings,
                format_name_key.as_ptr(),
                format_val.as_ptr(),
            );

            let venc_key = std::ffi::CString::new("video_encoder").unwrap();
            let venc_val = std::ffi::CString::new("libx264").unwrap();
            revo_lib::obs::obs_data_set_string(settings, venc_key.as_ptr(), venc_val.as_ptr());

            let aenc_key = std::ffi::CString::new("audio_encoder").unwrap();
            let aenc_val = std::ffi::CString::new("aac").unwrap();
            revo_lib::obs::obs_data_set_string(settings, aenc_key.as_ptr(), aenc_val.as_ptr());

            let vbit_key = std::ffi::CString::new("video_bitrate").unwrap();
            revo_lib::obs::obs_data_set_int(settings, vbit_key.as_ptr(), 2500);

            let abit_key = std::ffi::CString::new("audio_bitrate").unwrap();
            revo_lib::obs::obs_data_set_int(settings, abit_key.as_ptr(), 160);

            let gop_key = std::ffi::CString::new("gop_size").unwrap();
            revo_lib::obs::obs_data_set_int(settings, gop_key.as_ptr(), 60);
        }

        let output_name = std::ffi::CString::new("revo_stream").unwrap();
        let output_id = std::ffi::CString::new("ffmpeg_output").unwrap();
        let output = revo_lib::obs::obs_output_create(
            output_id.as_ptr(),
            output_name.as_ptr(),
            settings,
            std::ptr::null_mut(),
        );
        if !settings.is_null() {
            revo_lib::obs::obs_data_release(settings);
        }
        output
    }
}

/// Output that lets FFmpeg encode, for a custom recording target.
pub fn create_custom_output(
    custom: &CustomOutput,
    target: &str,
    config: &EncoderConfig,
    muxer_settings: Option<&str>,
) -> *mut revo_lib::obs::obs_output {
    let format = match custom.container.as_str() {
        "mkv" => "matroska",
        "ts" => "mpegts",
        other => other,
    };
    // SAFETY: plain libobs object creation; every string is copied.
    unsafe {
        let settings = revo_lib::obs::obs_data_create();
        for (key, value) in [
            (c"url", target),
            (c"path", target),
            (c"format_name", format),
            (c"video_encoder", custom.video_encoder.as_str()),
            (c"video_settings", custom.video_settings.as_str()),
            (c"audio_encoder", custom.audio_encoder.as_str()),
            (c"audio_settings", custom.audio_settings.as_str()),
            (c"muxer_settings", muxer_settings.unwrap_or_default()),
        ] {
            let value = crate::utils::cstr::lossy(value);
            revo_lib::obs::obs_data_set_string(settings, key.as_ptr(), value.as_ptr());
        }
        let fps = revo_lib::obs::obs_get_active_fps().round() as i64;
        for (key, value) in [
            (c"video_bitrate", i64::from(config.video_kbps)),
            (c"audio_bitrate", i64::from(config.tracks[0].kbps)),
            (c"gop_size", fps * i64::from(config.keyframe_seconds)),
            // Any codec: FFmpeg looks the encoders up by name.
            (c"video_encoder_id", 27),
            (c"audio_encoder_id", 86018),
        ] {
            revo_lib::obs::obs_data_set_int(settings, key.as_ptr(), value);
        }
        let output = revo_lib::obs::obs_output_create(
            c"ffmpeg_output".as_ptr(),
            c"revo_record".as_ptr(),
            settings,
            std::ptr::null_mut(),
        );
        revo_lib::obs::obs_data_release(settings);
        output
    }
}

/// Whether a module registered this output type. `obs_output_create` cannot be
/// asked: it returns an unusable placeholder for unknown types.
pub fn output_id_available(id: &str) -> bool {
    let mut index = 0;
    let mut current: *const std::os::raw::c_char = std::ptr::null();
    // SAFETY: libobs fills `current` with a string it owns while returning true.
    unsafe {
        while revo_lib::obs::obs_enum_output_types(index, &mut current) {
            if !current.is_null() && std::ffi::CStr::from_ptr(current).to_bytes() == id.as_bytes() {
                return true;
            }
            index += 1;
        }
    }
    false
}

/// Creates the service output for `target`. Null when it could not be created;
/// `Err` when this build has no module for the protocol.
pub fn create_service_stream_output(
    target: &super::streaming::StreamTarget,
    out_service: &mut *mut revo_lib::obs::obs_service,
    out_video_encoder: &mut *mut revo_lib::obs::obs_encoder,
    out_audio_encoder: &mut *mut revo_lib::obs::obs_encoder,
    preference: crate::VideoEncoderPreference,
    config: &EncoderConfig,
) -> Result<*mut revo_lib::obs::obs_output, String> {
    use super::streaming::StreamProtocol;
    let (output_id, service_id, key_name) = match target.protocol {
        StreamProtocol::Rtmp => ("rtmp_output", "rtmp_custom", "key"),
        StreamProtocol::Srt => ("ffmpeg_mpegts_muxer", "rtmp_custom", "key"),
        StreamProtocol::Whip => ("whip_output", "whip_custom", "bearer_token"),
    };
    if !output_id_available(output_id) {
        return match target.protocol {
            StreamProtocol::Rtmp => Ok(std::ptr::null_mut()),
            StreamProtocol::Srt => Err("this build of OBS has no SRT support".to_string()),
            StreamProtocol::Whip => {
                Err("this build of OBS has no WHIP support (obs-webrtc module)".to_string())
            }
        };
    }
    let whip = target.protocol == StreamProtocol::Whip;
    // SAFETY: plain libobs object creation; every path releases what it made.
    unsafe {
        let settings = revo_lib::obs::obs_data_create();
        if settings.is_null() {
            return Ok(std::ptr::null_mut());
        }
        for (name, value) in [("server", &target.server), (key_name, &target.key)] {
            let name = crate::utils::cstr::lossy(name);
            let value = crate::utils::cstr::lossy(value);
            revo_lib::obs::obs_data_set_string(settings, name.as_ptr(), value.as_ptr());
        }
        let service_id = crate::utils::cstr::lossy(service_id);
        let service = revo_lib::obs::obs_service_create(
            service_id.as_ptr(),
            c"revo_service".as_ptr(),
            settings,
            std::ptr::null_mut(),
        );
        revo_lib::obs::obs_data_release(settings);
        if service.is_null() {
            return Ok(std::ptr::null_mut());
        }

        let output_id = crate::utils::cstr::lossy(output_id);
        let output = revo_lib::obs::obs_output_create(
            output_id.as_ptr(),
            c"revo_stream".as_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        );
        if output.is_null() {
            revo_lib::obs::obs_service_release(service);
            return Ok(std::ptr::null_mut());
        }

        let video_encoder = create_configured_video_encoder(config, preference);
        // WebRTC carries Opus; everything else AAC.
        let codec = if whip { "opus" } else { "aac" };
        let audio_encoder = create_track_encoder(config, &config.tracks[0], Some(codec));
        if video_encoder.is_null() || audio_encoder.is_null() {
            if !video_encoder.is_null() {
                revo_lib::obs::obs_encoder_release(video_encoder);
            }
            if !audio_encoder.is_null() {
                revo_lib::obs::obs_encoder_release(audio_encoder);
            }
            revo_lib::obs::obs_output_release(output);
            revo_lib::obs::obs_service_release(service);
            return Ok(std::ptr::null_mut());
        }
        if whip {
            // Browsers cannot decode B-frames over WebRTC, and late viewers
            // need the headers repeated.
            let overrides = revo_lib::obs::obs_data_create();
            revo_lib::obs::obs_data_set_int(overrides, c"bf".as_ptr(), 0);
            revo_lib::obs::obs_data_set_bool(overrides, c"repeat_headers".as_ptr(), true);
            revo_lib::obs::obs_encoder_update(video_encoder, overrides);
            revo_lib::obs::obs_data_release(overrides);
        }

        revo_lib::obs::obs_encoder_set_video(video_encoder, revo_lib::obs::obs_get_video());
        revo_lib::obs::obs_encoder_set_audio(audio_encoder, revo_lib::obs::obs_get_audio());
        revo_lib::obs::obs_output_set_video_encoder(output, video_encoder);
        revo_lib::obs::obs_output_set_audio_encoder(output, audio_encoder, 0);
        revo_lib::obs::obs_output_set_service(output, service);

        *out_service = service;
        *out_video_encoder = video_encoder;
        *out_audio_encoder = audio_encoder;
        Ok(output)
    }
}

/// FFmpeg container for a recording path.
pub fn recording_format(path: &std::path::Path) -> Result<&'static str, String> {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "mp4" | "m4v" => Ok("mp4"),
        "mkv" => Ok("matroska"),
        "mov" => Ok("mov"),
        "flv" => Ok("flv"),
        "ts" => Ok("mpegts"),
        _ => Err(format!(
            "recording to .{extension} is not supported; use mp4, mkv, mov, flv, or ts"
        )),
    }
}

#[cfg(test)]
#[test]
fn the_container_follows_the_file_extension() {
    let format = |name: &str| recording_format(std::path::Path::new(name));
    assert_eq!(format("a.MKV"), Ok("matroska"));
    assert_eq!(format("a.ts"), Ok("mpegts"));
    assert!(format("a.webm").is_err());
    let safe = |name: &str| crash_safe_output_id(std::path::Path::new(name));
    assert_eq!(safe("a.MP4"), Some("mp4_output"));
    assert_eq!(safe("a.mov"), Some("mov_output"));
    // These survive a crash as they are.
    assert_eq!(safe("a.mkv"), None);
}
