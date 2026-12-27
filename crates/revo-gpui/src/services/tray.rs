//! System tray icon for "Minimize to system tray".
//!
//! Linux only: a StatusNotifierItem, which needs no GTK. GPUI cannot hide a
//! window, so closing minimizes it, and the icon brings it back or quits.

use std::sync::mpsc::{channel, Receiver};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayEvent {
    Show,
    Quit,
}

pub struct Tray {
    events: Receiver<TrayEvent>,
    #[cfg(target_os = "linux")]
    handle: ksni::blocking::Handle<linux::Icon>,
}

impl Tray {
    /// Shows the icon. Fails where there is no tray; talks to the session bus,
    /// so background threads only.
    pub fn show() -> Result<Self, String> {
        let (sender, events) = channel::<TrayEvent>();
        #[cfg(target_os = "linux")]
        {
            use ksni::blocking::TrayMethods;
            let icon = linux::Icon::new(sender);
            let handle = icon.spawn().map_err(|error| error.to_string())?;
            Ok(Self { events, handle })
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (sender, events);
            Err("there is no tray support on this platform".into())
        }
    }

    pub fn events(&self) -> Vec<TrayEvent> {
        self.events.try_iter().collect()
    }
}

#[cfg(target_os = "linux")]
impl Drop for Tray {
    fn drop(&mut self) {
        let _ = self.handle.shutdown();
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::TrayEvent;
    use std::sync::mpsc::Sender;

    pub struct Icon {
        events: Sender<TrayEvent>,
        pixmap: Vec<ksni::Icon>,
    }

    impl Icon {
        pub fn new(events: Sender<TrayEvent>) -> Self {
            Self {
                events,
                pixmap: pixmap().into_iter().collect(),
            }
        }
    }

    /// The brand mark, in the ARGB order the protocol wants.
    pub fn pixmap() -> Option<ksni::Icon> {
        let png = include_bytes!("../../assets/brand/favicon.png");
        let image = image::load_from_memory(png).ok()?.into_rgba8();
        let (width, height) = image.dimensions();
        let mut data = image.into_raw();
        for pixel in data.chunks_exact_mut(4) {
            pixel.rotate_right(1);
        }
        Some(ksni::Icon {
            width: width as i32,
            height: height as i32,
            data,
        })
    }

    impl ksni::Tray for Icon {
        fn id(&self) -> String {
            "revostream".into()
        }

        fn title(&self) -> String {
            "RevoStream".into()
        }

        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            self.pixmap.clone()
        }

        fn activate(&mut self, _x: i32, _y: i32, _token: Option<String>) {
            let _ = self.events.send(TrayEvent::Show);
        }

        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            let item = |label: &str, event| {
                ksni::menu::StandardItem {
                    label: label.into(),
                    activate: Box::new(move |icon: &mut Self, _token| {
                        let _ = icon.events.send(event);
                    }),
                    ..Default::default()
                }
                .into()
            };
            vec![
                item("Show RevoStream", TrayEvent::Show),
                item("Quit", TrayEvent::Quit),
            ]
        }
    }

    #[cfg(test)]
    #[test]
    fn the_icon_is_complete_argb() {
        let icon = pixmap().expect("bundled icon");
        assert_eq!(icon.data.len(), (icon.width * icon.height * 4) as usize);
        assert!(icon.data.chunks_exact(4).any(|pixel| pixel[0] == 255));
    }
}
