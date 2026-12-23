//! Tracks what a libobs output is really doing.
//!
//! A non-null output pointer only means one was created. Connecting, dropping,
//! reconnecting, and giving up all happen on libobs threads and are reported
//! through signals, which this module turns into an [`OutputState`].

use std::os::raw::c_void;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

use revo_core::service::OutputState;
use revo_lib::obs;

const STARTING: u8 = 0;
const ACTIVE: u8 = 1;
const RECONNECTING: u8 = 2;

#[derive(Default)]
struct Signals {
    phase: AtomicU8,
    stopped: AtomicBool,
    code: AtomicI64,
    /// File a recording has moved on to, until it is taken.
    next_file: Mutex<Option<String>>,
}

/// Signal subscription of one output. Drop it before releasing the output.
pub struct OutputMonitor {
    output: *mut obs::obs_output,
    signals: Arc<Signals>,
    reported: OutputState,
    watches_files: bool,
}

type Callback = unsafe extern "C" fn(*mut c_void, *mut obs::calldata_t);

const SUBSCRIPTIONS: [(&std::ffi::CStr, Callback); 4] = [
    (c"start", on_active),
    (c"reconnect_success", on_active),
    (c"reconnect", on_reconnect),
    (c"stop", on_stop),
];

// SAFETY (callbacks): `data` is the `Signals` the monitor keeps alive until it
// has disconnected; libobs serializes disconnecting with running callbacks.
unsafe extern "C" fn on_active(data: *mut c_void, _: *mut obs::calldata_t) {
    (*(data as *const Signals))
        .phase
        .store(ACTIVE, Ordering::Release);
}

unsafe extern "C" fn on_reconnect(data: *mut c_void, _: *mut obs::calldata_t) {
    (*(data as *const Signals))
        .phase
        .store(RECONNECTING, Ordering::Release);
}

unsafe extern "C" fn on_stop(data: *mut c_void, call: *mut obs::calldata_t) {
    let signals = &*(data as *const Signals);
    let mut code: i64 = 0;
    obs::calldata_get_data(
        call,
        c"code".as_ptr(),
        &mut code as *mut i64 as *mut c_void,
        std::mem::size_of::<i64>(),
    );
    signals.code.store(code, Ordering::Relaxed);
    signals.stopped.store(true, Ordering::Release);
}

const FILE_CHANGED: &std::ffi::CStr = c"file_changed";

unsafe extern "C" fn on_file_changed(data: *mut c_void, call: *mut obs::calldata_t) {
    let mut path = std::ptr::null();
    if obs::calldata_get_string(call, c"next_file".as_ptr(), &mut path) {
        if let Ok(mut next) = (*(data as *const Signals)).next_file.lock() {
            *next = Some(super::helpers::cstr_to_string(path));
        }
    }
}

impl OutputMonitor {
    /// Subscribes to `output`; call before starting it.
    ///
    /// # Safety
    /// `output` must stay alive until the monitor is dropped.
    pub unsafe fn attach(output: *mut obs::obs_output) -> Self {
        let signals = Arc::new(Signals::default());
        let handler = obs::obs_output_get_signal_handler(output);
        for (signal, callback) in SUBSCRIPTIONS {
            obs::signal_handler_connect(
                handler,
                signal.as_ptr(),
                Some(callback),
                Arc::as_ptr(&signals) as *mut c_void,
            );
        }
        Self {
            output,
            signals,
            reported: OutputState::Starting,
            watches_files: false,
        }
    }

    /// Also notices the new files of an output that splits its recording.
    pub fn watch_files(&mut self) {
        self.watches_files = true;
        // SAFETY: the output outlives the monitor (see `attach`).
        unsafe {
            obs::signal_handler_connect(
                obs::obs_output_get_signal_handler(self.output),
                FILE_CHANGED.as_ptr(),
                Some(on_file_changed),
                Arc::as_ptr(&self.signals) as *mut c_void,
            );
        }
    }

    /// The file the recording has continued in since the last call.
    pub fn take_next_file(&self) -> Option<String> {
        let mut next = self.signals.next_file.lock();
        next.as_mut().ok().and_then(|next| next.take())
    }

    pub fn state(&self) -> OutputState {
        match self.signals.phase.load(Ordering::Acquire) {
            ACTIVE => OutputState::Active,
            RECONNECTING => OutputState::Reconnecting,
            _ => OutputState::Starting,
        }
    }

    /// The new state, when it differs from the last one returned.
    pub fn take_change(&mut self) -> Option<OutputState> {
        let state = self.state();
        (state != self.reported).then(|| {
            self.reported = state.clone();
            state
        })
    }

