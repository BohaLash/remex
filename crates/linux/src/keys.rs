//! Keyboards, with the library that all desktops use for their layouts.

use crate::dl::library;
use remex_editor::context::KeyPress;
use remex_editor::keymap::{Key, mods};
use std::ffi::{CString, c_char, c_int, c_void};
use std::ptr::{null, null_mut};

type Pointer = *mut c_void;

library! {
    Xkb = [c"libxkbcommon.so.0"];
    fn xkb_context_new(flags: c_int) -> Pointer;
    fn xkb_keymap_new_from_string(context: Pointer, text: *const c_char, format: c_int, flags: c_int) -> Pointer;
    fn xkb_keymap_new_from_names(context: Pointer, names: *const Names, flags: c_int) -> Pointer;
    fn xkb_keymap_unref(keymap: Pointer);
    fn xkb_keymap_num_layouts_for_key(keymap: Pointer, key: u32) -> u32;
    fn xkb_keymap_key_get_syms_by_level(keymap: Pointer, key: u32, layout: u32, level: u32, out: *mut *const u32) -> c_int;
    fn xkb_keymap_key_repeats(keymap: Pointer, key: u32) -> c_int;
    fn xkb_state_new(keymap: Pointer) -> Pointer;
    fn xkb_state_unref(state: Pointer);
    fn xkb_state_update_mask(state: Pointer, down: u32, latched: u32, locked: u32, a: u32, b: u32, layout: u32) -> c_int;
    fn xkb_state_key_get_one_sym(state: Pointer, key: u32) -> u32;
    fn xkb_state_key_get_layout(state: Pointer, key: u32) -> u32;
    fn xkb_state_mod_name_is_active(state: Pointer, name: *const c_char, kind: c_int) -> c_int;
    fn xkb_keysym_to_utf32(sym: u32) -> u32;
    fn xkb_compose_table_new_from_locale(context: Pointer, locale: *const c_char, flags: c_int) -> Pointer;
    fn xkb_compose_state_new(table: Pointer, flags: c_int) -> Pointer;
    fn xkb_compose_state_feed(state: Pointer, sym: u32) -> c_int;
    fn xkb_compose_state_get_status(state: Pointer) -> c_int;
    fn xkb_compose_state_get_utf8(state: Pointer, out: *mut c_char, size: usize) -> c_int;
    fn xkb_compose_state_reset(state: Pointer);
}

library! {
    XkbX11 = [c"libxkbcommon-x11.so.0"];
    fn xkb_x11_setup_xkb_extension(c: Pointer, major: u16, minor: u16, flags: c_int, a: *mut u16, b: *mut u16, event: *mut u8, error: *mut u8) -> c_int;
    fn xkb_x11_get_core_keyboard_device_id(c: Pointer) -> i32;
    fn xkb_x11_keymap_new_from_device(context: Pointer, c: Pointer, device: i32, flags: c_int) -> Pointer;
}

library! {
    Xcb = [c"libxcb.so.1"];
    fn xcb_connect(name: *const c_char, screen: *mut c_int) -> Pointer;
    fn xcb_connection_has_error(c: Pointer) -> c_int;
    fn xcb_disconnect(c: Pointer);
}

#[repr(C)]
pub struct Names {
    rules: *const c_char,
    model: *const c_char,
    layout: *const c_char,
    variant: *const c_char,
    options: *const c_char,
}

/// What a key press means.
#[derive(Debug, PartialEq)]
pub enum Pressed {
    Key(KeyPress),
    /// Part of a letter that is composed of several keys.
    Partial,
    /// Shift and the like.
    Nothing,
}

/// The keyboard as it is now.
pub struct Keyboard {
    xkb: &'static Xkb,
    context: Pointer,
    keymap: Pointer,
    state: Pointer,
    compose: Pointer,
    asked_compose: bool,
}

impl Keyboard {
    /// Without a layout keys mean nothing yet.
    pub fn new() -> Option<Keyboard> {
        let xkb = Xkb::get()?;
        let context = unsafe { xkb.xkb_context_new(0) };
        let k = Keyboard {
            xkb,
            context,
            keymap: null_mut(),
            state: null_mut(),
            compose: null_mut(),
            asked_compose: false,
        };
        (!context.is_null()).then_some(k)
    }

