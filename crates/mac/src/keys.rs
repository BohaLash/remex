//! From key events to the names that keymaps use, and to menu shortcuts.

use objc2::rc::Retained;
use objc2_app_kit::{NSEvent, NSEventModifierFlags as Flags};
use objc2_foundation::{NSDictionary, NSString, NSUserDefaults, ns_string};
use remex_editor::context::KeyPress;
use remex_editor::keymap::{Key, mods};
use std::cell::RefCell;
use std::collections::HashMap;

thread_local! {
    /// The keys that the user gave to menu items in the system's settings, and
    /// the titles of these items.
    static CUSTOM: RefCell<Vec<(u8, char, String)>> = const { RefCell::new(vec![]) };
}

/// Reads the shortcuts that the user made for this application or for all.
pub fn read_custom() {
    let name = ns_string!("NSUserKeyEquivalents");
    let defaults = NSUserDefaults::standardUserDefaults();
    let all = defaults.persistentDomainForName(ns_string!("NSGlobalDomain"));
    let all = all.and_then(|d| d.objectForKey(name));
    let mut found = HashMap::new();
    // Those for this application are the last, and win.
    let both = all.into_iter().chain(defaults.objectForKey(name));
    for d in both.filter_map(|d| d.downcast::<NSDictionary>().ok()) {
        for title in d.allKeys().iter() {
            let key = d.objectForKey(&title).and_then(|k| k.downcast::<NSString>().ok());
            if let (Ok(title), Some(key)) = (title.downcast::<NSString>(), key) {
                found.insert(title.to_string(), custom(&key.to_string()));
            }
        }
    }
    let found = found.into_iter().filter_map(|(title, key)| key.map(|(held, c)| (held, c, title)));
    CUSTOM.with(|c| c.replace(found.collect()));
}

/// Reads a shortcut as the system writes it, such as `@$k` for shift+cmd+k.
fn custom(text: &str) -> Option<(u8, char)> {
    let mut held = 0;
    let mut rest = text.chars();
    loop {
        held |= match rest.next()? {
            '@' if !rest.as_str().is_empty() => mods::SUPER,
            '^' if !rest.as_str().is_empty() => mods::CTRL,
            '~' if !rest.as_str().is_empty() => mods::ALT,
            '$' if !rest.as_str().is_empty() => mods::SHIFT,
            '\0' => return None,
            c => {
                let shift = if c.is_uppercase() { mods::SHIFT } else { 0 };
                return Some((held | shift, c.to_lowercase().next()?));
            }
        }
    }
}

/// The titles of the menu items that the user gave this key.
pub fn custom_items(e: &NSEvent) -> Vec<String> {
    CUSTOM.with(|all| {
        let all = all.borrow();
        let held = modifiers(e.modifierFlags());
        if !all.iter().any(|(m, ..)| *m == held) {
            return vec![];
        }
        let first =
            |s: Option<Retained<NSString>>| s.and_then(|s| s.to_string().to_lowercase().chars().next());
        let mut names = [
            first(e.charactersIgnoringModifiers()),
            first(e.charactersByApplyingModifiers(Flags::empty())),
            None,
        ];
        // Layouts without Latin letters.
        if !names[1].is_some_and(|c| c.is_ascii()) && !names[0].is_some_and(is_named) {
            names[2] = US.get(usize::from(e.keyCode())).and_then(|k| k.chars().next());
        }
        let fits = all.iter().filter(|(m, k, _)| *m == held && names.contains(&Some(*k)));
        fits.map(|(.., title)| title.clone()).collect()
    })
}

/// May this be made with the globe key? Arrows and the like always look so. With
/// it, arrows become Home and the like, or lose the mark of the keypad.
pub fn may_have_globe(e: &NSEvent) -> bool {
    let flags = e.modifierFlags();
    let first = e.charactersIgnoringModifiers().and_then(|s| s.to_string().chars().next());
    let plain = flags.contains(Flags::NumericPad) || !flags.contains(Flags::Control);
    flags.contains(Flags::Function) && first.is_some_and(|c| !(is_named(c) && plain))
}

/// Is this an arrow, a function key or the like?
fn is_named(c: char) -> bool {
    ('\u{F700}'..='\u{F8FF}').contains(&c)
}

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
    let named = first.is_some_and(is_named);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_of_the_system_settings() {
        assert_eq!(custom("@~^d"), Some((mods::SUPER | mods::ALT | mods::CTRL, 'd')));
        assert_eq!(custom("$@K"), Some((mods::SUPER | mods::SHIFT, 'k')));
        assert_eq!(custom("\u{F708}"), Some((0, '\u{F708}')));
        assert_eq!(custom("@$"), Some((mods::SUPER, '$')));
        assert_eq!(custom("\0"), None);
        assert_eq!(custom(""), None);
    }
}
