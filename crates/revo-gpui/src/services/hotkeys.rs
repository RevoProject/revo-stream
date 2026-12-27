//! Shortcuts from Settings > Shortcuts that work outside the window.
//!
//! On X11 the keyboard state is read, as OBS does, instead of grabbing the
//! combinations, so other programs still receive them. Nothing is read while no
//! shortcut is set. Keys pressed inside the application come from GPUI.
//!
//! Wayland shows no program the keys of another. There the desktop watches for
//! the combinations and reports them through the GlobalShortcuts portal, once
//! the user has agreed.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{channel, Receiver},
    Arc,
};

/// An action and the combination that triggers it, in canonical form.
pub type Binding = (&'static str, String);

/// An action whose keys went down (`true`) or up.
pub type Event = (&'static str, bool);

pub struct GlobalHotkeys {
    events: Receiver<Event>,
    stop: Arc<AtomicBool>,
    takes_keys: bool,
    sees_our_windows: bool,
}

/// Name of the desktop entry.
#[cfg(target_os = "linux")]
pub const APP_ID: &str = "com.revoproject.stream";

/// Tells the portal which application this is; it wants to know before anything
/// else is asked of it. Without a name, some desktops refuse shortcuts.
pub fn introduce() {
    #[cfg(target_os = "linux")]
    if portal::on_wayland() {
        portal::introduce();
    }
}

impl GlobalHotkeys {
    /// Starts watching. On Wayland this waits for the user's consent.
    pub async fn watch(bindings: Vec<Binding>) -> Result<Self, String> {
        #[cfg(target_os = "linux")]
        {
            if !portal::on_wayland() {
                return Self::watch_keyboard(bindings);
            }
            let error = match portal::watch(&bindings).await {
                Ok(hotkeys) => return Ok(hotkeys),
                Err(error) => error,
            };
            // Xwayland still shows the keys pressed in the X11 programs.
            eprintln!("[hotkeys] no global shortcuts from the desktop: {error}");
            let mut hotkeys = Self::watch_keyboard(bindings)
                .map_err(|_| "this desktop offers no global shortcuts".to_string())?;
            hotkeys.sees_our_windows = false;
            Ok(hotkeys)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = bindings;
            Err("this platform is not supported yet".into())
        }
    }

    /// Connects to the X server, so background threads only.
    #[cfg(target_os = "linux")]
    fn watch_keyboard(bindings: Vec<Binding>) -> Result<Self, String> {
        let (sender, events) = channel::<Event>();
        let stop = Arc::new(AtomicBool::new(false));
        let mut keyboard = linux::Keyboard::connect()?;
        let stopped = stop.clone();
        std::thread::Builder::new()
            .name("hotkeys".into())
            .spawn(move || {
                let bindings = linux::resolve(&keyboard, &bindings);
                let mut held: Vec<&'static str> = Vec::new();
                while !stopped.load(Ordering::Acquire) {
                    std::thread::sleep(std::time::Duration::from_millis(30));
                    let Ok(keys) = keyboard.pressed() else {
                        // Nothing may stay pressed for good.
                        for action in held {
                            let _ = sender.send((action, false));
                        }
                        return;
                    };
                    for (action, combo) in &bindings {
                        let down = combo.matches(&keys);
                        let was = held.contains(action);
                        if down && !was {
                            held.push(action);
                            if sender.send((*action, true)).is_err() {
                                return;
                            }
                        } else if !down && was {
                            held.retain(|held| held != action);
                            if sender.send((*action, false)).is_err() {
                                return;
                            }
                        }
                    }
                }
            })
            .map_err(|error| error.to_string())?;
        Ok(Self {
            events,
            stop,
            takes_keys: false,
            sees_our_windows: true,
        })
    }

    /// Whether the combinations may not reach our own windows either.
    pub fn takes_keys(&self) -> bool {
        self.takes_keys
    }

    /// Whether keys pressed in our own windows are reported as well.
    pub fn sees_our_windows(&self) -> bool {
        self.sees_our_windows
    }

    pub fn events(&self) -> Vec<Event> {
        self.events.try_iter().collect()
    }
}

impl Drop for GlobalHotkeys {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

#[cfg(target_os = "linux")]
mod portal {
    use super::{channel, Arc, AtomicBool, Binding, GlobalHotkeys, Ordering};
    use ashpd::desktop::global_shortcuts::{BindShortcutsOptions, GlobalShortcuts, NewShortcut};
    use smol::{future::FutureExt, stream::StreamExt};
    use std::time::Duration;

    /// Name of the desktop entry the packages install.

    pub fn on_wayland() -> bool {
        std::env::var_os("WAYLAND_DISPLAY").is_some_and(|display| !display.is_empty())
    }

    pub fn introduce() {
        let Ok(id) = ashpd::AppID::try_from(super::APP_ID) else {
            return;
        };
        // Older portals have no such call, and a missing one must not hold up
        // the start.
        let register = async {
            ashpd::register_host_app(id)
                .await
                .map_err(|e| e.to_string())
        };
        let timeout = async {
            smol::Timer::after(Duration::from_millis(500)).await;
            Err("the portal does not answer".to_string())
        };
        if let Err(error) = smol::block_on(register.or(timeout)) {
            eprintln!("[hotkeys] not registered with the portal: {error}");
        }
    }

    pub async fn watch(bindings: &[Binding]) -> Result<GlobalHotkeys, String> {
        let shortcuts: Vec<NewShortcut> = bindings
            .iter()
            .map(|(action, combo)| {
                NewShortcut::new(*action, label(action))
                    .preferred_trigger(trigger(combo).as_deref())
            })
            .collect();
        let text = |error: ashpd::Error| error.to_string();
        let portal = GlobalShortcuts::new().await.map_err(text)?;
        let session = portal
            .create_session(Default::default())
            .await
            .map_err(text)?;
        // Before binding, so nothing pressed right after is missed.
        let pressed = portal.receive_activated().await.map_err(text)?;
        let released = portal.receive_deactivated().await.map_err(text)?;
        let mut events = Box::pin(smol::stream::or(
            pressed.map(|event| (event.shortcut_id().to_owned(), true)),
            released.map(|event| (event.shortcut_id().to_owned(), false)),
        ));
        let bound = async {
            let request = portal
                .bind_shortcuts(&session, &shortcuts, None, BindShortcutsOptions::default())
                .await?;
            request.response()
        };
        if let Err(error) = bound.await {
            let _ = session.close().await;
            return Err(error.to_string());
        }
        let (sender, receiver) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let actions: Vec<&'static str> = bindings.iter().map(|(action, _)| *action).collect();
        std::thread::Builder::new()
            .name("hotkeys".into())
            .spawn(move || {
                smol::block_on(async move {
                    while !stopped.load(Ordering::Acquire) {
                        let next = async { Some(events.next().await) };
                        let pause = async {
                            smol::Timer::after(Duration::from_millis(100)).await;
                            None
                        };
                        let (id, down) = match next.or(pause).await {
                            None => continue,
                            // The bus is gone; nothing may stay pressed for good.
                            Some(None) => {
                                for action in actions {
                                    let _ = sender.send((action, false));
                                }
                                return;
                            }
                            Some(Some(event)) => event,
                        };
                        let action = actions.iter().find(|action| **action == id);
                        if action.is_some_and(|action| sender.send((*action, down)).is_err()) {
                            break;
                        }
                    }
                    let _ = session.close().await;
                });
            })
            .map_err(|error| error.to_string())?;
        Ok(GlobalHotkeys {
            events: receiver,
            stop,
            takes_keys: true,
            sees_our_windows: true,
        })
    }

    fn label(action: &str) -> &'static str {
        crate::components::modal::SHORTCUTS
            .iter()
            .find(|(_, key)| *key == action)
            .map_or("RevoStream", |(label, _)| label)
    }

    /// A combination in the form of the XDG shortcuts specification.
    fn trigger(combo: &str) -> Option<String> {
        let (modifiers, key) = super::linux::split(combo)?;
        let key = match key {
            "Enter" => "Return",
            "Esc" => "Escape",
            "Backspace" => "BackSpace",
            "PageUp" => "Page_Up",
            "PageDown" => "Page_Down",
            "Quote" => "apostrophe",
            "BracketLeft" => "bracketleft",
            "BracketRight" => "bracketright",
            "Tab" | "Delete" | "Insert" | "Home" | "End" | "Up" | "Down" | "Left" | "Right" => key,
            _ if key.len() > 1 && key.starts_with('F') => key,
            // Letters and the remaining symbols have lower-case names.
            _ => &key.to_ascii_lowercase(),
        };
        let mut trigger = String::new();
        for modifier in modifiers {
            trigger += match modifier {
                "Ctrl" => "CTRL+",
                "Alt" => "ALT+",
                "Shift" => "SHIFT+",
                "Super" => "LOGO+",
                _ => return None,
            };
        }
        Some(trigger + key)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn combinations_follow_the_xdg_specification() {
            let trigger = |combo| trigger(combo).unwrap();
            assert_eq!(trigger("Ctrl+Shift+F9"), "CTRL+SHIFT+F9");
            assert_eq!(trigger("Super+R"), "LOGO+r");
            assert_eq!(trigger("Alt+PageUp"), "ALT+Page_Up");
            assert_eq!(trigger("Ctrl+Space"), "CTRL+space");
            assert_eq!(trigger("Ctrl+BracketLeft"), "CTRL+bracketleft");
            assert_eq!(label("shortcut_save_replay"), "Save replay");
        }

        /// Prints what arrives, for a session with a real or simulated portal.
        #[test]
        #[ignore = "needs a session bus with a GlobalShortcuts portal"]
        fn the_portal_reports_a_shortcut() {
            introduce();
            let bindings = vec![("shortcut_save_replay", "Ctrl+Shift+F9".to_string())];
            let hotkeys = smol::block_on(watch(&bindings)).unwrap();
            for _ in 0..100 {
                let events = hotkeys.events();
                if !events.is_empty() {
                    assert_eq!(events[0], ("shortcut_save_replay", true));
                    drop(hotkeys);
                    // Time to close the session.
                    std::thread::sleep(Duration::from_millis(500));
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            panic!("no shortcut arrived");
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::Binding;
    use x11rb::{
        connection::Connection, protocol::xproto::ConnectionExt, rust_connection::RustConnection,
    };

    /// One bit per keycode.
    pub type Keys = [u8; 32];

    pub struct Keyboard {
        connection: RustConnection,
        first: u8,
        per_code: usize,
        symbols: Vec<u32>,
    }

    impl Keyboard {
        pub fn connect() -> Result<Self, String> {
            let (connection, _) = x11rb::connect(None).map_err(|error| error.to_string())?;
            let first = connection.setup().min_keycode;
            let count = connection.setup().max_keycode - first + 1;
            let mapping = connection
                .get_keyboard_mapping(first, count)
                .map_err(|error| error.to_string())?
                .reply()
                .map_err(|error| error.to_string())?;
            Ok(Self {
                connection,
                first,
                per_code: mapping.keysyms_per_keycode as usize,
                symbols: mapping.keysyms,
            })
        }

        pub fn pressed(&mut self) -> Result<Keys, String> {
            let reply = self
                .connection
                .query_keymap()
                .map_err(|error| error.to_string())?
                .reply()
                .map_err(|error| error.to_string())?;
            Ok(reply.keys)
        }

        /// Keycodes with one of these symbols, shifted or not.
        fn codes(&self, wanted: &[u32]) -> Vec<u8> {
            self.symbols
                .chunks(self.per_code.max(1))
                .enumerate()
                .filter(|(_, symbols)| symbols.iter().take(2).any(|s| wanted.contains(s)))
                .map(|(index, _)| self.first + index as u8)
                .collect()
        }
    }

    pub struct Combo {
        /// Per modifier: whether it has to be down, and its keycodes.
        pub modifiers: Vec<(bool, Vec<u8>)>,
        pub keys: Vec<u8>,
    }

    impl Combo {
        pub fn matches(&self, pressed: &Keys) -> bool {
            let down = |codes: &[u8]| {
                codes
                    .iter()
                    .any(|code| pressed[*code as usize / 8] & (1 << (code % 8)) != 0)
            };
            down(&self.keys)
                && self
                    .modifiers
                    .iter()
                    .all(|(wanted, codes)| down(codes) == *wanted)
        }
    }

    /// Left and right keysym of each modifier.
    const MODIFIERS: [(&str, [u32; 2]); 4] = [
        ("Ctrl", [0xffe3, 0xffe4]),
        ("Alt", [0xffe9, 0xffea]),
        ("Shift", [0xffe1, 0xffe2]),
        ("Super", [0xffeb, 0xffec]),
    ];

    pub fn resolve(keyboard: &Keyboard, bindings: &[Binding]) -> Vec<(&'static str, Combo)> {
        bindings
            .iter()
            .filter_map(|(action, combo)| {
                let (modifiers, key) = split(combo)?;
                let keys = keyboard.codes(&keysyms(key)?);
                let modifiers = MODIFIERS
                    .iter()
                    .map(|(name, symbols)| (modifiers.contains(name), keyboard.codes(symbols)))
                    .collect();
                (!keys.is_empty()).then_some((*action, Combo { modifiers, keys }))
            })
            .collect()
    }

    pub fn split(combo: &str) -> Option<(Vec<&str>, &str)> {
        let mut parts: Vec<&str> = combo.split('+').collect();
        let key = parts.pop().filter(|key| !key.is_empty())?;
        Some((parts, key))
    }

    /// Symbols of a key as [`super::Binding`] spells it.
    pub fn keysyms(key: &str) -> Option<Vec<u32>> {
        let named = match key {
            "Space" => 0x20,
            "Enter" => 0xff0d,
            "Esc" => 0xff1b,
            "Tab" => 0xff09,
            "Backspace" => 0xff08,
            "Delete" => 0xffff,
            "Insert" => 0xff63,
            "Home" => 0xff50,
            "End" => 0xff57,
            "PageUp" => 0xff55,
            "PageDown" => 0xff56,
            "Up" => 0xff52,
            "Down" => 0xff54,
            "Left" => 0xff51,
            "Right" => 0xff53,
            "Minus" => 0x2d,
            "Equal" => 0x3d,
            "Comma" => 0x2c,
            "Period" => 0x2e,
            "Slash" => 0x2f,
            "Backslash" => 0x5c,
            "Semicolon" => 0x3b,
            "Quote" => 0x27,
            "Grave" => 0x60,
            "BracketLeft" => 0x5b,
            "BracketRight" => 0x5d,
            _ => 0,
        };
        if named != 0 {
            return Some(vec![named]);
        }
        let mut characters = key.chars();
        if let (Some(character), None) = (characters.next(), characters.next()) {
            // Latin-1 characters are their own symbols.
            return character.is_ascii().then(|| {
                vec![
                    character.to_ascii_lowercase() as u32,
                    character.to_ascii_uppercase() as u32,
                ]
            });
        }
        let number: u32 = key.strip_prefix('F')?.parse().ok()?;
        (1..=24).contains(&number).then(|| vec![0xffbd + number])
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn keys_resolve_to_x11_symbols() {
            assert_eq!(keysyms("F9"), Some(vec![0xffc6]));
            assert_eq!(keysyms("R"), Some(vec![0x72, 0x52]));
            assert_eq!(keysyms("Ż"), None);
            assert_eq!(keysyms("Mystery"), None);
            assert_eq!(split("Ctrl+Shift+F9"), Some((vec!["Ctrl", "Shift"], "F9")));
        }

        #[test]
        fn a_combination_needs_exactly_its_modifiers() {
            let combo = Combo {
                modifiers: vec![(true, vec![37, 105]), (false, vec![50])],
                keys: vec![75],
            };
            let keys = |codes: &[u8]| {
                let mut keys: Keys = [0; 32];
                for code in codes {
                    keys[*code as usize / 8] |= 1 << (code % 8);
                }
                keys
            };
            assert!(combo.matches(&keys(&[37, 75])));
            assert!(combo.matches(&keys(&[105, 75])));
            assert!(!combo.matches(&keys(&[75])));
            assert!(!combo.matches(&keys(&[37, 50, 75])));
        }
    }
}
