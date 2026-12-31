//! Key names, bindings and the conditions they depend on.

use remex_config::{Packages, Value};
use std::collections::HashMap;

pub mod mods {
    pub const SUPER: u8 = 1;
    pub const CTRL: u8 = 2;
    pub const ALT: u8 = 4;
    pub const SHIFT: u8 = 8;
}

/// The bit of a modifier.
pub(crate) fn mods_of(name: &str) -> Option<u8> {
    Some(match name.to_ascii_lowercase().as_str() {
        "super" | "command" | "cmd" | "win" => mods::SUPER,
        "ctrl" | "control" => mods::CTRL,
        "alt" | "option" => mods::ALT,
        "shift" => mods::SHIFT,
        "primary" if cfg!(target_os = "macos") => mods::SUPER,
        "primary" => mods::CTRL,
        _ => return None,
    })
}

/// A key with modifiers. `name` is a character or a name like `escape`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub mods: u8,
    pub name: String,
}

impl Key {
    pub fn new(mods: u8, name: &str) -> Key {
        Key { mods, name: name.to_owned() }
    }

    pub fn parse(text: &str) -> Option<Key> {
        let mut m = 0;
        let mut rest = text;
        // A plus sign may be the key itself.
        while let Some((name, after)) = rest.split_once('+').filter(|(n, a)| !n.is_empty() && !a.is_empty()) {
            m |= mods_of(name)?;
            rest = after;
        }
        let lower = rest.to_ascii_lowercase();
        let name = match lower.as_str() {
            "forward_slash" => "/",
            "backquote" => "`",
            "minus" => "-",
            "plus" => "+",
            "equals" => "=",
            "return" => "enter",
            "esc" => "escape",
            "pageup" | "page_up" => "pageup",
            "pagedown" | "page_down" => "pagedown",
            _ if rest.chars().count() == 1 && m & (mods::SUPER | mods::CTRL | mods::ALT) == 0 => rest,
            _ => &lower,
        };
        Some(Key::new(m, name))
    }

