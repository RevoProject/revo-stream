//! Works around the ALSA input of OBS. While its device cannot be opened, a
//! thread of the plugin waits to try again, and destroying the source does not
//! stop that thread: libobs then waits for ever, on shutdown and whenever
//! another scene collection is loaded.

use std::collections::HashMap;
use std::ffi::{c_void, CStr};
use std::time::{Duration, Instant};

use revo_lib::obs;

use crate::utils::obs_data::ObsData;

/// Always opens and never delivers sound.
const NULL_DEVICE: &str = "null";

/// The capture thread marks itself as running when it starts, and undoes a stop
/// that came before. That is one of the first things it does, so a thread that
/// was busy for this long is past it.
const THREAD_BUSY_NS: u64 = 1_000_000;
/// Longest wait for that. Only libobs' cleanup thread waits.
const THREAD_LIMIT: Duration = Duration::from_secs(5);
/// The wait where the system does not tell how busy a thread was.
const THREAD_START: Duration = Duration::from_millis(200);

/// The threads of this process with the time each spent running.
fn threads() -> HashMap<String, Option<u64>> {
    let Ok(tasks) = std::fs::read_dir("/proc/self/task") else {
        return HashMap::new();
    };
    tasks
        .flatten()
        .map(|task| {
            let busy = std::fs::read_to_string(task.path().join("schedstat"))
                .ok()
                .and_then(|stat| stat.split(' ').next()?.parse().ok());
            (task.file_name().to_string_lossy().into_owned(), busy)
        })
        .collect()
}

/// Waits until a thread that is not among `before` was busy.
fn wait_for_new_thread(before: &HashMap<String, Option<u64>>) {
    let started = Instant::now();
    while started.elapsed() < THREAD_LIMIT {
        let new: Vec<_> = threads()
            .into_iter()
            .filter(|(id, _)| !before.contains_key(id))
            .collect();
        if new.iter().any(|(_, busy)| busy.is_none()) {
            return std::thread::sleep(THREAD_START);
        }
        // All of them: another part of the program may start one just now.
        if !new.is_empty() && new.iter().all(|(_, busy)| *busy >= Some(THREAD_BUSY_NS)) {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Call once per libobs startup, before the first source.
pub fn guard_destruction() {
    // SAFETY: libobs is running; the handler lives as long as it does.
    unsafe {
        obs::signal_handler_connect(
            obs::obs_get_signal_handler(),
            c"source_destroy".as_ptr(),
            Some(on_destroy),
            std::ptr::null_mut(),
        );
    }
}

/// Runs right before the plugin's own cleanup. A new device makes the plugin
/// end the waiting thread, and closing an open device works.
unsafe extern "C" fn on_destroy(_: *mut c_void, call: *mut obs::calldata_t) {
    let mut source: *mut obs::obs_source_t = std::ptr::null_mut();
    obs::calldata_get_data(
        call,
        c"source".as_ptr(),
        &mut source as *mut _ as *mut c_void,
        std::mem::size_of::<*mut obs::obs_source_t>(),
    );
    if source.is_null() {
        return;
    }
    let id = obs::obs_source_get_id(source);
    if id.is_null() || CStr::from_ptr(id) != c"alsa_input_capture" {
        return;
    }
    if let Ok(settings) = ObsData::new() {
        settings.set_string(c"device_id", NULL_DEVICE);
        let before = threads();
        obs::obs_source_update(source, settings.as_ptr());
        wait_for_new_thread(&before);
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    #[test]
    fn waits_until_a_new_thread_was_busy() {
        let stop = Arc::new(AtomicBool::new(false));
        let before = threads();
        let thread = std::thread::spawn({
            let stop = stop.clone();
            move || {
                std::thread::sleep(Duration::from_millis(50));
                while !stop.load(Ordering::Relaxed) {
                    std::hint::spin_loop();
                }
            }
        });
        let started = Instant::now();
        wait_for_new_thread(&before);
        assert!(started.elapsed() >= Duration::from_millis(50));
        stop.store(true, Ordering::Relaxed);
        thread.join().unwrap();
    }
}
