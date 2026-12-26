//! The replay buffer: the last seconds, encoded and kept in memory, written to a
//! file when the user asks.

use std::os::raw::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use revo_core::service::OutputState;
use revo_lib::obs;

use super::output_monitor::OutputMonitor;
use super::recording::{self, Encoders};
use crate::settings::output_config::{EncoderConfig, RecordingConfig, ReplayConfig};

pub struct Replay {
    output: *mut obs::obs_output,
    /// `None` only while being dropped.
    monitor: Option<OutputMonitor>,
    encoders: Encoders,
    config: EncoderConfig,
    folder: PathBuf,
    /// Files written, counted by libobs' thread.
    written: Arc<AtomicU32>,
    reported: u32,
}

// SAFETY: `data` is the counter, which the replay keeps alive until it has
// disconnected; libobs serializes disconnecting with running callbacks.
unsafe extern "C" fn on_saved(data: *mut c_void, _: *mut obs::calldata_t) {
    (*(data as *const AtomicU32)).fetch_add(1, Ordering::Release);
}

impl Replay {
    fn start(
        output: *mut obs::obs_output,
        encoders: Encoders,
        config: EncoderConfig,
        folder: PathBuf,
    ) -> Result<Self, String> {
        let written = Arc::new(AtomicU32::new(0));
        // SAFETY: the output and encoders are owned by the new value, whose
        // `Drop` releases them in the right order.
        unsafe {
            recording::attach_encoders(output, encoders.0, &encoders.1);
            obs::signal_handler_connect(
                obs::obs_output_get_signal_handler(output),
                c"saved".as_ptr(),
                Some(on_saved),
                Arc::as_ptr(&written) as *mut c_void,
            );
            let replay = Self {
                output,
                monitor: Some(OutputMonitor::attach(output)),
                encoders,
                config,
                folder,
                written,
                reported: 0,
            };
            if obs::obs_output_start(output) {
                return Ok(replay);
            }
            let error = super::helpers::cstr_to_string(obs::obs_output_get_last_error(output));
            Err(if error.is_empty() {
                "the output did not start".into()
            } else {
                error
            })
        }
    }

    /// References to the encoders, when they do what `wanted` asks for.
    pub fn share_encoders(&self, wanted: &EncoderConfig) -> Option<Encoders> {
        if self.config != *wanted {
            return None;
        }
        // SAFETY: they live as long as the replay.
        unsafe { recording::reference_encoders(self.encoders.0, &self.encoders.1) }
    }

    /// Calls a procedure of the output, returning its `path` if it sets one.
    fn call(&self, procedure: &std::ffi::CStr) -> Option<String> {
        // SAFETY: the output is alive. libobs grows the zeroed call data as it
        // needs, and the buffer is freed here.
        unsafe {
            let mut data: obs::calldata_t = std::mem::zeroed();
            let handler = obs::obs_output_get_proc_handler(self.output);
            let called = obs::proc_handler_call(handler, procedure.as_ptr(), &mut data);
            let mut path = std::ptr::null();
            let found = called && obs::calldata_get_string(&data, c"path".as_ptr(), &mut path);
            let path = found.then(|| super::helpers::cstr_to_string(path));
            obs::bfree(data.stack as *mut c_void);
            path.filter(|path| !path.is_empty())
        }
    }
}

impl Drop for Replay {
    fn drop(&mut self) {
        super::helpers::stop_output_and_wait(self.output);
        self.monitor = None;
        // SAFETY: owned here; after disconnecting no callback sees the counter.
        unsafe {
            obs::signal_handler_disconnect(
                obs::obs_output_get_signal_handler(self.output),
                c"saved".as_ptr(),
                Some(on_saved),
                Arc::as_ptr(&self.written) as *mut c_void,
            );
            obs::obs_output_release(self.output);
            recording::release_encoders(std::mem::replace(
                &mut self.encoders,
                (std::ptr::null_mut(), Vec::new()),
            ));
        }
        super::helpers::release_free_memory();
    }
}

/// Starts keeping replays, which go next to the recordings.
pub fn start(runtime: &mut crate::ObsRuntime, record_path: &str) -> Result<String, String> {
    if runtime.replay.is_some() {
        return Ok("Replay buffer already active".into());
    }
    let settings = crate::settings::core::settings_get()?;
    let config = EncoderConfig::recording(&settings);
    config.check_available()?;
    let recording = RecordingConfig {
        custom: None,
        ..RecordingConfig::from_settings(&settings)
    };
    let target = PathBuf::from(recording.path(record_path));
    let folder = folder(&target)?;
    std::fs::create_dir_all(&folder)
        .map_err(|e| format!("the replay folder {} cannot be used: {e}", folder.display()))?;
    let length = ReplayConfig::from_settings(&settings);
    // FLV holds one track only; the buffer has as many as a recording.
    let extension = target
        .extension()
        .map(|extension| extension.to_string_lossy().to_lowercase())
        .filter(|extension| matches!(extension.as_str(), "mkv" | "mp4" | "mov" | "ts"))
        .unwrap_or_else(|| "mp4".into());

    let shared = match &runtime.record_encoder_config {
        // SAFETY: the runtime owns the encoders of the running recording.
        Some(running) if *running == config => unsafe {
            recording::reference_encoders(
                runtime.record_video_encoder,
                &runtime.record_audio_encoders,
            )
        },
        _ => None,
    };
    let preference = runtime.video_encoder_preference;
    let count = config.tracks.len();
    let first = match shared {
        Some(encoders) => Ok(encoders),
        None => recording::create_encoders(&config, preference, count, None),
    };
    let attempt = |encoders, config| {
        let output = create_output(&folder, &extension, &length, recording.no_spaces);
        if output.is_null() {
            // SAFETY: the references are ours.
            unsafe { recording::release_encoders(encoders) };
            return Err("this build of OBS has no replay buffer".to_string());
        }
        Replay::start(output, encoders, config, folder.clone())
    };
    let replay = match first.and_then(|encoders| attempt(encoders, config.clone())) {
        Ok(replay) => replay,
        Err(error) => {
            eprintln!("[replay] start failed ({error}); retrying with x264");
            let software = EncoderConfig {
                video_encoder: None,
                ..config
            };
            let preference = crate::VideoEncoderPreference::Software;
            recording::create_encoders(&software, preference, count, None)
                .and_then(|encoders| attempt(encoders, software))
                .map_err(|_| format!("the replay buffer did not start: {error}"))?
        }
    };
    runtime.replay = Some(replay);
    Ok(format!(
        "Replay buffer started: the last {} s",
        length.seconds
    ))
}

