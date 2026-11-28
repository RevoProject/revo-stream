/// Where a stream goes. Server and key stay separate: a key may itself contain
/// slashes, so they cannot be recovered from a joined URL.
#[derive(Debug, PartialEq, Eq)]
pub struct StreamTarget {
    pub server: String,
    pub key: String,
}

impl StreamTarget {
    /// Builds the target from the two settings fields. With only one of them
    /// filled in, it is a complete URL ending in the key.
    pub fn new(url: &str, key: &str) -> Result<Self, String> {
        let (url, key) = (url.trim(), key.trim());
        if url.contains('\0') || key.contains('\0') {
            return Err("stream URL or key contains a NUL character".to_string());
        }
        let target = match (url.is_empty(), key.is_empty()) {
            (true, true) => return Err("no streaming service is configured".to_string()),
            (false, false) => Self {
                server: url.trim_end_matches('/').to_string(),
                key: key.to_string(),
            },
            (false, true) => Self::split(url),
            (true, false) => Self::split(key),
        };
        let parsed = url::Url::parse(&target.server)
            .map_err(|error| format!("invalid stream URL: {error}"))?;
        if !matches!(parsed.scheme(), "rtmp" | "rtmps") {
            return Err(format!(
                "streaming over {}:// is not supported; use rtmp:// or rtmps://",
                parsed.scheme()
            ));
        }
        if parsed.host_str().map_or(true, str::is_empty) {
            return Err("the stream URL has no server".to_string());
        }
        Ok(target)
    }

    /// Splits at the last slash of the path; the query belongs to the key.
    fn split(full: &str) -> Self {
        let authority = full.find("://").map_or(0, |at| at + 3);
        let path_end = full.find('?').unwrap_or(full.len());
        match full[..path_end].rfind('/').filter(|at| *at >= authority) {
            Some(at) => Self {
                server: full[..at].to_string(),
                key: full[at + 1..].to_string(),
            },
            None => Self {
                server: full.to_string(),
                key: String::new(),
            },
        }
    }

    /// Joined form for outputs that take a single URL.
    pub fn full_url(&self) -> String {
        if self.key.is_empty() {
            self.server.clone()
        } else {
            format!("{}/{}", self.server, self.key)
        }
    }
}

pub fn start_streaming(
    runtime: &mut crate::ObsRuntime,
    stream_url: String,
) -> Result<String, String> {
    start_streaming_to(runtime, &StreamTarget::new(&stream_url, "")?)
}

pub fn start_streaming_to(
    runtime: &mut crate::ObsRuntime,
    target: &StreamTarget,
) -> Result<String, String> {
    // One that ended on its own must not block a new stream.
    super::output_monitor::poll(runtime);
    if !runtime.output_stream.is_null() {
        return Ok("Streaming already active".to_string());
    }

    runtime.stream_failure = None;
    let mut preference = runtime.video_encoder_preference;
    for _attempt in 0..3 {
        let mut service = std::ptr::null_mut();
        let mut video_encoder = std::ptr::null_mut();
        let mut audio_encoder = std::ptr::null_mut();
        let output = super::encoders::create_rtmp_stream_output(
            target,
            &mut service,
            &mut video_encoder,
            &mut audio_encoder,
            preference,
        );
        let output = if output.is_null() {
            super::encoders::create_ffmpeg_stream_output(&target.full_url())
        } else {
            output
        };
        if output.is_null() {
            return Err("failed to create stream output".to_string());
        }

        let flags = unsafe { revo_lib::obs::obs_output_get_flags(output) };
        if (flags & revo_lib::obs::OBS_OUTPUT_ENCODED) == 0 {
            unsafe {
                revo_lib::obs::obs_output_set_media(
                    output,
                    revo_lib::obs::obs_get_video(),
                    revo_lib::obs::obs_get_audio(),
                )
            };
        }

        // SAFETY: dropped before the output is released on every path.
        let monitor = unsafe { super::output_monitor::OutputMonitor::attach(output) };
        if unsafe { revo_lib::obs::obs_output_start(output) } {
            runtime.output_stream = output;
            runtime.stream_monitor = Some(monitor);
            runtime.stream_service = service;
            runtime.stream_video_encoder = video_encoder;
            runtime.stream_audio_encoder = audio_encoder;
            return Ok("Streaming started".to_string());
        }

        let last_error = unsafe {
            super::helpers::cstr_to_string(revo_lib::obs::obs_output_get_last_error(output))
        };
        let hardware_encoder = super::encoders::is_hardware_video_encoder(video_encoder);
        let texture_nvenc = super::encoders::is_texture_nvenc_encoder(video_encoder);
        drop(monitor);
        unsafe {
            revo_lib::obs::obs_output_release(output);
            if !service.is_null() {
                revo_lib::obs::obs_service_release(service);
            }
            if !video_encoder.is_null() {
                revo_lib::obs::obs_encoder_release(video_encoder);
            }
            if !audio_encoder.is_null() {
                revo_lib::obs::obs_encoder_release(audio_encoder);
            }
        }

        if texture_nvenc && !matches!(preference, crate::VideoEncoderPreference::NvencLegacy) {
            eprintln!(
				"[stream] texture NVENC start failed ({last_error}); retrying with legacy/non-texture NVENC"
			);
            preference = crate::VideoEncoderPreference::NvencLegacy;
            continue;
        }
        if hardware_encoder && !matches!(preference, crate::VideoEncoderPreference::Software) {
            eprintln!("[stream] hardware encoder start failed ({last_error}); retrying with x264");
            preference = crate::VideoEncoderPreference::Software;
            continue;
        }
        return Err(format!("stream start failed: {last_error}"));
    }
    Err("stream start failed with every available encoder".to_string())
}

pub fn stop_streaming(runtime: &mut crate::ObsRuntime) -> Result<String, String> {
    if runtime.output_stream.is_null() {
        return Ok("Streaming not active".to_string());
    }
    super::helpers::stop_streaming_internal(runtime);
    Ok("Streaming stopped".to_string())
}

#[cfg(test)]
mod tests {
    use super::StreamTarget;

    fn target(url: &str, key: &str) -> (String, String) {
        let target = StreamTarget::new(url, key).unwrap();
        (target.server, target.key)
    }

    #[test]
    fn keys_with_slashes_and_queries_stay_whole() {
        let app = "rtmp://host/app";
        assert_eq!(
            target("rtmp://host/app/", "a/b/c"),
            (app.into(), "a/b/c".into())
        );
        for (url, key) in [
            ("rtmp://host/app/k?x=a/b", ""),
            ("", "rtmp://host/app/k?x=a/b"),
        ] {
            assert_eq!(target(url, key), (app.into(), "k?x=a/b".into()));
        }
        assert_eq!(target("rtmp://host", ""), ("rtmp://host".into(), "".into()));
        let joined = StreamTarget::new(app, "a/b").unwrap().full_url();
        assert_eq!(joined, "rtmp://host/app/a/b");
    }

    #[test]
    fn unusable_targets_are_refused_with_a_reason() {
        for (url, key, reason) in [
            ("", "", "no streaming service"),
            ("", "just-a-key", "invalid stream URL"),
            ("https://host/live", "k", "not supported"),
            ("srt://host:9000", "k", "not supported"),
            ("rtmp://host/a\0b", "", "NUL"),
        ] {
            let error = StreamTarget::new(url, key).unwrap_err();
            assert!(error.contains(reason), "{url}: {error}");
        }
    }
}
