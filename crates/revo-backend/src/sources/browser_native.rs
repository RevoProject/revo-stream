//! The browser of OBS, `obs-browser` with its Chromium, when the runtime ships
//! it. It renders web pages as sources, with sound and, if wanted, on the GPU.
//! Without it, `super::browser` offers snapshots of an installed browser.

use std::{
    ffi::CString,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU16, Ordering},
        OnceLock,
    },
};

use revo_core::settings::{BROWSER_ACCELERATION_KEY, BROWSER_DEV_TOOLS_KEY};

static MODULE: OnceLock<PathBuf> = OnceLock::new();
static DEV_TOOLS_PORT: AtomicU16 = AtomicU16::new(0);

/// Whether browser sources come from OBS.
pub fn available() -> bool {
    MODULE.get().is_some()
}

/// Whether `module` is the browser of our own runtime, not some other file of
/// that name.
pub fn is_module(module: &Path) -> bool {
    MODULE.get().is_some_and(|own| own == module)
}

/// Port of the developer tools, while they are switched on.
pub fn dev_tools_port() -> Option<u16> {
    Some(DEV_TOOLS_PORT.load(Ordering::Acquire)).filter(|port| *port != 0)
}

fn find(plugins: &Path) -> Option<PathBuf> {
    let (module, chromium) = if cfg!(windows) {
        ("obs-browser.dll", "libcef.dll")
    } else {
        ("obs-browser.so", "libcef.so")
    };
    let complete = [module, chromium]
        .iter()
        .all(|file| plugins.join(file).is_file());
    complete.then(|| std::fs::canonicalize(plugins.join(module)).ok())?
}

fn flag(profile: Option<&serde_json::Value>, key: &str, default: bool) -> bool {
    match profile.and_then(|profile| profile.get(key)) {
        Some(serde_json::Value::Bool(value)) => *value,
        Some(serde_json::Value::String(value)) => value.trim().eq_ignore_ascii_case("true"),
        _ => default,
    }
}

/// Tells the browser how to start. Runs after libobs has started and before
/// the modules are loaded.
///
/// # Safety
/// libobs must be running, and its lifecycle serialized by the caller.
pub unsafe fn prepare(plugins: &Path, profile: Option<&serde_json::Value>) {
    let Some(module) = find(plugins) else {
        eprintln!("[browser] this runtime has no obs-browser");
        return;
    };
    let _ = MODULE.set(module);

    let accelerated = flag(profile, BROWSER_ACCELERATION_KEY, true);
    let data = revo_lib::obs::obs_get_private_data();
    revo_lib::obs::obs_data_set_bool(data, c"BrowserHWAccel".as_ptr(), accelerated);
    revo_lib::obs::obs_data_release(data);

    let port = match flag(profile, BROWSER_DEV_TOOLS_KEY, false) {
        true => free_port().unwrap_or(0),
        false => 0,
    };
    DEV_TOOLS_PORT.store(port, Ordering::Release);
    let mut arguments = vec!["revo-engine".to_string()];
    if port != 0 {
        arguments.push(format!("--remote-debugging-port={port}"));
        // Web pages must not reach the port, only its own tools may.
        arguments.push(format!("--remote-allow-origins=http://127.0.0.1:{port}"));
    }
    set_arguments(arguments);
    eprintln!("[browser] obs-browser: acceleration={accelerated} dev_tools_port={port}");
}

/// `obs-browser` hands the arguments of OBS on to Chromium.
unsafe fn set_arguments(arguments: Vec<String>) {
    let arguments: Vec<*const std::ffi::c_char> = arguments
        .into_iter()
        .filter_map(|argument| CString::new(argument).ok())
        .map(|argument| argument.into_raw().cast_const())
        .collect();
    // libobs keeps the pointers for good, so they are never freed.
    let arguments = Box::leak(arguments.into_boxed_slice());
    revo_lib::obs::obs_set_cmdline_args(arguments.len() as i32, arguments.as_ptr().cast());
}

fn free_port() -> Option<u16> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).ok()?;
    Some(listener.local_addr().ok()?.port())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_accept_both_spellings() {
        let profile = serde_json::json!({ "a": "true", "b": false, "c": "false", "d": 3 });
        let read = |key, default| flag(Some(&profile), key, default);
        assert!(read("a", false) && !read("b", true) && !read("c", true));
        assert!(read("d", true) && read("missing", true) && !read("missing", false));
        assert!(flag(None, "a", true));
    }

    #[test]
    fn the_browser_needs_its_chromium() {
        let dir = std::env::temp_dir().join(format!("revo-browser-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let end = if cfg!(windows) { "dll" } else { "so" };
        std::fs::write(dir.join(format!("obs-browser.{end}")), "").unwrap();
        assert_eq!(find(&dir), None);
        std::fs::write(dir.join(format!("libcef.{end}")), "").unwrap();
        assert!(find(&dir).is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
