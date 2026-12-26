//! The monitors a projector can fill.

use gpui::{App, Bounds, DisplayId, Pixels};

#[derive(Clone, Debug, PartialEq)]
pub struct Monitor {
    pub label: String,
    pub bounds: Bounds<Pixels>,
    /// On X11 all monitors are one display, and the place decides.
    pub display: Option<DisplayId>,
}

/// Empty where a program cannot choose, as on Wayland: a projector opens on the
/// monitor the desktop picks.
pub fn list(cx: &App) -> Vec<Monitor> {
    #[cfg(target_os = "linux")]
    return match gpui::guess_compositor() {
        "X11" => x11::list(cx).unwrap_or_default(),
        _ => Vec::new(),
    };
    #[cfg(target_os = "windows")]
    let connectors = connectors::list();
    #[cfg(target_os = "macos")]
    let connectors: Vec<String> = Vec::new();
    #[cfg(not(target_os = "linux"))]
    cx.displays()
        .into_iter()
        .enumerate()
        .map(|(index, display)| Monitor {
            label: label(
                index,
                connectors.get(index).map_or("", String::as_str),
                display.bounds(),
            ),
            bounds: display.bounds(),
            display: Some(display.id()),
        })
        .collect()
}

fn label(index: usize, name: &str, bounds: Bounds<Pixels>) -> String {
    let name = match name {
        "" => format!("Monitor {}", index + 1),
        name => name.to_string(),
    };
    let size = bounds.size;
    format!(
        "{name} ({}x{})",
        f32::from(size.width).round(),
        f32::from(size.height).round()
    )
}

#[cfg(target_os = "linux")]
mod x11 {
    use gpui::{point, px, size, App, Bounds};
    use x11rb::{connection::Connection, protocol::randr, protocol::xproto::ConnectionExt};

    pub fn list(cx: &App) -> Option<Vec<super::Monitor>> {
        let (connection, screen) = x11rb::connect(None).ok()?;
        let screen = connection.setup().roots.get(screen)?;
        let monitors = randr::get_monitors(&connection, screen.root, true).ok()?;
        let monitors = monitors.reply().ok()?.monitors;
        // GPUI measures in pixels of its own.
        let width = cx.displays().first()?.bounds().size.width;
        let scale = f32::from(screen.width_in_pixels) / f32::from(width).max(1.);
        let list = monitors.iter().enumerate().map(|(index, monitor)| {
            let name = connection.get_atom_name(monitor.name).ok();
            let name = name.and_then(|name| name.reply().ok());
            let name = name.map(|name| String::from_utf8_lossy(&name.name).into_owned());
            let real = Bounds::new(
                point(px(monitor.x.into()), px(monitor.y.into())),
                size(px(monitor.width.into()), px(monitor.height.into())),
            );
            super::Monitor {
                label: super::label(index, &name.unwrap_or_default(), real),
                bounds: real.map(|length| length / scale),
                display: None,
            }
        });
        Some(list.collect())
    }
}

/// What each monitor is plugged into, in the order GPUI lists them.
#[cfg(target_os = "windows")]
mod connectors {
    use windows::core::BOOL;
    use windows::Win32::{
        Devices::Display::*,
        Foundation::{LPARAM, RECT},
        Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW},
    };

    pub fn list() -> Vec<String> {
        let known = active_paths();
        devices()
            .into_iter()
            .map(|device| {
                let found = known.iter().find(|(name, _)| *name == device);
                found.map_or_else(String::new, |(_, connector)| connector.clone())
            })
            .collect()
    }

    /// `\\.\DISPLAY1` and so on.
    fn devices() -> Vec<[u16; 32]> {
        unsafe extern "system" fn visit(
            monitor: HMONITOR,
            _: HDC,
            _: *mut RECT,
            list: LPARAM,
        ) -> BOOL {
            let mut info = MONITORINFOEXW::default();
            info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
            // SAFETY: `cbSize` tells the size, and `list` is the vector below.
            unsafe {
                let _ = GetMonitorInfoW(monitor, (&raw mut info).cast());
                (*(list.0 as *mut Vec<[u16; 32]>)).push(info.szDevice);
            }
            true.into()
        }
        let mut list: Vec<[u16; 32]> = Vec::new();
        // SAFETY: the vector outlives the call, which visits before it returns.
        unsafe {
            let _ = EnumDisplayMonitors(None, None, Some(visit), LPARAM(&raw mut list as isize));
        }
        list
    }

    fn active_paths() -> Vec<([u16; 32], String)> {
        let (mut paths, mut modes) = (0, 0);
        // SAFETY: the lists are as long as Windows asked for, and every request
        // carries its own size and kind.
        unsafe {
            let flags = QDC_ONLY_ACTIVE_PATHS;
            if GetDisplayConfigBufferSizes(flags, &mut paths, &mut modes).is_err() {
                return Vec::new();
            }
            let mut path_list = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
            let mut mode_list = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
            let result = QueryDisplayConfig(
                flags,
                &mut paths,
                path_list.as_mut_ptr(),
                &mut modes,
                mode_list.as_mut_ptr(),
                None,
            );
            if result.is_err() {
                return Vec::new();
            }
            path_list.truncate(paths as usize);
            path_list
                .iter()
                .filter_map(|path| {
                    let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
                    source.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
                    source.header.size = size_of_val(&source) as u32;
                    source.header.adapterId = path.sourceInfo.adapterId;
                    source.header.id = path.sourceInfo.id;
                    let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
                    target.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
                    target.header.size = size_of_val(&target) as u32;
                    target.header.adapterId = path.targetInfo.adapterId;
                    target.header.id = path.targetInfo.id;
                    if DisplayConfigGetDeviceInfo(&mut source.header) != 0
                        || DisplayConfigGetDeviceInfo(&mut target.header) != 0
                    {
                        return None;
                    }
                    let kind = kind(target.outputTechnology)?;
                    let number = target.connectorInstance.max(1);
                    Some((source.viewGdiDeviceName, format!("{kind}-{number}")))
                })
                .collect()
        }
    }

    fn kind(technology: DISPLAYCONFIG_VIDEO_OUTPUT_TECHNOLOGY) -> Option<&'static str> {
        Some(match technology {
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_HDMI => "HDMI",
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DVI => "DVI",
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_HD15 => "VGA",
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EXTERNAL => "DP",
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED
            | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_LVDS
            | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL => "eDP",
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px, size};

    #[test]
    fn monitors_are_named_by_what_is_known() {
        let bounds = Bounds::new(point(px(0.), px(0.)), size(px(1920.), px(1080.)));
        assert_eq!(label(1, "", bounds), "Monitor 2 (1920x1080)");
        assert_eq!(label(0, "DP-1", bounds), "DP-1 (1920x1080)");
    }
}
