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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EncoderConfig {
    pub video_kbps: u32,
    pub keyframe_seconds: u32,
    /// libobs encoder ids; none means the general preference, and AAC.
    pub video_encoder: Option<String>,
    pub audio_encoder: Option<String>,
    pub rate_control: Option<RateControl>,
    pub profile: Option<String>,
    /// x264 only.
    pub preset: Option<String>,
    pub tune: Option<String>,
    pub extra_options: Option<String>,
    /// Audio tracks, the first of which always exists.
    pub tracks: Vec<AudioTrack>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RateControl {
    Cbr,
    Vbr,
    /// Constant quality.
    Cqp,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioTrack {
    /// Mixer the track records, from 0.
    pub mixer: usize,
    pub name: String,
    pub kbps: u32,
}

/// Quality of [`RateControl::Cqp`]; visually close to lossless for screens.
const CONSTANT_QUALITY: i64 = 20;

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

/// Encoder id for what a setting calls it. Older settings store FFmpeg's names.
fn encoder_id(value: &str) -> &str {
    match value {
        "x264" => "obs_x264",
        "h264_nvenc" => "obs_nvenc_h264_tex",
        "aac" | "mp4_aac" => "ffmpeg_aac",
        "opus" => "ffmpeg_opus",
        other => other,
    }
}

fn encoder(settings: &AppSettings, key: &str) -> Option<String> {
    text(settings, key)
        .filter(|value| !value.eq_ignore_ascii_case("auto"))
        .map(|value| encoder_id(value).to_string())
}

fn owned(settings: &AppSettings, key: &str) -> Option<String> {
    text(settings, key).map(|value| value.replace('\0', ""))
}

/// Track 1, and those of 2 to 5 that were given a name.
fn audio_tracks(settings: &AppSettings) -> Vec<AudioTrack> {
    (0..5)
        .filter_map(|mixer| {
            let key = |part| format!("audio_channel_{}_{part}", mixer + 1);
            let name = owned(settings, &key("name"));
            if mixer > 0 && name.is_none() {
                return None;
            }
            Some(AudioTrack {
                mixer,
                name: name.unwrap_or_else(|| format!("Track {}", mixer + 1)),
                kbps: number(settings, &key("bitrate"), 32..=512).unwrap_or(160),
            })
        })
        .collect()
}

impl EncoderConfig {
    pub fn streaming(settings: &AppSettings) -> Self {
        // Hidden options must not act behind the user's back.
        let advanced = enabled(settings, "streaming_advanced");
        let extra = |key| owned(settings, key).filter(|_| advanced);
        let mut tracks = audio_tracks(settings);
        tracks.truncate(1);
        Self {
            video_kbps: number(settings, "streaming_bitrate", 100..=100_000).unwrap_or(2500),
            keyframe_seconds: number(settings, "streaming_keyframe_interval", 1..=20).unwrap_or(2),
            video_encoder: encoder(settings, "streaming_video_encoder"),
            audio_encoder: encoder(settings, "streaming_audio_encoder"),
            rate_control: extra("streaming_rate_control").and_then(|value| {
                match value.to_ascii_uppercase().as_str() {
                    "CBR" => Some(RateControl::Cbr),
                    "VBR" => Some(RateControl::Vbr),
                    "CQP" | "CRF" => Some(RateControl::Cqp),
                    _ => None,
                }
            }),
            profile: owned(settings, "streaming_profile"),
            preset: extra("streaming_cpu_preset"),
            tune: extra("streaming_tune").map(|tune| match tune.as_str() {
                "none" => String::new(),
                _ => tune,
            }),
            extra_options: extra("streaming_extra_options"),
            tracks,
        }
    }

    /// Recording has its own encoders, bitrates, and tracks; what it has not
    /// matches the stream.
    pub fn recording(settings: &AppSettings) -> Self {
        let stream = Self::streaming(settings);
        let advanced = enabled(settings, "record_advanced");
        let own = |key| encoder(settings, key).filter(|_| advanced);
        let mut tracks = audio_tracks(settings);
        if let Some(kbps) = number(settings, "record_custom_audio_bitrate", 32..=512) {
            tracks[0].kbps = kbps;
        }
        Self {
            video_kbps: number(settings, "record_custom_video_bitrate", 100..=400_000)
                .unwrap_or(stream.video_kbps),
            video_encoder: own("record_video_encoder").or(stream.video_encoder.clone()),
            audio_encoder: own("record_audio_encoder").or(stream.audio_encoder.clone()),
            tracks,
            ..stream
        }
    }

    /// Refuses encoders this OBS does not have, instead of silently using
    /// another one.
    pub fn check_available(&self) -> Result<(), String> {
        let chosen = [
            ("video", &self.video_encoder),
            ("audio", &self.audio_encoder),
        ];
        for (kind, id) in chosen {
            let missing = id
                .as_deref()
                .filter(|id| !crate::runtime::encoders::encoder_id_available(id));
            if let Some(id) = missing {
                return Err(format!(
                    "the {kind} encoder '{id}' is not available on this computer"
                ));
            }
        }
        Ok(())
    }

    /// Applies the values to encoders that have not been started.
    pub fn apply(&self, video: *mut revo_lib::obs::obs_encoder) {
        if video.is_null() {
            return;
        }
        // SAFETY: the caller owns the encoder; libobs copies every value.
        unsafe {
            let id = revo_lib::obs::obs_encoder_get_id(video);
            let x264 = !id.is_null()
                && std::ffi::CStr::from_ptr(id)
                    .to_string_lossy()
                    .contains("x264");
            let data = revo_lib::obs::obs_data_create();
            let int = |key: &std::ffi::CStr, value: i64| {
                revo_lib::obs::obs_data_set_int(data, key.as_ptr(), value)
            };
            let string = |key: &std::ffi::CStr, value: &str| {
                let value = crate::utils::cstr::lossy(value);
                revo_lib::obs::obs_data_set_string(data, key.as_ptr(), value.as_ptr())
            };
            int(c"bitrate", self.video_kbps.into());
            int(c"buffer_size", self.video_kbps.into());
            int(c"max_bitrate", (self.video_kbps * 3 / 2).into());
            int(c"keyint_sec", self.keyframe_seconds.into());
            if let Some(profile) = &self.profile {
                string(c"profile", profile);
            }
            if let Some(rate_control) = self.rate_control {
                let name = match rate_control {
                    RateControl::Cbr => "CBR",
                    RateControl::Vbr => "VBR",
                    RateControl::Cqp if x264 => "CRF",
                    RateControl::Cqp => "CQP",
                };
                string(c"rate_control", name);
                int(c"crf", CONSTANT_QUALITY);
                int(c"cqp", CONSTANT_QUALITY);
                int(c"qp", CONSTANT_QUALITY);
                if rate_control != RateControl::Cbr {
                    // The defaults force a constant bitrate.
                    string(c"x264opts", "");
                }
            }
            if x264 {
                for (key, value) in [(c"preset", &self.preset), (c"tune", &self.tune)] {
                    if let Some(value) = value {
                        string(key, value);
                    }
                }
                if let Some(options) = &self.extra_options {
                    string(c"x264opts", options);
                }
            }
            revo_lib::obs::obs_encoder_update(video, data);
            revo_lib::obs::obs_data_release(data);
        }
    }
}

/// How a recording is written, apart from its encoders.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecordingConfig {
    /// Container, as a file extension.
    pub format: Option<String>,
    pub no_spaces: bool,
    pub muxer_settings: Option<String>,
    pub split: Option<SplitConfig>,
    pub custom: Option<CustomOutput>,
}

/// When a recording continues in a new file. The user can always ask for one;
/// a limit of zero is none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SplitConfig {
    pub minutes: u32,
    pub mb: u32,
}

