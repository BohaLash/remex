//! Key handling and the conditions of key bindings.

use crate::app::App;
use crate::keymap::{Condition, Key, Match, Op, mods};
use crate::mousemap::MouseBinding;
use crate::view::ViewId;
use crate::window::{Focus, WindowId};
use remex_config::{Map, Value};
use remex_regex::Regex;
use remex_syntax::Selector;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

thread_local! {
    static REGEXES: RefCell<HashMap<String, Option<Rc<Regex>>>> = RefCell::default();
}

fn regex(text: &str) -> Option<Rc<Regex>> {
    REGEXES.with_borrow_mut(|all| {
        all.entry(text.to_owned()).or_insert_with(|| Regex::new(text).ok().map(Rc::new)).clone()
    })
}

fn compare(c: &Condition, value: &Value) -> bool {
    let matches = |full: bool| {
        let (Some(text), Some(re)) = (value.as_str(), c.operand.as_str().and_then(regex)) else {
            return false;
        };
        if full { re.is_full_match(text) } else { re.is_match(text) }
    };
    match c.op {
        Op::Equal => *value == c.operand,
        Op::NotEqual => *value != c.operand,
        Op::RegexMatch => matches(true),
        Op::NotRegexMatch => !matches(true),
        Op::RegexContains => matches(false),
        Op::NotRegexContains => !matches(false),
    }
}

/// Checks a condition at every cursor.
fn per_region(
    app: &mut App,
    view: ViewId,
    c: &Condition,
    mut f: impl FnMut(&mut App, usize) -> bool,
) -> bool {
    let n = app.view(view).selection.len();
    // Conditions rarely differ between thousands of cursors.
    let n = n.min(1000);
    if c.match_all { (0..n).all(|i| f(app, i)) } else { (0..n).any(|i| f(app, i)) }
}

