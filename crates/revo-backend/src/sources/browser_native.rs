//! The browser of OBS, `obs-browser` with its Chromium, when the runtime ships
//! it. It renders web pages as sources, with sound and, if wanted, on the GPU.
//! Without it, `super::browser` offers snapshots of an installed browser.

use std::{
    ffi::CStr,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

use revo_core::ipc::PageState;
use revo_core::settings::BROWSER_ACCELERATION_KEY;

use crate::runtime::preview::{capture_view_pixels, CapturedPreviewFrame};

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

/// Calls a procedure that `scripts/obs/patch-obs-browser.py` adds, with numbers
/// that it may read and change.
///
/// # Safety
/// `source` has to stay alive during the call.
unsafe fn call(
    source: *mut revo_lib::obs::obs_source,
    procedure: &CStr,
    values: &mut [(&CStr, i64)],
) -> Result<(), String> {
    use revo_lib::obs::*;
    let mut arguments: calldata = std::mem::zeroed();
    let size = std::mem::size_of::<i64>();
    for (name, value) in values.iter() {
        let value: *const i64 = value;
        calldata_set_data(&mut arguments, name.as_ptr(), value.cast(), size);
    }
    let procedures = obs_source_get_proc_handler(source);
    let known = proc_handler_call(procedures, procedure.as_ptr(), &mut arguments);
    for (name, value) in values.iter_mut() {
        let value: *mut i64 = value;
        calldata_get_data(&arguments, name.as_ptr(), value.cast(), size);
    }
    bfree(arguments.stack.cast());
    match known {
        true => Ok(()),
        false => Err("the browser of OBS in this version cannot do that".into()),
    }
}

/// Opens the developer tools of Chromium for the page of a source, in a window
/// of their own.
pub fn open_dev_tools(runtime: &crate::ObsRuntime, id: &str) -> Result<String, String> {
    if !available() {
        return Err("this version of RevoStream comes without the browser of OBS".into());
    }
    super::source_flags::with_scene_item(runtime, id, |_, source| {
        // SAFETY: the scene keeps the source alive during this call.
        unsafe { call(source, c"revo_open_dev_tools", &mut []) }
            .map(|()| "developer tools opened".to_string())
            .map_err(|_| "this source has no developer tools".to_string())
    })?
}

/// A page the user is working in. It counts as shown for as long as this lives,
/// also when the scene changes.
pub struct Page {
    source: *mut revo_lib::obs::obs_weak_source,
    /// Of the picture sent last.
    shown: Option<Arc<CapturedPreviewFrame>>,
}

// SAFETY: a weak reference is counted atomically and may be used on any thread.
unsafe impl Send for Page {}

impl Page {
    pub fn open(runtime: &crate::ObsRuntime, id: &str) -> Result<Self, String> {
        super::source_flags::with_scene_item(runtime, id, |_, source| {
            // SAFETY: the scene keeps the source alive during this call.
            unsafe {
                let kind = revo_lib::obs::obs_source_get_id(source);
                if kind.is_null() || std::ffi::CStr::from_ptr(kind) != c"browser_source" {
                    return Err("select a browser source first".to_string());
                }
                revo_lib::obs::obs_source_inc_showing(source);
                revo_lib::obs::obs_source_send_focus(source, true);
                Ok(Self {
                    source: revo_lib::obs::obs_source_get_weak_source(source),
                    shown: None,
                })
            }
        })?
    }

    fn with<T>(&self, run: impl FnOnce(*mut revo_lib::obs::obs_source) -> T) -> Result<T, String> {
        // SAFETY: the weak reference is ours; the strong one is released below.
        let source = unsafe { revo_lib::obs::obs_weak_source_get_source(self.source) };
        if source.is_null() {
            return Err("the browser source was removed".into());
        }
        let result = run(source);
        unsafe { revo_lib::obs::obs_source_release(source) };
        Ok(result)
    }

    /// The page as it looks now, or `None` if it looks as it did last time.
    /// What is transparent comes out black.
    pub fn frame(
        &mut self,
        runtime: &mut crate::ObsRuntime,
    ) -> Result<Option<Arc<CapturedPreviewFrame>>, String> {
        if !runtime.initialized || runtime.preview_view.is_null() {
            return Err("OBS is not running".into());
        }
        let captured = self.with(|source| {
            // SAFETY: `with` holds the source.
            let (width, height) = unsafe {
                (
                    revo_lib::obs::obs_source_get_width(source),
                    revo_lib::obs::obs_source_get_height(source),
                )
            };
            if width == 0 || height == 0 {
                return Ok(None);
            }
            capture_view_pixels(runtime, width, height, source).map(Some)
        })??;
        let Some(captured) = captured else {
            return Ok(None);
        };
        let (width, height, mut pixels) = captured.into_parts();
        for pixel in pixels.chunks_exact_mut(4) {
            pixel[3] = 255;
        }
        let frame = CapturedPreviewFrame::from_parts(width, height, pixels);
        if self.shown.as_deref().is_some_and(|shown| {
            (shown.width(), shown.height()) == (width, height) && shown.pixels() == frame.pixels()
        }) {
            return Ok(None);
        }
        let frame = Arc::new(frame);
        self.shown = Some(Arc::clone(&frame));
        Ok(Some(frame))
    }

    /// One event with the names the interaction window uses. The point is in
    /// pixels of the page.
    #[allow(clippy::too_many_arguments)]
    pub fn mouse(
        &self,
        kind: &str,
        (x, y): (f64, f64),
        button: &str,
        buttons: i64,
        clicks: i64,
        (delta_x, delta_y): (f64, f64),
    ) -> Result<(), String> {
        let event = revo_lib::obs::obs_mouse_event {
            modifiers: held_buttons(buttons),
            x: x as i32,
            y: y as i32,
        };
        let button = match button {
            "middle" => 1,
            "right" => 2,
            _ => 0,
        };
        // SAFETY: `with` holds the source; libobs copies the event.
        self.with(|source| unsafe {
            use revo_lib::obs::*;
            match kind {
                "mouseMoved" => obs_source_send_mouse_move(source, &event, false),
                "mouseWheel" => {
                    obs_source_send_mouse_wheel(source, &event, delta_x as i32, delta_y as i32)
                }
                _ => {
                    let up = kind == "mouseReleased";
                    obs_source_send_mouse_click(source, &event, button, up, clicks.max(1) as u32)
                }
            }
        })
    }

    pub fn key(&self, kind: &str, key: &str, text: &str) -> Result<(), String> {
        let up = kind == "keyUp";
        let typed = if key == "enter" { "\r" } else { text };
        let typed = std::ffi::CString::new(if up { "" } else { typed }).unwrap_or_default();
        // SAFETY: as in `mouse`; `typed` outlives the call.
        self.with(|source| unsafe {
            let mut event: revo_lib::obs::obs_key_event = std::mem::zeroed();
            event.native_vkey = native_key(key, text);
            event.text = typed.as_ptr().cast_mut();
            revo_lib::obs::obs_source_send_key_click(source, &event, up);
        })
    }

    pub fn state(&self) -> Result<PageState, String> {
        let mut values = [
            (c"cursor", 0),
            (c"back", 0),
            (c"forward", 0),
            (c"loading", 0),
        ];
        // SAFETY: `with` holds the source.
        self.with(|source| unsafe {
            // Without our patch the pointer keeps its shape.
            let _ = call(source, c"revo_page_state", &mut values);
        })?;
        Ok(PageState {
            cursor: values[0].1 as u32,
            can_go_back: values[1].1 != 0,
            can_go_forward: values[2].1 != 0,
            loading: values[3].1 != 0,
        })
    }

    pub fn navigate(&self, forward: bool) -> Result<(), String> {
        let mut values = [(c"forward", i64::from(forward))];
        // SAFETY: `with` holds the source.
        self.with(|source| unsafe { call(source, c"revo_navigate", &mut values) })?
    }

    /// Loads the page again, past its cache.
    pub fn reload(&self) -> Result<(), String> {
        // SAFETY: `with` holds the source, and the properties are ours.
        self.with(|source| unsafe {
            let properties = revo_lib::obs::obs_source_properties(source);
            let button = revo_lib::obs::obs_properties_get(properties, c"refreshnocache".as_ptr());
            if !button.is_null() {
                revo_lib::obs::obs_property_button_clicked(button, source.cast());
            }
            revo_lib::obs::obs_properties_destroy(properties);
        })
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        // SAFETY: undoes `open` if the source still exists.
        let _ = self.with(|source| unsafe {
            revo_lib::obs::obs_source_send_focus(source, false);
            revo_lib::obs::obs_source_dec_showing(source);
        });
        unsafe { revo_lib::obs::obs_weak_source_release(self.source) };
    }
}

/// `MouseEvent.buttons` of the web as the flags of Chromium, for dragging.
fn held_buttons(buttons: i64) -> u32 {
    [(1, 1 << 4), (4, 1 << 5), (2, 1 << 6)]
        .into_iter()
        .filter(|(web, _)| buttons & web != 0)
        .fold(0, |flags, (_, flag)| flags | flag)
}

/// What obs-browser expects: on Linux the symbol of X11, elsewhere the virtual
/// key of Windows. Typed text goes along separately, so 0 does for the rest.
fn native_key(key: &str, text: &str) -> u32 {
    // Name, X11 symbol, virtual key.
    const NAMED: [(&str, u32, u32); 13] = [
        ("backspace", 0xff08, 0x08),
        ("tab", 0xff09, 0x09),
        ("enter", 0xff0d, 0x0d),
        ("escape", 0xff1b, 0x1b),
        ("delete", 0xffff, 0x2e),
        ("home", 0xff50, 0x24),
        ("left", 0xff51, 0x25),
        ("up", 0xff52, 0x26),
        ("right", 0xff53, 0x27),
        ("down", 0xff54, 0x28),
        ("pageup", 0xff55, 0x21),
        ("pagedown", 0xff56, 0x22),
        ("end", 0xff57, 0x23),
    ];
    if let Some((_, symbol, virtual_key)) = NAMED.iter().find(|(name, ..)| *name == key) {
        return if cfg!(target_os = "linux") {
            *symbol
        } else {
            *virtual_key
        };
    }
    let first = |text: &str| text.chars().next().filter(|_| text.chars().count() == 1);
    if cfg!(target_os = "linux") {
        return match first(text).or_else(|| first(key)) {
            Some(symbol) if u32::from(symbol) < 0x100 => symbol.into(),
            Some(symbol) => 0x0100_0000 + u32::from(symbol),
            None => 0,
        };
    }
    match first(key) {
        Some(symbol) if symbol.is_ascii_alphanumeric() || symbol == ' ' => {
            symbol.to_ascii_uppercase().into()
        }
        _ => 0,
    }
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
    fn punctuation_is_no_editing_key() {
        // As virtual keys these would be Delete, Page Up, and the arrows.
        for text in [".", "!", "%", "&", "'", "("] {
            let expected = if cfg!(target_os = "linux") {
                u32::from(text.as_bytes()[0])
            } else {
                0
            };
            assert_eq!(native_key(text, text), expected);
        }
        assert_ne!(native_key("delete", ""), native_key(".", "."));
        assert_ne!(native_key("a", "a"), 0);
    }

    #[test]
    fn held_buttons_have_their_own_flags() {
        assert_eq!(held_buttons(0), 0);
        assert_eq!(held_buttons(1 | 2), (1 << 4) | (1 << 6));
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