/// Recording through FFmpeg with its own encoders, to a file or a URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomOutput {
    /// Empty: the usual recording path.
    pub target: String,
    pub is_url: bool,
    pub container: String,
    pub video_encoder: String,
    pub video_settings: String,
    pub audio_encoder: String,
    pub audio_settings: String,
}

pub const RECORDING_FORMATS: [&str; 5] = ["mkv", "mp4", "mov", "flv", "ts"];

impl RecordingConfig {
    pub fn from_settings(settings: &AppSettings) -> Self {
        let format = |key| {
            text(settings, key)
                .map(str::to_ascii_lowercase)
                .filter(|format| RECORDING_FORMATS.contains(&format.as_str()))
        };
        let custom = enabled(settings, "record_custom_output").then(|| {
            let value = |key, default: &str| owned(settings, key).unwrap_or_else(|| default.into());
            CustomOutput {
                target: value("record_custom_path", ""),
                is_url: text(settings, "record_custom_type") == Some("url"),
                container: format("record_custom_container").unwrap_or_else(|| "mkv".into()),
                video_encoder: value("record_custom_video_encoder", "libx264"),
                video_settings: value("record_custom_video_settings", ""),
                audio_encoder: value("record_custom_audio_encoder", "aac"),
                audio_settings: value("record_custom_audio_settings", ""),
            }
        });
        Self {
            format: format("record_format"),
            no_spaces: enabled(settings, "record_no_spaces"),
            muxer_settings: owned(settings, "record_muxer_settings")
                .filter(|_| enabled(settings, "record_advanced")),
            split: enabled(settings, "record_split").then(|| SplitConfig {
                minutes: number(settings, "record_split_minutes", 1..=1440).unwrap_or(0),
                mb: number(settings, "record_split_mb", 20..=1_000_000).unwrap_or(0),
            }),
            custom,
        }
    }

