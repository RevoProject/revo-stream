//! Shortcuts from Settings > Shortcuts that work outside the window.
//!
//! X11 only. The keyboard state is read, as OBS does, instead of grabbing the
//! combinations, so other programs still receive them. Nothing is read while no
//! shortcut is set. Keys pressed inside the application come from GPUI.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{channel, Receiver},
    Arc,
};

/// An action and the combination that triggers it, in canonical form.
pub type Binding = (&'static str, String);

pub struct GlobalHotkeys {
    events: Receiver<&'static str>,
    stop: Arc<AtomicBool>,
}

impl GlobalHotkeys {
    /// Connects to the X server, so background threads only.
    pub fn watch(bindings: Vec<Binding>) -> Result<Self, String> {
        let (sender, events) = channel::<&'static str>();
        let stop = Arc::new(AtomicBool::new(false));
        #[cfg(target_os = "linux")]
        {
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
                            return;
                        };
                        for (action, combo) in &bindings {
                            let down = combo.matches(&keys);
                            let was = held.contains(action);
                            if down && !was {
                                held.push(action);
                                if sender.send(*action).is_err() {
                                    return;
                                }
                            } else if !down && was {
                                held.retain(|held| held != action);
                            }
                        }
                    }
                })
                .map_err(|error| error.to_string())?;
            Ok(Self { events, stop })
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (bindings, sender, events, stop);
            Err("shortcuts work only inside the window on this platform".into())
        }
    }

    pub fn events(&self) -> Vec<&'static str> {
        self.events.try_iter().collect()
    }
}

impl Drop for GlobalHotkeys {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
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

    fn split(combo: &str) -> Option<(Vec<&str>, &str)> {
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