pub fn check(app: &mut App, c: &Condition) -> bool {
    let window = app.active_window.and_then(|w| app.window(w));
    let Some(view) = window.and_then(|w| w.focused_view()) else {
        // Without any view most conditions are about something absent.
        let value = window.is_some_and(|w| match c.key.as_str() {
            "panel_visible" => w.panel.is_some(),
            "overlay_visible" => w.overlay.is_some(),
            _ => false,
        });
        return compare(c, &Value::Bool(value));
    };
    let w = window.expect("a view was found in it");
    let flag = |v: bool| compare(c, &Value::Bool(v));
    let v = app.view(view);
    match c.key.as_str() {
        "auto_complete_visible" => flag(app.completions.is_visible(view)),
        "auto_complete_primed" => flag(app.completions.is_visible(view)),
        "popup_visible" => flag(app.popup.as_ref().is_some_and(|p| p.view == view)),
        "has_next_field" => flag(v.field + 1 < v.fields.len()),
        "has_prev_field" => flag(v.field > 0 && !v.fields.is_empty()),
        "num_selections" => compare(c, &Value::Int(v.selection.len() as i64)),
        "overlay_visible" | "overlay_has_focus" => flag(w.overlay.is_some()),
        "overlay_name" => compare(c, &w.overlay.as_ref().map_or("", |o| o.kind_name()).into()),
        "panel_visible" => flag(w.panel.is_some()),
        "panel_has_focus" => flag(w.focus == Focus::Panel && w.overlay.is_none()),
        "panel_input_has_focus" => {
            flag(w.focus == Focus::Panel && w.overlay.is_none() && w.panel_input.starts_with("input."))
        }
        "panel" => compare(c, &w.panel.as_deref().unwrap_or("").into()),
        "panel_type" => {
            let kind = match w.panel.as_deref() {
                Some(p) if p.starts_with("output.") => "output",
                Some("find" | "replace" | "find_in_files" | "incremental_find") => "find",
                Some(p @ ("console" | "input")) => p,
                _ => "",
            };
            compare(c, &kind.into())
        }
        "group_has_transient_sheet" => {
            flag(w.groups[w.active_group].transient.is_some_and(|t| Some(t) == w.active_view()))
        }
        "group_has_multiselect" => flag(w.groups[w.active_group].selected.len() > 1),
        "is_recording_macro" => flag(app.macros.recording),
        "read_only" => flag(app.buffer(view).read_only),
        "selection_empty" => per_region(app, view, c, |app, i| {
            compare(c, &Value::Bool(app.view(view).selection[i].is_empty()))
        }),
        key @ ("preceding_text" | "following_text" | "text") => {
            let key = key.to_owned();
            per_region(app, view, c, |app, i| {
                let (r, rope) = (app.view(view).selection[i], &app.buffer(view).rope);
                const MAX: usize = 4096;
                let range = match key.as_str() {
                    "preceding_text" => {
                        rope.line_start(r.begin()).max(r.begin().saturating_sub(MAX))..r.begin()
                    }
                    "following_text" => r.end()..rope.line_end(r.end()).min(r.end() + MAX),
                    _ => r.begin()..r.end().min(r.begin() + (1 << 20)),
                };
                compare(c, &rope.text(range).into())
            })
        }
        key @ ("selector" | "eol_selector") => {
            let eol = key == "eol_selector";
            let selector = Selector::new(c.operand.as_str().unwrap_or(""));
            per_region(app, view, c, |app, i| {
                let r = app.view(view).selection[i];
                let b = app.buffer_mut(view);
                let at = if eol { b.rope.line_end(r.b) } else { r.b };
                selector.matches(b.scope_at(at)) == (c.op == Op::Equal)
            })
        }
        "indented_block" => per_region(app, view, c, |app, i| {
            let (v, rope) = (app.view(view), &app.buffer(view).rope);
            let block = crate::cmd_lines::indented_block(rope, v.selection[i].b, v.options.tab_size);
            compare(c, &Value::Bool(block.is_some()))
        }),
        "is_javadoc" => per_region(app, view, c, |app, i| {
            let at = app.view(view).selection[i].b;
            let b = app.buffer_mut(view);
            let line = b.rope.text(b.rope.line_start(at)..at);
            let opens = ["/**", "/*!", "*"].iter().any(|p| line.trim_start().starts_with(p));
            compare(c, &Value::Bool(opens && Selector::new("comment.block").matches(b.scope_at(at))))
        }),
        "has_snippet" => {
            let has = crate::complete::snippet_at_cursor(app, view).is_some();
            flag(has)
        }
        "last_command" => {
            let last = app.buffer(view).last_command().map_or(String::new(), |s| s.command.clone());
            compare(c, &last.into())
        }
        key => {
            if let Some(name) = key.strip_prefix("setting.") {
                let value = v.settings.get(name).cloned().unwrap_or(Value::Bool(false));
                // An operand of `true` stands for any value that is not empty.
                return match c.operand.as_bool() {
                    Some(want) => (value.truthy() == want) == (c.op != Op::NotEqual),
                    None => compare(c, &value),
                };
            }
            app.plugins_context(view, c).unwrap_or(false)
        }
    }
}