    pub fn is_ready(&self) -> bool {
        !self.state.is_null()
    }

    /// Uses a layout from now on. Returns whether it is a valid one.
    fn set_keymap(&mut self, keymap: Pointer) -> bool {
        if keymap.is_null() {
            return false;
        }
        // Safety: the old ones are not used anymore.
        unsafe {
            if !self.state.is_null() {
                self.xkb.xkb_state_unref(self.state);
                self.xkb.xkb_keymap_unref(self.keymap);
            }
            (self.keymap, self.state) = (keymap, self.xkb.xkb_state_new(keymap));
        }
        true
    }

    /// Reads a layout as Wayland gives it.
    pub fn load_text(&mut self, text: &[u8]) -> bool {
        let text = text.split(|b| *b == 0).next().unwrap_or(&[]);
        let Ok(text) = CString::new(text) else { return false };
        let keymap = unsafe { self.xkb.xkb_keymap_new_from_string(self.context, text.as_ptr(), 1, 0) };
        self.set_keymap(keymap)
    }

    /// Gets the layout of an X server. This needs a connection of its own, as
    /// the library is made for another one than ours.
    pub fn load_x11(&mut self) -> bool {
        let (Some(x), Some(xcb)) = (XkbX11::get(), Xcb::get()) else { return false };
        // Safety: the connection is checked, and closed at the end.
        unsafe {
            let c = xcb.xcb_connect(null(), null_mut());
            let mut keymap = null_mut();
            if xcb.xcb_connection_has_error(c) == 0
                && x.xkb_x11_setup_xkb_extension(c, 1, 0, 0, null_mut(), null_mut(), null_mut(), null_mut())
                    != 0
            {
                let device = x.xkb_x11_get_core_keyboard_device_id(c);
                keymap = x.xkb_x11_keymap_new_from_device(self.context, c, device, 0);
            }
            xcb.xcb_disconnect(c);
            self.set_keymap(keymap)
        }
    }

    /// Makes a layout from names such as `evdev`, `pc105`, `us,de`, empty ones
    /// for the defaults.
    pub fn load_names(&mut self, names: &[String]) -> bool {
        let name = |i: usize| CString::new(names.get(i).map_or("", |n| n)).unwrap_or_default();
        let all: [CString; 5] = std::array::from_fn(name);
        let at = |i: usize| if all[i].is_empty() { null() } else { all[i].as_ptr() };
        let names = Names { rules: at(0), model: at(1), layout: at(2), variant: at(3), options: at(4) };
        let keymap = unsafe { self.xkb.xkb_keymap_new_from_names(self.context, &names, 0) };
        self.set_keymap(keymap)
    }

    /// Which modifiers are down, only for the next key, or locked, and which of
    /// several layouts is in use.
    pub fn set_modifiers(&mut self, down: u32, latched: u32, locked: u32, layout: u32) {
        if self.is_ready() {
            unsafe { self.xkb.xkb_state_update_mask(self.state, down, latched, locked, 0, 0, layout) };
        }
    }

    pub fn held(&self) -> u8 {
        if !self.is_ready() {
            return 0;
        }
        const EFFECTIVE: c_int = 1 << 3;
        let is = |name: &std::ffi::CStr| unsafe {
            self.xkb.xkb_state_mod_name_is_active(self.state, name.as_ptr(), EFFECTIVE) == 1
        };
        [(c"Mod4", mods::SUPER), (c"Control", mods::CTRL), (c"Mod1", mods::ALT), (c"Shift", mods::SHIFT)]
            .into_iter()
            .fold(0, |all, (name, bit)| if is(name) { all | bit } else { all })
    }

    pub fn repeats(&self, code: u32) -> bool {
        self.is_ready() && unsafe { self.xkb.xkb_keymap_key_repeats(self.keymap, code) } != 0
    }

    /// The symbol of a key without any modifier, in one of the layouts.
    fn plain(&self, code: u32, layout: u32) -> u32 {
        self.symbol(code, layout, 0)
    }

