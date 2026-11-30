//! Playback of media sources: what plays, how far, and the controls.

use revo_core::service::{MediaAction, MediaState, MediaStatus};

/// Whether libobs lets this source be played, paused and seeked.
///
/// # Safety
/// `source` must be alive.
unsafe fn controllable(source: *mut revo_lib::obs::obs_source) -> bool {
    revo_lib::obs::obs_source_get_output_flags(source)
        & revo_lib::obs::OBS_SOURCE_CONTROLLABLE_MEDIA
        != 0
}

fn state_of(raw: revo_lib::obs::obs_media_state) -> MediaState {
    use revo_lib::obs::*;
    match raw {
        x if x == obs_media_state_OBS_MEDIA_STATE_PLAYING => MediaState::Playing,
        x if x == obs_media_state_OBS_MEDIA_STATE_PAUSED => MediaState::Paused,
        x if x == obs_media_state_OBS_MEDIA_STATE_OPENING
            || x == obs_media_state_OBS_MEDIA_STATE_BUFFERING =>
        {
            MediaState::Loading
        }
        x if x == obs_media_state_OBS_MEDIA_STATE_ENDED => MediaState::Ended,
        x if x == obs_media_state_OBS_MEDIA_STATE_ERROR => MediaState::Error,
        _ => MediaState::Stopped,
    }
}

/// The playback of every source in the current scene that has any.
pub fn statuses(runtime: &crate::ObsRuntime, sources: &[crate::SourceInfo]) -> Vec<MediaStatus> {
    sources
        .iter()
        .filter_map(|info| {
            crate::sources::source_flags::with_scene_item(runtime, &info.id, |_, source| {
                // SAFETY: the scene keeps the source alive during this call.
                unsafe {
                    if !controllable(source) {
                        return None;
                    }
                    Some(MediaStatus {
                        id: info.id.clone(),
                        state: state_of(revo_lib::obs::obs_source_media_get_state(source)),
                        time_ms: revo_lib::obs::obs_source_media_get_time(source).max(0) as u64,
                        duration_ms: revo_lib::obs::obs_source_media_get_duration(source).max(0)
                            as u64,
                    })
                }
            })
            .ok()
            .flatten()
        })
        .collect()
}

pub fn control(
    runtime: &crate::ObsRuntime,
    id: &str,
    action: MediaAction,
) -> Result<String, String> {
    crate::sources::source_flags::with_scene_item(runtime, id, |_, source| {
        // SAFETY: the scene keeps the source alive during this call.
        unsafe {
            if !controllable(source) {
                return Err(format!("{id} has no playback controls"));
            }
            match action {
                MediaAction::Play => {
                    // What ran to its end plays again from the start.
                    let state = revo_lib::obs::obs_source_media_get_state(source);
                    if state == revo_lib::obs::obs_media_state_OBS_MEDIA_STATE_ENDED
                        || state == revo_lib::obs::obs_media_state_OBS_MEDIA_STATE_STOPPED
                    {
                        revo_lib::obs::obs_source_media_restart(source);
                    } else {
                        revo_lib::obs::obs_source_media_play_pause(source, false);
                    }
                }
                MediaAction::Pause => revo_lib::obs::obs_source_media_play_pause(source, true),
                MediaAction::Restart => revo_lib::obs::obs_source_media_restart(source),
                MediaAction::Stop => revo_lib::obs::obs_source_media_stop(source),
                MediaAction::Next => revo_lib::obs::obs_source_media_next(source),
                MediaAction::Previous => revo_lib::obs::obs_source_media_previous(source),
                MediaAction::Seek(ms) => {
                    revo_lib::obs::obs_source_media_set_time(source, ms.min(i64::MAX as u64) as i64)
                }
            }
            Ok(format!("media {id}: {action:?}"))
        }
    })?
}
