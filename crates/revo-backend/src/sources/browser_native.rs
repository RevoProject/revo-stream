//! The browser of OBS, `obs-browser` with its Chromium, when the runtime ships
//! it. It renders web pages as sources, with sound and, if wanted, on the GPU.
//! Without it, `super::browser` offers snapshots of an installed browser.

use std::{
    path::{Path, PathBuf},
    sync::OnceLock,
};

use revo_core::settings::BROWSER_ACCELERATION_KEY;

static MODULE: OnceLock<PathBuf> = OnceLock::new();

/// Whether browser sources come from OBS.
pub fn available() -> bool {
    MODULE.get().is_some()
}

/// Whether `module` is the browser of our own runtime, not some other file of
/// that name.
pub fn is_module(module: &Path) -> bool {
    MODULE.get().is_some_and(|own| own == module)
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

    eprintln!("[browser] obs-browser: acceleration={accelerated}");
}

/// Opens the developer tools of Chromium for the page of a source, in a window
/// of their own.
pub fn open_dev_tools(runtime: &crate::ObsRuntime, id: &str) -> Result<String, String> {
    if !available() {
        return Err("this version of RevoStream comes without the browser of OBS".into());
    }
    super::source_flags::with_scene_item(runtime, id, |_, source| {
        // SAFETY: the scene keeps the source alive during this call, and the
        // procedure, added by our patch of obs-browser, takes no arguments.
        let opened = unsafe {
            let procedures = revo_lib::obs::obs_source_get_proc_handler(source);
            let mut arguments: revo_lib::obs::calldata = std::mem::zeroed();
            let name = c"revo_open_dev_tools".as_ptr();
            let opened = revo_lib::obs::proc_handler_call(procedures, name, &mut arguments);
            revo_lib::obs::bfree(arguments.stack.cast());
            opened
        };
        match opened {
            true => Ok("developer tools opened".to_string()),
            false => Err("this source has no developer tools".to_string()),
        }
    })?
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