    /// The same with shift in the usual layouts, if the level is one.
    fn symbol(&self, code: u32, layout: u32, level: u32) -> u32 {
        let mut syms = null();
        // Safety: the list belongs to the layout.
        unsafe {
            let n = self.xkb.xkb_keymap_key_get_syms_by_level(self.keymap, code, layout, level, &mut syms);
            if n > 0 { *syms } else { 0 }
        }
    }

    /// The name that a key has in key maps.
    fn name(&self, code: u32) -> Option<String> {
        let layout = unsafe { self.xkb.xkb_state_key_get_layout(self.state, code) };
        let sym = self.plain(code, layout);
        // The keypad has digits and other keys, depending on a lock.
        let now = unsafe { self.xkb.xkb_state_key_get_one_sym(self.state, code) };
        if let Some(n) = keypad(now).or_else(|| special(sym)) {
            return Some(n);
        }
        let char_of = |sym| char::from_u32(unsafe { self.xkb.xkb_keysym_to_utf32(sym) }).filter(|c| *c > ' ');
        let lower = |c: char| c.to_lowercase().collect::<String>();
        let own = char_of(sym);
        if let Some(c) = own.filter(char::is_ascii) {
            return Some(lower(c));
        }
        // Shortcuts are made for Latin letters. Another layout may have them,
        // or else the usual place of the key counts. Letters such as `ö` stay.
        let is_latin = own.is_some_and(|c| (c as u32) < 0x250);
        let all = unsafe { self.xkb.xkb_keymap_num_layouts_for_key(self.keymap, code) };
        let mut others = (0..all).filter_map(|l| char_of(self.plain(code, l))).filter(char::is_ascii);
        let found = if is_latin { None } else { others.next().or_else(|| usual(code)) };
        found.or(own).map(lower)
    }

    /// The text of a key with the modifiers that are held.
    fn text(&self, sym: u32) -> String {
        let c = char::from_u32(unsafe { self.xkb.xkb_keysym_to_utf32(sym) });
        c.filter(|c| *c as u32 != 0 && !c.is_control()).map_or(String::new(), String::from)
    }

    /// Feeds a symbol to the rules for letters that need several keys.
    fn compose(&mut self, sym: u32) -> Option<Pressed> {
        if !std::mem::replace(&mut self.asked_compose, true) {
            let of = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
            let locale = of("LC_ALL").or_else(|| of("LC_CTYPE")).or_else(|| of("LANG"));
            let locale = CString::new(locale.unwrap_or("C.UTF-8".into())).unwrap_or_default();
            // Safety: the table is kept as long as its state.
            unsafe {
                let new =
                    |l: &CString| self.xkb.xkb_compose_table_new_from_locale(self.context, l.as_ptr(), 0);
                let mut table = new(&locale);
                if table.is_null() {
                    table = new(&c"en_US.UTF-8".to_owned());
                }
                if !table.is_null() {
                    self.compose = self.xkb.xkb_compose_state_new(table, 0);
                }
            }
        }
        if self.compose.is_null() {
            return None;
        }
        unsafe {
            if self.xkb.xkb_compose_state_feed(self.compose, sym) == 0 {
                return None;
            }
            match self.xkb.xkb_compose_state_get_status(self.compose) {
                1 => Some(Pressed::Partial),
                2 => {
                    let mut out = [0 as c_char; 64];
                    let n = self.xkb.xkb_compose_state_get_utf8(self.compose, out.as_mut_ptr(), out.len());
                    self.xkb.xkb_compose_state_reset(self.compose);
                    let bytes: Vec<u8> = out.iter().take(n.clamp(0, 63) as usize).map(|c| *c as u8).collect();
                    let text = String::from_utf8_lossy(&bytes).into_owned();
                    Some(Pressed::Key(KeyPress { key: Key::new(0, &text), text, digit: None }))
                }
                // The keys do not go together.
                3 => {
                    self.xkb.xkb_compose_state_reset(self.compose);
                    Some(Pressed::Partial)
                }
                _ => None,
            }
        }
    }

