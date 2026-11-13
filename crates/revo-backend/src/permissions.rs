//! Legacy-compatible macOS privacy (TCC) helpers.
//!
//! The implementation lives in `revo_core::platform::permissions` so the GPUI
//! application and the engine share one framework-neutral contract. This
//! module keeps the legacy string-pane API used by the Tauri adapter.

pub use revo_core::platform::permissions::PermissionsStatus;

pub fn status() -> PermissionsStatus {
    revo_core::platform::permissions::status()
}

pub fn request_screen_capture() -> PermissionsStatus {
    revo_core::platform::permissions::request_screen_capture()
}

pub fn open_privacy_pane(pane: String) -> Result<(), String> {
    let pane = revo_core::platform::permissions::PrivacyPane::parse(&pane)
        .ok_or_else(|| format!("unsupported privacy pane: {pane}"))?;
    revo_core::platform::permissions::open_privacy_pane(pane)
}
