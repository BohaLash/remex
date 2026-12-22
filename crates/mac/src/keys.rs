//! From key events to the names that keymaps use, and to menu shortcuts.

use objc2_app_kit::{NSEvent, NSEventModifierFlags as Flags};
use remex_editor::context::KeyPress;
use remex_editor::keymap::{Key, mods};

pub fn modifiers(f: Flags) -> u8 {
    [
        (Flags::Command, mods::SUPER),
        (Flags::Control, mods::CTRL),
        (Flags::Option, mods::ALT),
        (Flags::Shift, mods::SHIFT),
    ]
    .iter()
    .filter(|(flag, _)| f.contains(*flag))
    .fold(0, |all, (_, m)| all | m)
}

/// Can this key be a shortcut of the system? Those have the command, control
/// or globe key. Arrows and the like always count as made with the globe key.
pub fn may_be_in_menu(e: &NSEvent) -> bool {
    let flags = e.modifierFlags();
    let first = e.charactersIgnoringModifiers().and_then(|s| s.to_string().chars().next());
    let named = first.is_some_and(|c| ('\u{F700}'..='\u{F8FF}').contains(&c));
    flags.intersects(Flags::Command | Flags::Control) || flags.contains(Flags::Function) && !named
}

/// Is this a shortcut that no menu of the system has? Without the key map
/// there are only those to hide and quit the application.
pub fn is_for_key_map(e: &NSEvent) -> bool {
    let flags = e.modifierFlags();
    let key = e.charactersIgnoringModifiers().map(|s| s.to_string().to_lowercase());
    let system = flags.contains(Flags::Command) && key.is_some_and(|k| k == "q" || k == "h");
    flags.intersects(Flags::Command | Flags::Control) && !system
}

/// Names of keys that do not stand for a character.
fn special(c: char) -> Option<String> {
    Some(
        match c {
            '\u{F700}' => "up",
            '\u{F701}' => "down",
            '\u{F702}' => "left",
            '\u{F703}' => "right",
            '\u{F727}' | '\u{F746}' => "insert",
            '\u{F728}' => "delete",
            '\u{F729}' => "home",
            '\u{F72B}' => "end",
            '\u{F72C}' => "pageup",
            '\u{F72D}' => "pagedown",
            '\u{F735}' => "context_menu",
            '\u{F739}' => "clear",
            '\u{7F}' | '\u{8}' => "backspace",
            '\u{1B}' => "escape",
            '\r' | '\n' => "enter",
            '\u{3}' => "keypad_enter",
            '\t' | '\u{19}' => "tab",
            ' ' => "space",
            '\u{F704}'..='\u{F722}' => return Some(format!("f{}", c as u32 - 0xF703)),
            _ => return None,
        }
        .to_owned(),
    )
}

/// Characters of an American keyboard, for layouts without Latin letters.
const US: [&str; 51] = [
    "a", "s", "d", "f", "h", "g", "z", "x", "c", "v", "", "b", "q", "w", "e", "r", "y", "t", "1", "2", "3",
    "4", "6", "5", "=", "9", "7", "-", "8", "0", "]", "o", "u", "[", "i", "p", "", "l", "j", "'", "k", ";",
    "\\", ",", "/", "n", "m", ".", "", "", "`",
];

pub fn press(e: &NSEvent) -> KeyPress {
    let flags = e.modifierFlags();
    let held = modifiers(flags);
    // With the command key some layouts change to Latin letters.
    let with = if held & mods::SUPER != 0 { Flags::Command } else { Flags::empty() };
    let plain = e.charactersByApplyingModifiers(with).map_or(String::new(), |s| s.to_string());
    let c = plain.chars().next();
    // Layouts give arrows and the like as control characters.
    let raw = e.charactersIgnoringModifiers().and_then(|s| s.to_string().chars().next());
    let name = raw.and_then(special).unwrap_or_else(|| {
        let shortcut = held & (mods::SUPER | mods::CTRL | mods::ALT) != 0;
        match c {
            Some(c) if shortcut && !c.is_ascii() => US
                .get(usize::from(e.keyCode()))
                .filter(|k| !k.is_empty())
                .map_or(c.to_string(), |k| (*k).to_owned()),
            Some(c) => c.to_lowercase().to_string(),
            None => String::new(),
        }
    });
    let typed = e.characters().map_or(String::new(), |s| s.to_string());
    let printable = |c: char| !c.is_control() && !('\u{F700}'..='\u{F8FF}').contains(&c);
    let text = if held & (mods::SUPER | mods::CTRL) == 0 && typed.chars().all(printable) {
        typed
    } else {
        String::new()
    };
    let mut held = held;
    let mut name = name;
    // Keymaps name characters that need the shift key by themselves.
    if held & (mods::SUPER | mods::CTRL | mods::ALT) == 0 && !text.is_empty() && name != "space" {
        name.clone_from(&text);
        held &= !mods::SHIFT;
    }
    KeyPress { key: Key::new(held, &name), text }
}

/// The text and modifiers of a menu shortcut.
pub fn equivalent(k: &Key) -> Option<(String, Flags)> {
    let c = match k.name.as_str() {
        "up" => '\u{F700}',
        "down" => '\u{F701}',
        "left" => '\u{F702}',
        "right" => '\u{F703}',
        "delete" => '\u{F728}',
        "home" => '\u{F729}',
        "end" => '\u{F72B}',
        "pageup" => '\u{F72C}',
        "pagedown" => '\u{F72D}',
        "backspace" => '\u{8}',
        "escape" => '\u{1B}',
        "enter" => '\r',
        "tab" => '\t',
        "space" => ' ',
        n => match n.strip_prefix('f').and_then(|n| n.parse::<u32>().ok()) {
            Some(i @ 1..=20) => char::from_u32(0xF703 + i)?,
            _ => Some(n).filter(|n| n.chars().count() == 1)?.chars().next()?,
        },
    };
    let mut flags = Flags::empty();
    flags.set(Flags::Command, k.mods & mods::SUPER != 0);
    flags.set(Flags::Control, k.mods & mods::CTRL != 0);
    flags.set(Flags::Option, k.mods & mods::ALT != 0);
    flags.set(Flags::Shift, k.mods & mods::SHIFT != 0);
    Some((c.to_string(), flags))
}