    pub fn is_control(&self, code: u32) -> bool {
        let sym = || unsafe { self.xkb.xkb_state_key_get_one_sym(self.state, code) };
        self.is_ready() && matches!(sym(), 0xFFE3 | 0xFFE4)
    }

    /// Drops the first keys of a letter that needs several.
    pub fn forget_partial(&mut self) {
        if !self.compose.is_null() {
            unsafe { self.xkb.xkb_compose_state_reset(self.compose) };
        }
    }

    /// What it means that a key went down. The code is that of X11.
    pub fn press(&mut self, code: u32) -> Pressed {
        if !self.is_ready() {
            return Pressed::Nothing;
        }
        let sym = unsafe { self.xkb.xkb_state_key_get_one_sym(self.state, code) };
        let held = self.held();
        if is_modifier(sym) {
            return Pressed::Nothing;
        }
        if held & (mods::CTRL | mods::SUPER | mods::ALT) != 0 {
            self.forget_partial();
        } else if let Some(p) = self.compose(sym) {
            return p;
        }
        let Some(name) = self.name(code) else { return Pressed::Nothing };
        // French keyboards need shift for digits.
        let digit = (10..20).contains(&code).then(|| usual(code)).flatten();
        let shifted = |c| unsafe {
            let layout = self.xkb.xkb_state_key_get_layout(self.state, code);
            self.symbol(code, layout, 1) == c as u32
        };
        let digit = digit.filter(|c| shifted(*c)).map(|c| Key::new(held, &c.to_string()));
        Pressed::Key(KeyPress { key: Key::new(held, &name), text: self.text(sym), digit })
    }
}

fn is_modifier(sym: u32) -> bool {
    matches!(sym, 0 | 0xFFE1..=0xFFEE | 0xFE01..=0xFE13 | 0xFF7E | 0xFF7F | 0xFF14)
}

/// Keys at the right of large keyboards.
fn keypad(sym: u32) -> Option<String> {
    let name = match sym {
        0xFF8D => "keypad_enter",
        0xFFAB => "keypad_plus",
        0xFFAD => "keypad_minus",
        0xFFAA => "*",
        0xFFAF => "/",
        0xFFAC | 0xFFAE => return char::from_u32(sym - 0xFF80).map(String::from),
        0xFFB0..=0xFFB9 => return char::from_u32(sym - 0xFF80).map(String::from),
        0xFF95 => "home",
        0xFF96 => "left",
        0xFF97 => "up",
        0xFF98 => "right",
        0xFF99 => "down",
        0xFF9A => "pageup",
        0xFF9B => "pagedown",
        0xFF9C => "end",
        0xFF9D => "clear",
        0xFF9E => "insert",
        0xFF9F => "delete",
        _ => return None,
    };
    Some(name.to_owned())
}

/// Names of keys that do not stand for a character.
fn special(sym: u32) -> Option<String> {
    let name = match sym {
        0x20 => "space",
        0xFF08 => "backspace",
        0xFF09 | 0xFE20 => "tab",
        0xFF0D => "enter",
        0xFF1B => "escape",
        0xFFFF => "delete",
        0xFF63 => "insert",
        0xFF50 => "home",
        0xFF51 => "left",
        0xFF52 => "up",
        0xFF53 => "right",
        0xFF54 => "down",
        0xFF55 => "pageup",
        0xFF56 => "pagedown",
        0xFF57 => "end",
        0xFF67 => "context_menu",
        0xFF13 | 0xFF6B => "break",
        0xFF0B => "clear",
        0xFFBE..=0xFFE0 => return Some(format!("f{}", sym - 0xFFBD)),
        0x1008_FF26 => "browser_back",
        0x1008_FF27 => "browser_forward",
        _ => return None,
    };
    Some(name.to_owned())
}

