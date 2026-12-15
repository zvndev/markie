//! Markie patch: hardware keyboard and menu-shortcut conversion for UIKit.
//!
//! UIKit reports a hardware key as a `UIKey`: a HID usage code, the characters
//! it typed, the characters with no modifiers, and the modifier flags. This
//! module turns those into GPUI keystrokes, tracks which modifier keys are
//! held, decides when a held key repeats, and turns a GPUI keystroke into a
//! `UIKeyCommand` input for the menu bar.
//!
//! It takes plain numbers and strings, not UIKit objects, so it compiles and
//! its tests run on the Mac host as well as on iOS.

use gpui::{Keystroke, Modifiers};
use std::time::Duration;

/// HID usage codes (`UIKeyboardHIDUsage`) that need a name of their own.
pub mod hid {
    pub const A: isize = 0x04;
    pub const Z: isize = 0x1D;
    pub const RETURN: isize = 0x28;
    pub const ESCAPE: isize = 0x29;
    pub const BACKSPACE: isize = 0x2A;
    pub const TAB: isize = 0x2B;
    pub const SPACE: isize = 0x2C;
    pub const CAPS_LOCK: isize = 0x39;
    pub const F1: isize = 0x3A;
    pub const F12: isize = 0x45;
    pub const INSERT: isize = 0x49;
    pub const HOME: isize = 0x4A;
    pub const PAGE_UP: isize = 0x4B;
    pub const DELETE_FORWARD: isize = 0x4C;
    pub const END: isize = 0x4D;
    pub const PAGE_DOWN: isize = 0x4E;
    pub const RIGHT: isize = 0x4F;
    pub const LEFT: isize = 0x50;
    pub const DOWN: isize = 0x51;
    pub const UP: isize = 0x52;
    pub const KEYPAD_ENTER: isize = 0x58;
    pub const F13: isize = 0x68;
    pub const F24: isize = 0x73;
    pub const LEFT_CONTROL: isize = 0xE0;
    pub const LEFT_SHIFT: isize = 0xE1;
    pub const LEFT_ALT: isize = 0xE2;
    pub const LEFT_GUI: isize = 0xE3;
    pub const RIGHT_CONTROL: isize = 0xE4;
    pub const RIGHT_SHIFT: isize = 0xE5;
    pub const RIGHT_ALT: isize = 0xE6;
    pub const RIGHT_GUI: isize = 0xE7;
}

/// How long a key is held before it repeats, and how often it then repeats.
/// UIKit sends one `pressesBegan` per press and no repeats, so the window
/// repeats keys that GPUI handled itself. Keys left to the text system repeat
/// there.
pub const KEY_REPEAT_DELAY: Duration = Duration::from_millis(400);
pub const KEY_REPEAT_INTERVAL: Duration = Duration::from_millis(50);

