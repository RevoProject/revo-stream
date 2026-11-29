//! Video, audio, and encoder parameters taken from the user's settings.
//!
//! Every value is validated here: they come from free-text fields, and libobs
//! either refuses or misbehaves on nonsense.

use revo_core::models::AppSettings;
use revo_core::planner::parse_resolution;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoConfig {
    /// Canvas.
    pub base: (u32, u32),
    /// What encoders receive.
    pub output: (u32, u32),
    /// Frames per second as a fraction.
    pub fps: (u32, u32),
    pub scale: ScaleFilter,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScaleFilter {
    Bilinear,
    Area,
    Bicubic,
    Lanczos,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EncoderConfig {
    pub video_kbps: u32,
    pub audio_kbps: u32,
    pub keyframe_seconds: u32,
}

const DEFAULT_SIZE: (u32, u32) = (1920, 1080);
const MAX_SIDE: u32 = 8192;

pub fn text<'a>(settings: &'a AppSettings, key: &str) -> Option<&'a str> {
    settings
        .ui_profile
        .as_ref()?
        .get(key)?
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn number(settings: &AppSettings, key: &str, range: std::ops::RangeInclusive<u32>) -> Option<u32> {
    text(settings, key)?
        .parse()
        .ok()
        .filter(|value| range.contains(value))
}

fn size(value: Option<&str>) -> Option<(u32, u32)> {
    let (width, height) = parse_resolution(value?)?;
    // Encoders need even dimensions.
    let (width, height) = (width & !1, height & !1);
    ((16..=MAX_SIDE).contains(&width) && (16..=MAX_SIDE).contains(&height))
        .then_some((width, height))
}

/// Accepts whole rates and the NTSC ones written as decimals.
fn rate(value: &str) -> Option<(u32, u32)> {
    match value.trim() {
        "23.976" => Some((24_000, 1001)),
        "29.97" => Some((30_000, 1001)),
        "59.94" => Some((60_000, 1001)),
        whole => fraction(whole.parse().ok()?, 1),
    }
}

fn fraction(numerator: u32, denominator: u32) -> Option<(u32, u32)> {
    let sane = denominator > 0
        && numerator >= denominator
        && u64::from(numerator) <= 240 * u64::from(denominator);
    sane.then_some((numerator, denominator))
}

impl VideoConfig {
    pub fn from_settings(settings: &AppSettings) -> Self {
        let base = size(settings.scene_resolution.as_deref())
            .or_else(|| size(text(settings, "video_base_resolution")))
            .unwrap_or(DEFAULT_SIZE);
        // Scaling up in the encoder path only wastes bitrate.
        let output = size(text(settings, "video_output_resolution"))
            .filter(|output| output.0 <= base.0 && output.1 <= base.1)
            .unwrap_or(base);
        let fps = match text(settings, "video_fps_type") {
            Some("Integer") => text(settings, "video_fps_integer").and_then(rate),
            Some("Fractional") => {
                let part = |key| number(settings, key, 1..=1_000_000);
                part("video_fps_fraction_numerator")
                    .zip(part("video_fps_fraction_denominator"))
                    .and_then(|(numerator, denominator)| fraction(numerator, denominator))
            }
            _ => text(settings, "video_fps_custom")
                .and_then(rate)
                .or_else(|| text(settings, "video_fps_common").and_then(rate)),
        };
        let scale = match text(settings, "video_downscale_filter")
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str()
        {
            "bilinear" => ScaleFilter::Bilinear,
            "area" => ScaleFilter::Area,
            "lanczos" => ScaleFilter::Lanczos,
            _ => ScaleFilter::Bicubic,
        };
        Self {
            base,
            output,
            fps: fps.unwrap_or((30, 1)),
            scale,
        }
    }
}

impl EncoderConfig {
    pub fn streaming(settings: &AppSettings) -> Self {
        Self {
            video_kbps: number(settings, "streaming_bitrate", 100..=100_000).unwrap_or(2500),
            audio_kbps: 160,
            keyframe_seconds: number(settings, "streaming_keyframe_interval", 1..=20).unwrap_or(2),
        }
    }

    /// Recording has its own bitrates; without them it matches the stream.
    pub fn recording(settings: &AppSettings) -> Self {
        let stream = Self::streaming(settings);
        Self {
            video_kbps: number(settings, "record_custom_video_bitrate", 100..=400_000)
                .unwrap_or(stream.video_kbps),
            audio_kbps: number(settings, "record_custom_audio_bitrate", 32..=512)
                .unwrap_or(stream.audio_kbps),
            ..stream
        }
    }

    /// Applies the values to encoders that have not been started.
    pub fn apply(
        &self,
        video: *mut revo_lib::obs::obs_encoder,
        audio: *mut revo_lib::obs::obs_encoder,
    ) {
        // SAFETY: the caller owns both encoders; null ones are skipped.
        unsafe {
            for (encoder, values) in [
                (
                    video,
                    &[
                        (c"bitrate", self.video_kbps),
                        (c"buffer_size", self.video_kbps),
                        (c"keyint_sec", self.keyframe_seconds),
                    ][..],
                ),
                (audio, &[(c"bitrate", self.audio_kbps)][..]),
            ] {
                if encoder.is_null() {
                    continue;
                }
                let data = revo_lib::obs::obs_data_create();
                for (key, value) in values {
                    revo_lib::obs::obs_data_set_int(data, key.as_ptr(), i64::from(*value));
                }
                revo_lib::obs::obs_encoder_update(encoder, data);
                revo_lib::obs::obs_data_release(data);
            }
        }
    }
}

/// Audio format of the session; takes effect when OBS starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioConfig {
    pub sample_rate: u32,
    pub speakers: revo_lib::obs::speaker_layout,
    /// Small, fixed buffering, for NDI and other network outputs.
    pub low_latency: bool,
}

