use std::os::raw::{c_char, c_int};

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
type VaListParam = *mut revo_lib::obs::__va_list_tag;

#[cfg(target_os = "windows")]
type VaListParam = *mut c_char;

#[cfg(target_os = "windows")]
extern "C" {
    fn vsnprintf(
        buffer: *mut c_char,
        count: usize,
        format: *const c_char,
        arglist: VaListParam,
    ) -> c_int;
}

fn format_message(msg: *const c_char, args: VaListParam, buf: &mut [u8]) -> String {
    if msg.is_null() || buf.is_empty() {
        return String::new();
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    let written = unsafe {
        revo_lib::obs::vsnprintf(
            buf.as_mut_ptr() as *mut c_char,
            buf.len() as ::std::os::raw::c_ulong,
            msg,
            args,
        )
    };

    #[cfg(target_os = "windows")]
    let written = unsafe { vsnprintf(buf.as_mut_ptr() as *mut c_char, buf.len(), msg, args) };

    buf[buf.len() - 1] = 0;
    let formatted = unsafe { std::ffi::CStr::from_ptr(buf.as_ptr() as *const c_char) }
        .to_string_lossy()
        .trim_end()
        .to_string();
    if formatted.is_empty() || written <= 0 {
        return unsafe { std::ffi::CStr::from_ptr(msg) }
            .to_string_lossy()
            .trim_end()
            .to_string();
    }
    formatted
}

/// How often a message was logged since it was last let through.
struct Repeats {
    seen: u32,
    since: std::time::Instant,
}

type Seen = std::collections::HashMap<String, Repeats>;

/// A message is logged this many times before repetitions are held back.
const FREE_REPEATS: u32 = 3;
const REPEAT_INTERVAL: std::time::Duration = std::time::Duration::from_secs(300);

/// Some plugins report the same failure with every retry, once a second.
/// `None` means to leave the message out for now.
fn without_repeats(message: String) -> Option<String> {
    static SEEN: std::sync::Mutex<Option<Seen>> = std::sync::Mutex::new(None);
    // Called from the audio and render threads: rather log than wait.
    let Ok(mut seen) = SEEN.try_lock() else {
        return Some(message);
    };
    let now = std::time::Instant::now();
    throttle(seen.get_or_insert_with(Seen::new), message, now)
}

fn throttle(seen: &mut Seen, message: String, now: std::time::Instant) -> Option<String> {
    if seen.len() > 256 {
        seen.clear();
    }
    let entry = seen.entry(message.clone()).or_insert(Repeats {
        seen: 0,
        since: now,
    });
    entry.seen += 1;
    if entry.seen <= FREE_REPEATS {
        return Some(message);
    }
    if now.duration_since(entry.since) < REPEAT_INTERVAL {
        return None;
    }
    let held_back = entry.seen - FREE_REPEATS;
    *entry = Repeats {
        seen: FREE_REPEATS,
        since: now,
    };
    Some(format!("{message} (repeated {held_back} times)"))
}

pub unsafe extern "C" fn obs_log_handler(
    lvl: c_int,
    msg: *const c_char,
    args: VaListParam,
    _p: *mut std::os::raw::c_void,
) {
    if msg.is_null() {
        return;
    }

    thread_local! {
        static BUFFER: std::cell::RefCell<Vec<u8>> = std::cell::RefCell::new(vec![0; 16384]);
    }
    let message = BUFFER
        .try_with(|buffer| match buffer.try_borrow_mut() {
            Ok(mut buffer) => format_message(msg, args, &mut buffer),
            Err(_) => String::new(),
        })
        .unwrap_or_default();
    if message.is_empty() {
        return;
    }

    let message = crate::logging::debug::redact_text(&message);

    let level = match lvl {
        x if x == revo_lib::obs::LOG_ERROR as i32 => "error",
        x if x == revo_lib::obs::LOG_WARNING as i32 => "warning",
        x if x == revo_lib::obs::LOG_INFO as i32 => "info",
        _ => "debug",
    };

    if message.contains("Could not update timestamps for skipped samples") {
        return;
    }

    let retried = level == "error" || level == "warning" || message.starts_with("alsa-input:");
    let message = match retried {
        true => match without_repeats(message) {
            Some(message) => message,
            None => return,
        },
        false => message,
    };

    // Never `eprintln!` here: it panics once the parent's stderr is gone, and a
    // panic inside this callback would abort the engine mid-recording.
    let _ = std::io::Write::write_fmt(
        &mut std::io::stderr(),
        format_args!("[libobs:{level}] {message}\n"),
    );

    crate::logging::debug::push_debug_log_entry(
        format!("libobs:{level}"),
        Some(serde_json::json!({
            "level": level,
            "message": message,
        })),
    );
}

#[cfg(test)]
#[test]
fn repeated_messages_are_summed_up() {
    let mut seen = Seen::new();
    let start = std::time::Instant::now();
    let mut log = |text: &str, seconds| {
        let now = start + std::time::Duration::from_secs(seconds);
        throttle(&mut seen, text.to_string(), now)
    };
    for second in 0..3 {
        assert_eq!(log("busy", second).as_deref(), Some("busy"));
    }
    assert_eq!(log("busy", 4), None);
    assert_eq!(log("other", 4).as_deref(), Some("other"));
    assert_eq!(log("busy", 400).as_deref(), Some("busy (repeated 2 times)"));
    assert_eq!(log("busy", 401), None);
}
