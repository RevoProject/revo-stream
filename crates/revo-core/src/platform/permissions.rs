//! macOS privacy permissions (TCC) helpers shared by the GPUI UI and the
//! engine process.
//!
//! Permissions belong to the signed application bundle, not to a single
//! process inside it. These helpers expose the same preflight/request/open-pane
//! contract the legacy Tauri adapter used, without any GUI-framework
//! dependency. Non-macOS builds compile stubs that report no macOS onboarding
//! is needed and reject privacy-pane requests.

use serde::{Deserialize, Serialize};

/// The `ui_profile` flag set when the user dismisses first-run onboarding.
pub const ONBOARDING_DISMISSED_FLAG: &str = "permissions_onboarding_dismissed";

/// Current macOS privacy state. `macos` is false on every other platform, so
/// callers can gate onboarding without a compile-time branch at the call site.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionsStatus {
    pub macos: bool,
    pub screen_capture: bool,
    pub accessibility: bool,
}

impl Default for PermissionsStatus {
    fn default() -> Self {
        Self {
            macos: false,
            screen_capture: true,
            accessibility: true,
        }
    }
}

impl PermissionsStatus {
    /// True when the first-run overlay should explain the missing permission.
    /// Accessibility is optional, so it never opens the overlay on its own.
    pub fn onboarding_required(&self, dismissed: bool) -> bool {
        self.macos && !dismissed && !self.screen_capture
    }

    /// True while the overlay should be on screen. A just-granted screen
    /// capture keeps it visible once more so the restart note can be read.
    pub fn onboarding_visible(&self, dismissed: bool, just_granted: bool) -> bool {
        self.macos && !dismissed && (!self.screen_capture || just_granted)
    }
}

/// One System Settings privacy pane the onboarding can open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrivacyPane {
    ScreenCapture,
    Microphone,
    Camera,
    Accessibility,
    ListenEvent,
    AllFiles,
}

impl PrivacyPane {
    pub const ALL: [Self; 6] = [
        Self::ScreenCapture,
        Self::Microphone,
        Self::Camera,
        Self::Accessibility,
        Self::ListenEvent,
        Self::AllFiles,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ScreenCapture => "ScreenCapture",
            Self::Microphone => "Microphone",
            Self::Camera => "Camera",
            Self::Accessibility => "Accessibility",
            Self::ListenEvent => "ListenEvent",
            Self::AllFiles => "AllFiles",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|pane| pane.as_str() == value)
    }
}

#[cfg(target_os = "macos")]
mod imp {
    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGPreflightScreenCaptureAccess() -> bool;
        fn CGRequestScreenCaptureAccess() -> bool;
    }

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXIsProcessTrusted() -> bool;
    }

    pub fn preflight_screen_capture() -> bool {
        unsafe { CGPreflightScreenCaptureAccess() }
    }

    pub fn request_screen_capture() {
        // Posts the macOS Screen Recording consent dialog; safe off the main
        // thread, the system presents its own window.
        unsafe {
            CGRequestScreenCaptureAccess();
        }
    }

    pub fn accessibility_trusted() -> bool {
        unsafe { AXIsProcessTrusted() }
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    pub fn preflight_screen_capture() -> bool {
        true
    }

    pub fn accessibility_trusted() -> bool {
        true
    }
}

/// Reads the current screen-capture and accessibility state.
pub fn status() -> PermissionsStatus {
    PermissionsStatus {
        macos: cfg!(target_os = "macos"),
        screen_capture: imp::preflight_screen_capture(),
        accessibility: imp::accessibility_trusted(),
    }
}

/// Posts the system screen-recording consent dialog, then re-reads the state.
pub fn request_screen_capture() -> PermissionsStatus {
    #[cfg(target_os = "macos")]
    {
        imp::request_screen_capture();
    }
    status()
}

/// Opens the matching System Settings privacy pane on macOS.
pub fn open_privacy_pane(pane: PrivacyPane) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let url = format!(
            "x-apple.systempreferences:com.apple.preference.security?Privacy_{}",
            pane.as_str()
        );
        std::process::Command::new("open")
            .arg(url)
            .spawn()
            .map_err(|error| format!("failed to open System Settings: {error}"))?;
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = pane;
        Err("privacy panes are only available on macOS".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_reports_the_host_platform() {
        let status = status();
        assert_eq!(status.macos, cfg!(target_os = "macos"));
    }

    #[test]
    fn onboarding_is_macos_only_and_screen_capture_gated() {
        let required = PermissionsStatus {
            macos: true,
            screen_capture: false,
            accessibility: true,
        };
        assert!(required.onboarding_required(false));

        // The user dismissed it.
        assert!(!required.onboarding_required(true));

        // Access already granted.
        assert!(!PermissionsStatus {
            screen_capture: true,
            ..required
        }
        .onboarding_required(false));

        // Accessibility alone is optional and never opens the overlay.
        assert!(!PermissionsStatus {
            screen_capture: true,
            accessibility: false,
            ..required
        }
        .onboarding_required(false));

        // Non-macOS hosts never show macOS onboarding.
        assert!(!PermissionsStatus {
            macos: false,
            ..required
        }
        .onboarding_required(false));
    }

    #[test]
    fn onboarding_visibility_keeps_the_restart_note_readable() {
        let required = PermissionsStatus {
            macos: true,
            screen_capture: false,
            accessibility: true,
        };
        assert!(required.onboarding_visible(false, false));
        assert!(!required.onboarding_visible(true, false));

        let granted = PermissionsStatus {
            screen_capture: true,
            ..required
        };
        assert!(!granted.onboarding_visible(false, false));
        assert!(granted.onboarding_visible(false, true));
        assert!(!granted.onboarding_visible(true, true));

        assert!(!PermissionsStatus {
            macos: false,
            ..required
        }
        .onboarding_visible(false, true));
    }

    #[test]
    fn privacy_panes_round_trip_through_their_names() {
        for pane in PrivacyPane::ALL {
            assert_eq!(PrivacyPane::parse(pane.as_str()), Some(pane));
        }
        assert_eq!(PrivacyPane::parse("ScreenRecording"), None);
        assert_eq!(PrivacyPane::parse(""), None);
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn privacy_panes_are_rejected_off_macos() {
        for pane in PrivacyPane::ALL {
            assert_eq!(
                open_privacy_pane(pane).unwrap_err(),
                "privacy panes are only available on macOS"
            );
        }
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn non_macos_request_is_a_no_op_that_reports_granted() {
        let status = request_screen_capture();
        assert!(!status.macos);
        assert!(status.screen_capture);
        assert!(status.accessibility);
    }
}
