//! Audio meters. The callbacks run on libobs' audio thread, so they only store
//! one number; names and ids are resolved when somebody reads.

use std::os::raw::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use revo_lib::obs;

static VOLMETERS: OnceLock<Mutex<Vec<VolmeterEntry>>> = OnceLock::new();

/// Quietest level a meter shows.
const FLOOR_DB: f32 = -60.0;

/// Peak level of the left and right channel, each stored as the bits of an
/// `f32` in dB, and whether the right one ever carried a signal (a mono source
/// shows its one channel on both sides).
struct Meter {
    left: AtomicU32,
    right: AtomicU32,
    stereo: AtomicBool,
}

impl Meter {
    fn silent() -> Self {
        Self {
            left: AtomicU32::new(f32::NEG_INFINITY.to_bits()),
            right: AtomicU32::new(f32::NEG_INFINITY.to_bits()),
            stereo: AtomicBool::new(false),
        }
    }
}

/// One attached meter, tracked so it can be detached before its source is
/// destroyed.
struct VolmeterEntry {
    source: *mut obs::obs_source_t,
    volmeter: *mut obs::obs_volmeter_t,
    meter: Arc<Meter>,
}

// SAFETY: entries are only accessed while holding the VOLMETERS mutex, and
// libobs calls serialize the pointer use.
unsafe impl Send for VolmeterEntry {}

fn volmeters() -> MutexGuard<'static, Vec<VolmeterEntry>> {
    VOLMETERS
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Percent of the meter's range for a peak in dB.
fn percent(db: f32) -> f64 {
    if db.is_nan() {
        return 0.0;
    }
    f64::from(((db - FLOOR_DB) / -FLOOR_DB).clamp(0.0, 1.0) * 100.0)
}

/// Current level of every metered source, by source name.
pub fn levels() -> Vec<(String, (f64, f64))> {
    volmeters()
        .iter()
        .filter_map(|entry| {
            // SAFETY: entries are removed before their source is destroyed.
            let name = unsafe { obs::obs_source_get_name(entry.source) };
            if name.is_null() {
                return None;
            }
            // SAFETY: libobs returned a string owned by the living source.
            let name = unsafe { std::ffi::CStr::from_ptr(name) };
            let left = f32::from_bits(entry.meter.left.load(Ordering::Relaxed));
            let right = if entry.meter.stereo.load(Ordering::Relaxed) {
                f32::from_bits(entry.meter.right.load(Ordering::Relaxed))
            } else {
                left
            };
            Some((
                name.to_string_lossy().into_owned(),
                (percent(left), percent(right)),
            ))
        })
        .collect()
}

pub fn init_audio_volmeters() {
    unsafe {
        obs::obs_enum_sources(Some(enum_sources_callback), std::ptr::null_mut());
    }
}

pub fn cleanup_audio_volmeters() {
    let drained: Vec<VolmeterEntry> = volmeters().drain(..).collect();
    for entry in drained {
        unsafe { destroy_volmeter(entry) };
    }
}

/// Detach and destroy every volmeter bound to `source`. Must be called before
/// the source is destroyed.
pub unsafe fn detach_volmeters_for_source(source: *mut obs::obs_source_t) {
    if source.is_null() {
        return;
    }
    let mut removed = Vec::new();
    {
        let mut entries = volmeters();
        let mut index = 0;
        while index < entries.len() {
            if entries[index].source == source {
                removed.push(entries.swap_remove(index));
            } else {
                index += 1;
            }
        }
    }
    for entry in removed {
        destroy_volmeter(entry);
    }
}

/// Removing the callback waits for a running one, so the meter it writes to can
/// be dropped afterwards.
unsafe fn destroy_volmeter(entry: VolmeterEntry) {
    obs::obs_volmeter_remove_callback(
        entry.volmeter,
        Some(volmeter_updated_callback),
        Arc::as_ptr(&entry.meter) as *mut c_void,
    );
    obs::obs_volmeter_detach_source(entry.volmeter);
    obs::obs_volmeter_destroy(entry.volmeter);
}

pub unsafe fn attach_volmeter(source: *mut obs::obs_source_t) {
    if source.is_null()
        || obs::obs_source_get_output_flags(source) & obs::OBS_SOURCE_AUDIO == 0
        || volmeters().iter().any(|entry| entry.source == source)
    {
        return;
    }
    let volmeter = obs::obs_volmeter_create(obs::obs_fader_type_OBS_FADER_LOG);
    if volmeter.is_null() {
        return;
    }
    obs::obs_volmeter_set_peak_meter_type(volmeter, obs::obs_peak_meter_type_SAMPLE_PEAK_METER);
    let entry = VolmeterEntry {
        source,
        volmeter,
        meter: Arc::new(Meter::silent()),
    };
    obs::obs_volmeter_add_callback(
        volmeter,
        Some(volmeter_updated_callback),
        Arc::as_ptr(&entry.meter) as *mut c_void,
    );
    if obs::obs_volmeter_attach_source(volmeter, source) {
        volmeters().push(entry);
    } else {
        destroy_volmeter(entry);
    }
}

unsafe extern "C" fn enum_sources_callback(
    _param: *mut c_void,
    source: *mut obs::obs_source_t,
) -> bool {
    attach_volmeter(source);
    true
}

unsafe extern "C" fn volmeter_updated_callback(
    param: *mut c_void,
    _magnitude: *const f32,
    peak: *const f32,
    _input_peak: *const f32,
) {
    if param.is_null() || peak.is_null() {
        return;
    }
    // Peaks are in dB, at most 0; silent channels report -inf.
    let meter = &*(param as *const Meter);
    let left = *peak;
    // Channels beyond the second (surround) are folded into the right side.
    let mut right = f32::NEG_INFINITY;
    for channel in 1..obs::MAX_AUDIO_CHANNELS as usize {
        right = right.max(*peak.add(channel));
    }
    if right.is_finite() {
        meter.stereo.store(true, Ordering::Relaxed);
    }
    meter.left.store(left.to_bits(), Ordering::Relaxed);
    meter.right.store(right.to_bits(), Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::percent;

    #[test]
    fn decibels_map_onto_the_meter_range() {
        assert_eq!(percent(0.0), 100.0);
        assert_eq!(percent(-30.0), 50.0);
        assert_eq!(percent(-60.0), 0.0);
        assert_eq!(percent(f32::NEG_INFINITY), 0.0);
        assert_eq!(percent(f32::NAN), 0.0);
        assert_eq!(percent(6.0), 100.0);
    }
}