impl AudioConfig {
    pub fn from_settings(settings: &AppSettings) -> Self {
        use revo_lib::obs::*;
        let layout = text(settings, "audio_channels").unwrap_or_default();
        Self {
            sample_rate: match text(settings, "audio_sample_rate") {
                Some("44100") => 44_100,
                _ => 48_000,
            },
            speakers: match layout.to_ascii_lowercase().as_str() {
                "mono" => speaker_layout_SPEAKERS_MONO,
                "2.1" => speaker_layout_SPEAKERS_2POINT1,
                "4.0" => speaker_layout_SPEAKERS_4POINT0,
                "4.1" => speaker_layout_SPEAKERS_4POINT1,
                "5.1" => speaker_layout_SPEAKERS_5POINT1,
                "7.1" => speaker_layout_SPEAKERS_7POINT1,
                _ => speaker_layout_SPEAKERS_STEREO,
            },
            low_latency: enabled(settings, "audio_low_latency"),
        }
    }
}

/// Whether a profile switch is on.
pub fn enabled(settings: &AppSettings, key: &str) -> bool {
    let value = settings.ui_profile.as_ref().and_then(|map| map.get(key));
    match value {
        Some(serde_json::Value::Bool(on)) => *on,
        Some(serde_json::Value::String(text)) => text.trim().eq_ignore_ascii_case("true"),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(profile: serde_json::Value) -> AppSettings {
        AppSettings {
            ui_profile: Some(profile),
            ..revo_core::settings::default_settings()
        }
    }

    #[test]
    fn video_follows_the_settings() {
        let config = VideoConfig::from_settings(&settings(serde_json::json!({
            "video_output_resolution": "1280x720",
            "video_fps_type": "Common",
            "video_fps_common": "59.94",
            "video_downscale_filter": "Lanczos",
        })));
        assert_eq!(config.base, (1920, 1080));
        assert_eq!(config.output, (1280, 720));
        assert_eq!(config.fps, (60_000, 1001));
        assert_eq!(config.scale, ScaleFilter::Lanczos);
        let fps = |profile| VideoConfig::from_settings(&settings(profile)).fps;
        assert_eq!(
            fps(serde_json::json!({"video_fps_type":"Integer","video_fps_integer":"50"})),
            (50, 1)
        );
        assert_eq!(
            fps(serde_json::json!({"video_fps_type":"Fractional",
                "video_fps_fraction_numerator":"24000","video_fps_fraction_denominator":"1001"})),
            (24_000, 1001)
        );
    }

    #[test]
    fn nonsense_falls_back_to_working_values() {
        let mut broken = settings(serde_json::json!({
            "video_output_resolution": "99999x1",
            "video_fps_type": "Fractional",
            "video_fps_fraction_numerator": "1",
            "video_fps_fraction_denominator": "0",
            "streaming_bitrate": "fast",
            "streaming_keyframe_interval": "0",
            "audio_sample_rate": "1",
        }));
        broken.scene_resolution = Some("1921x1081".into());
        let config = VideoConfig::from_settings(&broken);
        assert_eq!((config.base, config.output), ((1920, 1080), (1920, 1080)));
        assert_eq!(config.fps, (30, 1));
        let encoder = EncoderConfig::streaming(&broken);
        assert_eq!((encoder.video_kbps, encoder.keyframe_seconds), (2500, 2));
        let audio = AudioConfig::from_settings(&broken);
        assert_eq!(audio.sample_rate, 48_000);
        assert_eq!(
            audio.speakers,
            revo_lib::obs::speaker_layout_SPEAKERS_STEREO
        );
        assert!(!audio.low_latency);
        broken.ui_profile = None;
        assert_eq!(VideoConfig::from_settings(&broken).fps, (30, 1));
    }

    #[test]
    fn recording_bitrates_default_to_the_stream() {
        let same = settings(serde_json::json!({"streaming_bitrate": "6000"}));
        assert_eq!(EncoderConfig::recording(&same).video_kbps, 6000);
        let own = settings(serde_json::json!({
            "streaming_bitrate": "6000",
            "record_custom_video_bitrate": "40000",
            "record_custom_audio_bitrate": "320",
        }));
        let config = EncoderConfig::recording(&own);
        assert_eq!((config.video_kbps, config.audio_kbps), (40_000, 320));
    }
}