/// The modifier a HID usage code is, if it is one.
pub fn modifier_key(code: isize) -> Option<ModifierKey> {
    Some(match code {
        hid::LEFT_CONTROL | hid::RIGHT_CONTROL => ModifierKey::Control,
        hid::LEFT_SHIFT | hid::RIGHT_SHIFT => ModifierKey::Shift,
        hid::LEFT_ALT | hid::RIGHT_ALT => ModifierKey::Alt,
        hid::LEFT_GUI | hid::RIGHT_GUI => ModifierKey::Platform,
        _ => return None,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModifierKey {
    Control,
    Shift,
    Alt,
    Platform,
}

/// The modifier keys held down, counted per physical key so that letting go
/// of one Shift while the other is held keeps Shift on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HeldModifiers {
    held: [bool; 8],
}

impl HeldModifiers {
    /// Records a modifier key going down or up. Returns the new modifiers if
    /// they changed.
    pub fn update(&mut self, code: isize, down: bool) -> Option<Modifiers> {
        if !(hid::LEFT_CONTROL..=hid::RIGHT_GUI).contains(&code) {
            return None;
        }
        let before = self.modifiers();
        self.held[(code - hid::LEFT_CONTROL) as usize] = down;
        let after = self.modifiers();
        (before != after).then_some(after)
    }

    /// Forgets every held key, for when the window loses the keyboard.
    /// Returns the cleared modifiers if any were held.
    pub fn clear(&mut self) -> Option<Modifiers> {
        let before = self.modifiers();
        *self = Self::default();
        (before != Modifiers::default()).then(Modifiers::default)
    }

    pub fn modifiers(&self) -> Modifiers {
        let held = |left: isize, right: isize| {
            self.held[(left - hid::LEFT_CONTROL) as usize]
                || self.held[(right - hid::LEFT_CONTROL) as usize]
        };
        Modifiers {
            control: held(hid::LEFT_CONTROL, hid::RIGHT_CONTROL),
            alt: held(hid::LEFT_ALT, hid::RIGHT_ALT),
            shift: held(hid::LEFT_SHIFT, hid::RIGHT_SHIFT),
            platform: held(hid::LEFT_GUI, hid::RIGHT_GUI),
            function: false,
        }
    }
}

/// GPUI's name for a key that has one, by HID usage code.
fn named_key(code: isize) -> Option<&'static str> {
    const F_KEYS: [&str; 24] = [
        "f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8", "f9", "f10", "f11", "f12", "f13", "f14",
        "f15", "f16", "f17", "f18", "f19", "f20", "f21", "f22", "f23", "f24",
    ];
    Some(match code {
        hid::RETURN | hid::KEYPAD_ENTER => "enter",
        hid::ESCAPE => "escape",
        hid::BACKSPACE => "backspace",
        hid::TAB => "tab",
        hid::SPACE => "space",
        hid::INSERT => "insert",
        hid::HOME => "home",
        hid::PAGE_UP => "pageup",
        hid::DELETE_FORWARD => "delete",
        hid::END => "end",
        hid::PAGE_DOWN => "pagedown",
        hid::RIGHT => "right",
        hid::LEFT => "left",
        hid::DOWN => "down",
        hid::UP => "up",
        hid::F1..=hid::F12 => F_KEYS[(code - hid::F1) as usize],
        hid::F13..=hid::F24 => F_KEYS[(code - hid::F13 + 12) as usize],
        _ => return None,
    })
}

/// Turns a hardware key press into a GPUI keystroke, the way GPUI's Mac
/// backend reads an `NSEvent`: `key` is the unmodified key, Shift stays a
/// modifier on letters and is folded into the character elsewhere
/// (`cmd-?`, not `cmd-shift-/`), and `key_char` is what the key would type,
/// absent while Command or Control is held.
///
/// Returns `None` for modifier keys, Caps Lock and keys that carry no
/// character UIKit can name.
pub fn keystroke(
    code: isize,
    characters: &str,
    characters_ignoring_modifiers: &str,
    modifiers: Modifiers,
) -> Option<Keystroke> {
    if modifier_key(code).is_some() || code == hid::CAPS_LOCK {
        return None;
    }
    let mut modifiers = modifiers;
    let types_text = !modifiers.control && !modifiers.platform;
    if let Some(name) = named_key(code) {
        let key_char = match name {
            "space" => Some(" "),
            "tab" => Some("\t"),
            "enter" => Some("\n"),
            _ => None,
        };
        return Some(Keystroke {
            modifiers,
            key: name.to_string(),
            key_char: key_char.map(str::to_string),
        });
    }

    let printable = |text: &str| !text.is_empty() && !text.chars().any(char::is_control);
    let mut base = characters_ignoring_modifiers.to_string();
    if !printable(&base) {
        // A letter key whose unmodified character UIKit left out: name it by
        // its position, as GPUI's keymaps expect.
        if (hid::A..=hid::Z).contains(&code) {
            base = char::from(b'a' + (code - hid::A) as u8).to_string();
        } else {
            return None;
        }
    }
    let base = base.to_lowercase();

    let key = if modifiers.shift && base.chars().all(|c| c.is_ascii_lowercase()) {
        base
    } else if modifiers.shift && !modifiers.alt && printable(characters) && characters != base {
        // Shift picked another character: `?` rather than `shift-/`.
        modifiers.shift = false;
        characters.to_string()
    } else {
        base
    };

    let key_char = (types_text && printable(characters)).then(|| characters.to_string());
    Some(Keystroke {
        modifiers,
        key,
        key_char,
    })
}

/// What a press should do once GPUI has seen it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PressRoute {
    /// GPUI handled it. UIKit's text system never sees it, and it repeats
    /// while held.
    Gpui,
    /// UIKit's text system gets it: unhandled typing, marked text, and keys
    /// GPUI passed on.
    System,
}

