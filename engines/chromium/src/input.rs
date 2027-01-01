//! Turns the shell's pointer and key messages into Chromium's events.

use std::time::{Duration, Instant};

use cef::{KeyEvent, KeyEventType, MouseButtonType, MouseEvent};
use engine_ipc::{Key, Modifiers, MouseButton, NamedKey};

// Chromium's event flags.
const SHIFT: u32 = 1 << 1;
const CONTROL: u32 = 1 << 2;
const ALT: u32 = 1 << 3;
const LEFT_BUTTON: u32 = 1 << 4;
const MIDDLE_BUTTON: u32 = 1 << 5;
const RIGHT_BUTTON: u32 = 1 << 6;
const COMMAND: u32 = 1 << 7;

/// Presses this close together, in time and place, count as one multiple click.
const MULTI_CLICK: Duration = Duration::from_millis(400);
const MULTI_CLICK_REACH: i32 = 4;

/// Where the pointer is, in points, and what is held down.
#[derive(Default)]
pub struct Pointer {
    x: i32,
    y: i32,
    buttons: u32,
    /// The last press: when, where, which button and how many in a row.
    last_press: Option<(Instant, i32, i32, u32, i32)>,
}

/// What a button message means.
pub enum Pressed {
    /// A click to pass on: the event, the button, and the click count.
    Click(MouseEvent, MouseButtonType, i32),
    /// The mouse's back or forward button: go this far through history.
    Travel(i32),
}

impl Pointer {
    pub fn event(&self) -> MouseEvent {
        MouseEvent {
            x: self.x,
            y: self.y,
            modifiers: self.buttons,
        }
    }

    /// The pointer is at `(x, y)` device pixels.
    pub fn moved(&mut self, x: f32, y: f32, scale: f32) -> MouseEvent {
        self.x = (x / scale).round() as i32;
        self.y = (y / scale).round() as i32;
        self.event()
    }

    pub fn pressed(
        &mut self,
        x: f32,
        y: f32,
        scale: f32,
        button: MouseButton,
        down: bool,
    ) -> Pressed {
        let (kind, flag) = match button {
            MouseButton::Primary => (MouseButtonType::LEFT, LEFT_BUTTON),
            MouseButton::Auxiliary => (MouseButtonType::MIDDLE, MIDDLE_BUTTON),
            MouseButton::Secondary => (MouseButtonType::RIGHT, RIGHT_BUTTON),
            MouseButton::Back => return Pressed::Travel(-1),
            MouseButton::Forward => return Pressed::Travel(1),
        };
        self.moved(x, y, scale);
        let clicks = if down {
            let now = Instant::now();
            let clicks = match self.last_press {
                Some((at, x, y, last, clicks))
                    if last == flag
                        && now.duration_since(at) < MULTI_CLICK
                        && (x - self.x).abs() <= MULTI_CLICK_REACH
                        && (y - self.y).abs() <= MULTI_CLICK_REACH =>
                {
                    clicks % 3 + 1
                }
                _ => 1,
            };
            self.last_press = Some((now, self.x, self.y, flag, clicks));
            self.buttons |= flag;
            clicks
        } else {
            self.buttons &= !flag;
            self.last_press.map_or(1, |press| press.4)
        };
        // A press's own event already says the button is down.
        let mut event = self.event();
        event.modifiers |= flag;
        Pressed::Click(event, kind, clicks)
    }
}

/// An editing command that a Mac gives with the command key.
pub enum Edit {
    Copy,
    Cut,
    Paste,
    SelectAll,
    Undo,
    Redo,
}

/// The command a key gives, on a Mac. Elsewhere Chromium itself edits when
/// it gets the key with control held, after the page has had its say.
pub fn edit_command(key: &Key, modifiers: Modifiers) -> Option<Edit> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let Key::Character(character) = key else {
        return None;
    };
    if !modifiers.meta || modifiers.control || modifiers.alt {
        return None;
    }
    Some(match (character.to_lowercase().as_str(), modifiers.shift) {
        ("c", false) => Edit::Copy,
        ("x", false) => Edit::Cut,
        ("v", false) => Edit::Paste,
        ("a", false) => Edit::SelectAll,
        ("z", false) => Edit::Undo,
        ("z", true) => Edit::Redo,
        _ => return None,
    })
}

fn flags(modifiers: Modifiers) -> u32 {
    [
        (modifiers.shift, SHIFT),
        (modifiers.control, CONTROL),
        (modifiers.alt, ALT),
        (modifiers.meta, COMMAND),
    ]
    .into_iter()
    .filter_map(|(held, flag)| held.then_some(flag))
    .sum()
}

/// A named key's Windows virtual key code, which Chromium uses on every
/// system, its code on a keyboard of this system, and the character it
/// types, if any.
fn named(key: NamedKey) -> (i32, i32, u16) {
    // Codes on a Mac, in X11 (which Wayland shares), and the PC scan code.
    let (code, mac, x11, scan, character) = match key {
        NamedKey::Enter => (0x0D, 36, 36, 0x1C, 0x0D),
        NamedKey::Tab => (0x09, 48, 23, 0x0F, 0x09),
        NamedKey::Backspace => (0x08, 51, 22, 0x0E, 0x08),
        NamedKey::Delete => (0x2E, 117, 119, 0xE053, 0x7F),
        NamedKey::Escape => (0x1B, 53, 9, 0x01, 0x1B),
        NamedKey::ArrowLeft => (0x25, 123, 113, 0xE04B, 0),
        NamedKey::ArrowUp => (0x26, 126, 111, 0xE048, 0),
        NamedKey::ArrowRight => (0x27, 124, 114, 0xE04D, 0),
        NamedKey::ArrowDown => (0x28, 125, 116, 0xE050, 0),
        NamedKey::Home => (0x24, 115, 110, 0xE047, 0),
        NamedKey::End => (0x23, 119, 115, 0xE04F, 0),
        NamedKey::PageUp => (0x21, 116, 112, 0xE049, 0),
        NamedKey::PageDown => (0x22, 121, 117, 0xE051, 0),
    };
    let native = if cfg!(target_os = "macos") {
        mac
    } else if cfg!(windows) {
        scan
    } else {
        x11
    };
    (code, native, character)
}