    /// Why the output ended on its own, once it has.
    pub fn failure(&self) -> Option<String> {
        if !self.signals.stopped.load(Ordering::Acquire) {
            return None;
        }
        // SAFETY: the output outlives the monitor.
        let detail = unsafe {
            if obs::obs_output_active(self.output) {
                return None; // still flushing
            }
            super::helpers::cstr_to_string(obs::obs_output_get_last_error(self.output))
        };
        let reason = describe_stop(self.signals.code.load(Ordering::Relaxed));
        Some(if detail.trim().is_empty() {
            reason.to_string()
        } else {
            format!("{reason}: {}", detail.trim())
        })
    }
}

impl Drop for OutputMonitor {
    fn drop(&mut self) {
        // SAFETY: the output is still alive (see `attach`), and after
        // disconnecting no callback can see `signals` any more.
        unsafe {
            let handler = obs::obs_output_get_signal_handler(self.output);
            for (signal, callback) in SUBSCRIPTIONS {
                obs::signal_handler_disconnect(
                    handler,
                    signal.as_ptr(),
                    Some(callback),
                    Arc::as_ptr(&self.signals) as *mut c_void,
                );
            }
            if self.watches_files {
                obs::signal_handler_disconnect(
                    handler,
                    FILE_CHANGED.as_ptr(),
                    Some(on_file_changed),
                    Arc::as_ptr(&self.signals) as *mut c_void,
                );
            }
        }
    }
}

fn describe_stop(code: i64) -> &'static str {
    match i32::try_from(code).unwrap_or(obs::OBS_OUTPUT_ERROR) {
        0 => "the output ended",
        obs::OBS_OUTPUT_BAD_PATH => "the path or URL is invalid",
        obs::OBS_OUTPUT_CONNECT_FAILED => "could not connect to the server",
        obs::OBS_OUTPUT_INVALID_STREAM => "the server refused the stream (check the key)",
        obs::OBS_OUTPUT_DISCONNECTED => "the server disconnected",
        obs::OBS_OUTPUT_UNSUPPORTED => "the format is not supported",
        obs::OBS_OUTPUT_NO_SPACE => "the disk is full",
        obs::OBS_OUTPUT_ENCODE_ERROR => "encoding failed",
        _ => "an unexpected error occurred",
    }
}

pub fn record_failed(runtime: &mut crate::ObsRuntime, message: String) {
    runtime.record_failure = Some(message);
    runtime.record_failures = runtime.record_failures.wrapping_add(1);
}

/// Notices state changes of both outputs, releasing the ones that ended on
/// their own so they can be started again. `None` when nothing changed.
pub fn poll(runtime: &mut crate::ObsRuntime) -> Option<Vec<String>> {
    let mut changed = false;
    let mut messages = Vec::new();

    let stream = runtime.stream_monitor.as_mut();
    if let Some(failure) = stream.as_ref().and_then(|monitor| monitor.failure()) {
        super::helpers::stop_streaming_internal(runtime);
        let message = format!("streaming stopped: {failure}");
        runtime.stream_failure = Some(message.clone());
        runtime.stream_failures = runtime.stream_failures.wrapping_add(1);
        messages.push(message);
        changed = true;
    } else if stream.and_then(OutputMonitor::take_change).is_some() {
        changed = true;
    }

    let record = runtime.record_monitor.as_mut();
    if let Some(failure) = record.as_ref().and_then(|monitor| monitor.failure()) {
        // FFmpeg reports everything it cannot open this way, also files.
        let failure = failure.replace(
            describe_stop(obs::OBS_OUTPUT_CONNECT_FAILED.into()),
            "the output could not be opened",
        );
        let path = runtime.last_record_path.clone();
        super::helpers::stop_recording_internal(runtime);
        // Nothing was written: do not leave the reserved file behind.
        if let Some(path) = path {
            super::helpers::release_reserved_file(&path);
        }
        let message = format!("recording stopped: {failure}");
        record_failed(runtime, message.clone());
        messages.push(message);
        changed = true;
    } else if record.and_then(OutputMonitor::take_change).is_some() {
        changed = true;
    }
    changed.then_some(messages)
}

pub fn state(monitor: &Option<OutputMonitor>, failure: &Option<String>) -> OutputState {
    match (monitor, failure) {
        (Some(monitor), _) => monitor.state(),
        (None, Some(failure)) => OutputState::Failed(failure.clone()),
        (None, None) => OutputState::Idle,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_codes_have_readable_reasons() {
        assert!(describe_stop(obs::OBS_OUTPUT_NO_SPACE as i64).contains("disk"));
        assert!(describe_stop(obs::OBS_OUTPUT_INVALID_STREAM as i64).contains("key"));
        assert!(describe_stop(i64::MAX).contains("unexpected"));
    }

    #[test]
    fn an_output_without_a_monitor_is_idle_or_failed() {
        assert_eq!(state(&None, &None), OutputState::Idle);
        let failed = state(&None, &Some("gone".into()));
        assert_eq!(failed, OutputState::Failed("gone".into()));
        assert!(!failed.is_running());
        assert!(poll(&mut crate::ObsRuntime::default()).is_none());
    }
}
