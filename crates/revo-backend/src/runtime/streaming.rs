#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamProtocol {
    /// RTMP and RTMPS.
    Rtmp,
    Srt,
    /// WebRTC ingest over HTTP(S); the key is a bearer token.
    Whip,
}

/// Where a stream goes. Server and key stay separate: a key may itself contain
/// slashes, so they cannot be recovered from a joined URL.
#[derive(Debug, PartialEq, Eq)]
pub struct StreamTarget {
    pub protocol: StreamProtocol,
    pub server: String,
    pub key: String,
}

impl StreamTarget {
    /// Builds the target from the two settings fields. With only one of them
    /// filled in, it is a complete URL; for RTMP that URL ends in the key.
    pub fn new(url: &str, key: &str) -> Result<Self, String> {
        let (url, key) = (url.trim(), key.trim());
        if url.contains('\0') || key.contains('\0') {
            return Err("stream URL or key contains a NUL character".to_string());
        }
        let (address, key) = match (url.is_empty(), key.is_empty()) {
            (true, true) => return Err("no streaming service is configured".to_string()),
            (true, false) => (key, ""),
            _ => (url, key),
        };
        let parsed =
            url::Url::parse(address).map_err(|error| format!("invalid stream URL: {error}"))?;
        if parsed.host_str().map_or(true, str::is_empty) {
            return Err("the stream URL has no server".to_string());
        }
        let target = |protocol, server: &str, key: &str| Self {
            protocol,
            server: server.to_string(),
            key: key.to_string(),
        };
        match parsed.scheme() {
            "rtmp" | "rtmps" if key.is_empty() => {
                let (server, key) = split_rtmp(address);
                Ok(target(StreamProtocol::Rtmp, server, key))
            }
            "rtmp" | "rtmps" => {
                let server = address.trim_end_matches('/');
                Ok(target(StreamProtocol::Rtmp, server, key))
            }
            // The key is the stream id. libobs passes it on verbatim, while one
            // put into the URL would not be percent-decoded.
            "srt" => {
                if parsed.port().is_none() {
                    return Err("an SRT URL needs a port, e.g. srt://host:9000".to_string());
                }
                if !key.is_empty() && parsed.query_pairs().any(|(name, _)| name == "streamid") {
                    return Err(
                        "the SRT URL already has a streamid; clear the stream key".to_string()
                    );
                }
                Ok(target(StreamProtocol::Srt, address, key))
            }
            "http" | "https" => Ok(target(StreamProtocol::Whip, address, key)),
            other => Err(format!(
                "streaming over {other}:// is not supported; use rtmp://, rtmps://, srt://, \
                 or an http(s):// WHIP address"
            )),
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

/// Splits at the last slash of the path; the query belongs to the key.
fn split_rtmp(full: &str) -> (&str, &str) {
    let authority = full.find("://").map_or(0, |at| at + 3);
    let path_end = full.find('?').unwrap_or(full.len());
    match full[..path_end].rfind('/').filter(|at| *at >= authority) {
        Some(at) => (&full[..at], &full[at + 1..]),
        None => (full, ""),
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
    let config = crate::settings::output_config::EncoderConfig::streaming(
        &crate::settings::core::settings_get()?,
    );
    config.check_available()?;
    let mut preference = runtime.video_encoder_preference;
    for _attempt in 0..3 {
        let mut service = std::ptr::null_mut();
        let mut video_encoder = std::ptr::null_mut();
        let mut audio_encoder = std::ptr::null_mut();
        let output = super::encoders::create_service_stream_output(
            target,
            &mut service,
            &mut video_encoder,
            &mut audio_encoder,
            preference,
            &config,
        )?;
        let output = if output.is_null() && target.protocol == StreamProtocol::Rtmp {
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

        config.apply(video_encoder);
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
    use super::{StreamProtocol, StreamTarget};

    fn target(url: &str, key: &str) -> (StreamProtocol, String, String) {
        let target = StreamTarget::new(url, key).unwrap();
        (target.protocol, target.server, target.key)
    }

    #[test]
    fn rtmp_keys_with_slashes_and_queries_stay_whole() {
        let rtmp = |server: &str, key: &str| (StreamProtocol::Rtmp, server.into(), key.into());
        let app = "rtmp://host/app";
        assert_eq!(target("rtmp://host/app/", "a/b/c"), rtmp(app, "a/b/c"));
        for (url, key) in [
            ("rtmp://host/app/k?x=a/b", ""),
            ("", "rtmp://host/app/k?x=a/b"),
        ] {
            assert_eq!(target(url, key), rtmp(app, "k?x=a/b"));
        }
        assert_eq!(target("rtmps://host", ""), rtmp("rtmps://host", ""));
        let joined = StreamTarget::new(app, "a/b").unwrap().full_url();
        assert_eq!(joined, "rtmp://host/app/a/b");
    }

    #[test]
    fn srt_keys_are_passed_on_verbatim() {
        let srt = |server: &str, key: &str| (StreamProtocol::Srt, server.into(), key.into());
        assert_eq!(target("srt://host:9000", ""), srt("srt://host:9000", ""));
        assert_eq!(
            target("srt://host:9000?latency=200", "publish:a/b&c"),
            srt("srt://host:9000?latency=200", "publish:a/b&c")
        );
        let given = "srt://host:9000?streamid=x";
        assert_eq!(target("", given), srt(given, ""));
    }

    #[test]
    fn web_addresses_are_whip_with_the_key_as_token() {
        let url = "https://host/app/whip";
        assert_eq!(
            target(url, "token"),
            (StreamProtocol::Whip, url.into(), "token".into())
        );
        assert_eq!(
            target("", url),
            (StreamProtocol::Whip, url.into(), "".into())
        );
    }

    #[test]
    fn unusable_targets_are_refused_with_a_reason() {
        for (url, key, reason) in [
            ("", "", "no streaming service"),
            ("", "just-a-key", "invalid stream URL"),
            ("ftp://host/live", "k", "not supported"),
            ("srt://host", "k", "needs a port"),
            ("srt://host:1?streamid=a", "k", "already has a streamid"),
            ("rtmp://host/a\0b", "", "NUL"),
        ] {
            let error = StreamTarget::new(url, key).unwrap_err();
            assert!(error.contains(reason), "{url}: {error}");
        }
    }
}
