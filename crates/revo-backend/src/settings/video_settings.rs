use super::output_config::VideoConfig;

/// Applies a video configuration to a running libobs. Does nothing when it is
/// already in effect.
pub fn apply_video_config(
    runtime: &mut crate::ObsRuntime,
    config: VideoConfig,
) -> Result<(), String> {
    if runtime.video_config == Some(config) {
        return Ok(());
    }
    if !runtime.output_record.is_null()
        || !runtime.output_stream.is_null()
        || runtime.replay.is_some()
        || runtime.virtual_camera.is_some()
    {
        return Err(
            "Cannot change video settings while recording, streaming, keeping a replay, or \
             showing the virtual camera"
                .to_string(),
        );
    }
    // obs_reset_video frees graphics resources — drop the texrender first so
    // the preview re-creates it lazily instead of using a dangling pointer.
    crate::runtime::preview::destroy_preview_renderer(runtime);
    if !crate::runtime::helpers::reset_video(&config) {
        return Err("obs_reset_video failed".to_string());
    }
    runtime.scene_resolution = format!("{}x{}", config.base.0, config.base.1);
    runtime.video_config = Some(config);
    Ok(())
}

pub fn set_scene_resolution(
    runtime: &mut crate::ObsRuntime,
    resolution: String,
) -> Result<String, String> {
    let base = revo_core::planner::parse_resolution(&resolution)
        .ok_or_else(|| "Invalid resolution format".to_string())?;
    let current = runtime
        .video_config
        .unwrap_or_else(|| VideoConfig::from_settings(&revo_core::settings::default_settings()));
    let config = VideoConfig {
        base,
        output: base,
        ..current
    };
    apply_video_config(runtime, config)?;
    Ok(format!("Resolution set to {}x{}", base.0, base.1))
}