/// A key as the platform reports it.
#[derive(Clone, Debug, PartialEq)]
pub struct KeyPress {
    /// The key without the effect of shift and other modifiers.
    pub key: Key,
    /// Text it would insert.
    pub text: String,
    /// The digit on the key if it has one only together with shift.
    pub digit: Option<Key>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyResult {
    /// A command ran, or the key belongs to a longer binding.
    Handled,
    /// Nothing is bound; the platform may handle the key itself.
    Unhandled,
}

impl App {
    pub fn key_press(&mut self, window: WindowId, press: &KeyPress) -> KeyResult {
        self.active_window = Some(window);
        let plain = press.key.mods & (mods::SUPER | mods::CTRL) == 0;
        let mut candidates = vec![press.key.clone()];
        candidates.extend(press.digit.clone());
        if !press.text.is_empty() && !press.text.chars().any(char::is_control) {
            // `"` is bound by its character, not as shift and a quote.
            if plain {
                candidates.push(Key::new(0, &press.text));
            } else if press.key.mods & mods::SHIFT != 0 {
                // A slash is a slash, also above the 7 of a German keyboard.
                let at = if press.text.chars().any(char::is_alphanumeric) { candidates.len() } else { 0 };
                candidates.insert(at, Key::new(press.key.mods & !mods::SHIFT, &press.text));
            }
        }
        // The side bar uses the keys that move the cursors elsewhere.
        if self.pending_keys.is_empty() && self.side_bar_key(window, press) {
            return KeyResult::Handled;
        }
        let pending = std::mem::take(&mut self.pending_keys);
        for key in candidates {
            let keys: Vec<Key> = pending.iter().cloned().chain([key]).collect();
            // The keymap is taken out so that conditions can use the rest.
            let keymap = std::mem::take(&mut self.prefs.keymap);
            let found = match keymap.find(&keys, &mut |c| self.check(c)) {
                Match::Command(b) => Some(Some((b.command.clone(), b.args.clone()))),
                Match::Prefix => Some(None),
                Match::None => None,
            };
            self.prefs.keymap = keymap;
            match found {
                Some(Some((command, args))) => {
                    if !pending.is_empty() {
                        self.status(Some(window), "");
                    }
                    self.run_key_command(&command, &args);
                    return KeyResult::Handled;
                }
                Some(None) => {
                    let label = keys.iter().map(Key::label).collect::<Vec<_>>().join(" ");
                    self.status(Some(window), &format!("{label}…"));
                    self.pending_keys = keys;
                    return KeyResult::Handled;
                }
                None => {}
            }
        }
        if !pending.is_empty() {
            self.status(Some(window), "");
            return KeyResult::Handled;
        }
        KeyResult::Unhandled
    }

    /// What packages do with a button of the mouse.
    pub fn mouse_binding(&mut self, button: &str, held: u8, clicks: usize) -> Option<MouseBinding> {
        if self.prefs.mousemap.is_empty() {
            return None;
        }
        let map = std::mem::take(&mut self.prefs.mousemap);
        let found = map.find(button, held, clicks, &mut |c| self.check(c)).cloned();
        self.prefs.mousemap = map;
        found
    }

    fn run_key_command(&mut self, command: &str, args: &Value) {
        self.run(command, args);
    }

    /// Inserts typed text, for keys without a binding.
    pub fn type_text(&mut self, window: WindowId, text: &str) {
        self.active_window = Some(window);
        if self.window(window).is_some_and(|w| w.focus == Focus::SideBar && w.overlay.is_none()) {
            return;
        }
        let mut args = Map::new();
        args.insert("characters", text);
        self.run("insert", &Value::Object(args));
    }

    /// Moves through the side bar while it has the focus.
    fn side_bar_key(&mut self, window: WindowId, press: &KeyPress) -> bool {
        let filters = self.filters(window);
        let Some(w) = self.window_mut(window) else { return false };
        if w.focus != Focus::SideBar || w.overlay.is_some() || press.key.mods != 0 {
            return false;
        }
        let rows = w.side_bar.rows();
        let at = rows.iter().position(|r| Some(&r.path) == w.side_bar.selected.as_ref());
        let next = match press.key.name.as_str() {
            "down" => at.map_or(0, |i| (i + 1).min(rows.len().saturating_sub(1))),
            "up" => at.map_or(0, |i| i.saturating_sub(1)),
            name @ ("right" | "left") => {
                let Some(row) = at.map(|i| &rows[i]) else { return true };
                if row.is_dir && row.expanded == (name == "left") {
                    w.side_bar.toggle(&row.path.clone(), &filters);
                } else if name == "left" {
                    w.side_bar.selected = row.path.parent().map(Into::into);
                }
                self.redraw = true;
                return true;
            }
            "enter" => {
                if let Some(row) = at.map(|i| rows[i].clone()) {
                    if row.is_dir {
                        w.side_bar.toggle(&row.path, &filters);
                    } else {
                        self.open_file(window, &row.path, Default::default());
                    }
                }
                self.redraw = true;
                return true;
            }
            "escape" => {
                self.focus_tabs(window);
                return true;
            }
            _ => return false,
        };
        w.side_bar.selected = rows.get(next).map(|r| r.path.clone());
        if let Some(row) = rows.get(next).filter(|r| !r.is_dir) {
            let path = row.path.clone();
            self.open_file(
                window,
                &path,
                crate::files::OpenFlags { transient: true, keep_focus: true, ..Default::default() },
            );
        }
        self.redraw = true;
        true
    }
}
