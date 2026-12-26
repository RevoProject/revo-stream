//! The virtual camera of OBS: what viewers see, as a camera other programs can
//! choose. The output is a plugin's, and each system needs something installed
//! for it.

use revo_core::service::OutputState;
use revo_lib::obs;

use super::output_monitor::OutputMonitor;

const OUTPUT: &str = "virtualcam_output";

pub struct VirtualCamera {
    output: *mut obs::obs_output,
    /// `None` only while being dropped.
    monitor: Option<OutputMonitor>,
}

impl Drop for VirtualCamera {
    fn drop(&mut self) {
        super::helpers::stop_output_and_wait(self.output);
        self.monitor = None;
        // SAFETY: owned here, and nothing listens to it any more.
        unsafe { obs::obs_output_release(self.output) };
    }
}

/// What is missing, in the user's words.
fn check_available() -> Result<(), String> {
    // The plugin would load the module itself, waiting for a password in a
    // dialog, and everything else would wait with it.
    #[cfg(target_os = "linux")]
    if !has_module(&std::fs::read_to_string("/proc/modules").unwrap_or_default()) {
        return Err(
            "the virtual camera needs the v4l2loopback module. Install it, then run: \
             sudo modprobe v4l2loopback exclusive_caps=1 card_label=\"OBS Virtual Camera\""
                .into(),
        );
    }
    if super::encoders::output_id_available(OUTPUT) {
        return Ok(());
    }
    #[cfg(target_os = "windows")]
    {
        let folder = crate::settings::core::resolve_root_dir(None)
            .map(|root| root.join(r"core\share\obs\obs-plugins\win-dshow"))
            .unwrap_or_default();
        return Err(format!(
            "the virtual camera is not registered in Windows yet. Run virtualcam-install.bat as \
             administrator, then start RevoStream again. It is in {}",
            folder.display()
        ));
    }
    #[cfg(not(target_os = "windows"))]
    Err(if cfg!(target_os = "macos") {
        "this build has no virtual camera: macOS accepts one only from a signed program"
    } else {
        "the virtual camera appears after RevoStream is started again with v4l2loopback loaded"
    }
    .into())
}

#[cfg(target_os = "linux")]
fn has_module(modules: &str) -> bool {
    modules
        .lines()
        .any(|line| line.split_whitespace().next() == Some("v4l2loopback"))
}

pub fn start(runtime: &mut crate::ObsRuntime) -> Result<String, String> {
    if !runtime.initialized {
        return Err("OBS is not running".into());
    }
    if runtime.virtual_camera.is_some() {
        return Ok("Virtual camera already active".into());
    }
    check_available()?;
    let id = crate::utils::cstr::lossy(OUTPUT);
    // SAFETY: plain libobs object creation; the new value owns the output.
    unsafe {
        let output = obs::obs_output_create(
            id.as_ptr(),
            c"revo_virtual_camera".as_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        );
        if output.is_null() {
            return Err("the virtual camera could not be created".into());
        }
        let camera = VirtualCamera {
            output,
            monitor: Some(OutputMonitor::attach(output)),
        };
        if !obs::obs_output_start(output) {
            let error = super::helpers::cstr_to_string(obs::obs_output_get_last_error(output));
            return Err(match error.is_empty() {
                true => "the virtual camera did not start: no free device was found".into(),
                false => format!("the virtual camera did not start: {error}"),
            });
        }
        runtime.virtual_camera = Some(camera);
    }
    Ok("Virtual camera started".into())
}

pub fn stop(runtime: &mut crate::ObsRuntime) {
    runtime.virtual_camera = None;
}

pub fn state(runtime: &crate::ObsRuntime) -> OutputState {
    let camera = runtime.virtual_camera.as_ref();
    let monitor = camera.and_then(|camera| camera.monitor.as_ref());
    monitor.map_or(OutputState::Idle, OutputMonitor::state)
}

/// Whether the state changed since the last call, and why the camera ended if
/// it did so on its own.
pub fn poll(runtime: &mut crate::ObsRuntime) -> (bool, Option<String>) {
    let camera = runtime.virtual_camera.as_mut();
    let Some(monitor) = camera.and_then(|camera| camera.monitor.as_mut()) else {
        return (false, None);
    };
    let changed = monitor.take_change().is_some();
    let failure = monitor.failure();
    if failure.is_some() {
        runtime.virtual_camera = None;
    }
    let failure = failure.map(|failure| format!("the virtual camera stopped: {failure}"));
    (changed || failure.is_some(), failure)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_starts_without_obs() {
        let mut runtime = crate::ObsRuntime::default();
        assert!(start(&mut runtime).unwrap_err().contains("not running"));
        assert_eq!(state(&runtime), OutputState::Idle);
        assert_eq!(poll(&mut runtime), (false, None));
        stop(&mut runtime);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_module_is_told_from_those_that_mention_it() {
        assert!(has_module("a 1 0\nv4l2loopback 77824 0 - Live 0x0\n"));
        assert!(!has_module(
            "videodev 409600 3 uvcvideo,v4l2loopback, Live 0x0\n"
        ));
        assert!(!has_module(""));
    }
}