/// The code of the key that types `character` on a keyboard of this system
/// laid out as in the United States, or one that no key has. The page is
/// told of it as the place of the key; what the key types is said separately.
fn place_of(character: char) -> i32 {
    /// A row of the keyboard: what its keys type, without and with shift.
    struct Row {
        plain: &'static str,
        shifted: &'static str,
        /// The PC scan code of its first key. The others follow it.
        scan: i32,
        /// The codes its keys have on a Mac, which follow no order.
        mac: &'static [i32],
    }
    const ROWS: [Row; 5] = [
        Row {
            plain: "1234567890-=",
            shifted: "!@#$%^&*()_+",
            scan: 0x02,
            mac: &[18, 19, 20, 21, 23, 22, 26, 28, 25, 29, 27, 24],
        },
        Row {
            plain: "qwertyuiop[]",
            shifted: "QWERTYUIOP{}",
            scan: 0x10,
            mac: &[12, 13, 14, 15, 17, 16, 32, 34, 31, 35, 33, 30],
        },
        Row {
            plain: "asdfghjkl;'`",
            shifted: "ASDFGHJKL:\"~",
            scan: 0x1E,
            mac: &[0, 1, 2, 3, 5, 4, 38, 40, 37, 41, 39, 50],
        },
        Row {
            plain: "\\zxcvbnm,./",
            shifted: "|ZXCVBNM<>?",
            scan: 0x2B,
            mac: &[42, 6, 7, 8, 9, 11, 45, 46, 43, 47, 44],
        },
        Row {
            plain: " ",
            shifted: " ",
            scan: 0x39,
            mac: &[49],
        },
    ];
    let found = ROWS.iter().find_map(|row| {
        let along = |keys: &str| keys.chars().position(|typed| typed == character);
        Some((row, along(row.plain).or_else(|| along(row.shifted))?))
    });
    match found {
        // On a Mac, 0 is the key for A.
        None if cfg!(target_os = "macos") => 0xFFFF,
        None => 0,
        Some((row, along)) if cfg!(target_os = "macos") => row.mac[along],
        Some((row, along)) if cfg!(windows) => row.scan + along as i32,
        // X11 numbers these keys as a PC does, from eight.
        Some((row, along)) => row.scan + along as i32 + 8,
    }
}

/// The virtual key code of the key that types `character`, where there is
/// an obvious one: letters, digits and the space bar.
fn key_code_of(character: char) -> i32 {
    match character {
        'a'..='z' => character.to_ascii_uppercase() as i32,
        'A'..='Z' | '0'..='9' | ' ' => character as i32,
        _ => 0,
    }
}

/// The events Chromium needs for one key going down or up. A key that types
/// something is a key press and then the text it types.
pub fn key_events(key: &Key, down: bool, modifiers: Modifiers) -> Vec<KeyEvent> {
    let modifiers_held = flags(modifiers);
    let event = |kind: KeyEventType, code: i32, native: i32, character: u16| KeyEvent {
        type_: kind,
        modifiers: modifiers_held,
        windows_key_code: code,
        native_key_code: native,
        character,
        unmodified_character: character,
        ..Default::default()
    };
    let kind = if down {
        KeyEventType::RAWKEYDOWN
    } else {
        KeyEventType::KEYUP
    };
    match key {
        Key::Named(key) => {
            let (code, native, character) = named(*key);
            let mut events = vec![event(kind, code, native, character)];
            // Enter and Tab also arrive as text.
            if down && matches!(key, NamedKey::Enter | NamedKey::Tab) {
                events.push(event(KeyEventType::CHAR, code, native, character));
            }
            events
        }
        Key::Character(text) => {
            let first = text.chars().next().unwrap_or_default();
            let (code, place) = (key_code_of(first), place_of(first));
            let mut events = vec![event(kind, code, place, first as u16)];
            // With command or control held it is a shortcut, not text.
            if down && !modifiers.meta && !modifiers.control {
                let mut units = [0; 2];
                for text in text.chars() {
                    for unit in text.encode_utf16(&mut units) {
                        events.push(event(KeyEventType::CHAR, *unit as i32, place, *unit));
                    }
                }
            }
            events
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_has_one_place_whatever_shift_makes_it_type() {
        assert_eq!(place_of('k'), place_of('K'));
        assert_eq!(place_of('/'), place_of('?'));
        assert_eq!(place_of('é'), place_of('日'));
        let keys = "1234567890-=qwertyuiop[]asdfghjkl;'`\\zxcvbnm,./ ";
        let places: std::collections::HashSet<i32> = keys.chars().map(place_of).collect();
        assert_eq!(places.len(), keys.len(), "two keys share a place");
        assert!(!places.contains(&place_of('é')));
    }
}