/// Decides where a key-down goes after GPUI's dispatch.
///
/// `handled` is whether GPUI stopped propagation. A key still composing in
/// an input method always goes to the system first, as on the Mac, and so
/// never reaches GPUI's keymap.
pub fn route_after_dispatch(handled: bool) -> PressRoute {
    if handled {
        PressRoute::Gpui
    } else {
        PressRoute::System
    }
}

/// Markie patch (lane H, ENG-9447): where a key-down goes, by key. Return
/// is GPUI's whether or not a binding stopped it, as on the Mac, where
/// AppKit turns Return into `insertNewline:` and GPUI dispatches it once as
/// a key and never types a line break for it. Passing an unhandled Return
/// on to UIKit typed a second, stray line break: a single-line field's Enter
/// propagates on purpose, so Go to Line went to the line and then broke it.
pub fn route_key_after_dispatch(key: &str, handled: bool) -> PressRoute {
    if key == "enter" {
        PressRoute::Gpui
    } else {
        route_after_dispatch(handled)
    }
}

/// Markie patch (lane H): the key behind text UIKit inserts, for the keys
/// of the on-screen keyboard that reach the app as text, not as presses:
/// Return and Tab. On the Mac both reach GPUI as keys and type nothing.
pub fn text_key(text: &str) -> Option<&'static str> {
    match text {
        "\n" | "\r" | "\r\n" => Some("enter"),
        "\t" => Some("tab"),
        _ => None,
    }
}

/// What a key types, as GPUI's keystrokes carry it.
pub fn key_char(key: &str) -> Option<&'static str> {
    match key {
        "enter" => Some("\n"),
        "tab" => Some("\t"),
        _ => None,
    }
}

/// A key a `UIKeyCommand` can name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuKeyInput {
    /// A character, sent as the command's input string.
    Text(String),
    Up,
    Down,
    Left,
    Right,
    Escape,
    Home,
    End,
    PageUp,
    PageDown,
    /// Forward delete.
    Delete,
    /// F1 to F12.
    Function(u8),
}

/// Modifier flags as `UIKeyModifierFlags` bits.
pub mod modifier_flags {
    pub const SHIFT: isize = 1 << 17;
    pub const CONTROL: isize = 1 << 18;
    pub const ALTERNATE: isize = 1 << 19;
    pub const COMMAND: isize = 1 << 20;
}