/// Folder of the recordings, absolute: libobs resolves nothing.
pub(super) fn folder(target: &std::path::Path) -> Result<PathBuf, String> {
    let folder = target.parent().unwrap_or(std::path::Path::new(""));
    std::path::absolute(if folder.as_os_str().is_empty() {
        std::path::Path::new(".")
    } else {
        folder
    })
    .map_err(|e| format!("the replay folder cannot be used: {e}"))
}

fn create_output(
    folder: &std::path::Path,
    extension: &str,
    length: &ReplayConfig,
    no_spaces: bool,
) -> *mut obs::obs_output {
    if !super::encoders::output_id_available("replay_buffer") {
        return std::ptr::null_mut();
    }
    // SAFETY: plain libobs object creation; every string is copied.
    unsafe {
        let settings = obs::obs_data_create();
        let folder = folder.to_string_lossy();
        for (key, value) in [
            (c"directory", folder.as_ref()),
            (c"format", "RevoReplay_%CCYY%MM%DD_%hh%mm%ss"),
            (c"extension", extension),
        ] {
            let value = crate::utils::cstr::lossy(value);
            obs::obs_data_set_string(settings, key.as_ptr(), value.as_ptr());
        }
        obs::obs_data_set_bool(settings, c"allow_spaces".as_ptr(), !no_spaces);
        obs::obs_data_set_int(settings, c"max_time_sec".as_ptr(), length.seconds.into());
        obs::obs_data_set_int(settings, c"max_size_mb".as_ptr(), length.max_mb.into());
        let output = obs::obs_output_create(
            c"replay_buffer".as_ptr(),
            c"revo_replay".as_ptr(),
            settings,
            std::ptr::null_mut(),
        );
        obs::obs_data_release(settings);
        output
    }
}

/// Asks for the buffer to be written; [`poll`] tells when it was.
pub fn save(runtime: &crate::ObsRuntime) -> Result<String, String> {
    let Some(replay) = &runtime.replay else {
        return Err("the replay buffer is not running".into());
    };
    if recording::is_paused(runtime) && runtime.record_video_encoder == replay.encoders.0 {
        return Err("resume the recording first: the replay buffer is paused with it".into());
    }
    recording::check_free_space(&replay.folder.join("replay"))
        .map_err(|error| error.replace("recording disk", "replay disk"))?;
    replay.call(c"save");
    Ok("Saving the replay…".into())
}

pub fn stop(runtime: &mut crate::ObsRuntime) {
    runtime.replay = None;
}

pub fn state(runtime: &crate::ObsRuntime) -> OutputState {
    let monitor = runtime.replay.as_ref().and_then(|r| r.monitor.as_ref());
    monitor.map_or(OutputState::Idle, OutputMonitor::state)
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Changes {
    pub state: bool,
    /// The file just written.
    pub saved: Option<String>,
    pub failure: Option<String>,
}

/// What happened to the buffer since the last call.
pub fn poll(runtime: &mut crate::ObsRuntime) -> Changes {
    let mut changes = Changes::default();
    let Some(replay) = &mut runtime.replay else {
        return changes;
    };
    let written = replay.written.load(Ordering::Acquire);
    if written != replay.reported {
        replay.reported = written;
        changes.saved = Some(replay.call(c"get_last_replay").unwrap_or_default());
    }
    if let Some(monitor) = &mut replay.monitor {
        changes.state = monitor.take_change().is_some();
        changes.failure = monitor.failure();
    }
    if let Some(failure) = &mut changes.failure {
        *failure = format!("the replay buffer stopped: {failure}");
        runtime.replay = None;
    }
    changes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_happens_without_a_buffer() {
        let mut runtime = crate::ObsRuntime::default();
        assert_eq!(state(&runtime), OutputState::Idle);
        assert_eq!(poll(&mut runtime), Changes::default());
        assert!(save(&runtime).unwrap_err().contains("not running"));
        stop(&mut runtime);
    }

    #[test]
    fn replays_go_next_to_the_recordings() {
        let folder = |path: &str| folder(std::path::Path::new(path)).unwrap();
        let here = std::env::current_dir().unwrap();
        assert_eq!(folder("clip.mkv"), here);
        assert_eq!(folder("v/clip.mkv"), here.join("v"));
    }
}