    /// The configured path with the chosen container and naming.
    pub fn path(&self, configured: &str) -> String {
        let custom = self.custom.as_ref().filter(|custom| !custom.is_url);
        let mut path = custom
            .map(|custom| custom.target.as_str())
            .filter(|target| !target.is_empty())
            .unwrap_or(configured)
            .trim()
            .to_string();
        let format = custom
            .map(|custom| &custom.container)
            .or(self.format.as_ref());
        let is_dir = path.ends_with(['/', '\\']) || std::path::Path::new(&path).is_dir();
        if let Some(format) = format {
            path = if is_dir {
                let dir = std::path::Path::new(&path);
                dir.join(format!("RevoRecord.{format}"))
            } else {
                std::path::Path::new(&path).with_extension(format)
            }
            .to_string_lossy()
            .into_owned();
        }
        if self.no_spaces {
            // Only the name: the folders exist as they are.
            let cut = path.rfind(['/', '\\']).map_or(0, |at| at + 1);
            let name = path.split_off(cut).replace(' ', "_");
            path.push_str(&name);
        }
        path
    }
}

/// The replay buffer: how much of the past it keeps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplayConfig {
    pub seconds: u32,
    /// Memory it may take; reached first, it shortens the replay.
    pub max_mb: u32,
}

impl ReplayConfig {
    pub fn from_settings(settings: &AppSettings) -> Self {
        Self {
            seconds: number(settings, "replay_seconds", 5..=3600).unwrap_or(30),
            max_mb: number(settings, "replay_max_mb", 16..=16_384).unwrap_or(512),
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
        assert_eq!((config.video_kbps, config.tracks[0].kbps), (40_000, 320));
    }

    #[test]
    fn hidden_options_do_not_act() {
        let profile = |advanced: &str| {
            settings(serde_json::json!({
                "streaming_advanced": advanced,
                "streaming_rate_control": "VBR",
                "streaming_cpu_preset": "faster",
                "streaming_tune": "none",
                "streaming_video_encoder": "x264",
                "record_advanced": advanced,
                "record_video_encoder": "h264_vaapi",
                "record_muxer_settings": "movflags=faststart",
            }))
        };
        let off = EncoderConfig::streaming(&profile("false"));
        assert_eq!((off.rate_control, off.preset), (None, None));
        assert_eq!(off.video_encoder.as_deref(), Some("obs_x264"));
        assert_eq!(
            EncoderConfig::recording(&profile("false"))
                .video_encoder
                .as_deref(),
            Some("obs_x264")
        );
        let on = EncoderConfig::streaming(&profile("true"));
        assert_eq!(on.rate_control, Some(RateControl::Vbr));
        assert_eq!(on.tune.as_deref(), Some(""));
        assert_eq!(
            EncoderConfig::recording(&profile("true"))
                .video_encoder
                .as_deref(),
            Some("h264_vaapi")
        );
        assert!(RecordingConfig::from_settings(&profile("false"))
            .muxer_settings
            .is_none());
    }

    #[test]
    fn only_named_tracks_are_recorded_and_the_stream_has_one() {
        let settings = settings(serde_json::json!({
            "audio_channel_1_bitrate": "128",
            "audio_channel_3_name": "Mic",
            "audio_channel_3_bitrate": "320",
            "audio_channel_4_bitrate": "320",
        }));
        let tracks = EncoderConfig::recording(&settings).tracks;
        let tracks: Vec<_> = tracks.iter().map(|t| (t.mixer, t.kbps)).collect();
        assert_eq!(tracks, [(0, 128), (2, 320)]);
        assert_eq!(EncoderConfig::streaming(&settings).tracks.len(), 1);
    }

    #[test]
    fn the_replay_length_is_kept_within_limits() {
        let config = |profile| {
            let config = ReplayConfig::from_settings(&settings(profile));
            (config.seconds, config.max_mb)
        };
        assert_eq!(config(serde_json::json!({})), (30, 512));
        let set = serde_json::json!({"replay_seconds": "90", "replay_max_mb": "1024"});
        assert_eq!(config(set), (90, 1024));
        let bad = serde_json::json!({"replay_seconds": "0", "replay_max_mb": "x"});
        assert_eq!(config(bad), (30, 512));
    }

    #[test]
    fn recordings_split_only_when_asked_to() {
        let split = |profile| RecordingConfig::from_settings(&settings(profile)).split;
        let off = serde_json::json!({"record_split_minutes": "10"});
        assert_eq!(split(off), None);
        let by_hand = serde_json::json!({"record_split": "true", "record_split_mb": "1"});
        assert_eq!(split(by_hand), Some(SplitConfig::default()));
        let both = serde_json::json!({
            "record_split": "true", "record_split_minutes": "10", "record_split_mb": "4000",
        });
        let limits = SplitConfig {
            minutes: 10,
            mb: 4000,
        };
        assert_eq!(split(both), Some(limits));
    }

    #[test]
    fn recording_paths_follow_format_and_naming() {
        let path = |profile, configured| {
            RecordingConfig::from_settings(&settings(profile)).path(configured)
        };
        let none = serde_json::json!({});
        assert_eq!(path(none, "/v/my rec.mp4"), "/v/my rec.mp4");
        let format = serde_json::json!({"record_format": "mkv", "record_no_spaces": "true"});
        assert_eq!(path(format, "/my dir/my rec.mp4"), "/my dir/my_rec.mkv");
        let bad = serde_json::json!({"record_format": "webm"});
        assert_eq!(path(bad, "/v/a.mp4"), "/v/a.mp4");
        let custom = serde_json::json!({"record_custom_output": "true",
            "record_custom_path": "/c/x.y", "record_custom_container": "ts"});
        assert_eq!(path(custom, "/v/a.mp4"), "/c/x.ts");
    }
}