/// The `UIKeyCommand` input and modifier flags for a menu item's shortcut,
/// or `None` for keys a key command cannot carry.
pub fn menu_key_equivalent(keystroke: &Keystroke) -> Option<(MenuKeyInput, isize)> {
    let mut flags = 0;
    let modifiers = &keystroke.modifiers;
    if modifiers.platform {
        flags |= modifier_flags::COMMAND;
    }
    if modifiers.control {
        flags |= modifier_flags::CONTROL;
    }
    if modifiers.alt {
        flags |= modifier_flags::ALTERNATE;
    }
    if modifiers.shift {
        flags |= modifier_flags::SHIFT;
    }
    if modifiers.function {
        return None;
    }
    let input = match keystroke.key.as_str() {
        "up" => MenuKeyInput::Up,
        "down" => MenuKeyInput::Down,
        "left" => MenuKeyInput::Left,
        "right" => MenuKeyInput::Right,
        "escape" => MenuKeyInput::Escape,
        "home" => MenuKeyInput::Home,
        "end" => MenuKeyInput::End,
        "pageup" => MenuKeyInput::PageUp,
        "pagedown" => MenuKeyInput::PageDown,
        "delete" => MenuKeyInput::Delete,
        "space" => MenuKeyInput::Text(" ".into()),
        "tab" => MenuKeyInput::Text("\t".into()),
        "enter" => MenuKeyInput::Text("\r".into()),
        "backspace" => MenuKeyInput::Text("\u{8}".into()),
        key if key.len() > 1 && key.starts_with('f') => {
            let number: u8 = key[1..].parse().ok()?;
            if !(1..=12).contains(&number) {
                return None;
            }
            MenuKeyInput::Function(number)
        }
        key if key.chars().count() == 1 => MenuKeyInput::Text(key.to_string()),
        _ => return None,
    };
    Some((input, flags))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mods(spec: &str) -> Modifiers {
        Modifiers {
            control: spec.contains("ctrl"),
            alt: spec.contains("alt"),
            shift: spec.contains("shift"),
            platform: spec.contains("cmd"),
            function: false,
        }
    }

    fn stroke(code: isize, chars: &str, plain: &str, spec: &str) -> String {
        let keystroke = keystroke(code, chars, plain, mods(spec)).expect("a keystroke");
        format!("{} {:?}", keystroke.unparse(gpui::OperatingSystem::Mac), keystroke.key_char)
    }

    #[test]
    fn named_keys_have_gpui_names() {
        assert_eq!(stroke(hid::LEFT, "", "", ""), "left None");
        assert_eq!(stroke(hid::RIGHT, "", "", "shift"), "shift-right None");
        assert_eq!(stroke(hid::UP, "", "", "cmd"), "cmd-up None");
        assert_eq!(stroke(hid::DOWN, "", "", "alt-shift"), "alt-shift-down None");
        assert_eq!(stroke(hid::ESCAPE, "\u{1b}", "\u{1b}", ""), "escape None");
        assert_eq!(stroke(hid::TAB, "\t", "\t", ""), "tab Some(\"\\t\")");
        assert_eq!(stroke(hid::TAB, "\t", "\t", "shift"), "shift-tab Some(\"\\t\")");
        assert_eq!(stroke(hid::RETURN, "\r", "\r", ""), "enter Some(\"\\n\")");
        assert_eq!(stroke(hid::KEYPAD_ENTER, "\r", "\r", ""), "enter Some(\"\\n\")");
        assert_eq!(stroke(hid::BACKSPACE, "\u{8}", "\u{8}", ""), "backspace None");
        assert_eq!(stroke(hid::DELETE_FORWARD, "", "", ""), "delete None");
        assert_eq!(stroke(hid::HOME, "", "", ""), "home None");
        assert_eq!(stroke(hid::END, "", "", "shift"), "shift-end None");
        assert_eq!(stroke(hid::PAGE_DOWN, "", "", ""), "pagedown None");
        assert_eq!(stroke(hid::SPACE, " ", " ", ""), "space Some(\" \")");
        assert_eq!(stroke(hid::F1, "", "", ""), "f1 None");
        assert_eq!(stroke(hid::F12, "", "", ""), "f12 None");
        assert_eq!(stroke(hid::F13, "", "", ""), "f13 None");
    }

    #[test]
    fn letters_keep_shift_and_type_their_character() {
        assert_eq!(stroke(0x05, "b", "b", ""), "b Some(\"b\")");
        assert_eq!(stroke(0x05, "B", "b", "shift"), "shift-b Some(\"B\")");
        // Command and Control type nothing.
        assert_eq!(stroke(0x05, "b", "b", "cmd"), "cmd-b None");
        assert_eq!(stroke(0x05, "B", "b", "cmd-shift"), "cmd-shift-b None");
        assert_eq!(stroke(0x04, "\u{1}", "a", "ctrl"), "ctrl-a None");
        // Option types its character but keeps the plain key for bindings.
        assert_eq!(stroke(0x16, "ß", "s", "alt"), "alt-s Some(\"ß\")");
        // UIKit sometimes reports Control letters with no plain character.
        assert_eq!(stroke(0x04, "\u{1}", "", "ctrl"), "ctrl-a None");
    }

    #[test]
    fn shift_folds_into_symbols() {
        // Shift-/ is ?, and Command-Shift-/ is cmd-?, as on the Mac.
        assert_eq!(stroke(0x38, "?", "/", "shift"), "? Some(\"?\")");
        assert_eq!(stroke(0x38, "?", "/", "cmd-shift"), "cmd-? None");
        assert_eq!(stroke(0x1F, "@", "2", "shift"), "@ Some(\"@\")");
        assert_eq!(stroke(0x2F, "[", "[", "cmd"), "cmd-[ None");
        assert_eq!(stroke(0x2E, "=", "=", "cmd"), "cmd-= None");
        // With Option the shifted character is unknown: Shift stays.
        assert_eq!(stroke(0x38, "¿", "/", "alt-shift"), "alt-shift-/ Some(\"¿\")");
    }

    #[test]
    fn modifier_keys_are_not_keystrokes() {
        for code in hid::LEFT_CONTROL..=hid::RIGHT_GUI {
            assert!(keystroke(code, "", "", Modifiers::default()).is_none());
        }
        assert!(keystroke(hid::CAPS_LOCK, "", "", Modifiers::default()).is_none());
        // A key UIKit cannot name.
        assert!(keystroke(0x87, "", "", Modifiers::default()).is_none());
    }

    #[test]
    fn held_modifiers_count_each_physical_key() {
        let mut held = HeldModifiers::default();
        assert_eq!(held.update(hid::LEFT_SHIFT, true), Some(mods("shift")));
        assert_eq!(held.update(hid::RIGHT_SHIFT, true), None);
        assert_eq!(held.update(hid::LEFT_SHIFT, false), None);
        assert_eq!(held.update(hid::LEFT_GUI, true), Some(mods("cmd-shift")));
        assert_eq!(held.update(hid::RIGHT_SHIFT, false), Some(mods("cmd")));
        assert_eq!(held.update(0x05, true), None, "not a modifier");
        assert_eq!(held.clear(), Some(Modifiers::default()));
        assert_eq!(held.clear(), None);
    }

    #[test]
    fn only_handled_keys_stay_with_gpui() {
        assert_eq!(route_after_dispatch(true), PressRoute::Gpui);
        assert_eq!(route_after_dispatch(false), PressRoute::System);
        // Lane H: Return is GPUI's either way; other keys follow `handled`.
        assert_eq!(route_key_after_dispatch("enter", false), PressRoute::Gpui);
        assert_eq!(route_key_after_dispatch("enter", true), PressRoute::Gpui);
        assert_eq!(route_key_after_dispatch("a", false), PressRoute::System);
        assert_eq!(route_key_after_dispatch("left", true), PressRoute::Gpui);
        assert_eq!(text_key("\n"), Some("enter"));
        assert_eq!(text_key("\r"), Some("enter"));
        assert_eq!(text_key("\t"), Some("tab"));
        assert_eq!(text_key("a\n"), None);
        assert_eq!(text_key(" "), None);
        assert_eq!(key_char("enter"), Some("\n"));
        assert_eq!(key_char("backspace"), None);
    }

    #[test]
    fn menu_shortcuts_become_key_command_inputs() {
        let eq = |spec: &str| menu_key_equivalent(&Keystroke::parse_with_os(spec, gpui::OperatingSystem::Mac).unwrap());
        use modifier_flags::*;
        assert_eq!(eq("cmd-b"), Some((MenuKeyInput::Text("b".into()), COMMAND)));
        assert_eq!(
            eq("cmd-shift-s"),
            Some((MenuKeyInput::Text("s".into()), COMMAND | SHIFT))
        );
        assert_eq!(
            eq("ctrl-cmd-f"),
            Some((MenuKeyInput::Text("f".into()), COMMAND | CONTROL))
        );
        assert_eq!(eq("cmd-alt-up"), Some((MenuKeyInput::Up, COMMAND | ALTERNATE)));
        assert_eq!(eq("cmd-["), Some((MenuKeyInput::Text("[".into()), COMMAND)));
        assert_eq!(eq("cmd-enter"), Some((MenuKeyInput::Text("\r".into()), COMMAND)));
        assert_eq!(eq("escape"), Some((MenuKeyInput::Escape, 0)));
        assert_eq!(eq("f5"), Some((MenuKeyInput::Function(5), 0)));
        assert_eq!(eq("f13"), None);
        assert_eq!(eq("cmd-delete"), Some((MenuKeyInput::Delete, COMMAND)));
    }
}