/// What an American keyboard has at this place.
fn usual(code: u32) -> Option<char> {
    const ROWS: [(u32, &str); 5] =
        [(10, "1234567890-="), (24, "qwertyuiop[]"), (38, "asdfghjkl;'"), (49, "`"), (51, "\\zxcvbnm,./")];
    ROWS.iter().find_map(|(first, keys)| keys.chars().nth(code.checked_sub(*first)? as usize))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHIFT: u32 = 1;
    const CTRL: u32 = 4;

    fn keyboard(layout: &str) -> Keyboard {
        let mut k = Keyboard::new().unwrap();
        let names = ["evdev", "pc105", layout, "", ""].map(str::to_owned);
        assert!(k.load_names(&names));
        k
    }

    fn press(k: &mut Keyboard, down: u32, layout: u32, code: u32) -> (u8, String, String) {
        k.set_modifiers(down, 0, 0, layout);
        match k.press(code) {
            Pressed::Key(p) => (p.key.mods, p.key.name, p.text),
            p => panic!("{p:?}"),
        }
    }

    fn is(found: (u8, String, String), mods: u8, name: &str, text: &str) {
        assert_eq!((found.0, &found.1[..], &found.2[..]), (mods, name, text));
    }

    #[test]
    fn names_and_text() {
        let mut k = keyboard("us");
        is(press(&mut k, 0, 0, 38), 0, "a", "a");
        is(press(&mut k, SHIFT, 0, 38), mods::SHIFT, "a", "A");
        is(press(&mut k, CTRL | SHIFT, 0, 38), mods::CTRL | mods::SHIFT, "a", "A");
        is(press(&mut k, SHIFT, 0, 61), mods::SHIFT, "/", "?");
        is(press(&mut k, 0, 0, 36), 0, "enter", "");
        is(press(&mut k, 0, 0, 65), 0, "space", " ");
        is(press(&mut k, SHIFT, 0, 23), mods::SHIFT, "tab", "");
        is(press(&mut k, 0, 0, 95), 0, "f11", "");
        is(press(&mut k, 0, 0, 104), 0, "keypad_enter", "");
        // Without the lock the keypad moves the cursor.
        is(press(&mut k, 0, 0, 79), 0, "home", "");
        k.set_modifiers(0, 0, 16, 0);
        assert!(matches!(k.press(79), Pressed::Key(p) if p.key.name == "7" && p.text == "7"));
        k.set_modifiers(1, 0, 0, 0);
        assert_eq!(k.press(50), Pressed::Nothing);
        assert!(k.repeats(38) && !k.repeats(50));
    }

    #[test]
    fn other_layouts() {
        let mut k = keyboard("ru,us");
        is(press(&mut k, 0, 0, 38), 0, "a", "ф");
        is(press(&mut k, CTRL, 0, 54), mods::CTRL, "c", "с");
        // Alone it has no Latin letters at all.
        let mut k = keyboard("gr");
        is(press(&mut k, CTRL, 0, 54), mods::CTRL, "c", "ψ");
        let mut k = keyboard("de");
        is(press(&mut k, 0, 0, 47), 0, "ö", "ö");
        is(press(&mut k, SHIFT, 0, 16), mods::SHIFT, "7", "/");
        // AltGr is no modifier for shortcuts.
        is(press(&mut k, 128, 0, 16), 0, "7", "{");
    }

    #[test]
    fn digits_with_shift() {
        let digit = |layout, code| {
            let mut k = keyboard(layout);
            k.set_modifiers(CTRL, 0, 0, 0);
            match k.press(code) {
                Pressed::Key(p) => p.digit.map(|k| k.name),
                p => panic!("{p:?}"),
            }
        };
        assert_eq!(digit("fr", 10).as_deref(), Some("1"));
        assert_eq!(digit("us", 10), None);
        assert_eq!(digit("fr", 24), None);
    }

    #[test]
    fn composed_letters() {
        let mut k = keyboard("de");
        k.set_modifiers(0, 0, 0, 0);
        assert_eq!(k.press(21), Pressed::Partial);
        is(press(&mut k, 0, 0, 26), 0, "é", "é");
        is(press(&mut k, 0, 0, 26), 0, "e", "e");
        assert_eq!(k.press(21), Pressed::Partial);
        k.forget_partial();
        is(press(&mut k, 0, 0, 26), 0, "e", "e");
    }
}