    /// The key as shown in menus on this platform.
    pub fn label(&self) -> String {
        let mut out = String::new();
        let mac = cfg!(target_os = "macos");
        for (bit, symbol, word) in [
            (mods::CTRL, "⌃", "Ctrl+"),
            (mods::ALT, "⌥", "Alt+"),
            (mods::SHIFT, "⇧", "Shift+"),
            (mods::SUPER, "⌘", "Super+"),
        ] {
            if self.mods & bit != 0 {
                out.push_str(if mac { symbol } else { word });
            }
        }
        out.push_str(&match self.name.as_str() {
            "enter" if mac => "↩".into(),
            "tab" if mac => "⇥".into(),
            "backspace" if mac => "⌫".into(),
            "delete" if mac => "⌦".into(),
            "escape" if mac => "⎋".into(),
            "left" => "←".into(),
            "right" => "→".into(),
            "up" => "↑".into(),
            "down" => "↓".into(),
            n if n.chars().count() == 1 => n.to_uppercase(),
            n => n[..1].to_uppercase() + &n[1..],
        });
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Equal,
    NotEqual,
    RegexMatch,
    NotRegexMatch,
    RegexContains,
    NotRegexContains,
}

impl Op {
    fn parse(name: &str) -> Option<Op> {
        Some(match name {
            "equal" => Op::Equal,
            "not_equal" => Op::NotEqual,
            "regex_match" => Op::RegexMatch,
            "not_regex_match" => Op::NotRegexMatch,
            "regex_contains" => Op::RegexContains,
            "not_regex_contains" => Op::NotRegexContains,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Op::Equal => "equal",
            Op::NotEqual => "not_equal",
            Op::RegexMatch => "regex_match",
            Op::NotRegexMatch => "not_regex_match",
            Op::RegexContains => "regex_contains",
            Op::NotRegexContains => "not_regex_contains",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Condition {
    pub key: String,
    pub op: Op,
    pub operand: Value,
    pub match_all: bool,
}

#[derive(Clone, Debug)]
pub struct Binding {
    pub keys: Vec<Key>,
    pub command: String,
    pub args: Value,
    pub context: Vec<Condition>,
}

#[derive(Default)]
pub struct Keymap {
    bindings: Vec<Binding>,
    by_first: HashMap<Key, Vec<usize>>,
}

pub enum Match<'a> {
    Command(&'a Binding),
    /// The keys begin a longer sequence.
    Prefix,
    None,
}

pub fn platform_name() -> &'static str {
    match std::env::consts::OS {
        "macos" => "OSX",
        "windows" => "Windows",
        _ => "Linux",
    }
}

/// The files with bindings that apply on this platform.
pub(crate) fn own_files(packages: &Packages, extension: &str) -> Vec<String> {
    let names = [format!("Default.{extension}"), format!("Default ({}).{extension}", platform_name())];
    let mut files = packages.with_extension(extension);
    files.retain(|f| names.iter().any(|n| f.rsplit('/').next() == Some(n)));
    files
}

/// The context of a binding, or nothing if one of its operators is unknown.
pub(crate) fn conditions(binding: &Value) -> Option<Vec<Condition>> {
    let mut context = Vec::new();
    for c in binding.get("context").map_or(&[][..], Value::items) {
        let Some(key) = c.str("key") else { continue };
        context.push(Condition {
            key: key.to_owned(),
            op: Op::parse(c.str("operator").unwrap_or("equal"))?,
            operand: c.get("operand").cloned().unwrap_or(Value::Bool(true)),
            match_all: c.bool("match_all").unwrap_or(false),
        });
    }
    Some(context)
}

impl Keymap {
    /// Reads all key bindings that apply on this platform.
    pub fn load(packages: &Packages) -> Keymap {
        let mut k = Keymap::default();
        for path in own_files(packages, "sublime-keymap") {
            packages.read_json(&path).iter().flat_map(Value::items).for_each(|v| k.add(v));
        }
        k
    }

    pub fn add(&mut self, v: &Value) {
        let keys: Option<Vec<Key>> =
            v.get("keys").map_or(&[][..], Value::items).iter().map(|k| Key::parse(k.as_str()?)).collect();
        let (Some(keys), Some(command)) = (keys.filter(|k| !k.is_empty()), v.str("command")) else { return };
        let Some(context) = conditions(v) else { return };
        self.by_first.entry(keys[0].clone()).or_default().push(self.bindings.len());
        self.bindings.push(Binding {
            keys,
            command: command.to_owned(),
            args: v.get("args").cloned().unwrap_or_default(),
            context,
        });
    }

    /// Finds what a sequence of keys does. Later bindings take precedence.
    pub fn find(&self, keys: &[Key], check: &mut dyn FnMut(&Condition) -> bool) -> Match<'_> {
        let Some(list) = keys.first().and_then(|k| self.by_first.get(k)) else { return Match::None };
        for b in list.iter().rev().map(|&i| &self.bindings[i]) {
            if b.keys.starts_with(keys) && b.context.iter().all(&mut *check) {
                return if b.keys.len() == keys.len() { Match::Command(b) } else { Match::Prefix };
            }
        }
        Match::None
    }

    /// The binding to show next to a command, preferring one without
    /// conditions.
    fn best_for(&self, command: &str, args: &Value) -> Option<&Binding> {
        let empty = |v: &Value| v.is_null() || v.as_object().is_some_and(|m| m.is_empty());
        let same =
            |b: &&Binding| b.command == command && (b.args == *args || (empty(&b.args) && empty(args)));
        let best = self
            .bindings
            .iter()
            .rev()
            .filter(same)
            .min_by_key(|b| (b.context.len(), b.keys.iter().any(|k| k.name.starts_with("keypad_"))))?;
        // The keys may do something else by now.
        let taken = (self.by_first.get(&best.keys[0])?.iter().rev().map(|&i| &self.bindings[i]))
            .find(|b| b.keys == best.keys && b.context.is_empty());
        let other = taken.is_some_and(|t| t.command != command) && best.context.is_empty();
        (!other).then_some(best)
    }

    pub fn keys_for(&self, command: &str, args: &Value) -> Option<String> {
        let b = self.best_for(command, args)?;
        Some(b.keys.iter().map(Key::label).collect::<Vec<_>>().join(" "))
    }

    /// Like [`Keymap::keys_for`] for menus, which show single keys only.
    pub fn single_key_for(&self, command: &str, args: &Value) -> Option<&Key> {
        let b = self.best_for(command, args)?;
        (b.keys.len() == 1).then(|| &b.keys[0])
    }

    pub fn len(&self) -> usize {
        self.bindings.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bindings.is_empty()
    }
}
